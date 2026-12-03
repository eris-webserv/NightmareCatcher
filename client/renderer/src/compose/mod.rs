mod filters;
mod picking;
mod schedule;

use std::{collections::BTreeMap, sync::Arc};

use crate::{
	drawlist::{AF_PIXEL_SCALE, DrawList, Entry},
	gpu::{
		Sprite,
		atlas::Atlas,
		flags::{CLEAR, FILL, LINEAR, PM, STRAIGHT, SURFACE, UNPM},
		passes::{PassParams, Shader},
	},
	maptext,
	sheets::{IconSlot, Sheet, cell_of, entry_frame},
	types::{FastMap, FastSet},
	world::Member,
};

#[derive(Clone, Copy, Debug)]
pub struct ViewBox {
	pub x: f32,
	pub y: f32,
	pub w: f32,
	pub h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
	pub x0: f32,
	pub y0: f32,
	pub w: u32,
	pub h: u32,
}

impl Frame {
	pub fn fit(self, bounds: Option<[f32; 4]>) -> Self {
		let Some(b) = bounds.filter(|b| b.iter().all(|v| v.is_finite())) else { return self };
		let x = (self.x0 - b[0]).max(b[2] - self.x0 - self.w as f32).max(0.0).ceil() as u32;
		let y = (self.y0 - b[1]).max(b[3] - self.y0 - self.h as f32).max(0.0).ceil() as u32;
		Self { x0: self.x0 - x as f32, y0: self.y0 - y as f32,
			w: self.w.saturating_add(x.saturating_mul(2)), h: self.h.saturating_add(y.saturating_mul(2)) }
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
	Atlas,
	Surface(usize),
	Particle(usize),
}

pub struct ParticleTexture {
	pub sheet: Arc<Sheet>,
	pub state: usize,
	pub cell: usize,
}

impl ParticleTexture {
	pub fn key(&self) -> (usize, usize, usize) {
		(Arc::as_ptr(&self.sheet) as usize, self.state, self.cell)
	}
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
	Clear {
		target: usize,
		rgba: [f32; 4],
	},
	Run {
		target: usize,
		blend: Blend,
		source: Source,
		from: u32,
		n: u32,
	},
	Pass {
		target: usize,
		shader: Shader,
		src: usize,
		aux: Option<usize>,
		index: u32,
	},
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Blend {
	Default,
	Add,
	Subtract,
	Multiply,
	InsetOverlay,
	Replace,
}

impl Blend {
	fn of(mode: u8) -> Self {
		match mode {
			2 => Self::Add,
			3 => Self::Subtract,
			4 => Self::Multiply,
			5 => Self::InsetOverlay,
			_ => Self::Default,
		}
	}
}

pub struct Composed {
	pub ops: Vec<Op>,
	pub sprites: Vec<Sprite>,
	pub particle_textures: Vec<ParticleTexture>,
	pub steps: Vec<[f32; 20]>,
	pub passes: Vec<PassParams>,
	pub taps: Vec<f32>,
	pub root: usize,
	pub surfaces: usize,
	pub waiting: usize,
	pub failures: BTreeMap<(u32, String), usize>,
	pub notes: BTreeMap<String, usize>,
	pub runs: usize,
	pub picks: Vec<Pick>,
	pub required: Option<[f32; 4]>,
}

impl Composed {
	pub fn same_picture(&self, last: &Self) -> bool {
		fn bytes<T: bytemuck::Pod>(v: &[T]) -> &[u8] {
			bytemuck::cast_slice(v)
		}
		self.root == last.root
			&& self.ops == last.ops
			&& self.steps == last.steps
			&& self.taps == last.taps
			&& bytes(&self.passes) == bytes(&last.passes)
			&& bytes(&self.sprites) == bytes(&last.sprites)
			&& self.particle_textures.iter().map(ParticleTexture::key).eq(last.particle_textures.iter().map(ParticleTexture::key))
	}
}

pub struct Env<'a> {
	pub frame: Frame,
	pub view: [f32; 4],
	pub icons: &'a FastMap<u32, IconSlot>,
	pub atlas: &'a mut Atlas,
	pub world: &'a crate::world::World,
	pub maptext: &'a crate::maptext::Maptext,
	pub particles: &'a mut crate::particles::Systems,
	pub now: f64,
	pub background: [f32; 4],
	pub tile: (f32, f32),
	pub offset: &'a dyn Fn(&Entry) -> Option<[f32; 2]>,
}

const IDENTITY_STEP: [f32; 20] = [
	1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
	0.0,
];

fn is_identity(t: &Option<[f32; 6]>) -> bool {
	t.is_none_or(|t| t == [1.0, 0.0, 0.0, 0.0, 1.0, 0.0])
}

fn step_straight(
	color: Option<[f32; 4]>,
	matrix: Option<[f32; 20]>,
	blend: u8,
) -> Option<[f32; 20]> {
	if matrix.is_some() {
		return matrix;
	}
	let [r, g, b, a] = color?;
	if r == 1.0 && g == 1.0 && b == 1.0 && a == 1.0 {
		return None;
	}
	let k = if blend == 4 && a < 1.0 { a } else { 1.0 };
	Some(diagonal([r * k, g * k, b * k, a]))
}

fn step_premultiplied(color: Option<[f32; 4]>, matrix: Option<[f32; 20]>) -> Option<[f32; 20]> {
	if matrix.is_some() {
		return matrix;
	}
	let [r, g, b, a] = color?;
	if r == 1.0 && g == 1.0 && b == 1.0 && a == 1.0 {
		return None;
	}
	Some(diagonal([r * a, g * a, b * a, a]))
}

fn diagonal([r, g, b, a]: [f32; 4]) -> [f32; 20] {
	let mut m = [0.0; 20];
	m[0] = r;
	m[5] = g;
	m[10] = b;
	m[15] = a;
	m
}

fn const_through(c: [f32; 4], m: &[f32; 20]) -> [f32; 20] {
	let mut out = [0.0; 20];
	for j in 0..4 {
		out[16 + j] =
			c[0] * m[j] + c[1] * m[4 + j] + c[2] * m[8 + j] + c[3] * m[12 + j] + m[16 + j];
	}
	out
}

type Box4 = [f32; 4];

fn text_box(e: &Entry, at: [f32; 2], t: &maptext::Text) -> Option<Box4> {
	let (_, boxed, wz) = e.text.as_ref()?;
	let [ox, oy] = t.origin;
	let below = maptext::size(*boxed)[1] as i32 - oy - t.sheet.height as i32;
	let x = at[0] + (wz[0] + i32::from(boxed[2]) + ox) as f32;
	let y = at[1] + (wz[1] + i32::from(boxed[3]) + below) as f32;
	Some([x, y, x + t.sheet.width as f32, y + t.sheet.height as f32])
}

fn union(a: Option<Box4>, b: Option<Box4>) -> Option<Box4> {
	match (a, b) {
		(Some(a), Some(b)) => Some([
			a[0].min(b[0]),
			a[1].min(b[1]),
			a[2].max(b[2]),
			a[3].max(b[3]),
		]),
		(a, b) => a.or(b),
	}
}

struct Surf {
	pool: Option<usize>,
	area: Option<Box4>,
	bounds: Option<Box4>,
	whole: bool,
	kept: bool,
}

#[derive(Clone)]
struct Props {
	color: Option<[f32; 4]>,
	matrix: Option<[f32; 20]>,
	transform: Option<[f32; 6]>,
	blend: u8,
	aflags: u32,
	centre: Option<[f32; 2]>,
}

impl Props {
	fn of(e: &Entry) -> Self {
		Self {
			color: e.color,
			matrix: e.matrix,
			transform: e.transform,
			blend: e.blend,
			aflags: e.aflags,
			centre: None,
		}
	}

