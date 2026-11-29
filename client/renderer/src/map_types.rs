use std::cmp::Ordering;

use crate::types::Filter;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MapType {
	#[default]
	Topdown,
	Side,
}

impl MapType {
	// isometric gets topdown, we don't like it
	pub fn from_format(format: u16) -> Self {
		if format == 2 { Self::Side } else { Self::Topdown }
	}

	pub fn layer_offset(self, x: i32, y: i32) -> f64 {
		match self {
			Self::Topdown => -f64::from(x + 32 * y) / 262_144.0,
			Self::Side => 0.0,
		}
	}

	pub fn first_pass(self, a: &SideKey, b: &SideKey) -> Ordering {
		match self {
			Self::Topdown => Ordering::Equal,
			Self::Side => b.foot[Y2].cmp(&a.foot[Y2]).then(a.drawn[X1].cmp(&b.drawn[X1])),
		}
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SideKey {
	pub foot: [i32; 4],
	pub drawn: [i32; 4],
	pub layer: f32,
	pub order: f64,
}

const X1: usize = 0;
const Y1: usize = 1;
const X2: usize = 2;
const Y2: usize = 3;

pub fn drawn_box(x: f32, y: f32, (w, h): (f32, f32), transform: Option<[f32; 6]>, filters: &[Filter]) -> [i32; 4] {
	let mut b = match transform {
		None => [x, y, x + w, y + h],
		Some([a, b, c, d, e, f]) => {
			let (cx, cy) = (x + w / 2.0, y + h / 2.0);
			let pts = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)].map(|(u, v): (f32, f32)| {
				let (u, v) = (u * w / 2.0, v * h / 2.0);
				(cx + a * u + b * v + c, cy + d * u + e * v + f)
			});
			let pick = |f: fn(f32, f32) -> f32, axis: fn(&(f32, f32)) -> f32| pts.iter().map(axis).reduce(f).unwrap_or_default();
			[pick(f32::min, |p| p.0), pick(f32::min, |p| p.1), pick(f32::max, |p| p.0), pick(f32::max, |p| p.1)]
		}
	}
	.map(|v| v as i32);
	overflow(filters, &mut b);
	b
}

fn ceil(v: f64) -> i32 {
	v as i32 + i32::from(v > f64::from(v as i32))
}

fn soft(size: f32) -> i32 {
	ceil(f64::from((f64::from(size.abs()).sqrt() as f32) * 5.0)).min(15)
}

fn grow(b: &mut [i32; 4], x: i32, y: i32) {
	b[X1] -= x;
	b[Y1] -= y;
	b[X2] += x;
	b[Y2] += y;
}

pub fn overflow(filters: &[Filter], b: &mut [i32; 4]) {
	let mut i = 0;
	while i < filters.len() {
		let f = &filters[i];
		let [size, offset, x, y, ..] = f.values;
		let bounded = f.flags & 2 != 0;
		match f.kind {
			1 => grow(b, soft(size), soft(size)),
			2 => grow(b, ceil(f64::from(size.abs())), ceil(f64::from(size.abs()))),
			3 if size > 0.0 => {
				let s = soft(size) as f32;
				let floor = |v: f32| v.floor() as i32;
				if x - s < 0.0 {
					b[X1] += floor(x - s);
				}
				if x + s > 0.0 {
					b[X2] += ceil(f64::from(x + s));
				}
				if y - s < 0.0 {
					b[Y1] += floor(y - s);
				}
				if y + s > 0.0 {
					b[Y2] += ceil(f64::from(y + s));
				}
			}
			4 => grow(b, soft(x), soft(y)),
			5 => {
				let (mut dx, mut dy, mut n) = (0.0, 0.0, 0);
				loop {
					let [size, _, x, y, ..] = filters[i].values.map(f64::from);
					let len = (x * x + y * y).sqrt();
					if len >= 0.001 {
						n += 1;
						dx += (x / len * size).abs();
						dy += (size * (y / len)).abs();
					}
					let joins = |next: &Filter| next.kind == 5 && (next.flags & 2 != 0) == bounded;
					if n >= 10 || !filters.get(i + 1).is_some_and(joins) {
						break;
					}
					i += 1;
				}
				if !bounded {
					grow(b, ceil(dx).min(32), ceil(dy).min(32));
				}
			}
			6 => {
				let (mut sum, mut n, mut first) = (0.0, 0, None);
				while i < filters.len() && filters[i].kind == 6 {
					let v = &filters[i];
					let [size, .., repeat, falloff, _] = v.values;
					let valid = size.abs() >= 0.001 && repeat.abs() >= 0.001 && falloff >= 0.0;
					if valid {
						match first {
							None => first = Some((v.flags & 2, repeat.abs(), falloff)),
							Some(key) if n >= 10 || key != (v.flags & 2, repeat.abs(), falloff) => break,
							_ => {}
						}
						sum += f64::from(size.abs());
						n += 1;
					}
					i += 1;
				}
				i -= 1;
				if first.is_some_and(|(flags, ..)| flags == 0) {
					let g = ceil(sum).min(32);
					grow(b, g, g);
				}
			}
			12 => {
				let (w, h) = ((b[X2] - b[X1]) as f32, (b[Y2] - b[Y1]) as f32);
				let (cx, cy) = (w * 0.5 + x, h * 0.5 - y);
				if cx > 0.0 && w > cx && cy > 0.0 && h > cy {
					let reach = |d: f32| ceil(f64::from(size.abs() - d - 0.0625)).min(32);
					let edges = [reach(cx), reach(cy), reach(w - cx), reach(h - cy)];
					for (k, r) in edges.into_iter().enumerate() {
						if r > 0 {
							b[k] += if k < 2 { -r } else { r };
						}
					}
				}
			}
			14 => {
				let g = soft(size) + ceil(f64::from(offset.abs()));
				grow(b, g, g);
			}
			_ => {}
		}
		i += 1;
	}
}

