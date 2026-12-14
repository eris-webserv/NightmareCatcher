use std::{
	sync::{Arc, mpsc},
	thread,
	time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use eframe::{
	egui::{self, Rect},
	egui_wgpu::{self, CallbackResources, CallbackTrait, ScreenDescriptor},
	wgpu,
};
use nc_renderer::{
	anim::Looker,
	compose::{self, Composed, Env, Frame, Pick, ViewBox},
	drawlist::{self, DrawList, Entry, Setup},
	glide,
	gpu::{BlitParams, Blitter, Gpu, Output, atlas::Atlas},
	icons::{self, IconCache},
	maptext::{self, Maptext},
	sheets::{IconSlot, cell_of},
	sight::Sight,
	types::{AtomKind, FastMap, FastSet},
	world::{Delta, Member, World},
};
use nc_connection::mouse::{self, tag};
use parking_lot::{Mutex, RwLock};

use crate::game::Input;

pub enum Feed {
	Delta { delta: Delta, tile: f32, tick_ms: f64 },
	File(u32, Arc<[u8]>),
	Decoded(u32, IconSlot),
	Style(String),
	Open { key: Arc<str>, map: Option<Arc<str>>, slot: Arc<Mutex<Option<Job>>> },
	Frame(Arc<str>),
	Cursor(u32),
	Measure { text: String, style: String, width: u16, id: u32 },
	#[cfg(feature = "debug")]
	Snapshot,
	Quit,
}

pub struct Job {
	out: Option<Arc<Output>>,
	blit: BlitParams,
	view: Arc<View>,
	built: Duration,
	#[cfg(feature = "tracy")]
	ready: std::time::Instant,
}

#[derive(Clone)]
pub struct Target {
	pub name: Arc<str>,
	pub pick: Pick,
	pub opacity: u8,
	pub flags: u64,
	pub at: mouse::Ref,
	pub loc: mouse::Ref,
}

#[derive(Default)]
pub struct View {
	targets: Vec<Target>,
	shown: [f32; 4],
	origin: [f32; 2],
	tile: f32,
}

pub struct Hit {
	pub target: Option<Target>,
	pub icon: [i32; 2],
	pub screen_loc: String,
	pub href: Option<Arc<str>>,
}

pub struct Cursor {
	pub image: egui::ColorImage,
	pub hotspot: [f32; 2],
}

pub struct Map {
	pub feed: mpsc::Sender<Feed>,
	panes: FastMap<String, Pane>,
	main: String,
	pub cursors: Arc<Mutex<FastMap<u32, Cursor>>>,
	css: String,
	pub ui_work: Duration,
}

#[derive(Default)]
struct Pane {
	job: Arc<Mutex<Option<Job>>>,
	blit: Option<BlitParams>,
	out: Option<Arc<Output>>,
	view: Arc<View>,
	drawn: Option<Rect>,
	shown: std::collections::VecDeque<std::time::Instant>,
	built: Duration,
	frame: Option<Duration>,
	asked: bool,
	live: bool,
}

pub fn key(control: &crate::skin::Control) -> String {
	control.id.to_lowercase()
}

fn stylesheet(control: &crate::skin::Control) -> String {
	let mut font = String::new();
	if let Some(family) = control.get("font-family").filter(|f| !f.is_empty()) {
		font += &format!("font-family: {family}; ");
	}
	if let Some(size) = control.get("font-size").and_then(|s| s.parse::<f32>().ok()).filter(|s| *s > 0.0) {
		font += &format!("font-size: {size}pt; ");
	}
	let style = control.get("font-style").unwrap_or_default().to_ascii_lowercase();
	if style.contains("bold") {
		font += "font-weight: bold; ";
	}
	if style.contains("italic") {
		font += "font-style: italic; ";
	}
	let color = control.get("text-color").filter(|c| c.starts_with('#')).unwrap_or("#ffffff");
	format!("body {{{font}color: {color}}}\nimg.icon {{width: 16px; height: 16px}}\n{}", control.get("style").unwrap_or_default())
}

struct Blits {
	device: Device,
	format: wgpu::TextureFormat,
	by: FastMap<Arc<str>, Blitter>,
}

#[derive(Clone)]
pub struct Device {
	gpu: wgpu::Device,
	queue: wgpu::Queue,
	work: crate::submission::Queue,
}

impl Device {
	#[cfg(feature = "debug")]
	fn submit_read(&self, ctx: &egui::Context, buffer: wgpu::CommandBuffer) -> Result<(), String> {
		let (done, wait) = mpsc::channel();
		buffer.on_submitted_work_done(move || { let _ = done.send(()); });
		self.work.push(vec![buffer], ctx);
		wait.recv().map_err(|_| "presentation stopped before snapshot readback".into())
	}

	pub fn flush(&self) { self.work.flush(); }
}

pub fn install(state: &egui_wgpu::RenderState) -> Device {
	let device = Device { gpu: state.device.clone(), queue: state.queue.clone(), work: crate::submission::Queue::install(state) };
	state.renderer.write().callback_resources.insert(Blits { device: device.clone(), format: state.target_format, by: FastMap::default() });
	device
}

pub fn start(world: mpsc::Sender<Input>, ctx: egui::Context, srgb: bool, device: Option<Device>) -> Map {
	let (feed, rx) = mpsc::channel();
	let decode = decoders(feed.clone());
	let mut render = Render {
		world: World::default(),
		tile: 32.0,
		tick_ms: 100.0,
		files: decode.1.clone(),
		decode: decode.0,
		slots: FastMap::default(),
		decoding: FastMap::default(),
		arrivals: 0,
		starved: false,
		asked: FastSet::default(),
		outs: FastMap::default(),
		generation: 1,
		srgb,
		ask: world,
		cursor_want: FastSet::default(),
		cursors: Arc::default(),
		maptext: Maptext::default(),
		particles: nc_renderer::particles::Systems::default(),
		#[cfg(feature = "debug")]
		snapshot: FastSet::default(),
		device,
		ctx: ctx.clone(),
	};
	let cursors = render.cursors.clone();
	thread::Builder::new()
		.name("nc-render".into())
		.spawn(move || {
			nc_tracy::thread!("nc-render");
			let mut wanted = FastSet::default();
			let mut later: Vec<(std::time::Instant, Arc<str>)> = Vec::new();
			let mut starved_until: Option<std::time::Instant> = None;
			loop {
				let now = std::time::Instant::now();
				let deadline = starved_until.or_else(|| later.iter().map(|(at, _)| *at).min());
				let first = match deadline {
					None => match rx.recv() {
						Ok(feed) => Some(feed),
						Err(_) => return,
					},
					Some(at) if at <= now => None,
					Some(at) => match rx.recv_timeout(at - now) {
						Ok(feed) => Some(feed),
						Err(mpsc::RecvTimeoutError::Timeout) => None,
						Err(mpsc::RecvTimeoutError::Disconnected) => return,
					},
				};
				{
					nc_tracy::zone!("render worker batch");
					let mut _feeds = 0u32;
					for feed in first.into_iter().chain(rx.try_iter()) {
						if matches!(feed, Feed::Quit) {
							return;
						}
						_feeds += 1;
						wanted.extend(render.feed(feed));
					}
					nc_tracy::plot!("render worker feed batch", _feeds);
				}
				// retries ride along with a real frame, or run off the beat when nothing else is going
				let now = std::time::Instant::now();
				if let Some(until) = starved_until {
					if now < until {
						continue;
					}
					starved_until = None;
				} else if wanted.is_empty() && later.iter().all(|(at, _)| *at > now) {
					continue;
				}
				later.retain(|(at, key)| *at > now || { wanted.insert(key.clone()); false });
				for key in std::mem::take(&mut wanted) {
					let started = std::time::Instant::now();
					let Some(mut made) = render.frame(&key) else {
						// a busy GPU clears up in a moment; a pane with nothing to show waits on its own, out of the others' way
						if std::mem::take(&mut render.starved) {
							wanted.insert(key);
						} else {
							later.push((started + RETRY, key));
						}
						continue;
					};
					later.retain(|(_, waiting)| *waiting != key);
					made.built = started.elapsed();
					let Some(out) = render.outs.get(&key) else { continue };
					*out.slot.lock() = Some(made);
					nc_tracy::frame!("map");
				}
				if !wanted.is_empty() {
					starved_until = Some(std::time::Instant::now() + STARVED);
				}
			}
		})
		.expect("render thread starts");
	Map { feed, panes: FastMap::default(), main: String::new(), cursors, css: String::new(), ui_work: Duration::ZERO }
}

// its icon decoders hold the feed, so the render thread never sees it close
impl Drop for Map {
	fn drop(&mut self) {
		let _ = self.feed.send(Feed::Quit);
	}
}

fn mouse_refs(world: &World, member: Member) -> (mouse::Ref, mouse::Ref) {
	// Packed x/y implicitly addresses the current grid z. A turf shown through
	// vis_contents on another level needs its full cell number instead.
	let turf = |(x, y, z)| {
		if z == world.rect.z { tag::turf(x, y) } else { (tag::TURF_CELL, world.cell(x, y, z)) }
	};
	match member {
		Member::Atom(kind, id) => {
			let tag = match kind { AtomKind::Obj => tag::OBJ, AtomKind::Mob => tag::MOB };
			let loc = world.get(kind, id).and_then(|t| t.tile).map_or(mouse::NULL, turf);
			((tag, id), loc)
		}
		Member::Turf { x, y, z, .. } => {
			let at = turf((x, y, z));
			(at, at)
		}
	}
}

type Files = Arc<RwLock<FastMap<u32, Arc<[u8]>>>>;

fn decoders(feed: mpsc::Sender<Feed>) -> (mpsc::Sender<u32>, Files) {
	let (tx, rx) = mpsc::channel::<u32>();
	let rx = Arc::new(Mutex::new(rx));
	let files: Files = Arc::default();
	let cache = Arc::new(IconCache::default());
	let workers = thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(2).clamp(1, 8));
	for n in 0..workers {
		let (rx, files, cache, feed) = (rx.clone(), files.clone(), cache.clone(), feed.clone());
		thread::Builder::new()
			.name(format!("nc-icons-{n}"))
			.spawn(move || {
				nc_tracy::thread!("nc-icons");
				while let Ok(id) = rx.lock().recv() {
					let bytes_of = |id| files.read().get(&id).cloned();
					let slot = icons::slot(icons::decode(id, &bytes_of, &cache));
					if feed.send(Feed::Decoded(id, slot)).is_err() {
						break;
					}
				}
			})
			.expect("icon thread starts");
	}
	(tx, files)
}

