use std::{
	f64::consts::PI,
	ops::Deref,
	sync::{Arc, OnceLock},
};

use crate::{
	filterargs::blended,
	sheets::{IconSlot, Timing, pass_ms},
	types::{FastMap, Filter, NONE, Ref},
	world::{FlickInfo, Look, Thing, World},
};

#[derive(Clone, Debug, PartialEq)]
pub struct MsgStep {
	pub from: u32,
	pub to: u32,
	pub time: f32,
	pub loop_count: i32,
	pub easing: u8,
	pub flags: u32,
	pub delay: Option<f64>,
	pub slice_delay: Option<f32>,
}

pub struct AnimRec {
	pub t: f64,
	pub t0: f64,
	pub steps: Vec<MsgStep>,
	seqs: OnceLock<Seqs>,
}

impl AnimRec {
	pub fn new(t: f64, t0: f64, steps: Vec<MsgStep>) -> Self {
		Self { t, t0, steps, seqs: OnceLock::new() }
	}
}

struct Sequence {
	start: f64,
	loop_count: i32,
	total: f64,
	steps: Vec<usize>,
	fields: OnceLock<u32>,
	end_loop: bool,
	replaces: bool,
	end: Option<f64>,
}

struct Slice {
	at: f64,
	from: f64,
	time: f64,
	loop_count: i32,
}

struct Seqs {
	list: Vec<Sequence>,
	slice: Option<Slice>,
}

fn sequences(rec: &AnimRec) -> Seqs {
	let mut list: Vec<Sequence> = Vec::new();
	let mut slice = None;
	for (index, step) in rec.steps.iter().enumerate() {
		if step.flags & 8 != 0 && step.from == NONE && step.to == NONE {
			slice = Some(Slice {
				at: rec.t,
				from: f64::from(step.slice_delay.unwrap_or(0.0)),
				time: f64::from(step.time),
				loop_count: step.loop_count,
			});
			continue;
		}
		if list.is_empty() || step.flags & 4 != 0 || step.flags & 0x4000_0000 != 0 {
			let delay = if !list.is_empty() {
				step.delay.unwrap_or(0.0)
			} else if slice.is_some() {
				step.delay.unwrap_or(rec.t0)
			} else {
				rec.t0
			};
			let replaces = !list.is_empty()
				&& step.flags & 0x4000_0000 != 0
				&& step.flags & 4 == 0
				&& !list.last().is_some_and(|last| last.end_loop);
			list.push(Sequence {
				start: rec.t + delay * 100.0,
				loop_count: step.loop_count,
				total: 0.0,
				steps: Vec::new(),
				fields: OnceLock::new(),
				end_loop: step.flags & 0x2000_0000 != 0,
				replaces,
				end: None,
			});
		}
		let seq = list.last_mut().expect("pushed above");
		seq.steps.push(index);
		seq.total += f64::from(step.time.max(0.0));
	}
	for i in 0..list.len().saturating_sub(1) {
		if list[i].end_loop && list[i + 1].start > list[i].start {
			list[i].end = Some(list[i + 1].start);
		}
	}
	for i in 1..list.len() {
		if !list[i].replaces {
			continue;
		}
		let start = list[i].start;
		for earlier in &mut list[..i] {
			if !earlier.end.is_some_and(|end| end <= start) {
				earlier.end = Some(earlier.start.max(start));
			}
		}
	}
	Seqs { list, slice }
}

fn sliced(seqs: &Seqs, slice: &Slice, at: f64) -> f64 {
	let e = (at - slice.at).max(0.0) / 100.0;
	let len = slice.time.max(0.0);
	let t = if len == 0.0 {
		0.0
	} else if slice.loop_count < 0
		|| (slice.loop_count > 1 && e < f64::from(slice.loop_count) * len)
	{
		e % len
	} else {
		e.min(len)
	};
	seqs.list[0].start + (slice.from + t) * 100.0
}