pub fn pair(a: &SideKey, b: &SideKey) -> Ordering {
	let (ad, bd) = (a.drawn, b.drawn);
	if ad[X2] <= bd[X1] || bd[X2] <= ad[X1] || ad[Y2] <= bd[Y1] || bd[Y2] <= ad[Y1] {
		return Ordering::Equal;
	}
	if a.foot[Y1] >= b.foot[Y2] {
		return Ordering::Less;
	}
	if b.foot[Y1] >= a.foot[Y2] {
		return Ordering::Greater;
	}
	if a.layer != b.layer {
		return if b.layer <= a.layer { Ordering::Greater } else { Ordering::Less };
	}
	let by_order = || a.order.total_cmp(&b.order);
	match b.foot[Y1].cmp(&a.foot[Y1]) {
		Ordering::Equal if a.foot == b.foot => by_order(),
		Ordering::Equal => (ad[X1] + ad[X2]).cmp(&(bd[X1] + bd[X2])).then_with(by_order),
		other => other,
	}
}

fn by_x(a: &SideKey, b: &SideKey) -> Ordering {
	a.drawn[X1]
		.cmp(&b.drawn[X1])
		.then(b.foot[Y2].cmp(&a.foot[Y2]))
		.then(a.layer.total_cmp(&b.layer))
		.then(a.order.total_cmp(&b.order))
}

fn by_y(a: &SideKey, b: &SideKey) -> Ordering {
	b.foot[Y2]
		.cmp(&a.foot[Y2])
		.then(a.drawn[X1].cmp(&b.drawn[X1]))
		.then(a.layer.total_cmp(&b.layer))
		.then(a.order.total_cmp(&b.order))
}

pub fn sort_run(run: &mut [usize], keys: &[SideKey]) {
	for (start, end) in groups_y(run, keys) {
		split_x(&mut run[start..end], keys);
	}
}

fn groups_y(run: &[usize], keys: &[SideKey]) -> Vec<(usize, usize)> {
	groups(run, |i| keys[i].foot[Y1], |i, low| (keys[i].foot[Y2] > low).then(|| low.min(keys[i].foot[Y1])))
}

fn groups_x(run: &[usize], keys: &[SideKey]) -> Vec<(usize, usize)> {
	groups(run, |i| keys[i].drawn[X2], |i, high| (keys[i].drawn[X1] < high).then(|| high.max(keys[i].drawn[X2])))
}

fn groups(run: &[usize], start: impl Fn(usize) -> i32, join: impl Fn(usize, i32) -> Option<i32>) -> Vec<(usize, usize)> {
	let mut out = Vec::new();
	let Some(&first) = run.first() else { return out };
	let (mut from, mut edge) = (0, start(first));
	for (at, &i) in run.iter().enumerate().skip(1) {
		match join(i, edge) {
			Some(next) => edge = next,
			None => {
				out.push((from, at));
				from = at;
				edge = start(i);
			}
		}
	}
	out.push((from, run.len()));
	out.retain(|(a, b)| b - a > 1);
	out
}

fn split_x(run: &mut [usize], keys: &[SideKey]) {
	run.sort_by(|&a, &b| by_x(&keys[a], &keys[b]));
	split(run, keys, groups_x, split_y);
}

fn split_y(run: &mut [usize], keys: &[SideKey]) {
	run.sort_by(|&a, &b| by_y(&keys[a], &keys[b]));
	split(run, keys, groups_y, split_x);
}