struct Render {
	world: World,
	tile: f32,
	tick_ms: f64,
	files: Files,
	decode: mpsc::Sender<u32>,
	slots: FastMap<u32, IconSlot>,
	decoding: FastMap<u32, u64>,
	arrivals: u64,
	starved: bool,
	asked: FastSet<u32>,
	outs: FastMap<Arc<str>, Out>,
	generation: u64,
	srgb: bool,
	ask: mpsc::Sender<Input>,
	cursor_want: FastSet<u32>,
	cursors: Arc<Mutex<FastMap<u32, Cursor>>>,
	maptext: Maptext,
	particles: nc_renderer::particles::Systems,
	#[cfg(feature = "debug")]
	snapshot: FastSet<Option<Arc<str>>>,
	device: Option<Device>,
	ctx: egui::Context,
}

struct Out {
	map: Option<Arc<str>>,
	slot: Arc<Mutex<Option<Job>>>,
	gpu: Option<Gpu>,
	stream: Option<crate::submission::Stream>,
	last: Option<(Frame, Composed)>,
	atlas: Atlas,
	list: Option<DrawList>,
	built: u64,
	sight: Option<(u64, Option<Sight>)>,
	screen_layout: Option<(u64, Option<[i32; 4]>)>,
	canvas_extra: [u32; 2],
}