pub fn ease(t: f64, e: u8, doubled: bool) -> f64 {
	let (mut ease_in, mut ease_out) = (e & 64 != 0, e & 128 != 0);
	let e = e & 63;
	let mut t = t.clamp(0.0, 1.0);
	if e == 0 {
		return t;
	}
	if !ease_in && !ease_out {
		if matches!(e, 4 | 5 | 8) {
			ease_out = true;
		} else {
			ease_in = true;
			ease_out = true;
		}
	}
	if ease_in && ease_out {
		if e == 8 {
			return if t <= 0.5 { 0.0 } else { 1.0 };
		}
		return if t <= 0.5 {
			ease(t * 2.0, e | 64, true)
		} else {
			ease(t * 2.0 - 1.0, e | 128, false) + 1.0
		} / 2.0;
	}
	if ease_in {
		return 1.0 - ease(1.0 - t, e | 128, doubled);
	}
	match e {
		1 => (t * PI / 2.0).sin(),
		2 => {
			t = 1.0 - t;
			(1.0 - t * t).sqrt()
		}
		3 => {
			t = 1.0 - t;
			1.0 - t * t * t
		}
		4 => {
			let mut b = t * 2.75;
			if b < 1.0 {
				return b * b;
			}
			if b < 2.0 {
				b -= 1.5;
				return b * b + 0.75;
			}
			if b < 2.5 {
				b -= 2.25;
				return b * b + 0.9375;
			}
			b -= 2.625;
			b * b + 0.984375
		}
		5 => 1.0 - 2f64.powf(-10.0 * t) * (t * PI / 0.15).cos(),
		6 => {
			let b = if doubled { 2.59491 } else { 1.70158 };
			t = 1.0 - t;
			1.0 - t * t * ((b + 1.0) * t - b)
		}
		7 => {
			t = 1.0 - t;
			1.0 - t * t
		}
		8 => {
			if t > 0.0 {
				1.0
			} else {
				0.0
			}
		}
		_ => t,
	}
}


fn lerp(a: f64, b: f64, t: f64) -> f64 {
	a + (b - a) * t
}

fn bytes(c: u32) -> [i32; 4] {
	[
		(c & 255) as i32,
		((c >> 8) & 255) as i32,
		((c >> 16) & 255) as i32,
		(c >> 24) as i32,
	]
}

fn pack([r, g, b, a]: [i32; 4]) -> u32 {
	(r as u32 & 255) | ((g as u32 & 255) << 8) | ((b as u32 & 255) << 16) | ((a as u32 & 255) << 24)
}

fn clamp_byte(v: f64) -> i32 {
	v.round().clamp(0.0, 255.0) as i32
}

fn step_int(a: i32, b: i32, t: f64) -> i32 {
	a + (f64::from(b - a) * t).trunc() as i32
}

fn byte_at(a: i32, b: i32, t: f64, change: bool) -> i32 {
	let v = if change {
		step_int(a, b, t)
	} else {
		lerp(f64::from(a), f64::from(b), t).trunc() as i32
	};
	v.clamp(0, 255)
}

fn sat(v: f64) -> f64 {
	v.clamp(0.0, 1.0)
}

fn hue_k(h: f64) -> [f64; 3] {
	let x = h / 60.0 - (h / 360.0).floor() * 6.0;
	[
		sat((x - 3.0).abs() - 1.0),
		sat(2.0 - (x - 2.0).abs()),
		sat(2.0 - (x - 4.0).abs()),
	]
}

fn rgb_to_hcy([r, g, b]: [f64; 3]) -> [f64; 3] {
	let (h, d);
	if g < b {
		if r < b {
			if g < r {
				d = b - g;
				h = 240.0 + (r - g) * 60.0 / d;
			} else {
				d = b - r;
				h = 240.0 - (g - r) * 60.0 / d;
			}
		} else {
			d = r - g;
			h = 360.0 - (b - g) * 60.0 / d;
		}
	} else if r < g {
		if b < r {
			d = g - b;
			h = 120.0 - (r - b) * 60.0 / d;
		} else {
			d = g - r;
			h = (b - r) * 60.0 / d + 120.0;
		}
	} else {
		d = r - b;
		h = (g - b) * 60.0 / (1e-20 + d);
	}
	let k = hue_k(h);
	let z = 0.299 * k[0] + 0.587 * k[1] + 0.114 * k[2];
	let y = (b * 0.114 + g * 0.587 + r * 0.299) / 255.0;
	let f = if z <= y {
		(1.0 - z) / (1.0 - y + 1e-20)
	} else {
		z / (1e-20 + y)
	};
	[h, sat(f * sat(d / 255.0)), sat(y)]
}

