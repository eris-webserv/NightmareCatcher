// from seeker-mcp's core/render/ddmi.mjs (Sophie Wallace, WTFPL)
use std::{io::Cursor, sync::{Arc, LazyLock}};

use dmi::icon::{Icon, IconState};
use image::RgbaImage;

use crate::ddmi_ops::Op;

pub fn load(bytes: &[u8]) -> Result<Icon, String> {
	let mut icon = Icon::load(Cursor::new(bytes)).or_else(|dmi_err| {
		let png = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
			.map_err(|_| dmi_err.to_string())?
			.to_rgba8();
		Ok::<_, String>(Icon {
			width: png.width(),
			height: png.height(),
			states: vec![IconState {
				images: vec![png],
				..IconState::default()
			}],
			..Icon::default()
		})
	})?;
	for state in &mut icon.states {
		let delays = delays(state);
		state.delay = Some(delays);
	}
	Ok(icon)
}

fn delays(state: &IconState) -> Vec<f32> {
	let given = state.delay.as_deref().unwrap_or_default();
	(0..state.frames as usize)
		.map(|frame| given.get(frame).copied().unwrap_or(1.0))
		.collect()
}

enum Value {
	Resource(u32),
	Icon(Arc<Icon>),
	Color([u8; 4]),
	Number,
	Text(String),
}

pub fn run(ops: &[Op], icon_of: &mut impl FnMut(u32) -> Option<Arc<Icon>>) -> Option<Arc<Icon>> {
	let mut stack: Vec<Value> = Vec::new();
	for op in ops {
		match op {
			Op::Icon(id) => stack.push(Value::Resource(*id)),
			Op::Color(color) => stack.push(Value::Color(*color)),
			Op::Number(_) => stack.push(Value::Number),
			Op::Text(text) => stack.push(Value::Text(text.clone())),
			Op::Copy => {
				let copy = match stack.last() {
					Some(Value::Resource(id)) => Value::Resource(*id),
					Some(Value::Icon(icon)) => Value::Icon(Arc::clone(icon)),
					Some(Value::Color(color)) => Value::Color(*color),
					Some(Value::Number) => Value::Number,
					Some(Value::Text(text)) => Value::Text(text.clone()),
					None => continue,
				};
				stack.push(copy);
			}
			Op::Nothing => {}
			Op::Extract { dir, frame, moving } => {
				let state = text(stack.pop());
				let icon = top_shared(&mut stack, icon_of)?;
				if state.is_some() || *dir >= 0 || *frame >= 0 || *moving >= 0 {
					let extracted = extract_from(&icon, state.as_deref(), *dir, *frame, *moving);
					*stack.last_mut()? = Value::Icon(Arc::new(extracted));
				}
			}
			Op::Insert {
				dir,
				frame,
				moving,
				delay,
			} => {
				let state = text(stack.pop());
				let source = shared(stack.pop(), icon_of)?;
				let icon = top(&mut stack, icon_of)?;
				insert(
					icon,
					&source,
					state.as_deref(),
					*dir,
					*frame,
					*moving,
					*delay,
				);
			}
			Op::Blend { mode, x, y } => {
				let with = stack.pop();
				if let Some(Value::Color(color)) = with {
					blend_color(top(&mut stack, icon_of)?, color, *mode);
				} else {
					let source = shared(with, icon_of)?;
					blend_icon(top(&mut stack, icon_of)?, &source, *mode, *x, *y);
				}
			}
			Op::SwapColor { flag } => {
				let new = color(stack.pop());
				let old = color(stack.pop());
				swap_color(top(&mut stack, icon_of)?, old, new, *flag);
			}
			Op::DrawBox { x1, y1, x2, y2 } => {
				let color = color(stack.pop());
				draw_box(top(&mut stack, icon_of)?, color, *x1, *y1, *x2, *y2);
			}
			Op::Intensity { r, g, b } => intensity(top(&mut stack, icon_of)?, *r, *g, *b),
			Op::Flip(dir) => flip(top(&mut stack, icon_of)?, *dir),
			Op::Turn(angle) => turn(top(&mut stack, icon_of)?, *angle),
			Op::Shift { dir, offset, wrap } => {
				shift(top(&mut stack, icon_of)?, *dir, *offset, *wrap)
			}
			Op::MapColors(factors) => map_colors(top(&mut stack, icon_of)?, factors),
			Op::Scale { w, h } => scale(top(&mut stack, icon_of)?, i32::from(*w), i32::from(*h)),
			Op::Crop { x1, y1, x2, y2 } => crop(top(&mut stack, icon_of)?, *x1, *y1, *x2, *y2),
		}
	}
	if stack.is_empty() {
		return None;
	}
	shared(Some(stack.swap_remove(0)), icon_of)
}