const RETRY: Duration = Duration::from_millis(50);
const STARVED: Duration = Duration::from_micros(200);

fn now_ms() -> f64 {
	SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_secs_f64() * 1e3
}

impl Render {
	fn feed(&mut self, feed: Feed) -> Option<Arc<str>> {
		match feed {
			Feed::Delta { delta, tile, tick_ms } => {
				nc_tracy::plot!("world delta things", delta.things.len() as u32);
				nc_tracy::plot!("world delta appearances", delta.appearances.len() as u32);
				nc_tracy::plot!("world delta animations", delta.anims.len() as u32);
				let resized = self.tile != tile;
				(self.tile, self.tick_ms) = (tile, tick_ms);
				let changed = self.world.apply(delta, tile, tick_ms) || resized;
				nc_tracy::plot!("world scene changed", u32::from(changed));
				let world = &self.world;
				self.particles.retain(|owner| owner.atom_kind().and_then(|k| world.get(k, owner.id)).is_some_and(|t| t.particles.is_some()));
				self.generation += u64::from(changed);
			}
			Feed::File(id, bytes) => {
				let dependencies = icons::needs(&bytes).into_iter().collect();
				let font = self.maptext.add_font(&bytes);
				self.files.write().insert(id, bytes);
				let before = self.slots.len();
				self.slots.retain(|_, slot| matches!(slot, IconSlot::Ready(_)));
				let retried = self.slots.len() != before;
				self.arrivals += 1;
				if font || retried || self.asked.contains(&id) || self.outs.values().any(|out| out.list.as_ref().is_some_and(|l| l.need.contains(&id))) {
					self.generation += 1;
				}
				self.want(&dependencies);
			}
			Feed::Decoded(id, slot) => {
				let sent = self.decoding.remove(&id);
				if matches!(slot, IconSlot::Ready(_)) || sent == Some(self.arrivals) {
					self.slots.insert(id, slot);
				}
				self.maptext.retry();
				self.generation += 1;
			}
			Feed::Style(css) => {
				if self.maptext.set_stylesheet(&css) {
					self.generation += 1;
				}
			}
			Feed::Open { key, map, slot } => {
				self.outs.insert(key, Out { map, slot, gpu: None, stream: self.device.as_ref().map(|device| device.work.stream(3)), last: None, atlas: Atlas::default(), list: None, built: 0, sight: None, screen_layout: None, canvas_extra: [0; 2] });
			}
			Feed::Frame(key) => return Some(key),
			Feed::Cursor(app) => {
				self.cursor_want.insert(app);
			}
			Feed::Measure { text, style, width, id } => {
				let size = self.maptext.measure(&text, &style, u32::from(width)).map(|v| v.min(0xFFFE) as u16);
				let _ = self.ask.send(Input::Measured(id, size));
			}
			#[cfg(feature = "debug")]
			Feed::Snapshot => {
				self.snapshot.extend(self.outs.values().map(|out| out.map.clone()));
				return self.outs.iter().find(|(_, out)| out.map.is_none()).map(|(key, _)| key.clone());
			}
			Feed::Quit => {}
		}
		None
	}

	fn texts(&mut self, list: &DrawList) {
		nc_tracy::zone!("Render::texts");
		let missing = std::cell::RefCell::new(FastSet::default());
		let slots = &self.slots;
		let images = |src: &str, state: &str, dir: u8, frame: u32| -> Option<image::RgbaImage> {
			let hex = src.trim().trim_start_matches('[').trim_end_matches(']');
			let raw = u32::from_str_radix(hex.trim_start_matches("0x"), 16).ok()?;
			let id = raw & 0x00FF_FFFF;
			if raw >> 24 != 0x0C {
				return None;
			}
			let Some(IconSlot::Ready(sheet)) = slots.get(&id) else {
				missing.borrow_mut().insert(id);
				return None;
			};
			let index = sheet.state_of(state)?;
			let cell = cell_of(&sheet.states[index], dir, None, Some(frame.saturating_sub(1)));
			sheet.cells(index).get(cell).cloned()
		};
		for e in &list.arena {
			if let Some((text, boxed, _)) = &e.text {
				self.maptext.ensure(text, maptext::size(*boxed), &images);
			}
		}
		let missing = missing.into_inner();
		self.want(&missing);
	}

	fn want(&mut self, need: &FastSet<u32>) {
		let mut missing = Vec::new();
		let mut files = None;
		for &id in need {
			if self.slots.contains_key(&id) || self.decoding.contains_key(&id) {
				continue;
			}
			let files = files.get_or_insert_with(|| self.files.read());
			if files.contains_key(&id) {
				self.decoding.insert(id, self.arrivals);
				let _ = self.decode.send(id);
			} else if self.asked.insert(id) {
				missing.push(id);
			}
		}
		if !missing.is_empty() {
			let _ = self.ask.send(Input::Want(missing));
		}
	}

	fn frame(&mut self, key: &Arc<str>) -> Option<Job> {
		nc_tracy::zone!("Render::frame");
		let mut out = self.outs.remove(key)?;
		let job = self.frame_of(&mut out);
		self.outs.insert(key.clone(), out);
		job
	}