	fn plain() -> Self {
		Self {
			color: None,
			matrix: None,
			transform: None,
			blend: 0,
			aflags: 0,
			centre: None,
		}
	}
}

struct Quad {
	x: f32,
	y: f32,
	w: f32,
	h: f32,
	tf: Option<[f32; 6]>,
	centre: Option<[f32; 2]>,
	rect: [f32; 4],
	layer: u32,
	step: Option<[f32; 20]>,
	flags: u32,
}

struct Lane {
	pools: [usize; 2],
	x: u32,
	y: u32,
	row: u32,
}

const MADE: usize = 8;
const MADE_POOLED: usize = 0;
const MADE_LANE: usize = 1;
const MADE_GROUP: usize = 2;
const MADE_PARTICLES: usize = 3;
const MADE_SOURCE: usize = 4;
const MADE_FILTERED: usize = 5;
const MADE_PLANE: usize = 6;
const MADE_SLATE: usize = 7;

#[derive(Default)]
struct Staged {
	ops: Vec<Op>,
	sprites: Vec<Sprite>,
	run: Option<usize>,
}

const LANES: usize = 8;

struct Slate {
	surf: usize,
	at: [f32; 2],
	area: Option<Box4>,
	pm: bool,
	dead: bool,
}

#[derive(Clone, Copy)]
struct ResolvedCell<'a> {
	sheet: &'a Arc<Sheet>,
	state: usize,
	index: usize,
}

struct Cell {
	layer: u32,
	rect: [f32; 4],
	w: f32,
	h: f32,
	sheet: Arc<Sheet>,
	state: usize,
	index: usize,
}

#[derive(Clone)]
pub struct Pick {
	pub atom: Member,
	pub app: u32,
	pub plane: i32,
	pub layer: f32,
	pub origin: [f32; 2],
	pub a: [f32; 2],
	pub b: [f32; 2],
	pub sheet: Option<Arc<Sheet>>,
	pub size: [f32; 2],
	pub state: usize,
	pub cell: usize,
	pub opacity: u8,
	pub flags: u64,
	pub screen: bool,
	pub anchor: [f32; 2],
	pub icon_offset: [f32; 2],
	pub coordinates: Option<PickCoordinates>,
	pub href: Option<Arc<str>>,
	pub link_id: Option<(u32, u32)>,
	pub own_turf: bool,
	pub masks: Vec<Arc<PickMask>>,
}

#[derive(Clone)]
pub struct PickCoordinates {
	pub origin: [f32; 2],
	pub a: [f32; 2],
	pub b: [f32; 2],
	pub size: [f32; 2],
}

#[derive(Clone)]
pub struct PickMask {
	pub origin: [f32; 2],
	pub a: [f32; 2],
	pub b: [f32; 2],
	pub size: [f32; 2],
	pub offset: [f32; 2],
	pub inverse: bool,
	pub source: Arc<[Pick]>,
}

impl Pick {
	pub fn local(&self, p: [f32; 2]) -> Option<[f32; 2]> {
		let ([ox, oy], [ax, ay], [bx, by]) = (self.origin, self.a, self.b);
		let det = ax * by - ay * bx;
		if det.abs() < 1e-6 {
			return None;
		}
		let (dx, dy) = (p[0] - ox, p[1] - oy);
		let (u, v) = ((dx * by - dy * bx) / det, (ax * dy - ay * dx) / det);
		(0.0..1.0).contains(&u).then_some(())?;
		(0.0..1.0).contains(&v).then_some(())?;
		Some([u * self.size[0], v * self.size[1]])
	}

	pub fn alpha(&self, [x, y]: [f32; 2]) -> u8 {
		let Some(sheet) = &self.sheet else { return 255 };
		let image = &sheet.cells(self.state)[self.cell];
		let (px, py) = (x as u32, sheet.height.saturating_sub(1).saturating_sub(y as u32));
		image.get_pixel_checked(px, py).map_or(0, |p| p[3])
	}
}

enum CellResult {
	Ready(Cell),
	Waiting,
	Failed,
}

struct Walk<'a, 'b> {
	list: &'b DrawList,
	env: Env<'a>,
	ops: Vec<Op>,
	sprites: Vec<Sprite>,
	particle_textures: Vec<ParticleTexture>,
	particle_sources: FastMap<(u32, usize, usize), usize>,
	cells: Vec<Option<ResolvedCell<'a>>>,
	steps: Vec<[f32; 20]>,
	steps_seen: FastMap<[u32; 20], u32>,
	passes: Vec<PassParams>,
	taps: Vec<f32>,
	surfs: Vec<Surf>,
	free: Vec<usize>,
	pool_size: usize,
	run: Option<usize>,
	waiting: usize,
	failures: BTreeMap<(u32, String), usize>,
	notes: BTreeMap<String, usize>,
	moved: [f32; 2],
	required: Option<Box4>,
	uses: FastMap<Arc<str>, usize>,
	left: FastMap<Arc<str>, usize>,
	slates: FastMap<Arc<str>, Option<Slate>>,
	fx_used: Vec<Arc<str>>,
	picks: Vec<Pick>,
	lanes: Vec<Lane>,
	stages: Vec<Staged>,
	lane: Option<(usize, usize)>,
	// surfaces made this frame by cause, for the tracy plots: each costs render passes
	made: [u32; MADE],
	hollow: FastSet<Arc<str>>,
	materialize: bool,
	flat: u32,
	root: usize,
}

