use std::sync::Arc;

use dmi::icon::Icon;
use image::RgbaImage;

use crate::types::FastMap;

pub enum IconSlot {
	Ready(Arc<Sheet>),
	Failed(String),
}

pub struct Sheet {
	pub width: u32,
	pub height: u32,
	pub states: Vec<SheetState>,
	by_name: FastMap<Box<str>, usize>,
	icon: Arc<Icon>,
}

pub struct SheetState {
	pub dirs: u8,
	pub frames: u32,
	pub delays: Vec<f32>,
	pub loop_count: u32,
	pub rewind: bool,
	pub movement: bool,
}

impl Sheet {
	pub fn new(icon: Arc<Icon>) -> Self {
		let mut by_name: FastMap<Box<str>, usize> = FastMap::default();
		for (index, state) in icon.states.iter().enumerate() {
			let keep = match by_name.get(state.name.as_str()) {
				None => true,
				Some(&was) => icon.states[was].movement && !state.movement,
			};
			if keep {
				by_name.insert(state.name.as_str().into(), index);
			}
		}
		let states = icon
			.states
			.iter()
			.map(|state| SheetState {
				dirs: state.dirs,
				frames: state.frames,
				delays: state.delay.clone().unwrap_or_default(),
				loop_count: state.loop_flag.unwrap_or_default(),
				rewind: state.rewind,
				movement: state.movement,
			})
			.collect();
		Self {
			width: icon.width,
			height: icon.height,
			states,
			by_name,
			icon,
		}
	}

	pub fn state_name(&self, state: usize) -> &str {
		&self.icon.states[state].name
	}

	pub fn hotspot(&self, state: usize) -> Option<[u32; 2]> {
		self.icon.states[state].hotspot.as_ref().map(|h| [h.x, h.y])
	}

	pub fn cells(&self, state: usize) -> &[RgbaImage] {
		&self.icon.states[state].images
	}

	pub fn state_of(&self, name: &str) -> Option<usize> {
		self.by_name
			.get(name)
			.or_else(|| self.by_name.get(""))
			.copied()
	}

	pub fn state_named(&self, name: &str) -> Option<usize> {
		self.by_name.get(name).copied()
	}

	pub fn state_moving(&self, name: &str, moving: bool) -> Option<usize> {
		self.icon.states.iter().position(|s| s.name == name && s.movement == moving)
	}

	pub fn bytes(&self) -> usize {
		icon_bytes(&self.icon)
	}

	pub fn save(&self, mut writer: impl std::io::Write) -> std::io::Result<()> {
		self.icon.save(&mut writer).map(|_| ()).map_err(std::io::Error::other)
	}
}

pub fn icon_bytes(icon: &Icon) -> usize {
	icon.states
		.iter()
		.flat_map(|state| &state.images)
		.map(|cell| cell.as_raw().len())
		.sum()
}

pub fn dir_slot(dirs: u8, dir: u8, prev: Option<u8>) -> usize {
	let index = |dir: u8| match dir {
		2 => Some(0),
		1 => Some(1),
		4 => Some(2),
		8 => Some(3),
		6 => Some(4),
		10 => Some(5),
		5 => Some(6),
		9 => Some(7),
		_ => None,
	};
	if dirs < 4 {
		return 0;
	}
	let dir = if index(dir).is_some() { dir } else { 2 };
	if dirs >= 8 || dir & (dir - 1) == 0 {
		return index(dir).unwrap_or(0);
	}
	let (ns, ew) = (dir & 3, dir & 12);
	index(if prev == Some(ns) { ns } else { ew }).unwrap_or(0)
}

pub fn cell_of(state: &SheetState, dir: u8, prev: Option<u8>, frame: Option<u32>) -> usize {
	let frames = state.frames.max(1);
	let frame = frame.map_or_else(|| rest_frame(state), |frame| frame % frames);
	frame as usize * usize::from(state.dirs.max(1)) + dir_slot(state.dirs, dir, prev)
}

fn rest_frame(state: &SheetState) -> u32 {
	if state.loop_count >= 1 && state.frames > 1 {
		state.frames - 1
	} else {
		0
	}
}

fn pass(state: &SheetState) -> impl Iterator<Item = (u32, f64)> + Clone + '_ {
	let delay = move |k: u32| {
		state
			.delays
			.get(k as usize)
			.copied()
			.filter(|&d| d > 0.0)
			.map_or(1.0, f64::from)
	};
	let forward = (0..state.frames.max(1)).map(move |k| (k, delay(k)));
	let back = (1..state.frames.saturating_sub(1))
		.rev()
		.filter(move |_| state.rewind)
		.map(move |k| (k, delay(k)));
	forward.chain(back)
}