	fn frame_of(&mut self, out: &mut Out) -> Option<Job> {
		let permit = match &out.stream {
			// permits come back in wgpu's callbacks, which only run when someone polls
			Some(stream) => Some(stream.reserve().or_else(|| {
				let _ = self.device.as_ref()?.gpu.poll(wgpu::PollType::Poll);
				stream.reserve()
			}).or_else(|| {
				self.starved = true;
				None
			})?),
			None => None,
		};
		let now = now_ms();
		self.particles.step(&self.world, now);
		let (tile, tick_ms) = (self.tile, self.tick_ms);
		let looker = Looker { now, clock0: 0.0 };
		let setup = match &out.map {
			None => setup(&self.world, tile, &self.slots, now),
			Some(map) => Setup { map: Some(map.clone()), ..Setup::default() },
		};
		let stale = out.built != self.generation;
		if stale || out.list.as_ref().is_none_or(|l| l.animated > 0) {
			if out.map.is_none() && out.sight.as_ref().is_none_or(|(g, _)| *g != self.generation) {
				nc_tracy::zone!("sight");
				out.sight = Some((self.generation, Sight::new(&self.world)));
			}
			let sight = out.sight.as_ref().and_then(|(_, s)| s.as_ref());
			// an unchanged world with only animations running redraws just those atoms
			let patched = !stale && out.list.as_mut().is_some_and(|list| drawlist::reanimate(list, &self.world, &self.slots, &looker, sight, &setup, (tile, tile)));
			nc_tracy::plot!("drawlist incremental", u32::from(patched));
			static CHECK_REANIMATE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
			if patched && *CHECK_REANIMATE.get_or_init(|| std::env::var_os("NC_CHECK_REANIMATE").is_some()) {
				let full = drawlist::build(&self.world, &self.slots, &looker, sight, &setup, (tile, tile));
				let list = out.list.as_ref().expect("patched");
				let mut bad = (list.arena.len() != full.arena.len()) as usize;
				for (i, (a, b)) in list.arena.iter().zip(&full.arena).enumerate() {
					let same = a.x == b.x && a.y == b.y && a.color == b.color && a.matrix == b.matrix && a.transform == b.transform && a.icon == b.icon && a.state == b.state && a.layer == b.layer && a.bucket == b.bucket && a.sort_layer == b.sort_layer && a.order == b.order && a.foot == b.foot && a.dir == b.dir && a.blend == b.blend;
					if !same {
						bad += 1;
						if bad < 4 {
							eprintln!("[reanimate] entry {i} differs: patched x{} y{} t{:?} c{:?} | full x{} y{} t{:?} c{:?}", a.x, a.y, a.transform, a.color, b.x, b.y, b.transform, b.color);
						}
					}
				}
				eprintln!("[reanimate] {} entries, {bad} differ", list.arena.len());
			}
			if patched {
				let need = out.list.as_ref().map(|l| l.need.clone()).unwrap_or_default();
				self.want(&need);
			} else {
				let list = drawlist::build(&self.world, &self.slots, &looker, sight, &setup, (tile, tile));
				self.want(&list.need);
				self.texts(&list);
				out.list = Some(list);
				out.built = self.generation;
			}
		}
		let world = &self.world;
		if out.screen_layout.as_ref().is_none_or(|(g, _)| *g != self.generation) {
			let layout = drawlist::screen_layout(world, &self.slots, world.view_size(), (tile, tile), out.map.as_deref());
			out.screen_layout = Some((self.generation, layout));
		}
		let layout = out.screen_layout.and_then(|(_, l)| l);
		let (view, cam_glide) = match &out.map {
			None => camera(world, layout, now, tile)?,
			Some(_) => (pane_camera(layout, tile)?, None),
		};
		let (base, shown) = compose::frame_of(&view, tile);
		let [ex, ey] = out.canvas_extra;
		let mut frame = Frame { x0: base.x0 - ex as f32, y0: base.y0 - ey as f32, w: base.w + 2 * ex, h: base.h + 2 * ey };
		let offset = |e: &Entry| {
			if e.src.screen {
				return cam_glide;
			}
			let (kind, id) = e.src.mover?;
			glide::offset(world, world.get(kind, id)?, now, tile, tick_ms)
		};
		drawlist::sort_glides(out.list.as_mut()?, world.map_type, &offset);
		out.atlas.begin_frame();
		let limit = self.device.as_ref().map_or(wgpu::Limits::default().max_texture_dimension_2d, |device| device.gpu.limits().max_texture_dimension_2d);
		let composed = loop {
			let composed = compose::walk(out.list.as_ref()?, Env {
				frame,
				view: shown,
				icons: &self.slots,
				atlas: &mut out.atlas,
				world,
				maptext: &self.maptext,
				particles: &mut self.particles,
				now,
				background: [0.0, 0.0, 0.0, 1.0],
				tile: (tile, tile),
				offset: &offset,
			});
			let next = frame.fit(composed.required);
			if next == frame || next.w > limit || next.h > limit { break composed; }
			frame = next;
			out.canvas_extra = [(frame.w - base.w) / 2, (frame.h - base.h) / 2];
		};
		let blit = BlitParams {
			origin: [shown[0] - frame.x0, shown[1] - frame.y0],
			size: [view.w, view.h],
			height: frame.h as f32,
			srgb: u32::from(self.srgb),
			pad: [0; 2],
		};
		let mut composed = composed;
		let picks = std::mem::take(&mut composed.picks);
		let uploads = std::mem::take(&mut out.atlas.uploads);
		let same = uploads.is_empty() && out.last.as_ref().is_some_and(|(last_frame, last)| *last_frame == frame && composed.same_picture(last));
		let shown_out = self.device.as_ref().and_then(|shared| {
			let (device, queue) = (&shared.gpu, &shared.queue);
			let gpu = out.gpu.get_or_insert_with(|| Gpu::new(device, queue, Arc::default()));
			if same && let Some(prev) = gpu.output() {
				drop(permit);
				return Some(prev);
			}
			let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("map") });
			let mut buffers = gpu.run(device, queue, &mut encoder, &composed, frame, &uploads);
			buffers.push({
				nc_tracy::zone!("map encoder finish");
				encoder.finish()
			});
			nc_tracy::zone!("map publish");
			// The completed job schedules the repaint, not its GPU packet.
			out.stream.as_ref().expect("GPU stream").enqueue(permit.expect("reserved frame"), buffers);
			gpu.output()
		});
		if !same {
			out.last = Some((frame, composed));
		}
		#[cfg(feature = "debug")]
		if self.snapshot.remove(&out.map) {
			match self.save_snapshot(out, frame, shown, now, &offset) {
				Ok(path) => eprintln!("[render snapshot] saved {}", path.display()),
				Err(error) => eprintln!("[render snapshot] failed: {error}"),
			}
		}
		nc_tracy::zone!("pick targets");
		let targets = picks
			.into_iter()
			.filter_map(|pick| {
				let flags = pick.flags;
				let (at, loc) = mouse_refs(world, pick.atom);
				let opacity = pick.opacity;
				(opacity > 0).then(|| Target { name: world.name_of(pick.atom), at, loc, opacity, flags, pick })
			})
			.collect();
		let view = Arc::new(View { targets, shown, origin: setup.screen_origin, tile });
		if out.map.is_none() { self.cursors(); }
		Some(Job { out: shown_out, blit, view, built: Duration::ZERO, #[cfg(feature = "tracy")] ready: std::time::Instant::now() })
	}

	#[cfg(feature = "debug")]
	fn save_snapshot(&self, out: &Out, frame: Frame, view: [f32; 4], now: f64, offset: &dyn Fn(&Entry) -> Option<[f32; 2]>) -> std::io::Result<std::path::PathBuf> {
		use std::{fs, io::Error};
		let list = out.list.as_ref().ok_or_else(|| Error::other("no draw list"))?;
		let map: String = out.map.as_deref().unwrap_or("main").chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(80).collect();
		let path = std::env::temp_dir().join(format!("nc-render-{}-{}-{map}", std::process::id(), now_ms() as u64));
		fs::create_dir_all(path.join("resources"))?;
		fs::create_dir_all(path.join("decoded"))?;
		let targets: std::collections::BTreeMap<_, _> = list.targets.iter().map(|(name, &index)| (name.to_string(), index)).collect();
		let offsets: Vec<_> = list.arena.iter().map(offset).collect();
		let animations: Vec<_> = self.world.anims.iter().map(|(target, rec)| {
			let steps: Vec<_> = rec.steps.iter().map(|step| serde_json::json!({
				"from": step.from, "to": step.to, "time": step.time, "loop_count": step.loop_count,
				"easing": step.easing, "flags": step.flags, "delay": step.delay, "slice_delay": step.slice_delay,
				"from_appearance": self.world.app(step.from).map(|a| format!("{a:?}")),
				"to_appearance": self.world.app(step.to).map(|a| format!("{a:?}")),
			})).collect();
			serde_json::json!({ "target": [target.tag as u32, target.id], "t": rec.t, "t0": rec.t0, "steps": steps })
		}).collect();
		let metadata = serde_json::json!({
			"build": crate::build_info::current().to_string(),
			"frame": [frame.x0, frame.y0, frame.w as f32, frame.h as f32],
			"view": view, "now": now, "tile": [self.tile, self.tile],
			"background": [0.0, 0.0, 0.0, 1.0], "top": list.top,
			"targets": targets, "offsets": offsets, "map": out.map.as_deref(),
			"stylesheet": self.maptext.stylesheet(), "animations": animations,
		});
		fs::write(path.join("scene.json"), serde_json::to_vec(&metadata)?)?;
		fs::write(path.join("entries.txt"), format!("{:#?}", list.arena))?;
		if let Some((_, composed)) = &out.last {
			fs::write(path.join("ops.txt"), format!("{:#?}", composed.ops))?;
			fs::write(path.join("sprites.bin"), bytemuck::cast_slice(&composed.sprites))?;
			fs::write(path.join("passes.bin"), bytemuck::cast_slice(&composed.passes))?;
		}
		let files = self.files.read();
		let mut pending: Vec<_> = list.arena.iter().flat_map(|e| e.icon.into_iter().chain(e.filters.iter().filter_map(|f| f.icon_used()))).collect();
		pending.extend(files.iter().filter(|(_, bytes)| bytes.starts_with(&[0, 1, 0, 0]) || bytes.starts_with(b"OTTO") || bytes.starts_with(b"true")).map(|(&id, _)| id));
		let mut seen = FastSet::default();
		while let Some(id) = pending.pop() {
			if !seen.insert(id) { continue; }
			if let Some(bytes) = files.get(&id) {
				fs::write(path.join("resources").join(format!("{id}.bin")), bytes)?;
				pending.extend(icons::needs(bytes));
			}
			// one sheet the dmi encoder chokes on (zero-width state) shouldn't eat the whole snapshot
			if let Some(IconSlot::Ready(sheet)) = self.slots.get(&id)
				&& let Err(error) = sheet.save(fs::File::create(path.join("decoded").join(format!("{id}.dmi")))?)
			{
				eprintln!("[render snapshot] skipped decoded {id}: {error}");
			}
		}
		if let (Some(gpu), Some(device)) = (&out.gpu, &self.device) {
			gpu.read_with_submit(&device.gpu, 0, 0, frame.w, frame.h, |buffer| device.submit_read(&self.ctx, buffer)).map_err(Error::other)?.save(path.join("render.png")).map_err(Error::other)?;
		}
		Ok(path)
	}

	fn cursors(&mut self) {
		let mut need = FastSet::default();
		for app in self.cursor_want.clone() {
			let Some(look) = self.world.app(app) else { continue };
			let Some(icon) = look.icon else {
				self.cursor_want.remove(&app);
				continue;
			};
			let Some(IconSlot::Ready(sheet)) = self.slots.get(&icon) else {
				need.insert(icon);
				continue;
			};
			self.cursor_want.remove(&app);
			let Some(state) = sheet.state_of(&look.icon_state) else { continue };
			let Some(cell) = sheet.cells(state).first() else { continue };
			let image = egui::ColorImage::from_rgba_unmultiplied([cell.width() as usize, cell.height() as usize], cell.as_raw());
			let hotspot = sheet.hotspot(state).map_or([0.0; 2], |[x, y]| [x.saturating_sub(1) as f32, y.saturating_sub(1) as f32]);
			self.cursors.lock().insert(app, Cursor { image, hotspot });
		}
		self.want(&need);
	}
}

