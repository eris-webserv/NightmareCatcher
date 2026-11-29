use std::sync::Arc;

use crate::{
	types::{AtomKind, Ref},
	world::{Look, OPAQUE, Thing, World},
};

const BLIND: u16 = 0x1;
const SEE_INVISIBLE_ALL: u16 = 0x2;
const SEE_MOBS: u16 = 0x4;
const SEE_OBJS: u16 = 0x8;
const SEE_TURFS: u16 = 0x10;
const SEE_SELF: u16 = 0x20;
const SEE_THRU: u16 = 0x200;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
	Turf,
	Obj,
	Mob,
}

struct Map {
	x0: i64,
	y0: i64,
	z: u32,
	w: i64,
	h: i64,
	seen: Vec<bool>,
}

pub struct Sight {
	me: u32,
	sight: u16,
	see_invisible: i32,
	map: Option<Map>,
}

const DIRS4: [(i64, i64); 4] = [(0, 1), (0, -1), (1, 0), (-1, 0)];
const DIRS8: [(i64, i64); 8] = [(0, 1), (0, -1), (1, 0), (-1, 0), (1, 1), (1, -1), (-1, 1), (-1, -1)];

impl Sight {
	pub fn new(world: &World) -> Option<Self> {
		let view = world.view.as_ref()?;
		let mut sight = Self { me: view.mob, sight: view.sight, see_invisible: i32::from(view.see_invisible), map: None };
		sight.map = view.virtual_eye_tile.map(|at| sight.build(world, at, view.perspective == 1, view.eye, view.margins));
		Some(sight)
	}