fn text(value: Option<Value>) -> Option<String> {
	match value {
		Some(Value::Text(text)) => Some(text),
		_ => None,
	}
}

fn color(value: Option<Value>) -> [u8; 4] {
	match value {
		Some(Value::Color(color)) => color,
		_ => [0; 4],
	}
}

fn shared(value: Option<Value>, icon_of: &mut impl FnMut(u32) -> Option<Arc<Icon>>) -> Option<Arc<Icon>> {
	match value? {
		Value::Resource(id) => icon_of(id),
		Value::Icon(icon) => Some(icon),
		_ => None,
	}
}

fn top_shared(
	stack: &mut [Value],
	icon_of: &mut impl FnMut(u32) -> Option<Arc<Icon>>,
) -> Option<Arc<Icon>> {
	let value = stack.last_mut()?;
	if let Value::Resource(id) = value {
		*value = Value::Icon(icon_of(*id)?);
	}
	match value {
		Value::Icon(icon) => Some(Arc::clone(icon)),
		_ => None,
	}
}

fn top<'a>(
	stack: &'a mut [Value],
	icon_of: &mut impl FnMut(u32) -> Option<Arc<Icon>>,
) -> Option<&'a mut Icon> {
	let value = stack.last_mut()?;
	if let Value::Resource(id) = value {
		*value = Value::Icon(icon_of(*id)?);
	}
	match value {
		Value::Icon(icon) => Some(Arc::make_mut(icon)),
		_ => None,
	}
}

static TABLE: LazyLock<Box<[u8]>> = LazyLock::new(|| {
	(0..256 * 256)
		.map(|at: u32| {
			let scale = (f64::from(at >> 8) / 255.0) as f32;
			let product = (f64::from(at & 0xFF) * f64::from(scale)) as f32;
			(f64::from(product) + 0.5).floor().clamp(0.0, 255.0) as u8
		})
		.collect()
});

fn t(i: u8, j: u8) -> u8 {
	TABLE[usize::from(i) << 8 | usize::from(j)]
}

fn sat(v: i32) -> u8 {
	v.clamp(0, 255) as u8
}

fn f32_of(v: f64) -> f64 {
	f64::from(v as f32)
}

fn blank(w: u32, h: u32) -> RgbaImage {
	RgbaImage::new(w, h)
}

fn each_image(icon: &mut Icon) -> impl Iterator<Item = &mut RgbaImage> {
	icon.states
		.iter_mut()
		.flat_map(|state| state.images.iter_mut())
}

fn extract_from(icon: &Icon, state: Option<&str>, dir: i8, frame: i8, moving: i8) -> Icon {
	let (dir, frame) = (i32::from(dir), i32::from(frame));
	let mut out = Vec::new();
	for source in &icon.states {
		if moving >= 0 && source.movement != (moving != 0) {
			continue;
		}
		if state.is_some_and(|name| source.name != name) {
			continue;
		}
		if dir >= i32::from(source.dirs) || frame >= source.frames as i32 {
			continue;
		}
		let src_dirs = usize::from(source.dirs);
		let images: Vec<RgbaImage> = match (dir >= 0, frame >= 0) {
			(true, true) => {
				let idx = frame as usize * src_dirs + dir as usize;
				source.images.get(idx).cloned().into_iter().collect()
			}
			(true, false) => source.images.iter().enumerate()
				.filter(|(at, _)| at % src_dirs == dir as usize)
				.map(|(_, image)| image.clone())
				.collect(),
			(false, true) => {
				let f = frame as usize;
				source.images[f * src_dirs..(f + 1) * src_dirs].to_vec()
			}
			(false, false) => source.images.clone(),
		};
		let kept = IconState {
			name: if state.is_some() { String::new() } else { source.name.clone() },
			dirs: if dir >= 0 { 1 } else { source.dirs },
			frames: if frame >= 0 { 1 } else { source.frames },
			images,
			delay: if frame >= 0 {
				Some(vec![delays(source).get(frame as usize).copied().unwrap_or(1.0)])
			} else {
				source.delay.clone()
			},
			loop_flag: source.loop_flag,
			rewind: source.rewind,
			movement: if state.is_some() { false } else { source.movement },
			hotspot: source.hotspot,
			unknown_settings: source.unknown_settings.clone(),
		};
		out.push(kept);
		if state.is_some() {
			break;
		}
	}
	Icon { version: icon.version.clone(), width: icon.width, height: icon.height, states: out }
}

