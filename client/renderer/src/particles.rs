mod color;

use std::sync::Arc;

use crate::types::{FastMap, Ref};

pub const ICON: u16 = 0x2B;
pub const STATE: u16 = 0x2C;
pub const COLOR: u16 = 0xF2;
pub const LIFE: u16 = 0x145;
pub const FADE: u16 = 0x146;
pub const POSITION: u16 = 0x147;
pub const VELOCITY: u16 = 0x148;
pub const COLOR_CHANGE: u16 = 0x14A;
pub const FRICTION: u16 = 0x14B;
pub const DRIFT: u16 = 0x14C;
pub const SCALE: u16 = 0x14D;
pub const ROTATION: u16 = 0x14E;
pub const SPIN: u16 = 0x14F;
pub const GROW: u16 = 0x159;
pub const FADEIN: u16 = 0x15A;

#[derive(Clone, Debug)]
pub enum Value {
	Number(f32, Option<f32>, u8),
	Vector([f32; 3], Option<[f32; 3]>, u8),
	Box([f32; 3], Option<[f32; 3]>, u8),
	Color([u8; 4], Option<[u8; 4]>, u8),
	Shape(u16, f32, Option<f32>, u8),
	Op(u16, Box<Value>, Box<Value>),
	Icons(Vec<(u32, f32)>),
	States(Vec<(Arc<str>, f32)>),
	Null,
}

#[derive(Clone, Debug)]
pub struct Set {
	pub id: u32,
	pub born: f64,
	pub added: f64,
	pub width: u16,
	pub height: u16,
	pub count: u16,
	pub spawning: f32,
	pub bounds: [[f32; 3]; 2],
	pub gravity: [f32; 3],
	pub transform: Vec<f32>,
	pub gradient: Vec<(f32, [u8; 4])>,
	pub looping: bool,
	pub space: u8,
	pub vars: FastMap<u16, Value>,
}

impl Default for Set {
	fn default() -> Self {
		Self {
			id: 0, born: 0.0, added: 0.0, width: 100, height: 100, count: 100, spawning: 1.0,
			bounds: [[-1000.0; 3], [1000.0; 3]], gravity: [0.0; 3], transform: Vec::new(),
			gradient: Vec::new(), looping: false, space: 0, vars: FastMap::default(),
		}
	}
}

impl Set {
	pub fn icons(&self) -> impl Iterator<Item = u32> + '_ {
		self.vars.get(&ICON).into_iter().flat_map(|v| match v { Value::Icons(v) => v.as_slice(), _ => &[] }).map(|&(id, _)| id)
	}

	fn num(&self, key: u16, fallback: f32, rng: &mut Rng) -> f32 {
		self.vars.get(&key).map_or(fallback, |v| v.num(rng))
	}

	fn vec(&self, key: u16, fallback: [f32; 3], rng: &mut Rng) -> [f32; 3] {
		self.vars.get(&key).map_or(fallback, |v| v.vec(rng))
	}

	fn color(&self, mut at: f32) -> [u8; 4] {
		let Some(&(lo, first)) = self.gradient.first() else { return [255; 4] };
		let &(hi, last) = self.gradient.last().expect("nonempty");
		if self.looping && hi > lo {
			at = lo + (at - lo).rem_euclid(hi - lo);
		}
		if at <= lo { return first; }
		if at >= hi { return last; }
		for pair in self.gradient.windows(2) {
			let [(a, ca), (b, cb)] = pair else { continue };
			if at <= *b {
				let t = if b > a { (at - a) / (b - a) } else { 1.0 };
				return color::interpolate(self.space, *ca, *cb, t);
			}
		}
		last
	}
}

struct Rng(u32);

impl Rng {
	fn next(&mut self) -> f32 {
		self.0 = self.0.wrapping_add(0x6D2B79F5);
		let mut t = (self.0 ^ (self.0 >> 15)).wrapping_mul(self.0 | 1);
		t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
		f64::from(t ^ (t >> 14)).mul_add(1.0 / 4294967296.0, 0.0) as f32
	}
}