fn hcy_to_rgb([h, mut c, y]: [f64; 3]) -> [i32; 3] {
	let k = hue_k(h);
	// yes, 0.557
	let z = 0.299 * k[0] + 0.557 * k[1] + 0.114 * k[2];
	if z <= y {
		if z < 1.0 {
			c *= (1.0 - y) / (1.0 - z + 1e-20);
		}
	} else {
		c *= y / (1e-20 + z);
	}
	c *= 255.0;
	let base = 0.5 + (y * 255.0 - z * c);
	k.map(|v| (v * c + base).trunc().clamp(0.0, 255.0) as i32)
}

fn hcy_blend(a: [f64; 3], b: [f64; 3], t: f64) -> [i32; 3] {
	let (p, q) = (rgb_to_hcy(a), rgb_to_hcy(b));
	let h0 = if p[1] != 0.0 { p[0] } else { q[0] };
	let h1 = if p[1] != 0.0 && q[1] == 0.0 { h0 } else { q[0] };
	let d = h1 - h0 + 180.0;
	hcy_to_rgb([
		(d - (d / 360.0).floor() * 360.0 - 180.0) * t + h0,
		(q[1] - p[1]) * t + p[1],
		(q[2] - p[2]) * t + p[2],
	])
}

fn to_space(space: u32, [r, g, b]: [f64; 3]) -> [f64; 3] {
	let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
	let c = mx - mn;
	let mut h = 0.0;
	if c != 0.0 {
		h = if mx == r {
			((g - b) / c + 6.0) % 6.0
		} else if mx == g {
			(b - r) / c + 2.0
		} else {
			(r - g) / c + 4.0
		};
	}
	h /= 6.0;
	if space == 1 {
		return [h, if mx != 0.0 { c / mx } else { 0.0 }, mx];
	}
	let l = (mx + mn) / 2.0;
	[
		h,
		if c != 0.0 {
			c / (1.0 - (2.0 * l - 1.0).abs())
		} else {
			0.0
		},
		l,
	]
}

fn from_space(space: u32, [h, s, v]: [f64; 3]) -> [f64; 3] {
	let hue = |c: f64, x0: f64| {
		let hp = (h % 1.0 + 1.0) % 1.0 * 6.0;
		let x = c * (1.0 - ((hp % 2.0) - 1.0).abs());
		let rgb = match hp.floor() as i32 % 6 {
			0 => [c, x, 0.0],
			1 => [x, c, 0.0],
			2 => [0.0, c, x],
			3 => [0.0, x, c],
			4 => [x, 0.0, c],
			_ => [c, 0.0, x],
		};
		rgb.map(|u| u + x0)
	};
	if space == 1 {
		let c = v * s;
		return hue(c, v - c);
	}
	let c = (1.0 - (2.0 * v - 1.0).abs()) * s;
	hue(c, v - c / 2.0)
}

fn blend_rgba(c0: u32, c1: u32, t: f64, space: u32, change: bool) -> u32 {
	let (a, b) = (bytes(c0), bytes(c1));
	let alpha = byte_at(a[3], b[3], t, change);
	let rgb_f = |c: [i32; 4]| [f64::from(c[0]), f64::from(c[1]), f64::from(c[2])];
	match space {
		0 => pack([
			byte_at(a[0], b[0], t, change),
			byte_at(a[1], b[1], t, change),
			byte_at(a[2], b[2], t, change),
			alpha,
		]),
		3 => {
			let [r, g, bl] = hcy_blend(rgb_f(a), rgb_f(b), t);
			pack([r, g, bl, alpha])
		}
		_ => {
			let p = to_space(space, rgb_f(a).map(|v| v / 255.0));
			let q = to_space(space, rgb_f(b).map(|v| v / 255.0));
			let (mut h0, mut h1) = (p[0], q[0]);
			if p[1] == 0.0 {
				h0 = h1;
			} else if q[1] == 0.0 {
				h1 = h0;
			}
			if h1 - h0 > 0.5 {
				h0 += 1.0;
			} else if h0 - h1 > 0.5 {
				h1 += 1.0;
			}
			let rgb = from_space(space, [
				lerp(h0, h1, t),
				lerp(p[1], q[1], t),
				lerp(p[2], q[2], t),
			]);
			let [r, g, bl] = rgb.map(|v| clamp_byte(v * 255.0));
			pack([r, g, bl, alpha])
		}
	}
}