fn insert(
	icon: &mut Icon,
	source: &Icon,
	state: Option<&str>,
	dir: i8,
	frame: i8,
	moving: i8,
	delay: f32,
) {
	if source.width != icon.width || source.height != icon.height {
		scale(icon, source.width as i32, source.height as i32);
	}
	let name = state.unwrap_or("");
	let movement = moving > 0;
	let Some(from) = source
		.states
		.iter()
		.find(|s| s.name == name && s.movement == movement)
		.or(source.states.first())
	else {
		return;
	};
	let (w, h) = (icon.width, icon.height);
	let (dir, frame) = (i32::from(dir), i32::from(frame));
	let at = icon
		.states
		.iter()
		.position(|s| s.name == name && s.movement == movement);
	let at = match at {
		Some(at) if dir < 0 && frame < 0 => {
			insert_whole(&mut icon.states[at], from, w, h, delay);
			return;
		}
		Some(at) => at,
		None => {
			let (dirs, frames) = if dir < 0 && frame < 0 {
				(from.dirs, from.frames)
			} else {
				let dirs = match dir {
					..0 => from.dirs,
					0 => 1,
					1..4 => 4,
					_ => 8,
				};
				let frames = if frame >= 0 {
					frame as u32 + 1
				} else {
					from.frames
				};
				(dirs, frames)
			};
			icon.states.push(IconState {
				name: name.to_owned(),
				dirs,
				frames,
				images: vec![blank(w, h); usize::from(dirs) * frames as usize],
				delay: Some(vec![1.0; frames as usize]),
				movement,
				..IconState::default()
			});
			icon.states.len() - 1
		}
	};
	let state = &mut icon.states[at];
	let dirs = match dir {
		4.. => 8,
		1.. => state.dirs.max(4),
		_ => state.dirs,
	};
	let frames = if frame >= 0 {
		state.frames.max(frame as u32 + 1)
	} else {
		state.frames
	};
	grow_state(state, w, h, dirs, frames);
	let mut delays = delays(state);
	for (f, frame_delay) in delays.iter_mut().enumerate() {
		if frame >= 0 && f != frame as usize {
			continue;
		}
		for d in 0..usize::from(state.dirs) {
			if dir >= 0 && d != dir as usize {
				continue;
			}
			let source_frame = if frame >= 0 {
				0
			} else {
				f % from.frames as usize
			};
			let source_dir = if d < usize::from(from.dirs) { d } else { 0 };
			state.images[f * usize::from(state.dirs) + d] =
				from.images[source_frame * usize::from(from.dirs) + source_dir].clone();
		}
		if delay != 0.0 {
			*frame_delay = delay.abs();
		}
	}
	state.delay = Some(delays);
	if delay != 0.0 {
		state.rewind = delay < 0.0;
	}
}

