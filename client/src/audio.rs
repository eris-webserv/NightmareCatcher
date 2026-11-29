use std::{
	collections::{BTreeMap, VecDeque},
	io::Cursor,
	sync::{
		Arc,
		atomic::{AtomicBool, AtomicU64, Ordering},
		mpsc,
	},
	thread,
	time::{Duration, Instant},
};

use nc_connection::sound::{MUTE, PAUSED, Sound, UPDATE};
use nc_renderer::types::FastMap;
use rodio::{
	Decoder, DeviceTrait, Sink, Source,
	cpal::{
		self,
		traits::{HostTrait, StreamTrait},
	},
	dynamic_mixer::{self, DynamicMixerController},
};

const NONE: u32 = 0xFFFF;

pub enum Cmd {
	Sound(Sound),
	File(u32, Arc<[u8]>),
}

struct Output {
	_stream: cpal::Stream,
	mixer: Arc<DynamicMixerController<f32>>,
	rate: u32,
	failed: Arc<AtomicBool>,
}

impl Output {
	fn open() -> Result<Self, String> {
		let device = cpal::default_host().default_output_device().ok_or("no audio output device")?;
		let config = device.default_output_config().map_err(|e| e.to_string())?;
		let (mixer, mut samples) = dynamic_mixer::mixer::<f32>(config.channels(), config.sample_rate().0);
		let failed = Arc::new(AtomicBool::new(false));
		let flag = failed.clone();
		let stream = device
			.build_output_stream(
				&config.config(),
				move |data: &mut [f32], _| {
					nc_tracy::zone!("audio output mix");
					data.iter_mut().for_each(|s| *s = samples.next().unwrap_or(0.0));
				},
				move |error| {
					if !flag.swap(true, Ordering::Relaxed) {
						eprintln!("audio output failed, reopening: {error}");
					}
				},
				None,
			)
			.map_err(|e| e.to_string())?;
		stream.play().map_err(|e| e.to_string())?;
		Ok(Self { _stream: stream, mixer, rate: config.sample_rate().0, failed })
	}
}

struct Audio {
	output: Option<Output>,
	retry: Instant,
	channels: BTreeMap<u32, (Sink, Arc<Gains>)>,
	pending: VecDeque<(Instant, Sound)>,
	files: FastMap<u32, Arc<[u8]>>,
	automatic: u32,
}

pub fn start() -> mpsc::Sender<Cmd> {
	let (tx, rx) = mpsc::channel();
	thread::Builder::new()
		.name("nc-audio".into())
		.spawn(move || {
			nc_tracy::thread!("nc-audio");
			let mut audio = Audio { output: None, retry: Instant::now() - Duration::from_secs(5), channels: BTreeMap::new(), pending: VecDeque::new(), files: FastMap::default(), automatic: 65536 };
			loop {
				match rx.recv_timeout(Duration::from_millis(100)) {
					Ok(Cmd::Sound(sound)) => audio.queue(sound),
					Ok(Cmd::File(id, bytes)) => {
						audio.files.insert(id, bytes);
					}
					Err(mpsc::RecvTimeoutError::Timeout) => {}
					Err(mpsc::RecvTimeoutError::Disconnected) => break,
				}
				audio.update();
			}
		})
		.expect("audio thread starts");
	tx
}

struct Gains(AtomicU64, AtomicU64);

impl Default for Gains {
	fn default() -> Self {
		Self(AtomicU64::new(0), AtomicU64::new(0x3f8000003f800000))
	}
}

impl Gains {
	fn set(&self, [l, r]: [f32; 2]) {
		self.0.store(u64::from(l.to_bits()) | (u64::from(r.to_bits()) << 32), Ordering::Relaxed);
	}

	fn get(&self) -> [f32; 2] {
		let bits = self.0.load(Ordering::Relaxed);
		[f32::from_bits(bits as u32), f32::from_bits((bits >> 32) as u32)]
	}
}

fn spatial(position: Option<[f32; 4]>) -> [f32; 2] {
	let Some([x, y, z, falloff]) = position else { return [1.0, 1.0] };
	if [x, y, z].iter().any(|v| v.abs() > 1e9) {
		return [0.0, 0.0];
	}
	let distance = (x * x + y * y + z * z).sqrt();
	let near = if falloff > 0.0 { falloff } else { 1.0 };
	let gain = if distance <= near { 1.0 } else { near / distance };
	if x == 0.0 && z == 0.0 {
		// fmod's zero-horizontal-direction case
		return [gain * 0.875_f32.sqrt(); 2];
	}
	let pan = x / distance;
	let centre = (2.0 - pan * pan).sqrt();
	[gain * (centre - pan) * 0.5, gain * (centre + pan) * 0.5]
}

struct Panned<S: Source<Item = f32>> {
	inner: rodio::source::UniformSourceIterator<S, f32>,
	gains: Arc<Gains>,
	current: [f32; 2],
	target: [f32; 2],
	step: [f32; 2],
	remaining: u8,
	side: usize,
}

impl<S: Source<Item = f32>> Iterator for Panned<S> {
	type Item = f32;
	fn next(&mut self) -> Option<f32> {
		let sample = self.inner.next()?;
		if self.side == 0 {
			let target = self.gains.get();
			if target != self.target {
				self.target = target;
				self.step = std::array::from_fn(|i| (target[i] - self.current[i]) / 64.0);
				self.remaining = 64;
			}
		}
		let gain = self.current[self.side];
		self.side ^= 1;
		if self.side == 0 && self.remaining > 0 {
			self.remaining -= 1;
			self.current = if self.remaining == 0 { self.target } else { std::array::from_fn(|i| self.current[i] + self.step[i]) };
		}
		Some(sample * gain)
	}
}