fn cm_of(look: &Look) -> [f32; 20] {
	if let Some(cm) = look.cm {
		return cm;
	}
	let [r, g, b, _] = bytes(look.rgba).map(|v| v as f32 / 255.0);
	let mut m = [0.0; 20];
	m[0] = r;
	m[5] = g;
	m[10] = b;
	m[15] = 1.0;
	m
}

const I6: [f32; 6] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

fn split(m: &[f32; 6]) -> Option<(f64, [f64; 4])> {
	let [a, b, _, d, e, _] = m.map(f64::from);
	if (a * e - b * d).abs() < 1e-9 || (a == 0.0 && d == 0.0) {
		return None;
	}
	let th = d.atan2(a);
	let (c, s) = ((-th).cos(), (-th).sin());
	Some((th, [
		c * a - s * d,
		c * b - s * e,
		s * a + c * d,
		s * b + c * e,
	]))
}

pub fn blend_transform(
	m0: Option<[f32; 6]>,
	m1: Option<[f32; 6]>,
	t: f64,
	linear: bool,
) -> [f32; 6] {
	let (m0, m1) = (m0.unwrap_or(I6), m1.unwrap_or(I6));
	let flat = || std::array::from_fn(|i| lerp(f64::from(m0[i]), f64::from(m1[i]), t) as f32);
	if linear {
		return flat();
	}
	let (Some((th0, s0)), Some((th1, s1))) = (split(&m0), split(&m1)) else {
		return flat();
	};
	let mut dth = th1 - th0;
	while dth > PI {
		dth -= 2.0 * PI;
	}
	while dth <= -PI {
		dth += 2.0 * PI;
	}
	if dth.abs() < 1e-4 || (dth.abs() - PI).abs() < 1e-4 {
		return flat();
	}
	let th = th0 + dth * t;
	let (c, s) = (th.cos(), th.sin());
	let sm: [f64; 4] = std::array::from_fn(|i| lerp(s0[i], s1[i], t));
	[
		(c * sm[0] - s * sm[2]) as f32,
		(c * sm[1] - s * sm[3]) as f32,
		lerp(f64::from(m0[2]), f64::from(m1[2]), t) as f32,
		(s * sm[0] + c * sm[2]) as f32,
		(s * sm[1] + c * sm[3]) as f32,
		lerp(f64::from(m0[5]), f64::from(m1[5]), t) as f32,
	]
}

fn blend_filters(a: &Arc<[Filter]>, b: &Arc<[Filter]>, t: f64) -> Arc<[Filter]> {
	if a.is_empty() || a == b {
		return b.clone();
	}
	b.iter().map(|next| {
		a.iter().find(|previous| previous.matches(next)).map_or_else(|| next.clone(), |previous| blend_filter(previous, next, t))
	}).collect()
}

fn blend_filter(f: &Filter, g: &Filter, t: f64) -> Filter {
	let Some(fields) = blended(g.kind) else {
		return g.clone();
	};
	let mut out = g.clone();
	for &i in fields.values {
		out.values[i] = lerp(f64::from(f.values[i]), f64::from(g.values[i]), t) as f32;
	}
	if fields.color {
		let (c0, c1) = (bytes(f.color), bytes(g.color));
		out.color = pack(std::array::from_fn(|k| byte_at(c0[k], c1[k], t, false)));
	}
	if fields.matrix
		&& let (Some(m0), Some(m1)) = (f.color_matrix, g.color_matrix)
	{
		out.color_matrix = Some(std::array::from_fn(|i| {
			lerp(f64::from(m0[i]), f64::from(m1[i]), t) as f32
		}));
	}
	if fields.transform
		&& let (Some(m0), Some(m1)) = (f.transform, g.transform)
	{
		out.transform = Some(blend_transform(Some(m0), Some(m1), t, false));
	}
	out
}