fn client_pixel_lag(world: &World, icons: &FastMap<u32, IconSlot>, now: f64) -> [i32; 4] {
	let Some(app) = world.client_app.and_then(|id| world.app(id)) else { return [0; 4] };
	let looked = Looker { now, clock0: 0.0 }.look(world, icons, None, nc_renderer::types::Ref { tag: 16, id: 0 }, app);
	std::array::from_fn(|i| looked.look.offset[i] - app.offset[i])
}

fn setup(world: &World, tile: f32, icons: &FastMap<u32, IconSlot>, now: f64) -> Setup {
	let Some(view) = &world.view else { return Setup::default() };
	let Some((vx, vy, _)) = view.virtual_eye_tile else { return Setup { sight: true, ..Setup::default() } };
	let mid = [(vx as f32 - world.rect.x0 as f32) * tile, (vy as f32 - world.rect.y0 as f32) * tile];
	let (w, h) = (i32::from(view.size[0]), i32::from(view.size[1]));
	let lag = client_pixel_lag(world, icons, now);
	let [px, py, pw, pz] = std::array::from_fn(|i| (i32::from(view.pixel[i]) + lag[i]) as f32);
	Setup {
		screen_origin: [mid[0] - (w >> 1) as f32 * tile, mid[1] - (h >> 1) as f32 * tile],
		shift: Some([px + pw, py + pz]),
		sight: true,
		map: None,
	}
}