fn power(p: f32, mut u: f32, a: f32, b: f32) -> f32 {
	let (mut lo, hi) = (a.min(b), a.max(b));
	if hi - lo < 1e-4 { return u; }
	if lo < 0.0 {
		if hi <= 0.0 { return 1.0 - power(p, 1.0 - u, -hi, -lo); }
		let (lp, hp) = ((-lo).powf(p), hi.powf(p));
		let w = lp / (lp + hp);
		if u < w { return 1.0 - power(p, 1.0 - u / w, 0.0, -lo); }
		u = (u - w) / (1.0 - w);
		lo = 0.0;
		if hi < 1e-4 { return u; }
	}
	((u * (hi.powf(p) - lo.powf(p)) + lo.powf(p)).powf(1.0 / p) - lo) / (hi - lo)
}

fn shape(rand: u8, u: f32, lo: f32, hi: f32) -> f32 {
	match rand {
		1 if u <= 0.0 => 0.0,
		1 if u >= 1.0 => 1.0,
		1 => {
			let l = ((1.0 - u) * 4.0 * u).ln();
			let h = l * 0.5 + 4.3307467;
			let z = (2.0 * ((h * h - l * 6.802721).sqrt() - h)).sqrt();
			let e = (z * if u < 0.5 { -1.0 } else { 1.0 }).exp();
			e / (1.0 + e)
		}
		2 => power(2.0, u, lo, hi),
		3 => power(3.0, u, lo, hi),
		_ => u,
	}
}

fn mix(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
	std::array::from_fn(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t).clamp(0.0, 255.0) as u8)
}

fn max(v: [f32; 3]) -> f32 { v.into_iter().map(f32::abs).fold(0.0, f32::max) }

fn op(code: u16, a: f32, b: f32) -> f32 {
	match code { 0x3E => a + b, 0x3F => a - b, 0x40 => a * b, 0x41 if b != 0.0 => a / b, 0x41 => 0.0, _ => a }
}

fn pick<T: Clone>(list: &[(T, f32)], rng: &mut Rng) -> Option<T> {
	let mut at = rng.next() * list.iter().map(|(_, w)| w.max(0.0)).sum::<f32>();
	for (v, w) in list {
		at -= w.max(0.0);
		if at < 0.0 { return Some(v.clone()); }
	}
	list.last().map(|(v, _)| v.clone())
}

impl Value {
	fn num(&self, rng: &mut Rng) -> f32 {
		let (a, b, rand) = match self {
			Self::Number(a, b, rand) | Self::Shape(_, a, b, rand) => (*a, *b, *rand),
			Self::Vector(a, b, rand) | Self::Box(a, b, rand) => (max(*a), b.map(max), *rand),
			Self::Op(code, a, b) => return op(*code, a.num(rng), b.num(rng)),
			_ => return 0.0,
		};
		b.map_or(a, |b| a + (b - a) * shape(rand, rng.next(), a, b))
	}

	fn color(&self, rng: &mut Rng) -> [u8; 4] {
		match self { Self::Color(a, b, rand) => b.map_or(*a, |b| mix(*a, b, shape(*rand, rng.next(), 0.0, 1.0))), _ => [255; 4] }
	}