fn blend_app(a: &Look, b: &Look, t: f64, space: u32, linear: bool, change: bool) -> Look {
	if t == 1.0 && space == 0 {
		return b.clone();
	}
	let mut out = b.clone();
	if a.cm.is_some() || b.cm.is_some() {
		let (m0, m1) = (cm_of(a), cm_of(b));
		out.cm = Some(std::array::from_fn(|i| {
			lerp(f64::from(m0[i]), f64::from(m1[i]), t) as f32
		}));
		let alpha = byte_at(bytes(a.rgba)[3], bytes(b.rgba)[3], t, change);
		out.rgba = pack([255, 255, 255, alpha]);
	} else if a.rgba != b.rgba {
		out.rgba = blend_rgba(a.rgba, b.rgba, t, space, change);
	}
	out.offset = std::array::from_fn(|i| step_int(a.offset[i], b.offset[i], t));
	out.maptext_box = std::array::from_fn(|i| {
		if i < 2 {
			step_int(i32::from(a.maptext_box[i] as u16), i32::from(b.maptext_box[i] as u16), t).clamp(0, 65535) as i16
		} else {
			step_int(i32::from(a.maptext_box[i]), i32::from(b.maptext_box[i]), t) as i16
		}
	});
	if a.transform.is_some() || b.transform.is_some() {
		out.transform = Some(blend_transform(a.transform, b.transform, t, linear));
	}
	if a.layer != b.layer {
		out.layer = lerp(f64::from(a.layer), f64::from(b.layer), t) as f32;
	}
	if a.filters != b.filters {
		out.filters = blend_filters(&a.filters, &b.filters, t);
	}
	out
}

fn mul(p: &[f32; 6], q: &[f32; 6]) -> [f32; 6] {
	[
		p[0] * q[0] + p[1] * q[3],
		p[0] * q[1] + p[1] * q[4],
		p[0] * q[2] + p[1] * q[5] + p[2],
		p[3] * q[0] + p[4] * q[3],
		p[3] * q[1] + p[4] * q[4],
		p[3] * q[2] + p[4] * q[5] + p[5],
	]
}

fn add_filter_values(base: &Arc<[Filter]>, from: &[Filter], now: &[Filter]) -> Arc<[Filter]> {
	let mut out = base.to_vec();
	for next in now {
		let Some(previous) = from.iter().find(|f| f.matches(next)) else { continue };
		if previous == next { continue; }
		let Some(fields) = blended(next.kind) else { continue };
		let Some(current) = out.iter_mut().find(|f| f.matches(next)) else {
			out.push(next.clone());
			continue;
		};
		for &i in fields.values {
			current.values[i] += next.values[i] - previous.values[i];
		}
	}
	out.into()
}

fn add_change(base: &Look, from: &Look, now: &Look) -> Look {
	let mut out = base.clone();
	if from.rgba != now.rgba {
		let (b, f, n) = (bytes(base.rgba), bytes(from.rgba), bytes(now.rgba));
		out.rgba = pack(std::array::from_fn(|i| (b[i] + n[i] - f[i]).clamp(0, 255)));
	}
	out.offset = std::array::from_fn(|i| base.offset[i] + now.offset[i] - from.offset[i]);
	out.maptext_box = std::array::from_fn(|i| {
		if i < 2 {
			(i32::from(base.maptext_box[i] as u16) + i32::from(now.maptext_box[i] as u16) - i32::from(from.maptext_box[i] as u16)).clamp(0, 65535) as i16
		} else {
			(i32::from(base.maptext_box[i]) + i32::from(now.maptext_box[i]) - i32::from(from.maptext_box[i])) as i16
		}
	});
	if from.maptext != now.maptext { out.maptext = now.maptext.clone(); }
	if from.filters != now.filters {
		out.filters = add_filter_values(&base.filters, &from.filters, &now.filters);
	}
	if from.transform.unwrap_or(I6) != now.transform.unwrap_or(I6) {
		let [a, b, cc, d, e, f] = from.transform.unwrap_or(I6);
		let det = a * e - b * d;
		if det.abs() > 1e-9 {
			let inv = [
				e / det,
				-b / det,
				(b * f - e * cc) / det,
				-d / det,
				a / det,
				(d * cc - a * f) / det,
			];
			let change = mul(&now.transform.unwrap_or(I6), &inv);
			out.transform = Some(mul(&change, &base.transform.unwrap_or(I6)));
		}
	}
	if from.layer != now.layer {
		out.layer = base.layer + now.layer - from.layer;
	}
	out
}

struct SeqAt {
	look: Option<Look>,
	done: bool,
	before: bool,
}