pub fn pass_ms(state: &SheetState) -> f64 {
	pass(state).map(|(_, d)| d).sum::<f64>() * 100.0
}

pub fn frame_at(state: &SheetState, ms: f64, once: bool) -> u32 {
	if state.frames < 2 {
		return 0;
	}
	let loops = if once { 1 } else { state.loop_count };
	let pass = pass(state);
	let total: f64 = pass.clone().map(|(_, d)| d).sum();
	let mut e = if loops >= 1 { ms.max(0.0) } else { ms } / 100.0;
	if loops >= 1 && e >= f64::from(loops) * total - 1e-9 {
		return if state.rewind {
			0
		} else {
			state.frames - 1
		};
	}
	e = e.rem_euclid(total);
	for (frame, delay) in pass {
		if e < delay - 1e-9 {
			return frame;
		}
		e -= delay;
	}
	0
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Timing {
	pub t0: Option<f64>,
	pub clock0: Option<f64>,
	pub flick: bool,
}

pub fn entry_frame(state: &SheetState, timing: Timing, now: f64, moving: bool) -> Option<u32> {
	if state.frames < 2 {
		return None;
	}
	// stock parks movement states on frame 0 until the atom actually moves
	if state.movement && !moving {
		return Some(0);
	}
	let start = if timing.flick || state.loop_count >= 1 {
		timing.t0
	} else {
		timing.clock0
	};
	Some(frame_at(state, now - start?, timing.flick))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn state(frames: u32, delays: &[f32], loop_count: u32, rewind: bool) -> SheetState {
		SheetState {
			dirs: 1,
			frames,
			delays: delays.to_vec(),
			loop_count,
			rewind,
			movement: false,
		}
	}

	const LOOPING: Timing = Timing {
		t0: Some(10_000.0),
		clock0: Some(0.0),
		flick: false,
	};

	#[test]
	fn a_state_that_loops_forever_runs_on_the_clock_not_the_atom() {
		let st = state(3, &[1.0, 2.0, 1.0], 0, false);
		assert_eq!(entry_frame(&st, LOOPING, 50.0, false), Some(0));
		assert_eq!(entry_frame(&st, LOOPING, 250.0, false), Some(1));
		assert_eq!(entry_frame(&st, LOOPING, 4_350.0, false), Some(2));
		assert_eq!(entry_frame(&st, LOOPING, -50.0, false), Some(2));
	}

	#[test]
	fn a_movement_state_sits_on_frame_0_until_the_atom_moves() {
		let st = SheetState { movement: true, ..state(4, &[], 0, false) };
		for now in [50.0, 150.0, 250.0, 350.0] {
			assert_eq!(entry_frame(&st, LOOPING, now, false), Some(0));
		}
		assert_eq!(entry_frame(&st, LOOPING, 250.0, true), Some(2));
	}

	#[test]
	fn rewind_plays_back_down_without_repeating_the_ends() {
		let st = state(4, &[], 0, true);
		let frames: Vec<u32> = (0..7)
			.map(|k| frame_at(&st, f64::from(k) * 100.0 + 50.0, false))
			.collect();
		assert_eq!(frames, [0, 1, 2, 3, 2, 1, 0]);
	}

	#[test]
	fn a_state_played_twice_counts_from_the_atom_and_stays_on_its_last_frame() {
		let st = state(3, &[], 2, false);
		let at = |ms| entry_frame(&st, LOOPING, 10_000.0 + ms, false);
		assert_eq!(at(150.0), Some(1));
		assert_eq!(at(450.0), Some(1));
		assert_eq!(at(650.0), Some(2));
		assert_eq!(at(5_000.0), Some(2));
		let rewound = state(3, &[], 1, true);
		assert_eq!(entry_frame(&rewound, LOOPING, 15_000.0, false), Some(0));
	}

	#[test]
	fn a_flick_plays_once_from_its_own_start_even_on_a_looping_state() {
		let st = state(2, &[], 0, false);
		let flick = Timing {
			t0: Some(1_000.0),
			clock0: Some(0.0),
			flick: true,
		};
		assert_eq!(entry_frame(&st, flick, 1_150.0, false), Some(1));
		assert_eq!(entry_frame(&st, flick, 9_000.0, false), Some(1));
		let unknown = Timing { t0: None, ..flick };
		assert_eq!(entry_frame(&st, unknown, 1_150.0, false), None);
	}

	#[test]
	fn a_diagonal_on_four_dirs_keeps_the_cardinal_it_faced() {
		assert_eq!(dir_slot(4, 5, Some(1)), 1);
		assert_eq!(dir_slot(4, 5, Some(2)), 2);
		assert_eq!(dir_slot(8, 5, None), 6);
		assert_eq!(dir_slot(1, 4, None), 0);
	}
}