impl<'a> Walk<'a, '_> {
	fn note(&mut self, what: String) {
		*self.notes.entry(what).or_default() += 1;
	}

	fn swap_stage(&mut self, stage: usize) {
		if self.stages.len() <= stage {
			self.stages.resize_with(stage + 1, Staged::default);
		}
		let st = &mut self.stages[stage];
		std::mem::swap(&mut self.ops, &mut st.ops);
		std::mem::swap(&mut self.sprites, &mut st.sprites);
		std::mem::swap(&mut self.run, &mut st.run);
	}

	fn lane_surf(&mut self, pool: usize) -> usize {
		self.surfs.push(Surf { pool: Some(pool), area: None, bounds: None, whole: false, kept: true });
		self.surfs.len() - 1
	}

	fn lane_place(&mut self, w: f32, h: f32) -> Option<(usize, [u32; 2])> {
		let f = self.env.frame;
		let (rw, rh) = (w.ceil() as u32 + 3, h.ceil() as u32 + 3);
		if rw > f.w || rh > f.h {
			return None;
		}
		if let Some(lane) = self.lanes.last_mut() {
			if lane.x + rw > f.w {
				(lane.x, lane.y, lane.row) = (0, lane.y + lane.row, 0);
			}
			if lane.y + rh <= f.h {
				let at = [lane.x, lane.y];
				lane.x += rw;
				lane.row = lane.row.max(rh);
				return Some((self.lanes.len() - 1, at));
			}
		}
		if self.lanes.len() == LANES {
			return None;
		}
		let pools = [self.pool_size, self.pool_size + 1];
		self.pool_size += 2;
		for (stage, target) in pools.into_iter().enumerate() {
			self.swap_stage(stage);
			self.ops.push(Op::Clear { target, rgba: [0.0; 4] });
			self.run = None;
			self.swap_stage(stage);
		}
		self.lanes.push(Lane { pools, x: rw, y: 0, row: rh });
		Some((self.lanes.len() - 1, [0, 0]))
	}

	fn surface(&mut self, rgba: [f32; 4]) -> usize {
		self.made[if self.lane.is_some() { MADE_LANE } else { MADE_POOLED }] += 1;
		if let Some((lane, stage)) = self.lane {
			self.swap_stage(stage);
			self.swap_stage(stage + 1);
			self.lane = Some((lane, stage + 1));
			return self.lane_surf(self.lanes[lane].pools[(stage + 1) % 2]);
		}
		let pool = self.free.pop().unwrap_or_else(|| {
			self.pool_size += 1;
			self.pool_size - 1
		});
		let f = self.env.frame;
		let area = (rgba[3] > 0.0).then_some([f.x0, f.y0, f.x0 + f.w as f32, f.y0 + f.h as f32]);
		self.surfs.push(Surf {
			pool: Some(pool),
			area,
			bounds: None,
			whole: false,
			kept: false,
		});
		self.ops.push(Op::Clear { target: pool, rgba });
		self.run = None;
		self.surfs.len() - 1
	}

	fn release(&mut self, s: usize) {
		let surf = &mut self.surfs[s];
		if surf.kept {
			return;
		}
		if let Some(pool) = surf.pool.take() {
			self.free.push(pool);
		}
	}

	fn step_index(&mut self, step: Option<[f32; 20]>) -> u32 {
		let Some(step) = step else {
			return 0;
		};
		let key = step.map(f32::to_bits);
		if let Some(&index) = self.steps_seen.get(&key) {
			return index;
		}
		self.steps.push(step);
		let index = (self.steps.len() - 1) as u32;
		self.steps_seen.insert(key, index);
		index
	}

	fn emit(&mut self, s: usize, source: Source, blend: Blend, q: Quad) -> Box4 {
		let Some(target) = self.surfs[s].pool else {
			return [0.0; 4];
		};
		let n = self.sprites.len() as u32;
		let same = self.run.is_some_and(|index| {
			matches!(self.ops[index], Op::Run { target: t, blend: b, source: src, .. }
				if t == target && b == blend && src == source)
		});
		if !same {
			self.ops.push(Op::Run {
				target,
				blend,
				source,
				from: n,
				n: 0,
			});
			self.run = Some(self.ops.len() - 1);
		}
		if let Some(Op::Run { n, .. }) = self.run.map(|index| &mut self.ops[index]) {
			*n += 1;
		}
		let (origin, a, b) = match q.tf {
			Some([ta, tb, tc, td, te, tf]) => {
				let [cx, cy] = q.centre.unwrap_or([q.x + q.w / 2.0, q.y + q.h / 2.0]);
				let (rx, ry) = (q.x - cx, q.y - cy);
				(
					[cx + ta * rx + tb * ry + tc, cy + td * rx + te * ry + tf],
					[ta * q.w, td * q.w],
					[tb * q.h, te * q.h],
				)
			}
			None => ([q.x, q.y], [q.w, 0.0], [0.0, q.h]),
		};
		let step = self.step_index(q.step);
		self.sprites.push(Sprite {
			origin,
			axis_a: a,
			axis_b: b,
			layer: q.layer,
			flags: q.flags,
			rect: q.rect,
			step,
			pad: [0; 3],
			warp: [0.0; 2],
			warp_pad: [0.0; 2],
		});
		let xs = [
			origin[0],
			origin[0] + a[0],
			origin[0] + b[0],
			origin[0] + a[0] + b[0],
		];
		let ys = [
			origin[1],
			origin[1] + a[1],
			origin[1] + b[1],
			origin[1] + a[1] + b[1],
		];
		let bounds = [
			xs.iter().copied().fold(f32::INFINITY, f32::min),
			ys.iter().copied().fold(f32::INFINITY, f32::min),
			xs.iter().copied().fold(f32::NEG_INFINITY, f32::max),
			ys.iter().copied().fold(f32::NEG_INFINITY, f32::max),
		];
		self.surfs[s].area = union(self.surfs[s].area, Some(bounds));
		bounds
	}

	fn pos(&self, e: &Entry) -> [f32; 2] {
		let [dx, dy] = (self.env.offset)(e).map_or([0.0, 0.0], |[x, y]| [x.round(), y.round()]);
		[e.x + dx + self.moved[0], e.y + dy + self.moved[1]]
	}

	fn resolve_cell(&mut self, e: &Entry, entry: Option<usize>) -> Option<ResolvedCell<'a>> {
		if let Some(cell) = entry.and_then(|i| self.cells[i]) { return Some(cell); }
		let icons = self.env.icons;
		let IconSlot::Ready(sheet) = icons.get(&e.icon?)? else { return None };
		let state = sheet.state_of(&e.state)?;
		let st = &sheet.states[state];
		let moving = !e.src.screen && (self.env.offset)(e).is_some();
		let index = cell_of(st, if e.dir == 0 { 2 } else { e.dir }, e.prev_dir, entry_frame(st, e.timing, self.env.now, moving));
		sheet.cells(state).get(index)?;
		let cell = ResolvedCell { sheet, state, index };
		if let Some(i) = entry { self.cells[i] = Some(cell); }
		Some(cell)
	}

	fn cell(&mut self, e: &Entry, entry: Option<usize>) -> CellResult {
		let Some(icon) = e.icon else {
			return CellResult::Failed;
		};
		let Some(ResolvedCell { sheet, state, index }) = self.resolve_cell(e, entry) else {
			let error = match self.env.icons.get(&icon) {
				None => { self.waiting += 1; return CellResult::Waiting; }
				Some(IconSlot::Failed(error)) => error.clone(),
				Some(IconSlot::Ready(sheet)) if sheet.state_of(&e.state).is_none() => "no state".to_owned(),
				_ => "no such cell".to_owned(),
			};
			*self.failures.entry((icon, error)).or_default() += 1;
			return CellResult::Failed;
		};
		match self.env.atlas.cell(icon, sheet, state, index) {
			Ok((layer, rect)) => CellResult::Ready(Cell {
				layer,
				rect,
				w: sheet.width as f32,
				h: sheet.height as f32,
				sheet: sheet.clone(),
				state,
				index,
			}),
			Err(err) => {
				*self.failures.entry((icon, err)).or_default() += 1;
				CellResult::Failed
			}
		}
	}

	fn size_of(&self, e: &Entry) -> (f32, f32) {
		match e.icon.and_then(|icon| self.env.icons.get(&icon)) {
			Some(IconSlot::Ready(sheet)) => (sheet.width as f32, sheet.height as f32),
			_ => self.env.tile,
		}
	}

	fn source_shift(&self, e: &Entry, at: [f32; 2]) -> [f32; 2] {
		let f = self.env.frame;
		let (w, h) = self.size_of(e);
		[(f.x0 + (f.w as f32 - w) / 2.0 - at[0]).round(),
		 (f.y0 + (f.h as f32 - h) / 2.0 - at[1]).round()]
	}

	fn sprite(&mut self, dst: usize, at: [f32; 2], c: &Cell, o: &Props) -> Box4 {
		let tf = if is_identity(&o.transform) {
			None
		} else {
			o.transform
		};
		let mut flags = 0;
		if tf.is_some() && o.aflags & AF_PIXEL_SCALE == 0 {
			flags |= LINEAR;
		}
		if o.blend == 4 {
			flags |= STRAIGHT;
		}
		self.emit(dst, Source::Atlas, Blend::of(o.blend), Quad {
			x: at[0],
			y: at[1],
			w: c.w,
			h: c.h,
			tf,
			centre: None,
			rect: c.rect,
			layer: c.layer,
			step: step_straight(o.color, o.matrix, o.blend),
			flags,
		})
	}

	fn fill(&mut self, dst: usize, at: [f32; 2], size: (f32, f32), rgba: [f32; 4]) -> Box4 {
		self.emit(dst, Source::Atlas, Blend::Default, Quad {
			x: at[0],
			y: at[1],
			w: size.0,
			h: size.1,
			tf: None,
			centre: None,
			rect: [0.0, 0.0, 1.0, 1.0],
			layer: 0,
			step: Some(const_through(rgba, &IDENTITY_STEP)),
			flags: FILL,
		})
	}

	fn put(&mut self, dst: usize, s: usize, o: &Props, d: [f32; 2]) -> Option<Box4> {
		let f = self.env.frame;
		let whole_frame = [f.x0, f.y0, f.x0 + f.w as f32, f.y0 + f.h as f32];
		let surf = &self.surfs[s];
		let lift = o.matrix.is_some_and(|m| m[19] > 0.0);
		let b = if lift || (surf.whole && o.transform.is_some() && surf.area.is_some()) {
			Some(surf.bounds.unwrap_or(whole_frame))
		} else {
			surf.area
		}?;
		let source = surf.pool?;
		let tf = if is_identity(&o.transform) {
			None
		} else {
			o.transform
		};
		let centre = match o.centre {
			Some([cx, cy]) => [cx + d[0], cy + d[1]],
			None => [
				f.x0 + f.w as f32 / 2.0 + d[0],
				f.y0 + f.h as f32 / 2.0 + d[1],
			],
		};
		let mut flags = PM | SURFACE;
		if tf.is_some() && o.aflags & AF_PIXEL_SCALE == 0 {
			flags |= LINEAR;
		}
		if o.matrix.is_some() {
			flags |= UNPM;
		}
		let tx = (b[0] - f.x0 + 1e-6).floor();
		let ty = (b[1] - f.y0 + 1e-6).floor();
		let tw = (b[2] - f.x0 - 1e-6).ceil() - tx;
		let th = (b[3] - f.y0 - 1e-6).ceil() - ty;
		if tw <= 0.0 || th <= 0.0 {
			return None;
		}
		let rect = [tx, f.h as f32 - ty - th, tw, th];
		Some(
			self.emit(dst, Source::Surface(source), Blend::of(o.blend), Quad {
				x: f.x0 + tx + d[0].round(),
				y: f.y0 + ty + d[1].round(),
				w: tw,
				h: th,
				tf,
				centre: Some(centre),
				rect,
				layer: 0,
				step: step_premultiplied(o.color, o.matrix),
				flags,
			}),
		)
	}

	fn keep(&mut self, s: usize, area: Box4) {
		let f = self.env.frame;
		let (fx1, fy1) = (f.x0 + f.w as f32, f.y0 + f.h as f32);
		let strips = [
			[f.x0, f.y0, fx1, area[1]],
			[f.x0, area[3], fx1, fy1],
			[f.x0, area[1], area[0], area[3]],
			[area[2], area[1], fx1, area[3]],
		];
		let saved = self.surfs[s].area;
		for [x0, y0, x1, y1] in strips {
			if x1 <= x0 || y1 <= y0 {
				continue;
			}
			self.emit(s, Source::Atlas, Blend::Replace, Quad {
				x: x0,
				y: y0,
				w: x1 - x0,
				h: y1 - y0,
				tf: None,
				centre: None,
				rect: [0.0, 0.0, 1.0, 1.0],
				layer: 0,
				step: None,
				flags: CLEAR,
			});
		}
		self.surfs[s].area = saved;
		self.run = None;
	}

	fn draw_list(&mut self, dst: usize, list: &[usize]) {
		for &index in list {
			let e = &self.list.arena[index];
			if e.pm {
				self.draw_plane(dst, index);
			} else {
				self.draw_entry(dst, index, Mode::default());
			}
		}
	}

	fn plane_surface(&mut self, pm: usize) -> usize {
		self.made[MADE_PLANE] += 1;
		let s = self.surface([0.0; 4]);
		let list = self.list;
		self.draw_list(s, &list.arena[pm].kids);
		let (mx, my) = if self.list.arena[pm].transform.is_some() {
			self.env.tile
		} else {
			(0.0, 0.0)
		};
		let v = self.env.view;
		let vb = [v[0] - mx, v[1] - my, v[2] + mx, v[3] + my];
		if let Some(area) = self.surfs[s].area
			&& (area[0] < vb[0] || area[1] < vb[1] || area[2] > vb[2] || area[3] > vb[3])
		{
			self.keep(s, vb);
			let clipped = [
				area[0].max(vb[0]),
				area[1].max(vb[1]),
				area[2].min(vb[2]),
				area[3].min(vb[3]),
			];
			self.surfs[s].area =
				(clipped[0] < clipped[2] && clipped[1] < clipped[3]).then_some(clipped);
		}
		self.surfs[s].whole = true;
		self.surfs[s].bounds = Some(vb);
		let filters = self.list.arena[pm].filters.clone();
		if filters.is_empty() {
			return s;
		}
		self.run_filters(s, &filters, Some(self.env.view), true, None)
	}

	fn draw_plane(&mut self, dst: usize, pm: usize) {
		let e = &self.list.arena[pm];
		if let Some(rt) = e.rt.clone() {
			if rt.starts_with('*') {
				return;
			}
			if let Some(sl) = self.slate(&rt) {
				let o = Props {
					blend: e.blend,
					aflags: e.aflags,
					..Props::plain()
				};
				self.put(dst, sl, &o, [0.0, 0.0]);
				self.done(&rt);
			}
			return;
		}
		if e.kids.is_empty() || (e.color.map_or(1.0, |c| c[3]) == 0.0 && e.matrix.is_none()) {
			return;
		}
		let o = Props::of(e);
		let s = self.plane_surface(pm);
		self.put(dst, s, &o, [0.0, 0.0]);
		self.release(s);
	}

	fn inlinable(&self, t: &Entry, o: &Props, filtered: bool) -> bool {
		!filtered
			&& t.filters.is_empty()
			&& t.group.is_empty()
			&& t.rs.is_none()
			&& t.icon.is_some()
			&& t.text.is_none()
			&& t.particles.is_none()
			&& !t.cover
			&& o.matrix.is_none()
			&& is_identity(&o.transform)
			&& !(t.matrix.is_some() && o.color.is_some())
	}

	fn normal(&self, i: usize) -> bool {
		let e = &self.list.arena[i];
		e.blend <= 1 && e.group.iter().all(|&m| m == i || self.normal(m)) && e.kids.iter().all(|&k| self.normal(k))
	}

	// over is associative, so a plain plane under a plain relay can draw straight into the parent
	fn flattens(&self, rs: &Arc<str>, e: &Entry, o: &Props, dst: usize) -> Option<usize> {
		let t = *self.list.targets.get(rs)?;
		let pm = &self.list.arena[t];
		let white = |c: Option<[f32; 4]>| c.is_none_or(|c| c == [1.0; 4]);
		(dst != self.root
			&& pm.pm
			&& self.uses.get(rs) == Some(&1)
			&& !self.slates.contains_key(rs)
			&& pm.filters.is_empty()
			&& pm.matrix.is_none()
			&& is_identity(&pm.transform)
			&& white(pm.color)
			&& o.matrix.is_none()
			&& is_identity(&o.transform)
			&& o.blend <= 1
			&& white(o.color)
			&& [e.x + self.moved[0], e.y + self.moved[1]] == [pm.x, pm.y]
			&& pm.kids.iter().all(|&k| self.normal(k)))
		.then_some(t)
	}

	fn flat_group(&self, e: &Entry, index: usize, o: &Props, filtered: bool) -> bool {
		!filtered
			&& o.matrix.is_none()
			&& is_identity(&o.transform)
			&& o.blend <= 1
			&& o.color.is_none_or(|c| c[3] >= 1.0)
			&& e.group.iter().all(|&m| {
				let member = &self.list.arena[m];
				m == index
					|| (!member.pm
						&& member.blend <= 1
						&& !(member.matrix.is_some() && o.color.is_some())
						&& member.rs.is_none()
						&& member.group.is_empty())
			})
	}

	fn draw_entry(&mut self, dst: usize, index: usize, mode: Mode) -> Option<Box4> {
		let list = self.list;
		let e = &list.arena[index];
		if e.rt.as_deref().is_some_and(|rt| rt.starts_with('*')) && !mode.slating {
			return None;
		}
		let filters = (!mode.plain && !e.filters.is_empty()).then(|| e.filters.clone());
		let mut o = if mode.plain {
			Props::plain()
		} else {
			let mut o = Props::of(e);
			if mode.blend0 {
				o.blend = 0;
			}
			o
		};
		if let Some(tint) = mode.tint {
			o.color = Some(match o.color {
				Some(c) => [
					c[0] * tint[0],
					c[1] * tint[1],
					c[2] * tint[2],
					c[3] * tint[3],
				],
				None => tint,
			});
		}
		if !e.group.is_empty() && !mode.plain && self.flat_group(e, index, &o, filters.is_some()) {
			let mut b = None;
			for &m in &e.group {
				let r = if m == index {
					self.draw_entry(dst, m, Mode {
						plain: true,
						slating: true,
						tint: o.color,
						..Mode::default()
					})
				} else if list.arena[m].pm {
					self.draw_plane(dst, m);
					None
				} else {
					self.draw_entry(dst, m, Mode {
						tint: o.color,
						..Mode::default()
					})
				};
				b = union(b, r);
			}
			return b;
		}
		if !e.group.is_empty() && !mode.plain {
			self.made[MADE_GROUP] += 1;
			let s = self.surface([0.0; 4]);
			let tf = if is_identity(&o.transform) {
				None
			} else {
				o.transform
			};
			let (sx, sy) = tf.map_or((0.0, 0.0), |tf| (tf[2].round(), tf[5].round()));
			let was = self.moved;
			self.moved = [was[0] + sx, was[1] + sy];
			for &m in &e.group {
				if m == index {
					self.draw_entry(s, m, Mode {
						plain: true,
						slating: true,
						..Mode::default()
					});
				} else if list.arena[m].pm {
					self.draw_plane(s, m);
				} else {
					self.draw_entry(s, m, Mode::default());
				}
			}
			self.surfs[s].bounds = self.surfs[s].area;
			let c = if e.icon.is_some() {
				Some(self.cell(e, Some(index)))
			} else {
				None
			};
			let [x, y] = self.pos(e);
			self.moved = was;
			let ready = match &c {
				Some(CellResult::Ready(c)) => Some((c.w, c.h)),
				_ => None,
			};
			let (cw, ch) = ready.unwrap_or_else(|| self.size_of(e));
			let centre = if ready.is_some() || e.icon.is_some() {
				Some([x + cw / 2.0, y + ch / 2.0])
			} else {
				self.surfs[s]
					.area
					.map(|a| [(a[0] + a[2]) / 2.0, (a[1] + a[3]) / 2.0])
			};
			let rest = match tf {
				Some(tf) if sx != 0.0 || sy != 0.0 => {
					Some([tf[0], tf[1], tf[2] - sx, tf[3], tf[4], tf[5] - sy])
				}
				_ => o.transform,
			};
			let r = match &filters {
				Some(filters) => {
					let bx = self.surfs[s].area;
					self.run_filters(s, filters, bx, false, Some([x, y, x + cw, y + ch]))
				}
				None => s,
			};
			let b = self.put(
				dst,
				r,
				&Props {
					transform: rest,
					centre,
					..o
				},
				[0.0, 0.0],
			);
			self.release(r);
			return b;
		}
		if let Some((owner, set)) = &e.particles
			&& !mode.no_particles
		{
			self.made[MADE_PARTICLES] += 1;
			let s = self.surface([0.0; 4]);
			let mut bounds = self.draw_entry(s, index, Mode { plain: true, slating: true, no_particles: true, no_text: true, ..Mode::default() });
			let at = self.pos(e);
			bounds = union(bounds, self.particles(s, e, *owner, set, at));
			if let Some(text) = e.text.as_ref().and_then(|(t, boxed, _)| self.env.maptext.get(maptext::key(t, maptext::size(*boxed))).cloned()) {
				bounds = union(bounds, self.text(s, e, at, &text, &Props::plain()));
			}
			self.surfs[s].bounds = bounds;
			let r = match &filters {
				Some(filters) => {
					let (w, h) = self.size_of(e);
					self.run_filters(s, filters, bounds, false, Some([at[0], at[1], at[0] + w, at[1] + h]))
				}
				None => s,
			};
			let (w, h) = self.size_of(e);
			let b = self.put(dst, r, &Props { centre: Some([at[0] + w / 2.0, at[1] + h / 2.0]), ..o }, [0.0; 2]);
			self.release(r);
			return b;
		}
		if let Some(rs) = e.rs.clone() {
			let target = list.targets.get(&rs).copied();
			if let Some(t) = target
				&& !list.arena[t].pm
				&& !self.slates.contains_key(&rs)
				&& self.inlinable(&list.arena[t], &o, filters.is_some())
			{
				let at = self.pos(e);
				let te = &list.arena[t];
				let CellResult::Ready(c) = self.cell(te, Some(t)) else {
					return None;
				};
				let color = match (te.color, o.color) {
					(Some(a), Some(b)) => {
						Some([a[0] * b[0], a[1] * b[1], a[2] * b[2], a[3] * b[3]])
					}
					(a, b) => a.or(b),
				};
				let props = Props {
					color,
					matrix: te.matrix,
					transform: te.transform,
					blend: o.blend,
					aflags: te.aflags,
					centre: None,
				};
				return Some(self.sprite(dst, at, &c, &props));
			}
			if let Some(t) = target.filter(|&t| !list.arena[t].pm) {
				let [x, y] = self.pos(e);
				let [tx, ty] = self.pos(&list.arena[t]);
				let local = self.source_shift(&list.arena[t], [x, y]);
				let was = self.moved;
				self.moved = [was[0] + x - tx + local[0], was[1] + y - ty + local[1]];
				self.made[MADE_SOURCE] += 1;
				let s = self.surface([0.0; 4]);
				self.draw_entry(s, t, Mode {
					slating: true,
					blend0: true,
					..Mode::default()
				});
				self.moved = was;
				let area = self.surfs[s].area;
				self.required = union(self.required, area);
				if area.is_some() {
					self.surfs[s].bounds = area;
				}
				let centre = area.map(|a| [(a[0] + a[2]) / 2.0, (a[1] + a[3]) / 2.0]);
				let r = match &filters {
					Some(filters) => self.run_filters(s, filters, area, false, None),
					None => s,
				};
				let b = self.put(dst, r, &Props { centre, ..o }, [-local[0], -local[1]]);
				self.release(r);
				return b;
			}
			if filters.is_none()
				&& let Some(t) = self.flattens(&rs, e, &o, dst)
			{
				self.flat += 1;
				self.slates.insert(rs, None);
				self.draw_list(dst, &list.arena[t].kids);
				return self.surfs[dst].area;
			}
			// a matrix that lifts alpha paints even an empty source, so that needs the real one
			if o.matrix.is_some_and(|m| m[19] > 0.0) && self.hollow.remove(&rs) {
				self.slates.remove(&rs);
				self.materialize = true;
			}
			let sl = self.slate(&rs);
			self.materialize = false;
			let Some(sl) = sl else {
				self.note(format!(
					"render_source \"{rs}\": no such render target in view"
				));
				return None;
			};
			let (s, at, area, pm) = {
				let slate = self.slates[&rs].as_ref().expect("slate made it");
				(sl, slate.at, slate.area, slate.pm)
			};
			let [x, y] = if pm {
				[e.x + self.moved[0], e.y + self.moved[1]]
			} else {
				self.pos(e)
			};
			let shift = [x - at[0], y - at[1]];
			let centre = area.map(|a| [(a[0] + a[2]) / 2.0, (a[1] + a[3]) / 2.0]);
			if let Some(filters) = &filters {
				let copy = self.copy_of(s);
				self.done(&rs);
				let bx = area.or(self.surfs[copy].area);
				let r = self.run_filters(copy, filters, bx, false, None);
				let b = self.put(dst, r, &Props { centre, ..o }, shift);
				self.release(r);
				return b;
			}
			let b = self.put(dst, s, &Props { centre, ..o }, shift);
			self.done(&rs);
			return b;
		}
		let at = self.pos(e);
		if e.cover {
			let bg = self.env.background;
			return Some(self.fill(dst, at, self.env.tile, [bg[0], bg[1], bg[2], 1.0]));
		}
		let cell = match e.icon {
			Some(_) => match self.cell(e, Some(index)) {
				CellResult::Ready(c) => Some(c),
				CellResult::Waiting | CellResult::Failed => None,
			},
			None => None,
		};
		let text = if mode.no_text { None } else {
			e.text.as_ref().and_then(|(t, boxed, _)| self.env.maptext.get(maptext::key(t, maptext::size(*boxed))).cloned())
		};
		if cell.is_none() && text.is_none() {
			return None;
		}
		let together = text.is_some() && (!is_identity(&o.transform) || o.matrix.is_some() || o.color.is_some_and(|c| c[3] < 1.0) || o.blend >= 2);
		if filters.is_none() && !together {
			let mut b = None;
			if let Some(c) = &cell {
				b = Some(self.sprite(dst, at, c, &Props {
					aflags: e.aflags,
					..o
				}));

			}
			if let Some(t) = &text {
				b = union(b, self.text(dst, e, at, t, &o));
			}
			return b;
		}
		if text.is_none()
			&& let (Some(c), Some(list)) = (&cell, &filters)
			&& filters::hoistable(list)
			&& let Some(room) = self.lane_place(c.w, c.h)
		{
			return self.hoisted(dst, room, at, c, list, o);
		}
		self.made[MADE_FILTERED] += 1;
		let s = self.surface([0.0; 4]);
		// the scratch surface is only frame sized, and a transform can pull in stuff that starts
		// off screen (tg's poll alert labels sit 128px right of the screen edge, then Translate back).
		// so slide it onto the frame here and put() slides it back
		let d = self.onto_frame(union(
			cell.as_ref().map(|c| [at[0], at[1], at[0] + c.w, at[1] + c.h]),
			text.as_ref().and_then(|t| text_box(e, at, t)),
		));
		let at = [at[0] + d[0], at[1] + d[1]];
		let mut bx = None;
		if let Some(c) = &cell {

			bx = Some(self.sprite(s, at, c, &Props::plain()));
		}
		if let Some(t) = &text {
			bx = union(bx, self.text(s, e, at, t, &Props::plain()));
		}
		self.surfs[s].bounds = bx;
		let (w, h) = cell.as_ref().map_or_else(|| self.size_of(e), |c| (c.w, c.h));
		let r = match &filters {
			Some(filters) => self.run_filters(s, filters, bx, false, Some([at[0], at[1], at[0] + w, at[1] + h])),
			None => s,
		};
		let centre = Some([at[0] + w / 2.0, at[1] + h / 2.0]);
		let b = self.put(dst, r, &Props { centre, ..o }, [-d[0], -d[1]]);
		self.release(r);
		b
	}

	fn onto_frame(&self, b: Option<Box4>) -> [f32; 2] {
		let Some(b) = b else { return [0.0; 2] };
		let f = self.env.frame;
		let axis = |lo: f32, hi: f32, start: f32, len: f32| {
			if lo < start {
				(start - lo).ceil()
			} else if hi > start + len {
				(start + len - hi).floor()
			} else {
				0.0
			}
		};
		[axis(b[0], b[2], f.x0, f.w as f32), axis(b[1], b[3], f.y0, f.h as f32)]
	}

	fn hoisted(&mut self, dst: usize, (lane, [lx, ly]): (usize, [u32; 2]), at: [f32; 2], c: &Cell, list: &[crate::types::Filter], o: Props) -> Option<Box4> {
		let f = self.env.frame;
		let d = [(f.x0 + lx as f32 - at[0]).ceil() + 1.0, (f.y0 + ly as f32 - at[1]).ceil() + 1.0];
		let at = [at[0] + d[0], at[1] + d[1]];
		self.lane = Some((lane, 0));
		self.swap_stage(0);
		let s = self.lane_surf(self.lanes[lane].pools[0]);
		let bx = self.sprite(s, at, c, &Props::plain());
		self.surfs[s].bounds = Some(bx);
		let r = self.run_filters(s, list, Some(bx), false, Some([at[0], at[1], at[0] + c.w, at[1] + c.h]));
		let (_, stage) = self.lane.take().expect("drawing in a lane");
		self.swap_stage(stage);
		let centre = Some([at[0] + c.w / 2.0, at[1] + c.h / 2.0]);
		self.put(dst, r, &Props { centre, ..o }, [-d[0], -d[1]])
	}

	fn particles(&mut self, dst: usize, e: &Entry, owner: crate::types::Ref, set: &crate::particles::Set, at: [f32; 2]) -> Option<Box4> {
		nc_tracy::zone!("compose::particles");
		let live = self.env.particles.advance(owner, set, self.env.now).to_vec();
		let (w, h) = (f32::from(set.width), f32::from(set.height));
		if live.is_empty() || w == 0.0 || h == 0.0 { return None; }
		let (iw, ih) = self.size_of(e);
		let left = at[0] + iw / 2.0 - w.max(iw) / 2.0;
		let top = at[1] + ih / 2.0 + h.max(ih) / 2.0;
		let clip = [left, top - h, left + w, top];
		let s = self.surface([0.0; 4]);
		let mut entry = e.clone();
		entry.particles = None;
		for p in live {
			if p.alpha <= 0.0 { continue; }
			let mut color = p.color.map(|v| f32::from(v) / 255.0);
			color[3] *= p.alpha;
			let Some(icon) = p.icon else {
				let [x, y, _] = crate::particles::project(&set.transform, p.position);
				let col = (w / 2.0 + x + 0.5).floor();
				let row = (h / 2.0 - y + 0.5).floor();
				if col >= 0.0 && row >= 0.0 && col < w && row < h {
					self.fill(s, [left + col, top - row - 1.0], (1.0, 1.0), color);
				}
				continue;
			};
			entry.icon = Some(icon);
			entry.state = p.state.clone();
			entry.dir = 2;
			entry.prev_dir = None;
			let CellResult::Ready(c) = self.cell(&entry, None) else { continue };
			let (sn, cs) = p.rotation.to_radians().sin_cos();
			let (px, py) = (p.position[0].round_ties_even(), p.position[1].round_ties_even());
			let mut corners = [[0.0; 3]; 4];
			for (i, corner) in corners.iter_mut().enumerate() {
				let dx = ((i & 1) as f32 - 0.5) * c.w;
				let dy = ((i >> 1) as f32 - 0.5) * c.h;
				let [x, y, weight] = crate::particles::project(&set.transform, [px + p.scale[0] * (cs * dx + sn * dy) - 0.5, py + p.scale[1] * (-sn * dx + cs * dy) + 0.5, p.position[2]]);
				let reciprocal = (1.0 - f32::EPSILON / 2.0) / weight;
				*corner = [
					left + (x * weight + ((w / 2.0).trunc() + 0.5) * weight) * reciprocal,
					top - (-y * weight + ((h / 2.0).trunc() + 0.5) * weight) * reciprocal,
					weight,
				];
			}
			if corners.iter().flatten().any(|v| !v.is_finite()) || corners.iter().any(|p| p[2].abs() < 1e-6) { continue; }
			let bounds = [
				corners.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min),
				corners.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min),
				corners.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max),
				corners.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max),
			];
			let source = *self.particle_sources.entry((icon, c.state, c.index)).or_insert_with(|| {
				let index = self.particle_textures.len();
				self.particle_textures.push(ParticleTexture { sheet: c.sheet.clone(), state: c.state, cell: c.index });
				index
			});
			self.emit(s, Source::Particle(source), Blend::Default, Quad {
				x: bounds[0], y: bounds[1], w: bounds[2] - bounds[0], h: bounds[3] - bounds[1],
				tf: None, centre: None, rect: [0.0, 0.0, c.w, c.h], layer: 0,
				step: step_straight(Some(color), None, 0), flags: crate::gpu::flags::ANISOTROPIC,
			});
			let sprite = self.sprites.last_mut().expect("just emitted");
			sprite.origin = [corners[0][0], corners[0][1]];
			sprite.axis_a = std::array::from_fn(|i| corners[1][i] - corners[0][i]);
			sprite.axis_b = std::array::from_fn(|i| corners[2][i] - corners[0][i]);
			sprite.warp = std::array::from_fn(|i| corners[3][i] - corners[2][i] - corners[1][i] + corners[0][i]);
		}
		self.keep(s, clip);
		self.surfs[s].area = self.surfs[s].area.and_then(|b| {
			let b = [b[0].max(clip[0]), b[1].max(clip[1]), b[2].min(clip[2]), b[3].min(clip[3])];
			(b[0] < b[2] && b[1] < b[3]).then_some(b)
		});
		let b = self.put(dst, s, &Props::plain(), [0.0; 2]);
		self.release(s);
		b
	}

	fn text(&mut self, dst: usize, e: &Entry, at: [f32; 2], t: &maptext::Text, o: &Props) -> Option<Box4> {
		let [x, y, ..] = text_box(e, at, t)?;
		let (layer, rect) = self.env.atlas.cell(t.id, &t.sheet, 0, 0).ok()?;
		let mut flags = 0;
		if o.blend == 4 {
			flags |= STRAIGHT;
		}
		Some(self.emit(dst, Source::Atlas, Blend::of(o.blend), Quad {
			x,
			y,
			w: t.sheet.width as f32,
			h: t.sheet.height as f32,
			tf: None,
			centre: None,
			rect,
			layer,
			step: step_straight(o.color, o.matrix, o.blend),
			flags,
		}))
	}

	fn slate(&mut self, name: &Arc<str>) -> Option<usize> {
		if let Some(was) = self.slates.get(name) {
			match was {
				Some(slate) if !slate.dead => return Some(slate.surf),
				None => return None,
				Some(_) => {
					self.slates.remove(name);
					self.left.insert(name.clone(), 1);
				}
			}
		}
		let list = self.list;
		let target = list.targets.get(name).copied();
		self.slates.insert(name.clone(), None);
		let index = target?;
		let e = &list.arena[index];
		// a plane master with nothing on it and nothing to add can't put a pixel down, so it
		// gets a slate without a texture: no clear, no render pass, read as empty by filters
		if e.pm && !self.materialize && e.kids.is_empty() && e.filters.is_empty() && e.matrix.is_none() {
			self.surfs.push(Surf { pool: None, area: None, bounds: None, whole: true, kept: true });
			let surf = self.surfs.len() - 1;
			self.slates.insert(name.clone(), Some(Slate { surf, at: [e.x, e.y], area: None, pm: true, dead: false }));
			self.hollow.insert(name.clone());
			return Some(surf);
		}
		let moved = self.moved;
		self.moved = [0.0; 2];
		let (s, area) = if e.pm {
			let p = self.plane_surface(index);
			let plain = e.matrix.is_none()
				&& is_identity(&e.transform)
				&& e.color.is_none_or(|c| c.iter().all(|&v| v == 1.0));
			let s = if plain {
				p
			} else {
				self.made[MADE_SLATE] += 1;
				let s = self.surface([0.0; 4]);
				self.put(
					s,
					p,
					&Props {
						blend: 0,
						..Props::of(e)
					},
					[0.0, 0.0],
				);
				let bounds = self.surfs[p].bounds;
				self.release(p);
				self.surfs[s].whole = true;
				self.surfs[s].bounds = bounds;
				s
			};
			let f = self.env.frame;
			self.surfs[s].bounds = Some([f.x0, f.y0, f.x0 + f.w as f32, f.y0 + f.h as f32]);
			(s, Some(self.env.view))
		} else {
			self.made[MADE_SLATE] += 1;
			self.moved = self.source_shift(e, self.pos(e));
			let s = self.surface([0.0; 4]);
			self.draw_entry(s, index, Mode {
				slating: true,
				blend0: true,
				..Mode::default()
			});
			let area = self.surfs[s].area;
			self.required = union(self.required, area);
			if area.is_some() {
				self.surfs[s].bounds = area;
			}
			(s, area)
		};
		self.surfs[s].kept = true;
		self.moved = [0.0; 2];
		let at = if e.pm { [e.x, e.y] } else { self.pos(e) };
		self.moved = moved;
		self.slates.insert(
			name.clone(),
			Some(Slate {
				surf: s,
				at,
				area,
				pm: e.pm,
				dead: false,
			}),
		);
		Some(s)
	}

	fn done(&mut self, name: &Arc<str>) {
		let Some(Some(slate)) = self.slates.get(name) else {
			return;
		};
		if slate.dead {
			return;
		}
		let left = self
			.left
			.get(name)
			.copied()
			.unwrap_or_else(|| self.uses.get(name).copied().unwrap_or(0));
		let left = left.saturating_sub(1);
		self.left.insert(name.clone(), left);
		if left == 0 {
			let s = slate.surf;
			if let Some(Some(slate)) = self.slates.get_mut(name) {
				slate.dead = true;
			}
			self.surfs[s].kept = false;
			self.release(s);
		}
	}
}