fn seq_at(world: &World, rec: &AnimRec, seq: &Sequence, at: f64, parallel: bool) -> SeqAt {
	let app = |id: u32| world.app(id).map(|look| (**look).clone());
	let e = (at - seq.start) / 100.0;
	let first = &rec.steps[seq.steps[0]];
	let last = &rec.steps[*seq.steps.last().expect("a sequence has a step")];
	if e < 0.0 {
		return SeqAt {
			look: app(first.from),
			done: false,
			before: true,
		};
	}
	let finished = seq.end.is_some_and(|end| at >= end)
		|| seq.total == 0.0
		|| (seq.loop_count >= 0 && e >= f64::from(seq.loop_count.max(1)) * seq.total);
	if finished {
		return SeqAt {
			look: app(last.to),
			done: true,
			before: false,
		};
	}
	let mut r = e % seq.total;
	let round = ((e - r) / seq.total).round();
	for (i, &index) in seq.steps.iter().enumerate() {
		let step = &rec.steps[index];
		let time = f64::from(step.time.max(0.0));
		if r < time {
			let from = if i == 0 && round > 0.0 {
				last.to
			} else {
				step.from
			};
			let eased = ease(r / time, step.easing, false);
			let look = match (world.app(from), world.app(step.to)) {
				(Some(a), Some(b)) => Some(blend_app(
					a,
					b,
					eased,
					(step.flags >> 16) & 7,
					step.flags & 2 != 0,
					parallel,
				)),
				(a, b) => b.or(a).map(|look| (**look).clone()),
			};
			return SeqAt {
				look,
				done: false,
				before: false,
			};
		}
		r -= time;
	}
	SeqAt {
		look: app(last.to),
		done: false,
		before: false,
	}
}

const F_ICON: u32 = 1;
const F_ICON_STATE: u32 = 2;
const F_DIR: u32 = 4;
const F_FLAGS: u32 = 8;
const F_LAYER: u32 = 16;
const F_PLANE: u32 = 32;
const F_OVERLAYS: u32 = 64;
const F_UNDERLAYS: u32 = 128;
const F_SCREEN_LOC: u32 = 256;
const F_INVISIBILITY: u32 = 512;
const F_RGBA: u32 = 1024;
const F_CM: u32 = 2048;
const F_OFFSET: u32 = 4096;
const F_ICON_WZ: u32 = 8192;
const F_TRANSFORM: u32 = 16384;
const F_BLEND: u32 = 32768;
const F_GLIDE: u32 = 65536;
const F_RENDER_SOURCE: u32 = 1 << 17;
const F_RENDER_TARGET: u32 = 1 << 18;
const F_FILTERS: u32 = 1 << 19;
const F_VIS_FLAGS: u32 = 1 << 20;
const F_MAPTEXT: u32 = 1 << 21;
const F_MAPTEXT_BOX: u32 = 1 << 22;

fn differing(a: &Look, b: &Look) -> u32 {
	let pairs = [
		(a.icon != b.icon, F_ICON),
		(a.icon_state != b.icon_state, F_ICON_STATE),
		(a.dir != b.dir, F_DIR),
		(a.flags != b.flags, F_FLAGS),
		(a.layer != b.layer, F_LAYER),
		(a.plane != b.plane, F_PLANE),
		(a.overlays != b.overlays, F_OVERLAYS),
		(a.underlays != b.underlays, F_UNDERLAYS),
		(a.screen_loc != b.screen_loc, F_SCREEN_LOC),
		(a.invisibility != b.invisibility, F_INVISIBILITY),
		(a.rgba != b.rgba, F_RGBA),
		(a.cm != b.cm, F_CM),
		(a.offset != b.offset, F_OFFSET),
		(a.icon_wz != b.icon_wz, F_ICON_WZ),
		(a.transform != b.transform, F_TRANSFORM),
		(a.blend_mode != b.blend_mode, F_BLEND),
		(a.glide_size != b.glide_size, F_GLIDE),
		(a.render_source != b.render_source, F_RENDER_SOURCE),
		(a.render_target != b.render_target, F_RENDER_TARGET),
		(a.filters != b.filters, F_FILTERS),
		(a.vis_flags != b.vis_flags, F_VIS_FLAGS),
		(a.maptext != b.maptext, F_MAPTEXT),
	];
	pairs
		.iter()
		.filter(|(differs, _)| *differs)
		.fold(0, |mask, (_, bit)| mask | bit)
		| (0..4).filter(|&i| a.maptext_box[i] != b.maptext_box[i]).fold(0, |mask, i| mask | (F_MAPTEXT_BOX << i))
}