	fn vec(&self, rng: &mut Rng) -> [f32; 3] {
		match self {
			Self::Number(a, None, _) => [*a; 3],
			Self::Number(..) => { let z = self.num(rng); let y = self.num(rng); [self.num(rng), y, z] }
			Self::Vector(a, None, _) | Self::Box(a, None, _) => *a,
			Self::Vector(a, Some(b), rand) => {
				let f = shape(*rand, rng.next(), max(*a), max(*b));
				std::array::from_fn(|i| a[i] + (b[i] - a[i]) * f)
			}
			Self::Box(a, Some(b), rand) => std::array::from_fn(|i| if a[i] == b[i] { a[i] } else { a[i] + (b[i] - a[i]) * shape(*rand, rng.next(), a[i], b[i]) }),
			Self::Color(..) => { let c = self.color(rng); std::array::from_fn(|i| f32::from(c[i]) / 255.0) }
			Self::Op(code, a, b) => { let a = a.vec(rng); let b = b.vec(rng); std::array::from_fn(|i| op(*code, a[i], b[i])) }
			Self::Shape(kind, ..) => {
				let r = self.num(rng);
				match kind {
					2 => {
						let u = rng.next() * 8.0;
						if u < 2.0 { [(u - 1.0) * r, -r, 0.0] } else if u < 4.0 { [(3.0 - u) * r, r, 0.0] }
						else if u < 6.0 { [r, (u - 5.0) * r, 0.0] } else { [-r, (7.0 - u) * r, 0.0] }
					}
					3 => {
						let (u, w) = (rng.next() * 12.0, rng.next() * 2.0 - 1.0);
						if u <= 2.0 { [(u - 1.0) * r, w * r, r] } else if u <= 4.0 { [(3.0 - u) * r, -w * r, -r] }
						else if u <= 6.0 { [(u - 5.0) * r, r, w * r] } else if u <= 8.0 { [(7.0 - u) * r, -r, -w * r] }
						else if u <= 10.0 { [r, w * r, (u - 9.0) * r] } else { [-r, -w * r, (11.0 - u) * r] }
					}
					_ => loop {
						let p = [rng.next() * 2.0 - 1.0, rng.next() * 2.0 - 1.0, if *kind == 1 { rng.next() * 2.0 - 1.0 } else { 0.0 }];
						let l = p.iter().map(|v| v * v).sum::<f32>().sqrt();
						if (1e-4..=1.0).contains(&l) { break p.map(|v| v / l * r); }
					},
				}
			}
			_ => [0.0; 3],
		}
	}
}

#[derive(Clone)]
pub struct Particle {
	birth: f64,
	last: f64,
	life: f32,
	fade: f32,
	fadein: f32,
	velocity: [f32; 3],
	accel: [f32; 3],
	friction: f32,
	color_at: f32,
	color_change: f32,
	grow: [f32; 3],
	spin: f32,
	pub position: [f32; 3],
	pub color: [u8; 4],
	pub alpha: f32,
	pub scale: [f32; 3],
	pub rotation: f32,
	pub icon: Option<u32>,
	pub state: Arc<str>,
}

impl Particle {
	fn spawn(set: &Set, rng: &mut Rng, birth: f64) -> Self {
		let life = set.num(LIFE, f32::from(set.count) / if set.spawning == 0.0 { 1.0 } else { set.spawning }, rng);
		let fade = set.num(FADE, 0.0, rng);
		let fadein = set.num(FADEIN, 0.0, rng);
		let position = set.vec(POSITION, [0.0; 3], rng);
		let velocity = set.vec(VELOCITY, [0.0; 3], rng);
		let (color_at, color_change, color) = if set.gradient.is_empty() {
			(0.0, 0.0, set.vars.get(&COLOR).map_or([255; 4], |v| v.color(rng)))
		} else { (set.num(COLOR, 0.0, rng), set.num(COLOR_CHANGE, 0.0, rng), [255; 4]) };
		let friction = set.num(FRICTION, 0.0, rng).clamp(0.0, 1.0);
		let scale = set.vec(SCALE, [1.0; 3], rng);
		let grow = set.vec(GROW, [0.0; 3], rng);
		let rotation = set.num(ROTATION, 0.0, rng);
		let spin = set.num(SPIN, 0.0, rng);
		let icon = match set.vars.get(&ICON) { Some(Value::Icons(list)) => pick(list, rng), _ => None };
		let state = if icon.is_some() { match set.vars.get(&STATE) { Some(Value::States(list)) => pick(list, rng).unwrap_or_default(), _ => Arc::from("") } } else { Arc::from("") };
		Self { birth, last: birth, life, fade, fadein, position, velocity, accel: [0.0; 3], friction, color_at, color_change, color, alpha: 1.0, scale, grow, rotation, spin, icon, state }
	}

