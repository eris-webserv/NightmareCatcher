use crate::{
	drawlist::AF_LONG_GLIDE,
	world::{Thing, World},
};

const C: f64 = 1.0 / 16.0;
const NO_GLIDE: u64 = 0x400;
const LONG: u64 = 0x200000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glide {
	dx: f32,
	dy: f32,
	t: f64,
	speed: f64,
	long: bool,
	tick_ms: f64,
	dir: u8,
	auto: f32,
	pub end: f64,
}

pub struct Move {
	pub d: [i32; 2],
	pub px: [f32; 2],
	pub flags: u64,
	pub fixed: f32,
	pub long: bool,
}

fn remaining(d0: f64, k: f64, v: f64, ticks: f64) -> f64 {
	let (mut d, mut ticks) = (d0, ticks);
	if k * d > 1.0 {
		let until = ((k * d + C) / (1.0 + C)).ln() / (v * k);
		if ticks < until {
			return ((k * d + C) * (-v * k * ticks).exp() - C) / k;
		}
		(d, ticks) = (1.0 / k, ticks - until);
	}
	d - v * ticks
}

fn duration(d0: f64, k: f64, v: f64) -> f64 {
	if k * d0 > 1.0 { ((k * d0 + C) / (1.0 + C)).ln() / (v * k) + 1.0 / (k * v) } else { d0 / v }
}

fn shape(g: &Glide, tile: f32) -> Option<(f64, f64)> {
	let (dx, dy) = (f64::from(g.dx), f64::from(g.dy));
	let d0 = if g.long { dx.abs().max(dy.abs()) } else { dx.hypot(dy) };
	(d0 > 0.0).then(|| (d0, dx.abs().max(dy.abs()) / f64::from(tile) / d0))
}

pub fn sample(g: &Glide, now: f64, tile: f32) -> Option<[f32; 2]> {
	let (d0, k) = shape(g, tile)?;
	let d = remaining(d0, k, g.speed.abs(), (now - g.t).max(0.0) / g.tick_ms);
	let snap = |v: f64| if v.abs() < 0.5 { 0.0 } else { v as f32 };
	let [x, y] = [snap(f64::from(g.dx) * d / d0), snap(f64::from(g.dy) * d / d0)];
	(d > 0.0 && (x != 0.0 || y != 0.0)).then_some([x, y])
}

pub fn offset(_world: &World, thing: &Thing, now: f64, tile: f32, _tick_ms: f64) -> Option<[f32; 2]> {
	sample(thing.glide.as_ref()?, now, tile)
}

fn dir(d: [i32; 2]) -> u8 {
	let x = match d[0].signum() { 1 => 8, -1 => 4, _ => 0 };
	x | match d[1].signum() { 1 => 2, -1 => 1, _ => 0 }
}

fn reversal(a: u8, b: u8) -> bool {
	matches!((a, b), (1, 2) | (2, 1) | (4, 8) | (8, 4) | (5, 10) | (10, 5) | (6, 9) | (9, 6))
}

pub fn retarget(prev: Option<&Glide>, m: Move, t: f64, tile: f32, tick_ms: f64) -> Option<Glide> {
	let rest = prev.and_then(|g| sample(g, t, tile));
	let mut rest = rest.unwrap_or_default();
	let mode = ((m.flags >> 14) as u8).wrapping_add(1) & 3;
	let old = prev.map_or(0, |g| g.dir);
	let new = if m.d == [0, 0] { old } else { dir(m.d) };
	let half = tile / 2.0;
	let mut auto = prev.map_or(0.0, |g| g.auto);
	if rest != [0.0; 2] {
		let same = [m.d[0] as f32 * rest[0] > 0.0, m.d[1] as f32 * rest[1] > 0.0];
		if same[0] || same[1] {
			auto = (auto + 2.0).min(half);
			if mode != 3 {
				for axis in 0..2 {
					if same[axis] {
						rest[axis] = 0.0;
					}
				}
			}
		}
		if new != old && mode == 1 && !reversal(new, old) {
			rest = [0.0; 2];
		}
	} else if let Some(g) = prev.filter(|g| g.auto != 0.0) {
		let idle = ((t - g.end) / tick_ms).max(0.0).floor() as f32;
		let ticks = tile / g.auto + idle;
		auto = tile / if ticks > 0.0 { ticks } else { 1.0 };
		auto = if auto < 4.0 { 4.0 } else if auto > half { half } else if (auto as i32) & 1 != 0 { (auto as i32 + 1) as f32 } else { auto };
	} else {
		auto = 4.0;
	}
	let dx = rest[0] + m.d[0] as f32 * tile + m.px[0];
	let dy = rest[1] + m.d[1] as f32 * tile + m.px[1];
	let far = dx.abs() >= 2.0 * tile || dy.abs() >= 2.0 * tile;
	let (dx, dy) = if far || m.flags & NO_GLIDE != 0 { (0.0, 0.0) } else { (dx, dy) };
	let speed = f64::from(if m.fixed != 0.0 { m.fixed } else { auto });
	let mut g = Glide { dx, dy, t, speed, long: m.long, tick_ms, dir: new, auto, end: t };
	if let Some((d0, k)) = shape(&g, tile) {
		g.end = t + duration(d0, k, speed) * tick_ms;
	}
	Some(g)
}

pub fn camera_move(prev: Option<&Glide>, d: [i32; 2], flags: u64, speeds: [f32; 2], t: f64, tile: f32, tick_ms: f64) -> Option<Glide> {
	let fixed = if speeds[0] != 0.0 { speeds[0] } else { speeds[1] };
	retarget(prev, Move { d, px: [0.0; 2], flags, fixed, long: flags & LONG != 0 }, t, tile, tick_ms)
}

type Place = (u32, u32, u32, f32, f32);

fn place(thing: &Thing) -> Option<Place> {
	let (x, y, z) = thing.tile?;
	Some((x, y, z, thing.step[0], thing.step[1]))
}

pub fn moved(world: &World, before: &Thing, after: &Thing, t: f64, tile: f32, tick_ms: f64) -> Option<Glide> {
	let (Some(from), Some(to)) = (place(before), place(after)) else { return None };
	if from.2 != to.2 || from.0.abs_diff(to.0) > 1 || from.1.abs_diff(to.1) > 1 {
		return None;
	}
	let look = world.app(after.app).map(|a| &**a);
	let d = [from.0 as i32 - to.0 as i32, from.1 as i32 - to.1 as i32];
	let px = [from.3 - to.3, from.4 - to.4];
	let fixed = look.map_or(0.0, |a| a.glide_size);
	let long = look.is_some_and(|a| a.appearance_flags() & AF_LONG_GLIDE != 0);
	if d == [0, 0] && px == [0.0; 2] {
		let g = before.glide?;
		let speed = f64::from(if fixed != 0.0 { fixed } else { g.auto });
		if g.speed == speed && g.long == long && g.tick_ms == tick_ms {
			return Some(g);
		}
		let [dx, dy] = sample(&g, t, tile).unwrap_or_default();
		let mut g = Glide { dx, dy, t, speed, long, tick_ms, end: t, ..g };
		if let Some((d0, k)) = shape(&g, tile) {
			g.end = t + duration(d0, k, speed) * tick_ms;
		}
		return Some(g);
	}
	let flags = look.map_or(0, |a| a.flags);
	retarget(before.glide.as_ref(), Move { d, px, flags, fixed, long }, t, tile, tick_ms)
}