fn changed_fields(world: &World, rec: &AnimRec, seq: &Sequence) -> u32 {
	if let Some(&fields) = seq.fields.get() { return fields; }
	let (mut fields, mut complete) = (0, true);
	for &i in &seq.steps {
		let step = &rec.steps[i];
		match (world.app(step.from), world.app(step.to)) {
			(Some(a), Some(b)) => fields |= differing(a, b),
			_ => complete = false,
		}
	}
	// missing endpoint definitions can arrive after the first sampled frame
	if complete { *seq.fields.get_or_init(|| fields) } else { fields }
}

fn with_animated(cur: &Look, blended: &Look, fields: u32) -> Look {
	let mut out = cur.clone();
	let take = |bit: u32| fields & bit != 0;
	if take(F_ICON) {
		out.icon = blended.icon;
	}
	if take(F_ICON_STATE) {
		out.icon_state = blended.icon_state.clone();
	}
	if take(F_DIR) {
		out.dir = blended.dir;
	}
	if take(F_FLAGS) {
		out.flags = blended.flags;
	}
	if take(F_LAYER) {
		out.layer = blended.layer;
	}
	if take(F_PLANE) {
		out.plane = blended.plane;
	}
	if take(F_OVERLAYS) {
		out.overlays = blended.overlays.clone();
	}
	if take(F_UNDERLAYS) {
		out.underlays = blended.underlays.clone();
	}
	if take(F_SCREEN_LOC) {
		out.screen_loc = blended.screen_loc.clone();
	}
	if take(F_INVISIBILITY) {
		out.invisibility = blended.invisibility;
	}
	if take(F_RGBA) {
		out.rgba = blended.rgba;
	}
	if take(F_CM) {
		out.cm = blended.cm;
	}
	if take(F_OFFSET) {
		out.offset = blended.offset;
	}
	if take(F_ICON_WZ) {
		out.icon_wz = blended.icon_wz;
	}
	if take(F_TRANSFORM) {
		out.transform = blended.transform;
	}
	if take(F_BLEND) {
		out.blend_mode = blended.blend_mode;
	}
	if take(F_GLIDE) {
		out.glide_size = blended.glide_size;
	}
	if take(F_RENDER_SOURCE) {
		out.render_source = blended.render_source.clone();
	}
	if take(F_RENDER_TARGET) {
		out.render_target = blended.render_target.clone();
	}
	if take(F_FILTERS) {
		let twin = |f: &Filter| blended.filters.iter().find(|b| b.matches(f)).unwrap_or(f).clone();
		out.filters = cur.filters.iter().map(twin).collect();
	}
	if take(F_VIS_FLAGS) {
		out.vis_flags = blended.vis_flags;
	}
	if take(F_MAPTEXT) { out.maptext = blended.maptext.clone(); }
	for i in 0..4 {
		if take(F_MAPTEXT_BOX << i) { out.maptext_box[i] = blended.maptext_box[i]; }
	}
	out
}

fn animated_app(world: &World, target: Ref, at: f64) -> Option<(Look, u32, bool)> {
	let rec = world.anims.get(&target)?;
	let seqs = rec.seqs.get_or_init(|| sequences(rec));
	if seqs.list.is_empty() {
		return None;
	}
	let at = match &seqs.slice {
		Some(slice) if at >= slice.at => sliced(seqs, slice, at),
		_ => at,
	};
	let first = seqs
		.list
		.iter()
		.enumerate()
		.rfind(|&(i, seq)| i > 0 && seq.replaces && at >= seq.start)
		.map(|(i, _)| i)
		.unwrap_or(0);
	let live = &seqs.list[first..];
	let mut base: Option<Look> = None;
	let mut active = false;
	let mut fields = 0;
	for seq in live {
		let head = &rec.steps[seq.steps[0]];
		let parallel = head.flags & 4 != 0;
		let r = seq_at(world, rec, seq, at, base.is_some() && parallel);
		if r.done {
			continue;
		}
		let look = r.look?;
		let changed = changed_fields(world, rec, seq);
		if !r.before {
			active = true;
		}
		base = Some(match base {
			None => look,
			Some(base) if parallel => {
				let from = world.app(head.from).map_or_else(|| look.clone(), |from| (**from).clone());
				let base = with_animated(&base, &from, changed & !fields);
				add_change(&base, &from, &look)
			}
			Some(base) => with_animated(&base, &look, changed),
		});
		fields |= changed;
	}
	if !active && live.iter().all(|seq| at >= seq.start) {
		return None;
	}
	Some((base?, fields, active))
}