	fn update(&mut self, set: &Set, rng: &mut Rng, now: f64) -> bool {
		let age = (now - self.birth) as f32;
		if age >= self.life - 1e-4 { return false; }
		self.alpha = if self.fade > 0.0 { ((self.life - age) / self.fade).min(1.0) } else { 1.0 };
		if self.fadein > 0.0 { self.alpha *= (age / self.fadein).min(1.0); }
		self.alpha = self.alpha.max(0.0);
		let dt = (now - self.last).max(0.0) as f32;
		if !set.gradient.is_empty() {
			self.color_at += dt * self.color_change;
			self.color = set.color(self.color_at);
		}
		let mut rem = dt;
		let drift_var = set.vars.get(&DRIFT);
		while rem > 0.0 {
			let h = if rem > 4.0 { rem * 0.5 } else { rem.min(1.0) };
			let k = (1.0 - self.friction).powf(h);
			let drift = drift_var.map_or([0.0; 3], |v| v.vec(rng));
			for i in 0..3 {
				self.velocity[i] *= k;
				self.accel[i] = self.accel[i] * k + drift[i] * h;
				let a = set.gravity[i] + self.accel[i];
				self.position[i] += (self.velocity[i] + a * h * 0.5) * h;
				self.velocity[i] += a * h;
			}
			rem -= h;
		}
		if self.icon.is_some() {
			self.rotation += self.spin * dt;
			for i in 0..2 { self.scale[i] += self.grow[i] * dt; }
		}
		self.last = now;
		(0..3).all(|i| self.position[i].is_finite() && self.position[i] >= set.bounds[0][i] && self.position[i] <= set.bounds[1][i])
	}
}

struct System {
	id: u32,
	born: f64,
	last: f64,
	added: f64,
	owed: f64,
	rng: Rng,
	live: Vec<Particle>,
}

#[derive(Default)]
pub struct Systems(FastMap<Ref, System>);

impl Systems {
	pub fn retain(&mut self, mut has: impl FnMut(Ref) -> bool) { self.0.retain(|&key, _| has(key)); }

	pub fn step(&mut self, world: &crate::world::World, ms: f64) {
		nc_tracy::zone!("particles::step");
		for thing in world.things() {
			if let Some(set) = &thing.particles { self.advance(Ref::atom(thing.kind, thing.id), set, ms); }
		}
		nc_tracy::plot!("particles live", self.0.values().map(|s| s.live.len()).sum::<usize>() as f64);
	}

	pub fn advance(&mut self, owner: Ref, set: &Set, ms: f64) -> &[Particle] {
		let st = self.0.entry(owner).or_insert_with(|| System { id: set.id, born: set.born, last: set.born, added: 0.0, owed: 0.0, rng: Rng(owner.id ^ set.id ^ set.born as u32), live: Vec::new() });
		if st.id != set.id || st.born != set.born {
			*st = System { id: set.id, born: set.born, last: set.born, added: 0.0, owed: 0.0, rng: Rng(owner.id ^ set.id ^ set.born as u32), live: Vec::new() };
		}
		let now = (ms - st.born).max(0.0) / 100.0;
		let dt = (ms - st.last).max(0.0) / 100.0;
		if dt <= 0.0 { return &st.live; }
		st.live.retain_mut(|p| p.update(set, &mut st.rng, now));
		st.owed += dt * f64::from(set.spawning) + set.added - st.added;
		st.added = set.added;
		let gap = if st.owed.floor() > 1.0 { dt / st.owed } else { dt };
		if st.live.len() >= usize::from(set.count) { st.owed -= st.owed.floor(); }
		while st.owed >= 1.0 - 1e-5 && st.live.len() < usize::from(set.count) {
			st.owed -= 1.0;
			let mut p = Particle::spawn(set, &mut st.rng, now - gap * st.owed.max(0.0));
			if p.update(set, &mut st.rng, now) { st.live.push(p); }
		}
		st.last = ms;
		&st.live
	}
}

pub fn project(m: &[f32], [x, y, z]: [f32; 3]) -> [f32; 3] {
	if m.is_empty() { return [x, y, 1.0]; }
	let cols = if m.len() <= 6 { 2 } else if m.len() <= 12 { 3 } else { 4 };
	let v = if cols == 2 { [x, y, 1.0, 0.0] } else { [x, y, z, 1.0] };
	let mut out = [0.0; 4];
	for (row, s) in v.into_iter().enumerate() {
		for (col, d) in out.iter_mut().enumerate().take(cols) { *d += s * m.get(row * cols + col).copied().unwrap_or(if row == col { 1.0 } else { 0.0 }); }
	}
	let w = if cols == 4 && out[3] != 0.0 { out[3] } else { 1.0 };
	[out[0] / w, out[1] / w, w]
}