fn insert_whole(state: &mut IconState, from: &IconState, w: u32, h: u32, delay: f32) {
	let dirs = state.dirs.max(from.dirs);
	let frames = state.frames.max(from.frames);
	let (old_dirs, old_frames) = (usize::from(state.dirs), state.frames as usize);
	let mut images = Vec::new();
	for f in 0..frames as usize {
		for d in 0..usize::from(dirs) {
			images.push(if f < old_frames && d < old_dirs {
				state.images[f * old_dirs + d].clone()
			} else {
				blank(w, h)
			});
		}
	}
	let (own, theirs) = (delays(state), delays(from));
	let mut delays: Vec<f32> = (0..frames as usize)
		.map(|f| own.get(f).or(theirs.get(f)).copied().unwrap_or(1.0))
		.collect();
	if from.dirs == 1 {
		let dirs = usize::from(dirs);
		for (k, image) in images.iter_mut().enumerate() {
			*image = from.images[(k / dirs) % from.frames as usize].clone();
		}
	}
	if delay != 0.0 {
		delays.fill(delay.abs());
		state.rewind = delay < 0.0;
	}
	state.dirs = dirs;
	state.frames = frames;
	state.images = images;
	state.delay = Some(delays);
}

fn grow_state(state: &mut IconState, w: u32, h: u32, dirs: u8, frames: u32) {
	if dirs == state.dirs && frames == state.frames {
		return;
	}
	let (old_dirs, old_frames) = (usize::from(state.dirs), state.frames as usize);
	let old_delays = delays(state);
	let mut images = Vec::new();
	for f in 0..frames as usize {
		for d in 0..usize::from(dirs) {
			let source_frame = if f < old_frames { f } else { f % old_frames };
			let source_dir = if d < old_dirs { d } else { 0 };
			images.push(
				(state
					.images
					.get(source_frame * old_dirs + source_dir)
					.cloned())
				.unwrap_or_else(|| blank(w, h)),
			);
		}
	}
	state.delay = Some(
		(0..frames as usize)
			.map(|f| {
				old_delays
					.get(f)
					.or(old_delays.get(f % old_frames))
					.copied()
					.unwrap_or(1.0)
			})
			.collect(),
	);
	state.dirs = dirs;
	state.frames = frames;
	state.images = images;
}

#[derive(Clone, Copy)]
enum Kernel {
	Add,
	Subtract,
	Multiply,
	Or,
	Overlay,
	Underlay,
}

fn kernel(mode: u8) -> Option<Kernel> {
	Some(match mode {
		0 | 3 => Kernel::Add,
		1 => Kernel::Subtract,
		2 => Kernel::Or,
		4 => Kernel::Multiply,
		7 => Kernel::Overlay,
		8 => Kernel::Underlay,
		_ => return None,
	})
}

fn blend_pixel(kernel: Kernel, d: &mut [u8], s: &[u8]) {
	let copy_color = |d: &mut [u8], alpha| {
		d[..3].copy_from_slice(&s[..3]);
		d[3] = alpha;
	};
	let channels = |d: &mut [u8], f: &dyn Fn(u8, u8) -> u8| {
		for c in 0..3 {
			d[c] = f(d[c], s[c]);
		}
	};
	match kernel {
		Kernel::Add | Kernel::Subtract | Kernel::Multiply => {
			if d[3] == 0 {
				return;
			}
			if s[3] == 0 {
				copy_color(d, 0);
				return;
			}
			match kernel {
				Kernel::Add => channels(d, &|a, b| sat(i32::from(a) + i32::from(b))),
				Kernel::Subtract => channels(d, &|a, b| sat(i32::from(a) - i32::from(b))),
				_ => channels(d, &t),
			}
			d[3] = t(d[3], s[3]);
		}
		Kernel::Or => {
			if s[3] == 0 {
				return;
			}
			if d[3] == 0 {
				copy_color(d, s[3]);
				return;
			}
			channels(d, &|a, b| sat(i32::from(a) + i32::from(b)));
			d[3] = 255 - t(255 - d[3], 255 - s[3]);
		}
		Kernel::Overlay => {
			let a = s[3];
			if a == 0 {
				return;
			}
			if a == 255 || d[3] == 0 {
				copy_color(d, a);
				return;
			}
			let na = 255 - a;
			channels(d, &|dc, sc| sat(i32::from(t(na, dc)) + i32::from(t(a, sc))));
			d[3] = 255 - t(na, 255 - d[3]);
		}
		Kernel::Underlay => {
			let a = d[3];
			if a == 0 {
				copy_color(d, s[3]);
				return;
			}
			if s[3] == 0 || a == 255 {
				return;
			}
			let na = 255 - a;
			channels(d, &|dc, sc| sat(i32::from(t(a, dc)) + i32::from(t(na, sc))));
			d[3] = 255 - t(na, 255 - s[3]);
		}
	}
}