fn camera(world: &World, layout: Option<[i32; 4]>, now: f64, tile: f32) -> Option<(ViewBox, Option<[f32; 2]>)> {
	let view = world.view.as_ref()?;
	let (vx, vy, _) = view.virtual_eye_tile?;
	// when the eye is something else (like whoever's carrying you), stock copies that atom's glide every tick
	// and ignores the header's speed, which is your own mob's glide_size
	let followed = (view.eye != nc_renderer::types::Ref::atom(AtomKind::Mob, view.mob))
		.then(|| view.eye.atom_kind().and_then(|kind| world.get(kind, view.eye.id)))
		.flatten()
		.filter(|thing| thing.tile.is_some());
	let glide = match followed {
		Some(thing) => thing.glide.as_ref(),
		None => world.camera.as_ref(),
	}
	.and_then(|g| glide::sample(g, now, tile));
	let size = (i32::from(view.size[0]), i32::from(view.size[1]));
	let [sx0, sy0, sx1, sy1] = layout.unwrap_or([0, 0, size.0, size.1]);
	let [gx, gy] = glide.unwrap_or_default();
	let x = vx as f32 - (size.0 >> 1) as f32 + (sx0 + sx1) as f32 / 2.0 + gx / tile;
	let y = vy as f32 - (size.1 >> 1) as f32 + (sy0 + sy1) as f32 / 2.0 + gy / tile;
	let screen = ((sx1 - sx0) as f32, (sy1 - sy0) as f32);
	let view = ViewBox {
		x: (x - screen.0 / 2.0 - world.rect.x0 as f32) * tile,
		y: (y - screen.1 / 2.0 - world.rect.y0 as f32) * tile,
		w: screen.0 * tile,
		h: screen.1 * tile,
	};
	Some((view, glide))
}

fn pane_camera(layout: Option<[i32; 4]>, tile: f32) -> Option<ViewBox> {
	let [x0, y0, x1, y1] = layout?;
	Some(ViewBox { x: x0 as f32 * tile, y: y0 as f32 * tile, w: (x1 - x0) as f32 * tile, h: (y1 - y0) as f32 * tile })
}

struct Callback {
	key: Arc<str>,
	blit: BlitParams,
	out: Arc<Output>,
}

impl CallbackTrait for Callback {
	fn prepare(
		&self,
		device: &wgpu::Device,
		queue: &wgpu::Queue,
		_screen: &ScreenDescriptor,
		encoder: &mut wgpu::CommandEncoder,
		resources: &mut CallbackResources,
	) -> Vec<wgpu::CommandBuffer> {
		nc_tracy::zone!("map prepare");
		if let Some(blits) = resources.get_mut::<Blits>() {
			blits.device.flush();
			let format = blits.format;
			let blitter = blits.by.entry(self.key.clone()).or_insert_with(|| Blitter::new(device, format));
			let out = self.out.clone();
			blitter.prepare(device, queue, &self.blit, &out.view);
			encoder.on_submitted_work_done(move || drop(out));
		}
		Vec::new()
	}

	fn paint(&self, _info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &CallbackResources) {
		if let Some(blitter) = resources.get::<Blits>().and_then(|b| b.by.get(&self.key)) {
			blitter.paint(pass);
		}
	}
}

impl Pane {
	fn point(&self, pos: egui::Pos2) -> Option<[f32; 2]> {
		let (drawn, v) = (self.drawn?, &self.view);
		if !drawn.contains(pos) || v.tile <= 0.0 {
			return None;
		}
		let scale = drawn.width() / (v.shown[2] - v.shown[0]);
		Some([v.shown[0] + (pos.x - drawn.min.x) / scale, v.shown[3] - (pos.y - drawn.min.y) / scale])
	}