fn split(
	run: &mut [usize],
	keys: &[SideKey],
	find: fn(&[usize], &[SideKey]) -> Vec<(usize, usize)>,
	other: fn(&mut [usize], &[SideKey]),
) {
	let found = find(run, keys);
	if found.len() == 1 && found[0] == (0, run.len()) {
		return cluster(run, keys);
	}
	for (start, end) in found {
		other(&mut run[start..end], keys);
	}
}

fn cluster(run: &mut [usize], keys: &[SideKey]) {
	match run.len() {
		0 | 1 => {}
		2 => {
			if pair(&keys[run[0]], &keys[run[1]]) == Ordering::Greater {
				run.swap(0, 1);
			}
		}
		_ => Graph::new(run, keys).sort(run, keys),
	}
}

fn neighbors(bits: &[u64]) -> impl Iterator<Item = usize> + '_ {
	bits.iter().enumerate().flat_map(|(word, &bits)| {
		let mut bits = bits;
		std::iter::from_fn(move || {
			if bits == 0 { return None; }
			let next = word * 64 + bits.trailing_zeros() as usize;
			bits &= bits - 1;
			Some(next)
		})
	})
}

struct Graph {
	succ: Vec<u64>,
	pred: Vec<u64>,
	words: usize,
	ins: Vec<usize>,
	outs: Vec<usize>,
	gone: Vec<bool>,
}

impl Graph {
	fn new(run: &[usize], keys: &[SideKey]) -> Self {
		let n = run.len();
		let words = n.div_ceil(64);
		let mut g = Self { succ: vec![0; n * words], pred: vec![0; n * words], words, ins: vec![0; n], outs: vec![0; n], gone: vec![false; n] };
		for a in 0..n {
			for b in a + 1..n {
				let (first, then) = match pair(&keys[run[a]], &keys[run[b]]) {
					Ordering::Less => (a, b),
					Ordering::Greater => (b, a),
					Ordering::Equal => continue,
				};
				g.succ[first * words + then / 64] |= 1 << (then % 64);
				g.pred[then * words + first / 64] |= 1 << (first % 64);
				g.outs[first] += 1;
				g.ins[then] += 1;
			}
		}
		g
	}

	fn remove(&mut self, node: usize) {
		self.gone[node] = true;
		let row = node * self.words..(node + 1) * self.words;
		for s in neighbors(&self.succ[row.clone()]) {
			if !self.gone[s] {
				self.ins[s] -= 1;
			}
		}
		for p in neighbors(&self.pred[row]) {
			if !self.gone[p] {
				self.outs[p] -= 1;
			}
		}
	}

	fn sort(mut self, run: &mut [usize], keys: &[SideKey]) {
		let mut slots: Vec<usize> = (0..run.len()).collect();
		let (mut lo, mut hi) = (0, run.len() - 1);
		'outer: while lo < hi {
			let mut moved = false;
			if self.ins[slots[lo]] == 0 {
				moved = true;
				while self.ins[slots[lo]] == 0 {
					self.remove(slots[lo]);
					lo += 1;
					if lo >= hi {
						break 'outer;
					}
				}
			}
			if self.outs[slots[hi]] == 0 {
				while self.outs[slots[hi]] == 0 {
					self.remove(slots[hi]);
					hi -= 1;
					if lo >= hi {
						break 'outer;
					}
				}
				continue;
			}
			if moved {
				continue;
			}
			let mut i = lo;
			while i <= hi {
				let node = slots[i];
				if self.ins[node] == 0 {
					self.remove(node);
					slots.swap(lo, i);
					lo += 1;
					moved = true;
					if lo >= hi {
						break 'outer;
					}
					while self.ins[slots[lo]] == 0 {
						self.remove(slots[lo]);
						lo += 1;
						if lo >= hi {
							break 'outer;
						}
					}
					i = i.max(lo - 1) + 1;
				} else if self.outs[node] == 0 {
					self.remove(node);
					slots.swap(hi, i);
					hi -= 1;
					moved = true;
					if lo >= hi {
						break 'outer;
					}
					while self.outs[slots[hi]] == 0 {
						self.remove(slots[hi]);
						hi -= 1;
						if lo >= hi {
							break 'outer;
						}
					}
				} else {
					i += 1;
				}
			}
			if moved {
				continue;
			}
			let lowest = (lo..=hi)
				.min_by(|&a, &b| {
					let (ka, kb) = (&keys[run[slots[a]]], &keys[run[slots[b]]]);
					ka.layer.total_cmp(&kb.layer).then(ka.order.total_cmp(&kb.order))
				})
				.unwrap_or(lo);
			slots.swap(lo, lowest);
			self.remove(slots[lo]);
			lo += 1;
		}
		let was = run.to_vec();
		for (at, node) in slots.into_iter().enumerate() {
			run[at] = was[node];
		}
	}
}