fn blend_icon(icon: &mut Icon, source: &Icon, mode: u8, x: i16, y: i16) {
	let Some(kernel) = kernel(mode) else {
		return;
	};
	let Some(last) = source.states.last() else {
		return;
	};
	let (w, h) = (icon.width as i32, icon.height as i32);
	let (sw, sh) = (source.width as i32, source.height as i32);
	let (ox, oy) = (i32::from(x) - 1, h - sh - (i32::from(y) - 1));
	for state in &mut icon.states {
		let from = (source.states.iter())
			.find(|s| s.name == state.name && s.movement == state.movement)
			.or_else(|| {
				(source.states.iter()).find(|s| s.name.is_empty() && s.movement == state.movement)
			})
			.unwrap_or(last);
		if state.dirs < from.dirs || state.frames < from.frames {
			if state.frames < 2 && from.frames > state.frames {
				state.loop_flag = from.loop_flag;
			}
			let (dirs, frames) = (state.dirs.max(from.dirs), state.frames.max(from.frames));
			grow_state(state, w as u32, h as u32, dirs, frames);
		}
		let mut source_frame = 0;
		for f in 0..state.frames as usize {
			if source_frame >= from.frames as usize {
				source_frame = 0;
			}
			for d in 0..usize::from(state.dirs) {
				let source_dir = if d < usize::from(from.dirs) { d } else { 0 };
				let s: &[u8] = &from.images[source_frame * usize::from(from.dirs) + source_dir];
				let image: &mut [u8] = &mut state.images[f * usize::from(state.dirs) + d];
				for sy in 0..sh {
					let dy = sy + oy;
					if !(0..h).contains(&dy) {
						continue;
					}
					for sx in 0..sw {
						let dx = sx + ox;
						if !(0..w).contains(&dx) {
							continue;
						}
						let at = ((dy * w + dx) * 4) as usize;
						let from_at = ((sy * sw + sx) * 4) as usize;
						blend_pixel(kernel, &mut image[at..at + 4], &s[from_at..from_at + 4]);
					}
				}
			}
			source_frame += 1;
		}
	}
}

fn blend_color(icon: &mut Icon, color: [u8; 4], mode: u8) {
	let [r, g, b, a] = color;
	let Some(kernel) = kernel(mode) else {
		return;
	};
	let pixels = |icon: &mut Icon, f: &dyn Fn(&mut [u8; 4])| {
		for image in each_image(icon) {
			image.as_chunks_mut::<4>().0.iter_mut().for_each(f);
		}
	};
	match kernel {
		Kernel::Multiply => {
			if r & g & b & a == 255 {
				return;
			}
			if a == 0 {
				let (w, h) = (icon.width, icon.height);
				each_image(icon).for_each(|image| *image = blank(w, h));
				return;
			}
			pixels(icon, &|d| {
				d[0] = t(r, d[0]);
				d[1] = t(g, d[1]);
				d[2] = t(b, d[2]);
				if a != 255 {
					d[3] = t(a, d[3]);
				}
			});
		}
		Kernel::Overlay => {
			if a == 0 {
				return;
			}
			pixels(icon, &|d| {
				if a == 255 || d[3] == 0 {
					d.copy_from_slice(&color);
					return;
				}
				let na = 255 - a;
				for (c, &with) in [r, g, b].iter().enumerate() {
					d[c] = sat(i32::from(t(na, d[c])) + i32::from(t(a, with)));
				}
				d[3] = 255 - t(na, 255 - d[3]);
			});
		}
		Kernel::Underlay => {
			if a == 0 {
				return;
			}
			pixels(icon, &|d| {
				let da = d[3];
				if da == 255 {
					return;
				}
				if da == 0 {
					d.copy_from_slice(&color);
					return;
				}
				let na = 255 - da;
				for (c, &with) in [r, g, b].iter().enumerate() {
					d[c] = sat(i32::from(t(da, d[c])) + i32::from(t(na, with)));
				}
				d[3] = 255 - t(na, 255 - a);
			});
		}
		Kernel::Add | Kernel::Subtract | Kernel::Or => {
			pixels(icon, &|d| blend_pixel(kernel, d, &color));
		}
	}
}