	fn under(&self, pos: egui::Pos2) -> Vec<Target> {
		let Some(p) = self.point(pos) else { return Vec::new() };
		let mut out: Vec<Target> = Vec::new();
		for t in self.view.targets.iter().rev() {
			if t.opacity != 0 && matches!(t.at.0, 1..=3) && t.pick.local(p).is_some() && !out.iter().any(|o| o.at == t.at) {
				out.push(t.clone());
			}
		}
		out
	}

	fn hit(&self, pos: egui::Pos2) -> Option<Hit> {
		let p = self.point(pos)?;
		let v = &self.view;
		let s = [p[0] - v.origin[0], p[1] - v.origin[1]];
		let part = |n: f32| format!("{}:{}", (n / v.tile).floor() as i32 + 1, n.rem_euclid(v.tile).floor() as i32 + 1);
		let screen_loc = format!("{},{}", part(s[0]), part(s[1]));
		let found = v.targets.iter().rev().find_map(|t| {
			let local = t.pick.hit(p)?;
			Some((t.clone(), local))
		});
		let icon = found.as_ref().map_or([0; 2], |(t, l)| [(l[0] + t.pick.icon_offset[0]).floor() as i32 + 1, (l[1] + t.pick.icon_offset[1]).floor() as i32 + 1]);
		Some(Hit { href: found.as_ref().and_then(|(t, _)| t.pick.href.clone()), target: found.map(|(t, _)| t), icon, screen_loc })
	}

	fn fresh(&self) -> bool {
		self.shown.back().is_some_and(|t| t.elapsed() < Duration::from_secs(1))
	}

	fn rate(&self) -> usize {
		if self.fresh() { self.shown.len() } else { 0 }
	}

	// the other maps' lines go under the main one, so their build cost adds up in one place
	fn fps_text(&self, others: &[(&str, &Pane)], ui_work: Duration) -> String {
		let ms = |d: Duration| d.as_secs_f32() * 1000.0;
		let frame = |pane: &Pane| pane.frame.map_or_else(|| "--".to_owned(), |d| format!("{:.2}", ms(d)));
		let mut text = format!("{} fps   build {:.2} ms   ui {:.2} ms   frame {} ms", self.rate(), ms(self.built), ms(ui_work), frame(self));
		let width = others.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
		for (name, pane) in others {
			text += &format!("\n{name:<width$}   {} fps   build {:.2} ms   frame {} ms", pane.rate(), ms(pane.built), frame(pane));
		}
		if !others.is_empty() {
			let total = self.built + others.iter().map(|(_, p)| p.built).sum::<Duration>();
			text += &format!("\n{:<width$}   total build {:.2} ms", "", ms(total));
		}
		text
	}

}

impl Map {
	pub fn under(&self, key: &str, pos: egui::Pos2) -> Vec<Target> {
		self.panes.get(key).map_or_else(Vec::new, |p| p.under(pos))
	}

	pub fn hit(&self, key: &str, pos: egui::Pos2) -> Option<Hit> {
		self.panes.get(key)?.hit(pos)
	}

	pub fn fps(&self, key: &str, ui: &egui::Ui) {
		let Some(main) = self.panes.get(key) else { return };
		let Some(rect) = main.drawn else { return };
		let others: Vec<(&str, &Pane)> = self.panes.iter().filter(|(k, p)| *k != key && p.fresh()).map(|(k, p)| (k.as_str(), p)).collect();
		let text = main.fps_text(&others, self.ui_work);
		let painter = ui.painter().with_clip_rect(rect);
		let at = rect.left_top() + egui::vec2(6.0, 6.0);
		let galley = painter.layout_no_wrap(text, egui::FontId::monospace(12.0), egui::Color32::WHITE);
		painter.rect_filled(Rect::from_min_size(at, galley.size()).expand(3.0), 2.0, egui::Color32::from_black_alpha(160));
		painter.galley(at, galley, egui::Color32::WHITE);
	}

	pub fn begin_layout(&mut self) {
		for pane in self.panes.values_mut() { pane.live = false; }
	}

	pub fn advance(&mut self, now: Instant) {
		for (key, pane) in &mut self.panes {
			if !pane.live { continue; }
			let Some(job) = pane.job.lock().take() else { continue };
			let _ = self.feed.send(Feed::Frame(Arc::from(key.as_str())));
			let main = *key == self.main;
			nc_tracy::plot!("map job accepted", u32::from(main));
			#[cfg(feature = "tracy")]
			if main { nc_tracy::plot!("map completed job age ms", job.ready.elapsed().as_secs_f64() * 1000.0); }
			pane.blit = Some(job.blit);
			pane.out = job.out.or(pane.out.take());
			pane.view = job.view;
			pane.built = job.built;
			pane.frame = pane.shown.back().map(|last| now - *last);
			if main && let Some(_interval) = pane.frame {
				nc_tracy::plot!("map frame interval ms", _interval.as_secs_f64() * 1000.0);
			}
			pane.shown.push_back(now);
			while pane.shown.front().is_some_and(|t| now - *t > Duration::from_secs(1)) { pane.shown.pop_front(); }
		}
	}

	pub fn drawn(&self, key: &str) -> Option<Rect> {
		self.panes.get(key)?.drawn
	}

	pub fn aspect(&self) -> Option<f32> {
		self.panes.get(&self.main)?.blit.map(|b| b.size[0] / b.size[1]).filter(|a| a.is_finite() && *a > 0.0)
	}