	fn build(&self, world: &World, at: (u32, u32, u32), perspective: bool, eye_ref: Ref, [ml, mb, mr, mt]: [u16; 4]) -> Map {
		let at = (i64::from(at.0), i64::from(at.1), at.2);
		let me = world.mobs.get(&self.me);
		let eye = if perspective {
			Some(at)
		} else if let Some((x, y, z)) = me.and_then(|me| me.tile) {
			Some((i64::from(x), i64::from(y), z))
		} else if eye_ref == Ref::atom(AtomKind::Mob, self.me) {
			Some(at)
		} else {
			None
		};
		let (vw, vh) = world.view_size();
		let (hw, hh) = (i64::from(vw >> 1), i64::from(vh >> 1));
		let (mx, my) = (i64::from(ml.max(mr)), i64::from(mb.max(mt)));
		let (sx, sy) = (i64::from(mr.saturating_sub(ml)), i64::from(mt.saturating_sub(mb)));
		let x0 = (at.0 + sx - hw - mx).max(0);
		let y0 = (at.1 + sy - hh - my).max(0);
		let x1 = (at.0 + sx + hw + mx).min(i64::from(world.map.0) - 1);
		let y1 = (at.1 + sy + hh + my).min(i64::from(world.map.1) - 1);
		let (w, h, z) = (x1 - x0 + 1, y1 - y0 + 1, at.2);
		let n = (w.max(0) * h.max(0)) as usize;
		let mut map = Map { x0, y0, z, w, h, seen: vec![false; n] };
		let all = SEE_MOBS | SEE_OBJS | SEE_TURFS;
		if self.sight & all == all {
			map.seen.fill(true);
			return map;
		}
		let inside = eye.filter(|&(ex, ey, ez)| {
			ez == z
				&& (ex - at.0).abs() <= hw + 2
				&& (ey - at.1).abs() <= hh + 2
				&& (x0..=x1).contains(&ex)
				&& (y0..=y1).contains(&ey)
		});
		let Some((ex, ey, _)) = inside else { return map };
		if self.sight & BLIND != 0 {
			return map;
		}
		let (cx, cy) = (ex - x0, ey - y0);
		let index = |i: i64, j: i64| (i + j * w) as usize;
		let inb = |a: i64, b: i64| a >= 0 && b >= 0 && a < w && b < h;
		let opaque = |look: Option<&Arc<Look>>| look.is_some_and(|l| l.flags & OPAQUE != 0);
		let mut thru = vec![false; n];
		for j in 0..h {
			for i in 0..w {
				let (x, y) = ((x0 + i) as u32, (y0 + j) as u32);
				let blocked = opaque(world.turf_at(x, y, z).and_then(|app| world.app(app)))
					|| world
						.on_cell
						.get(&world.cell(x, y, z))
						.into_iter()
						.flatten()
						.any(|&(kind, id)| opaque(world.get(kind, id).and_then(|thing| world.app(thing.app))));
				thru[index(i, j)] = !blocked || self.sight & SEE_THRU != 0;
			}
		}
		thru[index(cx, cy)] = true;
		let flood = |reach: &mut [bool], dist: &dyn Fn(i64, i64) -> i64, nbrs: &[(i64, i64)], only: Option<&[bool]>| {
			let mut rings: Vec<Vec<(i64, i64)>> = Vec::new();
			for j in 0..h {
				for i in 0..w {
					let d = dist(i, j) as usize;
					if rings.len() <= d {
						rings.resize(d + 1, Vec::new());
					}
					rings[d].push((i, j));
				}
			}
			for (d, ring) in rings.iter().enumerate().skip(1) {
				for &(i, j) in ring {
					if only.is_some_and(|only| !only[index(i, j)]) {
						continue;
					}
					reach[index(i, j)] |= nbrs.iter().any(|&(dx, dy)| {
						let (a, b) = (i + dx, j + dy);
						inb(a, b) && reach[index(a, b)] && thru[index(a, b)] && dist(a, b) == d as i64 - 1
					});
				}
			}
		};
		let mut king = vec![false; n];
		let mut taxi = vec![false; n];
		king[index(cx, cy)] = true;
		taxi[index(cx, cy)] = true;
		flood(&mut king, &|i, j| (i - cx).abs().max((j - cy).abs()), &DIRS8, None);
		flood(&mut taxi, &|i, j| (i - cx).abs() + (j - cy).abs(), &DIRS4, Some(&king));
		for k in 0..n {
			map.seen[k] = king[k] && taxi[k];
		}
		let seen = |s: &[bool], a: i64, b: i64| inb(a, b) && s[index(a, b)];
		let mut corners = Vec::new();
		for j in 0..h {
			for i in 0..w {
				let k = index(i, j);
				if thru[k] || map.seen[k] {
					continue;
				}
				let s = &map.seen;
				let line = (seen(s, i - 1, j) && seen(s, i + 1, j)) || (seen(s, i, j - 1) && seen(s, i, j + 1));
				let corner = [(1, 1), (1, -1), (-1, 1), (-1, -1)]
					.iter()
					.any(|&(dx, dy)| seen(s, i + dx, j) && seen(s, i, j + dy) && seen(s, i + dx, j + dy));
				if line || corner {
					corners.push(k);
				}
			}
		}
		for k in corners {
			map.seen[k] = true;
		}
		map
	}

	pub fn tile_unseen(&self, x: u32, y: u32, z: u32, kind: Kind) -> bool {
		let Some(m) = &self.map else { return false };
		if z != m.z {
			return false;
		}
		let (i, j) = (i64::from(x) - m.x0, i64::from(y) - m.y0);
		if i < 0 || j < 0 || i >= m.w || j >= m.h {
			return false;
		}
		if m.seen[(i + j * m.w) as usize] {
			return false;
		}
		let flag = match kind {
			Kind::Mob => SEE_MOBS,
			Kind::Obj => SEE_OBJS,
			Kind::Turf => SEE_TURFS,
		};
		self.sight & flag == 0
	}

	pub fn unseen(&self, thing: &Thing, look: &Look) -> bool {
		let me = thing.kind == AtomKind::Mob && thing.id == self.me;
		if me && self.sight & SEE_SELF != 0 {
			return false;
		}
		if !me
			&& (look.invisibility >= 101
				|| (look.invisibility > self.see_invisible && self.sight & SEE_INVISIBLE_ALL == 0))
		{
			return true;
		}
		let Some((x, y, z)) = thing.tile else { return false };
		let kind = match thing.kind {
			AtomKind::Obj => Kind::Obj,
			AtomKind::Mob => Kind::Mob,
		};
		self.tile_unseen(x, y, z, kind)
	}
}