fn intensity(icon: &mut Icon, r: f32, g: f32, b: f32) {
	let g = if g < 0.0 { r } else { g };
	let b = if b < 0.0 { r } else { b };
	for image in each_image(icon) {
		for d in image.as_chunks_mut::<4>().0 {
			for (c, factor) in [r, g, b].into_iter().enumerate() {
				d[c] = (f64::from(d[c]) * f64::from(factor) + 0.5)
					.floor()
					.clamp(0.0, 255.0) as u8;
			}
		}
	}
}

fn map_colors(icon: &mut Icon, factors: &[f32]) {
	let f = |k: usize| f64::from(factors.get(k).copied().unwrap_or(0.0));
	let m: [[f64; 4]; 5] = if factors.len() > 12 {
		std::array::from_fn(|i| std::array::from_fn(|c| f(i * 4 + c)))
	} else {
		[
			[f(0), f(1), f(2), 0.0],
			[f(3), f(4), f(5), 0.0],
			[f(6), f(7), f(8), 0.0],
			[0.0, 0.0, 0.0, 1.0],
			[f(9), f(10), f(11), 0.0],
		]
	};
	let constant: [f64; 4] = std::array::from_fn(|c| f32_of(m[4][c] * 255.0));
	for image in each_image(icon) {
		for d in image.as_chunks_mut::<4>().0 {
			let v = d.map(f64::from);
			for c in 0..4 {
				let sum = (0..4).fold(0.0, |sum, k| f32_of(sum + f32_of(v[k] * m[k][c])));
				d[c] = (f32_of(sum + constant[c]) + 0.5).floor().clamp(0.0, 255.0) as u8;
			}
		}
	}
}

fn remap(icon: &mut Icon, w: u32, h: u32, source: impl Fn(i32, i32) -> (i32, i32)) {
	let (old_w, old_h) = (icon.width as i32, icon.height as i32);
	for image in each_image(icon) {
		let mut out = blank(w, h);
		for y in 0..h as i32 {
			for x in 0..w as i32 {
				let (sx, sy) = source(x, y);
				if sx < 0 || sy < 0 || sx >= old_w || sy >= old_h {
					continue;
				}
				out.put_pixel(x as u32, y as u32, *image.get_pixel(sx as u32, sy as u32));
			}
		}
		*image = out;
	}
	icon.width = w;
	icon.height = h;
}

fn crop(icon: &mut Icon, x1: i16, y1: i16, x2: i16, y2: i16) {
	let (x1, y1) = (i32::from(x1), i32::from(y1));
	let (w, h) = (i32::from(x2) - x1, i32::from(y2) - y1);
	if w <= 0 || h <= 0 {
		return;
	}
	remap(icon, w as u32, h as u32, |x, y| (x + x1, y + y1));
}

const DIR_OF: [i32; 8] = [2, 1, 4, 8, 6, 10, 5, 9];

fn dir_of(index: i8) -> i32 {
	usize::try_from(index)
		.ok()
		.and_then(|index| DIR_OF.get(index))
		.copied()
		.unwrap_or(0)
}

fn flip(icon: &mut Icon, index: i8) {
	let dir = dir_of(index);
	let (w, h) = (icon.width as i32, icon.height as i32);
	if dir & 3 != 0 && dir & 12 == 0 {
		remap(icon, w as u32, h as u32, |x, y| (x, h - 1 - y));
	} else if dir & 12 != 0 && dir & 3 == 0 {
		remap(icon, w as u32, h as u32, |x, y| (w - 1 - x, y));
	} else if w == h {
		if dir == 5 || dir == 10 {
			remap(icon, w as u32, h as u32, |x, y| (y, x));
		} else {
			remap(icon, w as u32, h as u32, |x, y| (w - 1 - y, h - 1 - x));
		}
	}
}