impl<S: Source<Item = f32>> Source for Panned<S> {
	fn current_frame_len(&self) -> Option<usize> {
		self.inner.current_frame_len()
	}
	fn channels(&self) -> u16 {
		2
	}
	fn sample_rate(&self) -> u32 {
		self.inner.sample_rate()
	}
	fn total_duration(&self) -> Option<Duration> {
		self.inner.total_duration()
	}
}

fn panned<S: Source<Item = f32>>(source: S, gains: Arc<Gains>, rate: u32) -> Panned<S> {
	let current = gains.get();
	Panned { inner: rodio::source::UniformSourceIterator::new(source, 2, rate), gains, current, target: current, step: [0.0; 2], remaining: 0, side: 0 }
}

fn properties(sink: &Sink, gains: &Gains, sound: &Sound) {
	if sound.position.is_some() || sound.status & UPDATE == 0 {
		let [l, r] = spatial(sound.position);
		gains.1.store(u64::from(l.to_bits()) | (u64::from(r.to_bits()) << 32), Ordering::Relaxed);
	}
	let bits = gains.1.load(Ordering::Relaxed);
	let volume = if sound.status & MUTE != 0 { 0.0 } else { f32::from(sound.volume.min(255)) / 255.0 };
	gains.set([f32::from_bits(bits as u32) * volume, f32::from_bits((bits >> 32) as u32) * volume]);
	if sound.status & PAUSED != 0 {
		sink.pause();
	} else {
		sink.play();
	}
}

impl Audio {
	fn reset(&mut self) {
		self.channels.clear();
		self.pending.clear();
	}

	fn queue(&mut self, sound: Sound) {
		if sound.channel != 0 && !sound.wait && sound.status & UPDATE == 0 {
			self.pending.retain(|(_, p)| p.channel != sound.channel);
		}
		if self.pending.len() < 1024 {
			self.pending.push_back((Instant::now(), sound));
		}
	}

	fn update(&mut self) {
		nc_tracy::zone!("Audio::update");
		nc_tracy::plot!("audio active channels", self.channels.len() as f64);
		nc_tracy::plot!("audio pending sounds", self.pending.len() as f64);
		if self.output.as_ref().is_some_and(|o| o.failed.load(Ordering::Relaxed)) {
			self.output = None;
			self.channels.clear();
		}
		if self.output.is_none() && self.retry.elapsed() >= Duration::from_secs(2) {
			self.retry = Instant::now();
			match Output::open() {
				Ok(output) => self.output = Some(output),
				Err(error) => eprintln!("audio output unavailable: {error}"),
			}
		}
		let Some((mixer, output_rate)) = self.output.as_ref().map(|o| (o.mixer.clone(), o.rate)) else { return };
		self.channels.retain(|_, (sink, _)| !sink.empty());
		for _ in 0..self.pending.len() {
			let Some((started, sound)) = self.pending.pop_front() else { break };
			let channel = u32::from(sound.channel);
			if sound.status & UPDATE != 0 {
				if let Some((sink, gains)) = self.channels.get(&channel) {
					properties(sink, gains, &sound);
				}
				continue;
			}
			if sound.file == NONE || sound.file == u32::MAX {
				if channel == 0 { self.reset() } else { self.channels.remove(&channel); };
				continue;
			}
			let Some(bytes) = self.files.get(&sound.file).cloned() else {
				if started.elapsed() < Duration::from_secs(30) {
					self.pending.push_back((started, sound));
				}
				continue;
			};
			if let Err(error) = self.play(&mixer, output_rate, sound, channel, bytes) {
				eprintln!("sound: {error}");
			}
		}
	}

	fn play(&mut self, mixer: &Arc<DynamicMixerController<f32>>, output_rate: u32, sound: Sound, channel: u32, bytes: Arc<[u8]>) -> Result<(), String> {
		nc_tracy::zone!("Audio::decode and start");
		let decoder = Decoder::new(Cursor::new(bytes.clone())).map_err(|e| e.to_string())?;
		let rate = decoder.sample_rate();
		let channel = if channel == 0 {
			self.automatic = self.automatic.wrapping_add(1).max(65536);
			self.automatic
		} else {
			channel
		};
		if !sound.wait {
			self.channels.remove(&channel);
		}
		if !self.channels.contains_key(&channel) {
			if self.channels.len() >= 256 {
				return Err("channel limit reached".into());
			}
			let (sink, queue) = Sink::new_idle();
			let gains: Arc<Gains> = Arc::default();
			mixer.add(panned(queue, gains.clone(), output_rate));
			self.channels.insert(channel, (sink, gains));
		}
		let (sink, gains) = &self.channels[&channel];
		properties(sink, gains, &sound);
		if sound.frequency != 0.0 {
			let f = sound.frequency.abs();
			sink.set_speed(if f > 100.0 { f / rate as f32 } else { f });
		}
		if sound.repeat {
			sink.append(Decoder::new_looped(Cursor::new(bytes)).map_err(|e| e.to_string())?.convert_samples::<f32>());
		} else {
			sink.append(decoder.convert_samples::<f32>());
		}
		Ok(())
	}
}