pub enum EvaluatedLook<'a> {
	Base(&'a Look),
	Animated(Box<Look>),
}

impl Deref for EvaluatedLook<'_> {
	type Target = Look;

	fn deref(&self) -> &Look {
		match self {
			Self::Base(look) => look,
			Self::Animated(look) => look,
		}
	}
}

pub struct Looked<'a> {
	pub look: EvaluatedLook<'a>,
	pub pixel: [i32; 4],
	pub timing: Timing,
	pub animated: bool,
}

pub struct Looker {
	pub now: f64,
	pub clock0: f64,
}

impl Looker {
	pub fn look<'a>(
		&self,
		world: &World,
		icons: &FastMap<u32, IconSlot>,
		thing: Option<&Thing>,
		target: Ref,
		app: &'a Look,
	) -> Looked<'a> {
		let mut pixel = thing.map_or([0; 4], |thing| thing.pixel);
		let animated = animated_app(world, target, self.now);
		let mut playing = false;
		let mut look = match animated {
			Some((blended, fields, _)) => {
				playing = true;
				let mut look = with_animated(app, &blended, fields);
				if thing.is_some() && fields & F_OFFSET != 0 {
					pixel = look.offset;
					look.offset = [0; 4];
				}
				Some(look)
			}
			None => None,
		};
		let current = look.as_ref().unwrap_or(app);
		let flick = thing.and_then(|thing| self.flick(icons, thing, current));
		let t0 = match flick {
			Some((_, t)) => Some(t),
			None => thing.and_then(|thing| thing.app_t),
		};
		if let Some((info, _)) = flick {
			playing = true;
			let mut flicked = look.take().unwrap_or_else(|| app.clone());
			flicked.icon_state = info.state.clone();
			if let Some(icon) = info.icon {
				flicked.icon = Some(icon);
			}
			look = Some(flicked);
		}
		Looked {
			look: look.map_or(EvaluatedLook::Base(app), |look| EvaluatedLook::Animated(Box::new(look))),
			pixel,
			timing: Timing {
				t0,
				clock0: Some(self.clock0),
				flick: flick.is_some(),
			},
			animated: playing,
		}
	}

	fn flick<'a>(
		&self,
		icons: &FastMap<u32, IconSlot>,
		thing: &'a Thing,
		look: &Look,
	) -> Option<(&'a FlickInfo, f64)> {
		let flick = thing.flick.as_ref()?;
		let icon = flick.icon.or(look.icon)?;
		let Some(IconSlot::Ready(sheet)) = icons.get(&icon) else {
			return None;
		};
		let state = sheet.state_named(&flick.state)?;
		let end = flick.t + pass_ms(&sheet.states[state]);
		(self.now >= flick.t && self.now < end).then_some((flick, flick.t))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn easing_ends_where_it_should() {
		for e in 1..=7 {
			assert!((ease(0.0, e, false)).abs() < 1e-9, "easing {e} at 0");
			assert!((ease(1.0, e, false) - 1.0).abs() < 1e-3, "easing {e} at 1");
		}
		assert_eq!(ease(0.01, 8, false), 1.0);
	}

	#[test]
	fn a_half_turn_blends_as_six_numbers_and_a_quarter_turn_rotates() {
		let quarter = [0.0, -1.0, 0.0, 1.0, 0.0, 0.0];
		let half = blend_transform(None, Some(quarter), 0.5, false);
		let angle = f64::from(half[3]).atan2(f64::from(half[0]));
		assert!((angle - PI / 4.0).abs() < 1e-5, "{half:?}");
		let linear = blend_transform(None, Some(quarter), 0.5, true);
		assert_eq!(linear, [0.5, -0.5, 0.0, 0.5, 0.5, 0.0]);
	}

	#[test]
	fn a_fade_truncates_its_bytes() {
		let c = blend_rgba(0xFFFF_FFFF, 0x00FF_FFFF, 1.0 / 3.0, 0, false);
		assert_eq!(c >> 24, 170);
	}
}