fn turn(icon: &mut Icon, angle: f32) {
	let (w, h) = (icon.width as i32, icon.height as i32);
	if w != h {
		return;
	}
	let whole = angle.trunc();
	if whole == angle && whole % 90.0 == 0.0 {
		let quarter = (whole as i64).rem_euclid(360);
		match quarter {
			90 => remap(icon, h as u32, w as u32, |x, y| (y, h - 1 - x)),
			180 => remap(icon, w as u32, h as u32, |x, y| (w - 1 - x, h - 1 - y)),
			270 => remap(icon, h as u32, w as u32, |x, y| (w - 1 - y, x)),
			_ => {}
		}
		return;
	}
	let radians = f32_of(f64::from(angle) * f32_of(0.017453279346227646));
	let (sin, cos) = (f32_of(radians.sin()), f32_of(radians.cos()));
	let center_x = f32_of(f64::from(w - 1) * 0.5);
	let center_y = f32_of(f64::from(h - 1) * 0.5);
	for image in each_image(icon) {
		let mut out = blank(w as u32, h as u32);
		let mut best = vec![0f32; (w * h) as usize];
		for y in 0..h {
			let dy = f32_of(f64::from(y) - center_y);
			let (sin_dy, cos_dy) = (f32_of(dy * sin), f32_of(dy * cos));
			for x in 0..w {
				let dx = f32_of(f64::from(x) - center_x);
				let fx = f32_of(f32_of(f32_of(dx * cos) + center_x) - sin_dy);
				let fy = f32_of(f32_of(f32_of(dx * sin) + center_y) + cos_dy);
				let xs = [(fx + 0.1).floor(), (fx - 0.1).ceil()];
				let ys = [(fy + 0.1).floor(), (fy - 0.1).ceil()];
				let pixel = *image.get_pixel(x as u32, y as u32);
				for (i, tx) in xs.into_iter().enumerate() {
					let sign = if i == 1 { 1.0 } else { -1.0 };
					let weight_x = f32_of(1.0 - f32_of(f32_of(tx - fx) * sign));
					if tx < 0.0 || tx >= f64::from(w) {
						continue;
					}
					for (j, ty) in ys.into_iter().enumerate() {
						if ty < 0.0 || ty >= f64::from(h) {
							continue;
						}
						let sign = if j == 1 { 1.0 } else { -1.0 };
						let weight =
							f32_of(f32_of(1.0 - f32_of(f32_of(ty - fy) * sign)) * weight_x) as f32;
						let at = (ty as i32 * w + tx as i32) as usize;
						if weight < best[at] {
							continue;
						}
						best[at] = weight;
						out.put_pixel(tx as u32, ty as u32, pixel);
					}
				}
			}
		}
		*image = out;
	}
}

fn shift(icon: &mut Icon, index: i8, offset: i16, wrap: u8) {
	let dir = dir_of(index);
	let (w, h) = (icon.width as i32, icon.height as i32);
	let offset = i32::from(offset);
	let dx = if dir & 4 != 0 {
		offset
	} else if dir & 8 != 0 {
		-offset
	} else {
		0
	};
	let dy = if dir & 1 != 0 {
		-offset
	} else if dir & 2 != 0 {
		offset
	} else {
		0
	};
	remap(icon, w as u32, h as u32, |x, y| {
		let (sx, sy) = (x - dx, y - dy);
		if wrap != 0 {
			(sx.rem_euclid(w), sy.rem_euclid(h))
		} else {
			(sx, sy)
		}
	});
}

fn spans(t0: i64, t1: i64, k: i64) -> Vec<(i64, i64)> {
	let mut out = Vec::new();
	let mut p = t0 / k;
	let mut u = k * p;
	loop {
		let mut weight = k;
		if u < t0 {
			weight = u - t0 + k;
			u = t0;
		}
		if t1 < k + u {
			weight = t1 - u;
			u = t1;
		} else {
			u += weight;
		}
		out.push((p, weight));
		p += 1;
		if u >= t1 {
			return out;
		}
	}
}

fn gcd(mut a: i64, mut b: i64) -> i64 {
	while b != 0 {
		(a, b) = (b, a % b);
	}
	a
}