#[derive(Clone, Copy, Default)]
struct Mode {
	plain: bool,
	slating: bool,
	blend0: bool,
	no_particles: bool,
	no_text: bool,
	tint: Option<[f32; 4]>,
}

fn count_uses(list: &DrawList) -> FastMap<Arc<str>, usize> {
	let mut uses: FastMap<Arc<str>, usize> = FastMap::default();
	let mut seen = vec![false; list.arena.len()];
	let mut pending: Vec<usize> = list
		.top
		.iter()
		.chain(list.targets.values())
		.copied()
		.collect();
	while let Some(index) = pending.pop() {
		if std::mem::replace(&mut seen[index], true) {
			continue;
		}
		let e = &list.arena[index];
		if let Some(rs) = &e.rs {
			*uses.entry(rs.clone()).or_default() += 1;
		}
		if e.pm
			&& let Some(rt) = &e.rt
			&& !rt.starts_with('*')
		{
			*uses.entry(rt.clone()).or_default() += 1;
		}
		for filter in e.filters.iter().filter(|f| !f.render_source.is_empty()) {
			let name: Arc<str> = String::from_utf8_lossy(&filter.render_source).into();
			*uses.entry(name).or_default() += 1;
		}
		pending.extend(&e.kids);
		pending.extend(&e.group);
	}
	uses
}