	pub fn show(&mut self, ui: &mut egui::Ui, control: &crate::skin::Control, rect: Rect, main: bool) {
		nc_tracy::zone!("UI::map handoff");
		let key = key(control);
		if main {
			let css = stylesheet(control);
			if css != self.css {
				let _ = self.feed.send(Feed::Style(css.clone()));
				self.css = css;
			}
			self.main.clone_from(&key);
		}
		let pane = self.panes.entry(key.clone()).or_insert_with(|| {
			let pane = Pane::default();
			let map = (!main).then(|| Arc::from(key.as_str()));
			let _ = self.feed.send(Feed::Open { key: Arc::from(key.as_str()), map, slot: pane.job.clone() });
			pane
		});
		ui.painter().rect_filled(rect, 0.0, egui::Color32::BLACK);
		let ppp = ui.ctx().pixels_per_point();
		let zoom = control.get("zoom").and_then(|z| z.parse::<f32>().ok()).filter(|z| z.is_finite() && *z > 0.0);
		let letterbox = control.get("letterbox").is_none_or(|v| matches!(v, "true" | "1"));
		pane.live = true;
		if !pane.asked {
			pane.asked = true;
			let _ = self.feed.send(Feed::Frame(Arc::from(key.as_str())));
		}
		let Some(blit) = pane.blit else { return };
		let natural = egui::Vec2::from(blit.size);
		let size = match zoom {
			Some(zoom) => natural * zoom / ppp,
			None if letterbox => natural * (rect.width() / natural.x).min(rect.height() / natural.y),
			None => rect.size(),
		};
		let shown = Rect::from_min_size(((rect.center() - size / 2.0) * ppp).round() / ppp, size);
		pane.drawn = Some(shown);
		let Some(out) = pane.out.clone() else { return };
		let callback = egui_wgpu::Callback::new_paint_callback(shown, Callback { key: Arc::from(key.as_str()), blit, out });
		ui.painter().with_clip_rect(rect).add(callback);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use nc_renderer::world::{Look, Thing, WHITE};

	#[test]
	fn clicks_through_openspace_keep_the_lower_level() {
		let mut world = World { map: (10, 8, 3), ..World::default() };
		world.rect = nc_renderer::world::Rect { x0: 3, x1: 3, y0: 4, y1: 4, z: 2 };
		let above = Member::Turf { cell: 203, x: 3, y: 4, z: 2 };
		let below = Member::Turf { cell: 123, x: 3, y: 4, z: 1 };
		let mob = Member::Atom(AtomKind::Mob, 42);
		world.cells.insert(203, 1);
		world.turf_vis.insert(203, vec![below]);
		world.turf_apps.insert(123, 2);
		world.on_cell.insert(123, vec![(AtomKind::Mob, 42)]);
		world.mobs.insert(42, Thing {
			kind: AtomKind::Mob, id: 42, app: 3, dir: 2, pixel: [0; 4], step: [0.0; 2],
			bounds: None, app_t: None, tile: Some((3, 4, 1)), vis: Vec::new(),
			flick: None, glide: None, particles: None,
		});
		world.objs.insert(7, Thing { kind: AtomKind::Obj, id: 7, app: 5, tile: None, ..world.mobs[&42].clone() });
		world.screen.push((AtomKind::Obj, 7));
		for (id, name, plane, flags, icon) in [
			(1, "open space", -10, 3 << 12, 1),
			(2, "floor", -106, 0, 1),
			(3, "person", -104, 0, 2),
			(4, "floor overlay", -103, 0, 1),
			(5, "click catcher", -110, 1 << 12, 1),
		] {
			world.appearances.insert(id, Arc::new(Look {
				name: name.into(), icon: Some(icon), icon_state: "".into(), maptext: "".into(),
				maptext_box: [0; 4], dir: 2, flags, layer: 3.0, plane, overlays: if id == 2 { Arc::new([4]) } else { Arc::new([]) },
				underlays: Arc::new([]), screen_loc: if id == 5 { "CENTER" } else { "" }.into(), invisibility: 0, rgba: WHITE,
				cm: None, offset: [0; 4], icon_wz: [0; 2], transform: None, blend_mode: 0,
				glide_size: 0.0, render_source: None, render_target: None, filters: Arc::new([]), vis_flags: 0,
			}));
		}
		let mut icons = FastMap::default();
		for id in 1..=2 {
			let mut image = image::RgbaImage::from_pixel(32, 32, image::Rgba([255; 4]));
			if id == 2 { image.put_pixel(0, 0, image::Rgba([0; 4])); }
			let mut png = std::io::Cursor::new(Vec::new());
			image.write_to(&mut png, image::ImageFormat::Png).unwrap();
			let bytes = Arc::from(png.into_inner());
			icons.insert(id, icons::slot(icons::decode(id, &|_| Some(Arc::clone(&bytes)), &IconCache::default())));
		}
		let tile = (32.0, 32.0);
		let list = drawlist::build(&world, &icons, &Looker { now: 0.0, clock0: 0.0 }, None, &Setup::default(), tile);
		let scene = compose::walk(&list, Env {
			frame: Frame { x0: 0.0, y0: 0.0, w: 32, h: 32 }, view: [0.0, 0.0, 32.0, 32.0],
			icons: &icons, atlas: &mut Atlas::default(), world: &world, maptext: &Maptext::default(),
			particles: &mut Default::default(), now: 0.0, background: [0.0; 4], tile, offset: &|_| None,
		});
		assert!(scene.picks.iter().any(|p| p.screen && p.hit([0.5, 31.5]).is_some()));
		let hit = |point| scene.picks.iter().rev().find(|p| p.hit(point).is_some()).unwrap().atom;
		assert_eq!(hit([16.5, 16.5]), mob);
		assert_eq!(hit([0.5, 31.5]), below);
		let lower = (7, 123);
		assert_eq!(mouse_refs(&world, mob), ((tag::MOB, 42), lower));
		assert_eq!(mouse_refs(&world, below), (lower, lower));
		let upper = tag::turf(3, 4);
		assert_eq!(mouse_refs(&world, above), (upper, upper));
	}
}