fn scale_pixels(source: &RgbaImage, w: u32, h: u32) -> RgbaImage {
	let (sw, sh) = (i64::from(source.width()), i64::from(source.height()));
	let (dw, dh) = (i64::from(w), i64::from(h));
	let (kx, ky) = (dw / gcd(sw, dw), dh / gcd(sh, dh));
	let (ux, uy) = (kx * sw / dw, ky * sh / dh);
	let columns: Vec<Vec<(i64, i64)>> =
		(0..dw).map(|tx| spans(tx * ux, tx * ux + ux, kx)).collect();
	let mut out = blank(w, h);
	for ty in 0..dh {
		let rows = spans(ty * uy, ty * uy + uy, ky);
		for (tx, columns) in columns.iter().enumerate() {
			let (mut total, mut sums) = (0i64, [0i64; 4]);
			for &(sy, wy) in &rows {
				for &(sx, wx) in columns {
					if sx >= sw || sy >= sh {
						continue;
					}
					let pixel = source.get_pixel(sx as u32, sy as u32).0;
					if pixel[3] == 0 {
						continue;
					}
					let weight = wy * wx;
					total += weight;
					for c in 0..4 {
						sums[c] += i64::from(pixel[c]) * weight;
					}
				}
			}
			if total == 0 {
				continue;
			}
			let alpha = sums[3] / (ux * uy);
			let pixel = [sums[0] / total, sums[1] / total, sums[2] / total, alpha].map(|v| v as u8);
			out.put_pixel(tx as u32, ty as u32, image::Rgba(pixel));
		}
	}
	out
}

fn scale(icon: &mut Icon, w: i32, h: i32) {
	if w <= 0 || h <= 0 || (w as u32 == icon.width && h as u32 == icon.height) {
		return;
	}
	for image in each_image(icon) {
		*image = scale_pixels(image, w as u32, h as u32);
	}
	icon.width = w as u32;
	icon.height = h as u32;
}

fn swap_color(icon: &mut Icon, old: [u8; 4], new: [u8; 4], flag: u8) {
	for image in each_image(icon) {
		for d in image.as_chunks_mut::<4>().0 {
			if d[..3] != old[..3] || (flag != 0 && d[3] != old[3]) {
				continue;
			}
			if new[3] == 0 {
				d.fill(0);
				continue;
			}
			d[..3].copy_from_slice(&new[..3]);
			if flag != 0 {
				d[3] = new[3];
			}
		}
	}
}

fn draw_box(icon: &mut Icon, color: [u8; 4], x1: i16, y1: i16, x2: i16, y2: i16) {
	let (w, h) = (icon.width as i32, icon.height as i32);
	let (xa, xb) = (i32::from(x1.min(x2)), i32::from(x1.max(x2)));
	let (ya, yb) = (i32::from(y1.min(y2)), i32::from(y1.max(y2)));
	for image in each_image(icon) {
		for y in ya.max(1)..=yb.min(h) {
			for x in xa.max(1)..=xb.min(w) {
				image.put_pixel((x - 1) as u32, (h - y) as u32, image::Rgba(color));
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_hand_made_recipe_replays_like_seekers() {
		let frame = |pixels: [u8; 8]| RgbaImage::from_raw(2, 1, pixels.to_vec()).unwrap();
		let source = Icon {
			width: 2,
			height: 1,
			states: vec![IconState {
				name: "a".to_owned(),
				frames: 2,
				delay: Some(vec![1.0, 2.0]),
				images: vec![
					frame([200, 100, 50, 255, 10, 20, 30, 128]),
					frame([255, 255, 255, 255, 0, 0, 0, 0]),
				],
				..IconState::default()
			}],
			..Icon::default()
		};
		let ops = [
			Op::Icon(9),
			Op::Text("a".to_owned()),
			Op::Extract {
				dir: -1,
				frame: 1,
				moving: -1,
			},
			Op::Color([128, 255, 0, 255]),
			Op::Blend {
				mode: 4,
				x: 1,
				y: 1,
			},
			Op::Flip(2),
		];
		let source = Arc::new(source);
		let out = run(&ops, &mut |id| (id == 9).then(|| Arc::clone(&source))).unwrap();
		assert_eq!(out.states.len(), 1);
		assert_eq!(out.states[0].name, "");
		assert_eq!(out.states[0].frames, 1);
		assert_eq!(out.states[0].images[0].as_raw(), &[
			0, 0, 0, 0, 128, 255, 0, 255
		]);
		assert!(run(&ops, &mut |_| None).is_none());
	}
}