pub fn frame_of(view: &ViewBox, tile: f32) -> (Frame, [f32; 4]) {
	let (x, y) = (view.x.round(), view.y.round());
	let frame = Frame {
		x0: x - tile,
		y0: y - tile,
		w: ((x + view.w).ceil() - x + 2.0 * tile) as u32,
		h: ((y + view.h).ceil() - y + 2.0 * tile) as u32,
	};
	(frame, [x, y, x + view.w, y + view.h])
}

static LAST_SPRITES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn walk(list: &DrawList, env: Env) -> Composed {
	nc_tracy::zone!("compose::walk");
	let uses = {
		nc_tracy::zone!("compose::target uses");
		count_uses(list)
	};
	let background = env.background;
	let mut w = Walk {
		list,
		env,
		ops: Vec::new(),
		sprites: Vec::with_capacity(LAST_SPRITES.load(std::sync::atomic::Ordering::Relaxed)),
		particle_textures: Vec::new(),
		particle_sources: FastMap::default(),
		cells: vec![None; list.arena.len()],
		steps: vec![IDENTITY_STEP],
		steps_seen: FastMap::default(),
		passes: Vec::new(),
		taps: Vec::new(),
		surfs: Vec::new(),
		free: Vec::new(),
		pool_size: 0,
		run: None,
		waiting: 0,
		failures: BTreeMap::new(),
		notes: BTreeMap::new(),
		moved: [0.0, 0.0],
		required: None,
		uses,
		left: FastMap::default(),
		slates: FastMap::default(),
		fx_used: Vec::new(),
		picks: Vec::new(),
		lanes: Vec::new(),
		stages: Vec::new(),
		lane: None,
		made: [0; MADE],
		hollow: FastSet::default(),
		materialize: false,
		flat: 0,
		root: 0,
	};
	let root = w.surface(background);
	w.root = root;
	{
		nc_tracy::zone!("compose::draw tree");
		w.draw_list(root, &list.top);
	}
	w.picks = w.pick_list();
	nc_tracy::zone!("compose::pack");
	let main = Staged { ops: std::mem::take(&mut w.ops), sprites: std::mem::take(&mut w.sprites), run: None };
	let (ops, sprites) = if w.stages.is_empty() {
		(main.ops, main.sprites)
	} else {
		let all = || w.stages.iter().chain([&main]);
		let mut ops = Vec::with_capacity(all().map(|st| st.ops.len()).sum());
		let mut sprites = Vec::with_capacity(all().map(|st| st.sprites.len()).sum());
		for st in w.stages.drain(..).chain([main]) {
			let base = sprites.len() as u32;
			ops.extend(st.ops.into_iter().map(|mut op| {
				if let Op::Run { from, .. } = &mut op { *from += base; }
				op
			}));
			sprites.extend(st.sprites);
		}
		(ops, sprites)
	};
	LAST_SPRITES.store(sprites.len(), std::sync::atomic::Ordering::Relaxed);
	let (mut ops, root, surfaces) = schedule::schedule(ops, w.surfs[root].pool.expect("the root is never released"));
	// numbered in op order, so a stage's steps sit next to each other and draw as one instanced call
	let mut renumber = vec![u32::MAX; w.passes.len()];
	let mut passes = Vec::with_capacity(w.passes.len());
	for op in &mut ops {
		if let Op::Pass { index, .. } = op {
			let new = &mut renumber[*index as usize];
			if *new == u32::MAX {
				*new = passes.len() as u32;
				passes.push(w.passes[*index as usize]);
			}
			*index = *new;
		}
	}
	let runs = ops.iter().filter(|op| matches!(op, Op::Run { .. })).count();
	if nc_tracy::ENABLED {
		nc_tracy::plot!("surfaces: groups", w.made[MADE_GROUP]);
		nc_tracy::plot!("surfaces: particles", w.made[MADE_PARTICLES]);
		nc_tracy::plot!("surfaces: render_source", w.made[MADE_SOURCE]);
		nc_tracy::plot!("surfaces: filtered sprites", w.made[MADE_FILTERED]);
		nc_tracy::plot!("surfaces: planes", w.made[MADE_PLANE]);
		nc_tracy::plot!("surfaces: render targets", w.made[MADE_SLATE]);
		nc_tracy::plot!("surfaces: filter steps", w.made[MADE_POOLED].saturating_sub(1 + [MADE_GROUP, MADE_PARTICLES, MADE_SOURCE, MADE_FILTERED, MADE_PLANE, MADE_SLATE].iter().map(|&i| w.made[i]).sum::<u32>()));
		nc_tracy::plot!("surfaces: lane steps", w.made[MADE_LANE]);
		nc_tracy::plot!("planes skipped empty", w.hollow.len() as u32);
		nc_tracy::plot!("planes flattened", w.flat);
	}
	Composed {
		root,
		ops,
		sprites,
		particle_textures: w.particle_textures,
		steps: w.steps,
		passes,
		taps: w.taps,
		surfaces,
		waiting: w.waiting,
		failures: w.failures,
		notes: w.notes,
		runs,
		picks: w.picks,
		required: w.required,
	}
}
