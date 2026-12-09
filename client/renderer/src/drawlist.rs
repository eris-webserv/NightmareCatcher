use std::{cmp::Ordering, sync::Arc};

use crate::{
	anim::Looker,
	sheets::{IconSlot, Timing},
	map_types::{self, MapType, SideKey},
	sight::{Kind, Sight},
	types::{AtomKind, FastMap, FastSet, Filter, Ref},
	world::{ImageInfo, Look, Member, Thing, WHITE, World},
};

pub const AF_LONG_GLIDE: u32 = 1;
pub const AF_RESET_COLOR: u32 = 2;
pub const AF_RESET_ALPHA: u32 = 4;
pub const AF_RESET_TRANSFORM: u32 = 8;
pub const AF_NO_CLIENT_COLOR: u32 = 16;
pub const AF_KEEP_TOGETHER: u32 = 32;
pub const AF_KEEP_APART: u32 = 64;
pub const AF_PLANE_MASTER: u32 = 128;
pub const AF_TILE_BOUND: u32 = 256;
pub const AF_PIXEL_SCALE: u32 = 512;

const STATE_SET: u64 = 0x10000;
const VIS_INHERIT_ICON: u16 = 1;
const VIS_INHERIT_ICON_STATE: u16 = 2;
const VIS_INHERIT_DIR: u16 = 4;
const VIS_INHERIT_LAYER: u16 = 8;
const VIS_INHERIT_PLANE: u16 = 16;
const VIS_INHERIT_ID: u16 = 32;
const VIS_UNDERLAY: u16 = 64;
const VIS_HIDE: u16 = 128;

pub const REC_SCREEN: u32 = 0x1;
pub const REC_NO_POS: u32 = 0x100;

const SIGHT_INVISIBLE_ALL: u16 = 0x2;
const SIGHT_PIXELS: u16 = 0x100;
const SIGHT_BLACKNESS: u16 = 0x400;
const SIGHT_SEE4: u16 = 0x4 | 0x8 | 0x10 | 0x100;

#[derive(Clone, Debug)]
pub struct Entry {
	pub icon: Option<u32>,
	pub state: Arc<str>,
	pub text: Option<(Arc<str>, [i16; 4], [i32; 2])>,
	pub particles: Option<(Ref, Arc<crate::particles::Set>)>,
	pub dir: u8,
	pub prev_dir: Option<u8>,
	pub x: f32,
	pub y: f32,
	pub plane: i32,
	pub layer: f32,
	pub bucket: i32,
	pub sort_layer: f64,
	pub flags: u32,
	pub order: f64,
	pub color: Option<[f32; 4]>,
	pub matrix: Option<[f32; 20]>,
	pub transform: Option<[f32; 6]>,
	pub blend: u8,
	pub aflags: u32,
	pub src: Src,
	pub timing: Timing,
	pub pm: bool,
	pub kids: Vec<usize>,
	pub rs: Option<Arc<str>>,
	pub rt: Option<Arc<str>>,
	pub filters: Arc<[Filter]>,
	pub group: Vec<usize>,
	pub apart: bool,
	pub gone: bool,
	pub cover: bool,
	pub foot: Option<[i32; 4]>,
}

#[derive(Clone, Debug, Default)]
pub struct Src {
	pub tile: Option<(i32, i32)>,
	pub foot: Option<[f32; 4]>,
	pub sort_tile: Option<Option<(i32, i32)>>,
	pub mover: Option<(AtomKind, u32)>,
	pub screen: bool,
	pub on_map: bool,
	pub atom: Option<(Member, u32)>,
	pub anchor: Option<[f32; 2]>,
	pub vis: bool,
}

pub struct DrawList {
	pub arena: Vec<Entry>,
	pub top: Vec<usize>,
	pub targets: FastMap<Arc<str>, usize>,
	pub need: FastSet<u32>,
	pub notes: Vec<String>,
	pub animated: usize,
	ranks: Vec<Rank>,
	sort_base: Vec<SideKey>,
	sort_now: Vec<SideKey>,
	sort_movers: Vec<usize>,
	sort_dirty: Vec<usize>,
	spans: Vec<Span>,
	// animations that didn't come from a tracked call, which a patch can't redo
	loose: usize,
}

#[derive(Clone, Copy)]
enum Call {
	Turf(u32, u32),
	Thing(u32, u32, AtomKind, u32),
	Screen(AtomKind, u32),
}

struct Span {
	call: Call,
	range: std::ops::Range<usize>,
	animated: usize,
}

struct TileAt {
	x: u32,
	y: u32,
	px: f32,
	py: f32,
	unseen: bool,
	cover: bool,
	shown: bool,
	cell: u32,
	src: Src,
}

#[derive(Clone, Debug, Default)]
pub struct Setup {
	pub screen_origin: [f32; 2],
	pub shift: Option<[f32; 2]>,
	pub sight: bool,
	pub map: Option<Arc<str>>,
}

#[derive(Clone)]
struct Inherited {
	icon: Option<u32>,
	state: Arc<str>,
	dir: u8,
	prev_dir: Option<u8>,
	plane: i32,
	layer: f32,
	x: f32,
	y: f32,
	fx: f32,
	fy: f32,
	color: Option<[f32; 4]>,
	matrix: Option<[f32; 20]>,
	alpha: f32,
	transform: Option<[f32; 6]>,
	blend: u8,
	aflags: u32,
	apart: bool,
	keep_together: bool,
	group_plane: Option<i32>,
}

pub fn color_of(look: &Look) -> Option<[f32; 4]> {
	if look.rgba == WHITE {
		return None;
	}
	let byte = |shift: u32| ((look.rgba >> shift) & 0xFF) as f32 / 255.0;
	Some([byte(0), byte(8), byte(16), byte(24)])
}

pub fn cm_of_color([r, g, b, a]: [f32; 4]) -> [f32; 20] {
	let mut m = [0.0; 20];
	m[0] = r;
	m[5] = g;
	m[10] = b;
	m[15] = a;
	m
}

pub fn cm_compose(first: &[f32; 20], second: &[f32; 20]) -> [f32; 20] {
	let mut out = [0.0; 20];
	for i in 0..5 {
		for j in 0..4 {
			let mut sum = if i == 4 { second[16 + j] } else { 0.0 };
			for k in 0..4 {
				sum += first[i * 4 + k] * second[k * 4 + j];
			}
			out[i * 4 + j] = sum;
		}
	}
	out
}

pub fn tx_compose(first: &[f32; 6], second: &[f32; 6]) -> [f32; 6] {
	let [a1, b1, c1, d1, e1, f1] = *first;
	let [a2, b2, c2, d2, e2, f2] = *second;
	[
		a2 * a1 + b2 * d1,
		a2 * b1 + b2 * e1,
		a2 * c1 + b2 * f1 + c2,
		d2 * a1 + e2 * d1,
		d2 * b1 + e2 * e1,
		d2 * c1 + e2 * f1 + f2,
	]
}

fn shading(p: &Inherited) -> (Option<[f32; 4]>, Option<[f32; 20]>) {
	let alpha = p.alpha;
	if let Some(matrix) = &p.matrix {
		let matrix = if alpha < 1.0 {
			cm_compose(matrix, &cm_of_color([1.0, 1.0, 1.0, alpha]))
		} else {
			*matrix
		};
		return (None, Some(matrix));
	}
	if let Some([r, g, b, _]) = p.color {
		return (Some([r, g, b, alpha]), None);
	}
	((alpha < 1.0).then_some([1.0, 1.0, 1.0, alpha]), None)
}

fn timed(parent: Timing) -> Timing {
	Timing {
		t0: parent.t0,
		clock0: if parent.flick {
			parent.t0
		} else {
			parent.clock0
		},
		flick: false,
	}
}

struct Builder<'a> {
	world: &'a World,
	icons: &'a FastMap<u32, IconSlot>,
	look: &'a Looker,
	sight: Option<&'a Sight>,
	tile: (f32, f32),
	arena: Vec<Entry>,
	out: Vec<usize>,
	masters: Vec<usize>,
	need: FastSet<u32>,
	notes: Vec<String>,
	order: f64,
	animated: usize,
	spans: Vec<Span>,
}

impl Builder<'_> {
	fn own_icon(&self, look: &Look) -> Option<u32> {
		look.icon
			.filter(|id| !matches!(self.icons.get(id), Some(IconSlot::Failed(_))))
	}

	fn part(&self, p: &Inherited, a: &Look) -> Inherited {
		let mut q = self.inherit(p, a, None);
		if a.icon_state.is_empty() && a.flags & STATE_SET == 0 {
			q.state = p.state.clone();
		}
		q
	}

	fn inherit(&self, p: &Inherited, a: &Look, vis: Option<u16>) -> Inherited {
		let af = a.appearance_flags();
		let flag = |bit: u16| vis.is_some_and(|vis| vis & bit != 0);
		let icon = if flag(VIS_INHERIT_ICON) {
			p.icon
		} else if let Some(icon) = self.own_icon(a) {
			Some(icon)
		} else if !a.icon_state.is_empty() {
			p.icon
		} else {
			None
		};
		let state = if flag(VIS_INHERIT_ICON_STATE) {
			p.state.clone()
		} else {
			a.icon_state.clone()
		};
		let dir = match vis {
			Some(_) if flag(VIS_INHERIT_DIR) => p.dir,
			Some(_) if a.dir != 0 => a.dir,
			Some(_) => p.dir,
			None if a.dir_set() && a.dir != 0 => a.dir,
			None => p.dir,
		};
		let plane = if flag(VIS_INHERIT_PLANE) {
			p.plane
		} else if a.plane < -16384 {
			p.plane + (a.plane + 32767)
		} else {
			a.plane
		};
		let layer = if flag(VIS_INHERIT_LAYER) || a.layer < 0.0 {
			p.layer
		} else {
			a.layer
		};
		let off = a.offset;
		let x = p.x + (off[0] + off[2]) as f32;
		let y = p.y + (off[1] + off[3]) as f32;
		let apart = af & AF_KEEP_APART != 0 || p.group_plane.is_some_and(|gp| gp != plane);
		let in_group = p.keep_together && !apart;
		let reset_color = af & AF_RESET_COLOR != 0 || in_group;
		let (mut color, mut matrix) = if reset_color {
			(None, None)
		} else {
			(p.color, p.matrix)
		};
		let own = color_of(a);
		let parent_alpha = if af & AF_RESET_ALPHA != 0 || in_group {
			1.0
		} else {
			p.alpha
		};
		let alpha = parent_alpha * own.map_or(1.0, |own| own[3]);
		let rgb = own
			.filter(|own| own[0] < 1.0 || own[1] < 1.0 || own[2] < 1.0)
			.map(|own| [own[0], own[1], own[2], 1.0]);
		if let Some(cm) = &a.cm {
			matrix = Some(match (&matrix, color) {
				(Some(matrix), _) => cm_compose(cm, matrix),
				(None, Some(color)) => cm_compose(cm, &cm_of_color(color)),
				(None, None) => *cm,
			});
			color = None;
		} else if let Some(rgb) = rgb {
			match &matrix {
				Some(m) => matrix = Some(cm_compose(&cm_of_color(rgb), m)),
				None => {
					color = Some(match color {
						Some(c) => [c[0] * rgb[0], c[1] * rgb[1], c[2] * rgb[2], c[3] * rgb[3]],
						None => rgb,
					});
				}
			}
		}
		let mut transform = if af & AF_RESET_TRANSFORM != 0 || in_group {
			None
		} else {
			p.transform
		};
		if let Some(own) = &a.transform {
			transform = Some(match &transform {
				Some(parent) => tx_compose(own, parent),
				None => *own,
			});
		}
		let blend = if a.blend_mode != 0 {
			a.blend_mode
		} else if in_group {
			0
		} else {
			p.blend
		};
		let aflags = af | (p.aflags & (AF_LONG_GLIDE | AF_NO_CLIENT_COLOR | AF_TILE_BOUND));
		let keep_together = af & AF_KEEP_TOGETHER != 0;
		Inherited {
			icon,
			state,
			dir,
			prev_dir: p.prev_dir,
			plane,
			layer,
			x,
			y,
			fx: p.fx + off[0] as f32,
			fy: p.fy + off[1] as f32,
			color,
			matrix,
			alpha,
			transform,
			blend,
			aflags,
			apart,
			keep_together,
			group_plane: if keep_together {
				Some(plane)
			} else if apart {
				None
			} else {
				p.group_plane
			},
		}
	}

	fn want_icon(&mut self, icon: Option<u32>) {
		if let Some(icon) = icon
			&& !self.icons.contains_key(&icon)
		{
			self.need.insert(icon);
		}
	}

	fn want_filter_icons(&mut self, filters: &[Filter]) {
		for filter in filters {
			self.want_icon(filter.icon_used());
		}
	}

	#[allow(clippy::too_many_arguments)]
	fn expand(
		&mut self,
		a: &Arc<Look>,
		timing: Timing,
		p: &Inherited,
		src: &Src,
		depth: u32,
		flags: u32,
		part: bool,
		emitter: Option<&Thing>,
		more: Option<&mut dyn FnMut(&mut Self)>,
	) {
		if depth > 8 || (!part && a.invisibility >= 101) {
			return;
		}
		let start = self.out.len();
		let child_timing = timed(timing);
		let world = self.world;
		for &id in a.underlays.iter() {
			if let Some(b) = world.app(id) {
				let q = self.part(p, b);
				self.expand(b, child_timing, &q, src, depth + 1, flags, true, None, None);
			}
		}
		let mut own = None;
		let particles = emitter.and_then(|t| t.particles.as_ref().map(|s| (atom_ref(t), s.clone())));
		if let Some((_, set)) = &particles {
			for icon in set.icons() { self.want_icon(Some(icon)); }
		}
		if p.icon.is_some() || !a.maptext.is_empty() || a.render_source.is_some() || p.keep_together || particles.is_some() {
			let (color, matrix) = shading(p);
			let entry = Entry {
				icon: p.icon,
				state: p.state.clone(),
				text: (!a.maptext.is_empty()).then(|| (a.maptext.clone(), a.maptext_box, a.icon_wz)),
				particles,
				dir: p.dir,
				prev_dir: p.prev_dir,
				x: p.x - a.icon_wz[0] as f32,
				y: p.y - a.icon_wz[1] as f32,
				plane: p.plane,
				layer: p.layer,
				bucket: 0,
				sort_layer: 0.0,
				flags,
				order: self.next_order(),
				color,
				matrix,
				transform: p.transform,
				blend: p.blend,
				aflags: p.aflags,
				src: src.clone(),
				timing,
				pm: false,
				kids: Vec::new(),
				rs: a.render_source.clone(),
				rt: a.render_target.clone(),
				filters: a.filters.clone(),
				group: Vec::new(),
				apart: false,
				gone: false,
				cover: false,
				foot: src.foot.map(|[x, y, w, h]| {
					let x = x + p.fx - if depth == 0 { a.icon_wz[0] as f32 } else { 0.0 };
					let y = y + p.fy;
					[x as i32, y as i32, (x + w) as i32, (y + h) as i32]
				}),
			};
			own = Some(self.push(entry));
			self.want_icon(p.icon);
			self.want_filter_icons(&a.filters);
		}
		for &id in a.overlays.iter() {
			if let Some(b) = world.app(id) {
				let q = self.part(p, b);
				self.expand(b, child_timing, &q, src, depth + 1, flags, true, None, None);
			}
		}
		if let Some(more) = more {
			more(self);
		}
		if p.apart {
			for &index in &self.out[start..] {
				self.arena[index].apart = true;
			}
		}
		if p.keep_together
			&& let Some(own) = own
			&& !self.arena[own].gone
		{
			self.group(start, own);
		}
	}

	fn next_order(&mut self) -> f64 {
		let order = self.order;
		self.order += 1.0;
		order
	}

	fn push(&mut self, entry: Entry) -> usize {
		self.arena.push(entry);
		let index = self.arena.len() - 1;
		self.out.push(index);
		index
	}

	fn group(&mut self, start: usize, owner: usize) {
		let range: Vec<usize> = self.out.drain(start..).collect();
		let (mut before, mut after, mut members) = (Vec::new(), Vec::new(), Vec::new());
		let mut seen = false;
		for index in range {
			if index == owner {
				seen = true;
				members.push(index);
			} else if self.arena[index].apart {
				if seen { &mut after } else { &mut before }.push(index);
			} else {
				members.push(index);
			}
		}
		if members.len() > 1 {
			self.arena[owner].group = members;
		}
		self.out.extend(before);
		self.out.push(owner);
		self.out.extend(after);
	}

	fn root(&self, thing: Option<&Thing>, a: &Look, x: f32, y: f32) -> Inherited {
		let dir = match thing {
			Some(thing) if thing.dir != 0 => thing.dir,
			_ if a.dir != 0 => a.dir,
			_ => 2,
		};
		let root = Inherited {
			icon: None,
			state: a.icon_state.clone(),
			dir,
			prev_dir: thing.and_then(Thing::cardinal),
			plane: 0,
			layer: 0.0,
			x,
			y,
			fx: 0.0,
			fy: 0.0,
			color: None,
			matrix: None,
			alpha: 1.0,
			transform: None,
			blend: 0,
			aflags: 0,
			apart: false,
			keep_together: false,
			group_plane: None,
		};
		let mut p = self.inherit(&root, a, None);
		p.icon = self.own_icon(a);
		p.state = a.icon_state.clone();
		p.dir = dir;
		if thing.is_some() {
			(p.x, p.y, p.fx, p.fy) = (x, y, 0.0, 0.0);
		}
		p
	}

	#[allow(clippy::too_many_arguments)]
	fn atom(
		&mut self,
		thing: Option<&Thing>,
		turf: Option<u32>,
		a: &Arc<Look>,
		timing: Timing,
		x: f32,
		y: f32,
		src: &Src,
		flags: u32,
	) {
		let p = self.root(thing, a, x, y);
		let src = &Src { anchor: Some([p.x, p.y]), ..src.clone() };
		let first = self.order;
		let at0 = self.out.len();
		let world = self.world;
		let vis: &[Member] = match (thing, turf) {
			(Some(thing), _) => &thing.vis,
			(None, Some(cell)) => world.turf_vis.get(&cell).map_or(&[], Vec::as_slice),
			(None, None) => &[],
		};
		let images: &[usize] = match (thing, turf) {
			(Some(thing), _) => world
				.images_on
				.get(&(thing.kind, thing.id))
				.map_or(&[], Vec::as_slice),
			(None, Some(cell)) => world.turf_images.get(&cell).map_or(&[], Vec::as_slice),
			(None, None) => &[],
		};
		let mut more = |b: &mut Self| {
			let own_end = b.out.len();
			for &index in images {
				let image: &ImageInfo = &world.images[index];
				let Some(app) = world.app(image.app).cloned() else {
					continue;
				};
				let target = Ref {
					tag: 0x0D,
					id: image.id,
				};
				let looked = b.look.look(world, b.icons, None, target, &app);
				b.animated += usize::from(looked.animated);
				let img = looked.look;
				if img.overrides() && b.out.get(at0).is_some_and(|&e| !b.arena[e].gone) {
					let gone: Vec<usize> = b.out.drain(at0..own_end.min(b.out.len())).collect();
					for index in gone {
						b.arena[index].gone = true;
					}
				}
				let q = b.inherit(&p, &img, None);
				let image_start = b.out.len();
				let anchor = vis_anchor(&image.vis);
				for &member in &image.vis {
					b.vis_member(member, &q, src, 1, flags, anchor, true);
				}
				b.expand(&img, looked.timing, &q, src, 1, flags, true, None, None);
				if q.apart {
					for &index in &b.out[image_start..] { b.arena[index].apart = true; }
				}
			}
			let anchor = vis_anchor(vis);
			for &member in vis {
				let n0 = b.out.len();
				let under = b.vis_member(member, &p, src, 1, flags, anchor, false);
				if under {
					let n = (b.out.len() - n0 + 1) as f64;
					for k in n0..b.out.len() {
						let index = b.out[k];
						b.arena[index].order = first - 1.0 + (k - n0 + 1) as f64 / n;
					}
				}
			}
		};
		self.expand(a, timing, &p, src, 0, flags, false, thing, Some(&mut more));
	}

	#[allow(clippy::too_many_arguments)]
	fn vis_member(
		&mut self,
		member: Member,
		p: &Inherited,
		src: &Src,
		vis_depth: u32,
		flags: u32,
		anchor: Option<(u32, u32)>,
		image: bool,
	) -> bool {
		let (kind, id) = match member {
			Member::Turf { cell, x, y, z } => {
				return self.vis_turf(cell, (x, y, z), p, src, vis_depth, flags, anchor);
			}
			Member::Atom(kind, id) => (kind, id),
		};
		let world = self.world;
		let Some(thing) = world.get(kind, id) else {
			return false;
		};
		let Some(app) = world.app(thing.app).cloned() else {
			return false;
		};
		let looked = self
			.look
			.look(world, self.icons, Some(thing), atom_ref(thing), &app);
		self.animated += usize::from(looked.animated);
		let b = looked.look;
		let vf = b.vis_flags;
		if vf & VIS_HIDE != 0 {
			return false;
		}
		let mut q = self.inherit(p, &b, Some(vf));
		let pixel = looked.pixel;
		q.x += (pixel[0] + pixel[2]) as f32;
		q.y += (pixel[1] + pixel[3]) as f32;
		if vf & VIS_INHERIT_DIR == 0 {
			q.dir = thing.dir;
		}
		if vf & VIS_INHERIT_ICON == 0 {
			q.icon = self.own_icon(&b);
		}
		let mut src = src.clone();
		src.vis = true;
		if vf & VIS_INHERIT_ID == 0 {
			src.atom = Some((Member::Atom(kind, id), thing.app));
			src.anchor = Some([q.x, q.y]);
		}
		match thing.tile {
			Some((x, y, _)) => {
				src.tile = Some((x as i32, y as i32));
				src.sort_tile = Some(Some((x as i32, y as i32)));
			}
			None if image => {}
			None => {
				src.tile = None;
				src.sort_tile = Some(None);
			}
		}
		let mut nested = |me: &mut Self| {
			if vis_depth < 4 {
				let anchor = vis_anchor(&thing.vis);
				for &next in &thing.vis {
					me.vis_member(next, &q, &src, vis_depth + 1, flags, anchor, false);
				}
			}
		};
		self.expand(&b, looked.timing, &q, &src, 1, flags, false, Some(thing), Some(&mut nested));
		vf & VIS_UNDERLAY != 0
	}

	#[allow(clippy::too_many_arguments)]
	fn vis_turf(
		&mut self,
		cell: u32,
		(x, y, z): (u32, u32, u32),
		p: &Inherited,
		src: &Src,
		vis_depth: u32,
		flags: u32,
		anchor: Option<(u32, u32)>,
	) -> bool {
		let world = self.world;
		let Some(app) = world.turf_at(x, y, z).and_then(|id| world.app(id).cloned()) else {
			self.notes.push(format!(
				"turf {},{},{} in vis_contents: its appearance is not known",
				x + 1,
				y + 1,
				z + 1
			));
			return false;
		};
		let target = Ref {
			tag: Ref::TURF,
			id: cell,
		};
		let looked = self.look.look(world, self.icons, None, target, &app);
		self.animated += usize::from(looked.animated);
		let b = looked.look;
		let vf = b.vis_flags;
		if vf & VIS_HIDE != 0 {
			return false;
		}
		let (ax, ay) = anchor.unwrap_or((x, y));
		let dx = (x as f32 - ax as f32) * self.tile.0;
		let dy = (y as f32 - ay as f32) * self.tile.1;
		let mut q = self.inherit(p, &b, Some(vf));
		q.x += dx;
		q.y += dy;
		if vf & VIS_INHERIT_ICON == 0 {
			q.icon = self.own_icon(&b);
		}
		if vf & VIS_INHERIT_DIR == 0 {
			q.dir = if b.dir != 0 { b.dir } else { 2 };
		}
		let mut src = src.clone();
		src.vis = true;
		if vf & VIS_INHERIT_ID == 0 {
			src.atom = Some((Member::Turf { cell, x, y, z }, world.turf_at(x, y, z).unwrap_or(crate::types::NONE)));
			src.anchor = Some([q.x, q.y]);
		}
		src.tile = Some((x as i32, y as i32));
		src.sort_tile = Some(Some((x as i32, y as i32)));
		self.expand(&b, looked.timing, &q, &src, 1, flags, false, None, None);
		for &(kind, id) in world.on_cell.get(&cell).into_iter().flatten() {
			let Some(thing) = world.get(kind, id) else {
				continue;
			};
			let Some(app) = world.app(thing.app).cloned() else {
				continue;
			};
			let seeing = self.sight.is_some();
			if seeing
				&& app.invisibility > self.see_invisible()
				&& world
					.view
					.as_ref()
					.is_none_or(|v| v.sight & SIGHT_INVISIBLE_ALL == 0)
			{
				continue;
			}
			let looked = self
				.look
				.look(world, self.icons, Some(thing), atom_ref(thing), &app);
			self.animated += usize::from(looked.animated);
			let ma = looked.look;
			let mf = ma.vis_flags;
			if mf & VIS_HIDE != 0 {
				continue;
			}
			let mut r = self.inherit(p, &ma, Some(mf));
			let [mx, my] = draw_offset(looked.pixel, thing.step);
			r.x += dx + mx;
			r.y += dy + my;
			if mf & VIS_INHERIT_DIR == 0 {
				r.dir = thing.dir;
			}
			if mf & VIS_INHERIT_ICON == 0 {
				r.icon = self.own_icon(&ma);
			}
			let src = Src {
				mover: src.mover.or(Some((kind, id))),
				atom: if mf & VIS_INHERIT_ID != 0 { src.atom } else { Some((Member::Atom(kind, id), thing.app)) },
				anchor: if mf & VIS_INHERIT_ID != 0 { src.anchor } else { Some([r.x, r.y]) },
				..src.clone()
			};
			self.expand(&ma, looked.timing, &r, &src, 1, flags, false, Some(thing), None);
			if !thing.vis.is_empty() && vis_depth < 5 {
				let anchor = vis_anchor(&thing.vis);
				for &next in &thing.vis {
					self.vis_member(next, &r, &src, vis_depth + 1, flags, anchor, false);
				}
			}
		}
		if vis_depth < 5
			&& let Some(list) = world.turf_vis.get(&cell)
		{
			let anchor = vis_anchor(list);
			for &next in list {
				self.vis_member(next, &q, &src, vis_depth + 1, flags, anchor, false);
			}
		}
		vf & VIS_UNDERLAY != 0
	}

	fn area(&mut self, cell: u32, x: f32, y: f32, src: &Src) {
		let world = self.world;
		let Some(app) = world.areas.get(&cell).and_then(|id| world.area_apps.get(id)).and_then(|id| world.app(*id)).cloned() else {
			return;
		};
		let src = Src { atom: None, ..src.clone() };
		self.atom(None, None, &app, Timing { clock0: Some(self.look.clock0), ..Timing::default() }, x, y, &src, 0);
	}

	fn see_invisible(&self) -> i32 {
		self.world
			.view
			.as_ref()
			.map_or(0, |view| i32::from(view.see_invisible))
	}

	// records which top-level call drew an animation, so a later frame can redraw just that
	fn tracked(&mut self, call: Call, f: impl FnOnce(&mut Self)) {
		let (start, animated) = (self.arena.len(), self.animated);
		f(self);
		if self.animated > animated {
			self.spans.push(Span { call, range: start..self.arena.len(), animated: self.animated - animated });
		}
	}

	fn tile_at(&self, x: u32, y: u32) -> TileAt {
		let world = self.world;
		let rect = world.rect;
		let (tw, th) = self.tile;
		let sight_bits = world.view.as_ref().map_or(0, |view| view.sight);
		let px = (x - rect.x0) as f32 * tw;
		let py = (y - rect.y0) as f32 * th;
		let unseen = self.sight.is_some_and(|sight| sight.tile_unseen(x, y, rect.z, Kind::Turf));
		let pixels_only = sight_bits & SIGHT_SEE4 == SIGHT_PIXELS;
		let cover = unseen && (sight_bits & SIGHT_BLACKNESS != 0 || pixels_only);
		let shown = !unseen || (cover && pixels_only);
		let cell = world.cell(x, y, rect.z);
		let turf = Member::Turf { cell, x, y, z: rect.z };
		let src = Src {
			tile: Some((x as i32, y as i32)),
			foot: Some([px, py, tw, th]),
			sort_tile: None,
			mover: None,
			screen: false,
			on_map: true,
			atom: world.turf_at(x, y, rect.z).map(|app| (turf, app)),
			anchor: None,
			vis: false,
		};
		TileAt { x, y, px, py, unseen, cover, shown, cell, src }
	}

	fn turf(&mut self, t: &TileAt) {
		let world = self.world;
		if !t.shown {
			return;
		}
		self.area(t.cell, t.px, t.py, &t.src);
		if let Some(app) = world.turf_at(t.x, t.y, world.rect.z).and_then(|id| world.app(id).cloned()) {
			let target = Ref { tag: Ref::TURF, id: t.cell };
			let looked = self.look.look(world, self.icons, None, target, &app);
			self.animated += usize::from(looked.animated);
			self.atom(None, Some(t.cell), &looked.look, looked.timing, t.px, t.py, &t.src, 0);
		}
	}

	fn map(&mut self) {
		nc_tracy::zone!("drawlist::gather_map");
		let world = self.world;
		let rect = world.rect;
		for y in rect.y0..=rect.y1.min(world.map.1.saturating_sub(1)) {
			for x in rect.x0..=rect.x1.min(world.map.0.saturating_sub(1)) {
				let t = self.tile_at(x, y);
				self.tracked(Call::Turf(x, y), |b| b.turf(&t));
				let TileAt { px, py, cover, shown, cell, .. } = t;
				let src = &t.src;
				if cover {
					let entry = Entry {
						icon: None,
						state: Arc::from(""),
						text: None,
						particles: None,
						dir: 2,
						prev_dir: None,
						x: px,
						y: py,
						plane: 0,
						layer: f32::INFINITY,
						bucket: 0,
						sort_layer: 0.0,
						flags: 0,
						order: self.next_order(),
						color: None,
						matrix: None,
						transform: None,
						blend: 0,
						aflags: 0,
						src: src.clone(),
						timing: Timing::default(),
						pm: false,
						kids: Vec::new(),
						rs: None,
						rt: None,
						filters: Arc::default(),
						group: Vec::new(),
						apart: false,
						gone: false,
						cover: true,
						foot: None,
					};
					self.push(entry);
				}
				if cover && !shown {
					continue;
				}
				for &(kind, id) in world.on_cell.get(&cell).into_iter().flatten() {
					self.tracked(Call::Thing(x, y, kind, id), |b| b.thing(&t, kind, id));
				}
			}
		}
	}

	fn thing(&mut self, t: &TileAt, kind: AtomKind, id: u32) {
		let world = self.world;
		let (tw, th) = self.tile;
		let (Some(thing), true) = (world.get(kind, id), !(t.cover && !t.shown)) else { return };
		let Some(app) = world.app(thing.app).cloned() else { return };
		let hidden = if t.unseen && t.shown { app.invisibility > self.see_invisible() } else { self.sight.is_some_and(|sight| sight.unseen(thing, &app)) };
		if hidden {
			return;
		}
		let looked = self.look.look(world, self.icons, Some(thing), atom_ref(thing), &app);
		self.animated += usize::from(looked.animated);
		let [dx, dy] = draw_offset(looked.pixel, thing.step);
		let below = |d: f32, size: f32| if d < 0.0 { (d / size).floor() as i32 } else { 0 };
		let sort_tile = (t.x as i32 + below(dx, tw), t.y as i32 + below(dy, th));
		let [bx, by, bw, bh] = thing.bounds.map_or([0.0, 0.0, tw, th], |b| b.map(|v| v as f32));
		let src = Src {
			sort_tile: Some(Some(sort_tile)),
			mover: Some((kind, id)),
			atom: Some((Member::Atom(kind, id), thing.app)),
			foot: Some([t.px + thing.step[0] + looked.pixel[0] as f32 + bx, t.py + thing.step[1] + looked.pixel[1] as f32 + by, bw, bh]),
			..t.src.clone()
		};
		self.atom(Some(thing), None, &looked.look, looked.timing, t.px + dx, t.py + dy, &src, 0);
	}

	fn icon_size(&self, look: &Look) -> (f32, f32) {
		self.icon_size_of(self.own_icon(look))
	}

	fn icon_size_of(&self, icon: Option<u32>) -> (f32, f32) {
		match icon.and_then(|id| self.icons.get(&id)) {
			Some(IconSlot::Ready(sheet)) => (sheet.width as f32, sheet.height as f32),
			_ => self.tile,
		}
	}

	fn screen_size(&mut self, thing: &Thing, look: &Arc<Look>) -> (f32, f32) {
		if look.appearance_flags() & AF_TILE_BOUND != 0 { return self.tile; }
		self.arena.clear();
		self.out.clear();
		self.atom(Some(thing), None, look, Timing::default(), 0.0, 0.0, &Src::default(), REC_SCREEN);
		self.arena.iter()
			.filter(|e| !e.gone && e.aflags & AF_TILE_BOUND == 0)
			.fold(self.tile, |size, e| {
				let next = self.icon_size_of(e.icon);
				(size.0.max(next.0), size.1.max(next.1))
			})
	}

	fn screen(&mut self, setup: &Setup) {
		nc_tracy::zone!("drawlist::gather_screen");
		let world = self.world;
		let view = world.view_size();
		let screen_at = screen_layout(world, self.icons, view, self.tile, setup.map.as_deref());
		for &(kind, id) in &world.screen {
			self.tracked(Call::Screen(kind, id), |b| b.screen_thing(kind, id, setup, view, screen_at));
		}
	}

	fn screen_thing(&mut self, kind: AtomKind, id: u32, setup: &Setup, view: (i32, i32), screen_at: Option<[i32; 4]>) {
		let world = self.world;
		let (tw, th) = self.tile;
		{
			let Some(thing) = world.get(kind, id) else {
				return;
			};
			let Some(app) = world.app(thing.app).cloned() else {
				return;
			};
			let looked = self
				.look
				.look(world, self.icons, Some(thing), atom_ref(thing), &app);
			self.animated += usize::from(looked.animated);
			let a = looked.look;
			if map_of(&a.screen_loc).as_deref() != setup.map.as_deref() {
				return;
			}
			if a.appearance_flags() & AF_PLANE_MASTER != 0 {
				let color = color_of(&a);
				let mut matrix = a.cm;
				if let (Some(cm), Some(color)) = (&a.cm, color)
					&& color[3] < 1.0
				{
					matrix = Some(cm_compose(cm, &cm_of_color([1.0, 1.0, 1.0, color[3]])));
				}
				let (sx, sy) = screen_at.map_or((0, 0), |s| (s[0], s[1]));
				let entry = Entry {
					icon: None,
					state: Arc::from(""),
					text: None,
					particles: None,
					dir: 2,
					prev_dir: None,
					x: setup.screen_origin[0] + sx as f32 * tw,
					y: setup.screen_origin[1] + sy as f32 * th,
					plane: a.plane,
					layer: a.layer,
					bucket: 0,
					sort_layer: f64::from(a.layer),
					flags: REC_SCREEN,
					order: self.next_order(),
					color,
					matrix,
					transform: a.transform,
					blend: a.blend_mode,
					aflags: a.appearance_flags(),
					src: Src {
						screen: true,
						atom: Some((Member::Atom(kind, id), thing.app)),
						anchor: Some([setup.screen_origin[0] + sx as f32 * tw, setup.screen_origin[1] + sy as f32 * th]),
						..Src::default()
					},
					timing: looked.timing,
					pm: true,
					kids: Vec::new(),
					rs: None,
					rt: a.render_target.clone(),
					filters: a.filters.clone(),
					group: Vec::new(),
					apart: false,
					gone: false,
					cover: false,
					foot: None,
				};
				self.arena.push(entry);
				self.want_filter_icons(&a.filters);
				self.masters.push(self.arena.len() - 1);
				return;
			}
			if a.screen_loc.is_empty() {
				return;
			}
			if setup.sight && a.invisibility > self.see_invisible() {
				return;
			}
			let size = self.icon_size(&a);
			let src = Src {
				screen: true,
				atom: Some((Member::Atom(kind, id), thing.app)),
				..Src::default()
			};
			for (sx, sy) in screen_cells(on_map_loc(&a.screen_loc), view, self.tile, size) {
				self.atom(
					Some(thing),
					None,
					&a,
					looked.timing,
					sx + setup.screen_origin[0],
					sy + setup.screen_origin[1],
					&src,
					REC_SCREEN | REC_NO_POS,
				);
			}
		}
	}
}

fn atom_ref(thing: &Thing) -> Ref {
	Ref::atom(thing.kind, thing.id)
}

fn draw_offset(pixel: [i32; 4], step: [f32; 2]) -> [f32; 2] {
	[
		(pixel[0] + pixel[2]) as f32 + step[0],
		(pixel[1] + pixel[3]) as f32 + step[1],
	]
}

fn vis_anchor(list: &[Member]) -> Option<(u32, u32)> {
	list.iter()
		.filter_map(|member| match *member {
			Member::Turf { x, y, .. } => Some((x, y)),
			Member::Atom(..) => None,
		})
		.reduce(|(ax, ay), (x, y)| (ax.min(x), ay.min(y)))
}

static LAST_LEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn build(
	world: &World,
	icons: &FastMap<u32, IconSlot>,
	look: &Looker,
	sight: Option<&Sight>,
	setup: &Setup,
	tile: (f32, f32),
) -> DrawList {
	nc_tracy::zone!("drawlist::build");
	let len = LAST_LEN.load(std::sync::atomic::Ordering::Relaxed);
	let mut b = builder(world, icons, look, sight, setup, tile, len);
	if setup.map.is_none() {
		b.map();
	}
	b.screen(setup);
	finish(b, setup)
}

fn builder<'a>(world: &'a World, icons: &'a FastMap<u32, IconSlot>, look: &'a Looker, sight: Option<&'a Sight>, setup: &Setup, tile: (f32, f32), len: usize) -> Builder<'a> {
	Builder {
		world,
		icons,
		look,
		sight: sight.filter(|_| setup.sight),
		tile,
		arena: Vec::with_capacity(len),
		out: Vec::with_capacity(len),
		masters: Vec::new(),
		need: FastSet::default(),
		notes: Vec::new(),
		order: 0.0,
		animated: 0,
		spans: Vec::new(),
	}
}

/// Redraws only the animated atoms of an unchanged world into `list`, the same way a full build
/// would. False means something moved structurally and the caller has to rebuild.
pub fn reanimate(list: &mut DrawList, world: &World, icons: &FastMap<u32, IconSlot>, look: &Looker, sight: Option<&Sight>, setup: &Setup, tile: (f32, f32)) -> bool {
	nc_tracy::zone!("drawlist::reanimate");
	if list.loose > 0 || list.spans.is_empty() {
		return false;
	}
	let mut b = builder(world, icons, look, sight, setup, tile, list.spans.iter().map(|s| s.range.len()).sum());
	let view = world.view_size();
	let screen_at = if list.spans.iter().any(|s| matches!(s.call, Call::Screen(..))) {
		screen_layout(world, icons, view, tile, setup.map.as_deref())
	} else {
		None
	};
	let mut fresh = Vec::with_capacity(list.spans.len());
	let mut alive = Vec::with_capacity(list.spans.len());
	for span in &list.spans {
		let (start, animated) = (b.arena.len(), b.animated);
		match span.call {
			Call::Turf(x, y) => {
				let t = b.tile_at(x, y);
				b.tracked(span.call, |b| b.turf(&t));
			}
			Call::Thing(x, y, kind, id) => {
				let t = b.tile_at(x, y);
				b.tracked(span.call, |b| b.thing(&t, kind, id));
			}
			Call::Screen(kind, id) => b.tracked(span.call, |b| b.screen_thing(kind, id, setup, view, screen_at)),
		}
		fresh.push(start..b.arena.len());
		alive.push(b.animated - animated);
	}
	let tracked = b.animated;
	settle(&mut b, setup);
	if b.animated != tracked {
		return false;
	}
	let topdown = world.map_type == MapType::Topdown;
	let mut keys = Vec::new();
	for (span, new) in list.spans.iter().zip(&fresh) {
		if span.range.len() != new.len() {
			return false;
		}
		for (i, j) in span.range.clone().zip(new.clone()) {
			let (old, next) = (&list.arena[i], &b.arena[j]);
			let same = old.icon == next.icon
				&& old.state == next.state
				&& old.text == next.text
				&& old.particles.is_some() == next.particles.is_some()
				&& old.plane == next.plane
				&& old.flags == next.flags
				&& old.pm == next.pm
				&& old.cover == next.cover
				&& old.gone == next.gone
				&& old.apart == next.apart
				&& old.rs == next.rs
				&& old.rt == next.rt
				&& old.group.len() == next.group.len();
			let (was, now) = (list.ranks[i], Rank::of(next));
			if !same || (was.bucket, was.placed, was.pm) != (now.bucket, now.placed, now.pm) || was.sort_layer != now.sort_layer {
				return false;
			}
			if !topdown {
				let key = SideKey { foot: next.foot.unwrap_or_default(), drawn: map_types::drawn_box(next.x, next.y, b.icon_size_of(next.icon), next.transform, &next.filters), layer: next.layer, order: old.order };
				let base = &list.sort_base[i];
				if key.foot != base.foot || key.drawn != base.drawn || key.layer != base.layer {
					keys.push((i, key));
				}
			}
		}
	}
	for (span, new) in list.spans.iter().zip(&fresh) {
		for (i, j) in span.range.clone().zip(new.clone()) {
			let old = &mut list.arena[i];
			let (order, group, kids) = (old.order, std::mem::take(&mut old.group), std::mem::take(&mut old.kids));
			*old = b.arena[j].clone();
			(old.order, old.group, old.kids) = (order, group, kids);
		}
	}
	for (i, key) in keys {
		list.sort_base[i] = key;
		list.sort_dirty.push(i);
	}
	list.need.extend(b.need);
	list.animated = tracked;
	for (span, animated) in list.spans.iter_mut().zip(&alive) {
		span.animated = *animated;
	}
	list.spans.retain(|s| s.animated > 0);
	true
}

#[derive(Clone, Copy)]
struct Rank {
	plane: i32,
	pm: bool,
	bucket: i32,
	placed: bool,
	sort_layer: f64,
	order: f64,
}

impl Rank {
	fn of(e: &Entry) -> Self {
		let placed = e.flags & REC_NO_POS == 0 && e.foot.is_some();
		Self { plane: e.plane, pm: e.pm, bucket: e.bucket, placed, sort_layer: e.sort_layer, order: e.order }
	}
}

fn order(map: MapType, a: &Rank, b: &Rank, ka: &SideKey, kb: &SideKey) -> Ordering {
	a.plane
		.cmp(&b.plane)
		.then_with(|| b.pm.cmp(&a.pm))
		.then_with(|| a.bucket.cmp(&b.bucket))
		.then_with(|| if a.placed && b.placed { map.first_pass(ka, kb) } else { Ordering::Equal })
		.then_with(|| a.sort_layer.total_cmp(&b.sort_layer))
		.then_with(|| a.order.total_cmp(&b.order))
}

fn sort_side(list: &mut [usize], arena: &[Entry], keys: &[SideKey]) {
	let mut start = 0;
	while start < list.len() {
		let head = &arena[list[start]];
		if head.pm {
			start += 1;
			continue;
		}
		let same = |e: &Entry| e.plane == head.plane && e.bucket == head.bucket && !e.pm;
		let end = start + 1 + list[start + 1..].iter().take_while(|&&i| same(&arena[i])).count();
		if end - start > 1 && head.flags & REC_NO_POS == 0 && head.foot.is_some() {
			map_types::sort_run(&mut list[start..end], keys);
		}
		start = end;
	}
}

fn finish(mut b: Builder, setup: &Setup) -> DrawList {
	nc_tracy::zone!("drawlist::finish");
	settle(&mut b, setup);
	let map = b.world.map_type;
	let topdown = map == MapType::Topdown;
	let arena = std::mem::take(&mut b.arena);
	let loose = b.animated - b.spans.iter().map(|s| s.animated).sum::<usize>();
	finish_sorted(b, arena, map, topdown, loose)
}

// what finish does to each entry before sorting: camera shift, client color, layer buckets
fn settle(b: &mut Builder, setup: &Setup) {
	let (x0, y0) = (b.world.rect.x0 as i32, b.world.rect.y0 as i32);
	let map = b.world.map_type;
	let topdown = map == MapType::Topdown;
	let arena = &mut b.arena;
	if let Some([sx, sy]) = setup.shift
		&& (sx != 0.0 || sy != 0.0)
	{
		let mut pending: Vec<usize> = b.out.clone();
		while let Some(index) = pending.pop() {
			let entry = &mut arena[index];
			if entry.src.on_map {
				entry.x -= sx;
				entry.y -= sy;
				if let Some(anchor) = &mut entry.src.anchor {
					anchor[0] -= sx;
					anchor[1] -= sy;
				}
			}
			pending.extend(entry.group.iter().copied().filter(|&m| m != index));
		}
	}
	if let Some(app) = b.world.client_app.and_then(|id| b.world.app(id)) {
		let looked = b.look.look(b.world, b.icons, None, Ref { tag: 16, id: 0 }, app);
		b.animated += usize::from(looked.animated);
		let color = color_of(&looked.look);
		let matrix = looked.look.cm;
		for &index in &b.out {
			let entry = &mut arena[index];
			if entry.cover || entry.aflags & AF_NO_CLIENT_COLOR != 0 { continue; }
			if matrix.is_some() || entry.matrix.is_some() {
				let client = matrix.unwrap_or_else(|| cm_of_color(color.unwrap_or([1.0; 4])));
				let own = entry.matrix.or_else(|| entry.color.map(cm_of_color));
				entry.matrix = Some(own.map_or(client, |own| cm_compose(&own, &client)));
				entry.color = None;
			} else if let Some(color) = color {
				entry.color = Some(entry.color.map_or(color, |own| std::array::from_fn(|i| own[i] * color[i])));
			}
		}
	}
	let bucket = |entry: &mut Entry| {
		if entry.cover {
			entry.bucket = 0;
			entry.sort_layer = f64::INFINITY;
		} else {
			let (mut layer, mut bucket) = (entry.layer, 0);
			if layer >= 20000.0 {
				layer -= 20000.0;
				bucket -= 64;
			}
			if layer >= 10000.0 && !topdown {
				layer -= 10000.0;
				bucket += 32;
				entry.flags |= REC_NO_POS;
			}
			if layer >= 5000.0 {
				layer -= 5000.0;
				bucket += 16;
			}
			if entry.flags & REC_SCREEN != 0 {
				bucket += 1;
			}
			entry.layer = layer;
			entry.bucket = bucket;
			let tile = entry.src.sort_tile.unwrap_or(entry.src.tile);
			entry.sort_layer = f64::from(layer) + tile.map_or(0.0, |(x, y)| map.layer_offset(x - x0, y - y0));
		}
	};
	let mut pending = b.out.clone();
	{
		nc_tracy::zone!("finish bucket");
		while let Some(index) = pending.pop() {
			bucket(&mut arena[index]);
			pending.extend(arena[index].group.iter().copied().filter(|&m| m != index));
		}
	}
}

fn finish_sorted(mut b: Builder, mut arena: Vec<Entry>, map: MapType, topdown: bool, loose: usize) -> DrawList {
	let keys: Vec<SideKey> = if topdown {
		vec![SideKey::default(); arena.len()]
	} else {
		nc_tracy::zone!("finish keys");
		arena
			.iter()
			.map(|e| SideKey {
				foot: e.foot.unwrap_or_default(),
				drawn: map_types::drawn_box(e.x, e.y, b.icon_size_of(e.icon), e.transform, &e.filters),
				layer: e.layer,
				order: e.order,
			})
			.collect()
	};
	let ranks: Vec<Rank> = arena.iter().map(Rank::of).collect();
	let sort = |list: &mut Vec<usize>, arena: &[Entry]| {
		list.sort_by(|&a, &c| order(map, &ranks[a], &ranks[c], &keys[a], &keys[c]));
		if !topdown {
			nc_tracy::zone!("finish side");
			sort_side(list, arena, &keys);
		}
	};
	{
		nc_tracy::zone!("finish groups");
		for index in 0..arena.len() {
			if arena[index].group.is_empty() {
				continue;
			}
			let mut group = std::mem::take(&mut arena[index].group);
			sort(&mut group, &arena);
			arena[index].group = group;
		}
	}
	let mut all: Vec<usize> = b.out.iter().chain(&b.masters).copied().collect();
	{
		nc_tracy::zone!("finish sort");
		sort(&mut all, &arena);
	}
	nc_tracy::zone!("finish planes");
	let mut top: Vec<usize> = Vec::new();
	let mut planes: FastMap<i32, usize> = FastMap::default();
	for index in all {
		let plane = arena[index].plane;
		if arena[index].pm {
			if let Some(was) = planes.insert(plane, index) {
				b.notes.push(format!(
					"two plane masters on plane {plane}: the later one is used, the other draws \
					 nothing"
				));
				top.retain(|&t| t != was);
			}
			top.push(index);
			continue;
		}
		match planes.get(&plane) {
			Some(&master) => arena[master].kids.push(index),
			None => top.push(index),
		}
	}
	let mut targets: FastMap<Arc<str>, usize> = FastMap::default();
	for &index in &top {
		collect_targets(&arena, index, &mut targets);
	}
	for &index in &b.masters {
		if let Some(rt) = &arena[index].rt {
			targets.entry(rt.clone()).or_insert(index);
		}
	}
	let sort_movers = arena.iter().enumerate().filter_map(|(i, e)| {
		(e.foot.is_some() && e.src.mover.and_then(|(kind, id)| b.world.get(kind, id)).is_some_and(|t| t.glide.is_some_and(|g| g.end > b.world.time_ms))).then_some(i)
	}).collect();
	LAST_LEN.store(arena.len(), std::sync::atomic::Ordering::Relaxed);
	nc_tracy::plot!("drawlist entries", arena.len() as f64);
	nc_tracy::plot!("drawlist animated", b.animated as f64);
	DrawList {
		ranks,
		sort_now: keys.clone(),
		sort_base: keys,
		sort_movers,
		sort_dirty: Vec::new(),
		arena,
		top,
		targets,
		need: b.need,
		notes: b.notes,
		animated: b.animated,
		spans: b.spans,
		loose,
	}
}

fn collect_targets(arena: &[Entry], index: usize, targets: &mut FastMap<Arc<str>, usize>) {
	let entry = &arena[index];
	if let Some(rt) = &entry.rt {
		targets.entry(rt.clone()).or_insert(index);
	}
	let children = if entry.pm { &entry.kids } else { &entry.group };
	for &child in children {
		if child != index {
			collect_targets(arena, child, targets);
		}
	}
}

pub fn sort_glides(list: &mut DrawList, map: MapType, offset: &impl Fn(&Entry) -> Option<[f32; 2]>) {
	nc_tracy::zone!("drawlist::sort_glides");
	if map == MapType::Topdown { return; }
	let mut moved = vec![false; list.arena.len()];
	for i in list.sort_dirty.drain(..) {
		list.sort_now[i] = list.sort_base[i].clone();
		moved[i] = true;
	}
	for &i in &list.sort_movers {
		let [dx, dy] = offset(&list.arena[i]).unwrap_or_default().map(|v| v.round() as i32);
		let base = &list.sort_base[i];
		let key = &mut list.sort_now[i];
		let foot = [base.foot[0] + dx, base.foot[1] + dy, base.foot[2] + dx, base.foot[3] + dy];
		let drawn = [base.drawn[0] + dx, base.drawn[1] + dy, base.drawn[2] + dx, base.drawn[3] + dy];
		moved[i] |= key.foot != foot || key.drawn != drawn;
		key.foot = foot;
		key.drawn = drawn;
	}
	if !moved.contains(&true) { return; }
	// gliding never changes plane or bucket, so only the runs holding a mover can reorder
	let sort = |indices: &mut Vec<usize>, arena: &[Entry]| {
		let mut start = 0;
		while start < indices.len() {
			let head = &arena[indices[start]];
			let same = |e: &Entry| !head.pm && !e.pm && e.plane == head.plane && e.bucket == head.bucket;
			let end = start + 1 + indices[start + 1..].iter().take_while(|&&i| same(&arena[i])).count();
			let run = &mut indices[start..end];
			if run.iter().any(|&i| moved[i]) {
				run.sort_by(|&a, &b| order(map, &list.ranks[a], &list.ranks[b], &list.sort_now[a], &list.sort_now[b]));
				let first = &arena[run[0]];
				if run.len() > 1 && !first.pm && first.flags & REC_NO_POS == 0 && first.foot.is_some() {
					map_types::sort_run(run, &list.sort_now);
				}
			}
			start = end;
		}
	};
	sort(&mut list.top, &list.arena);
	for i in 0..list.arena.len() {
		if !list.arena[i].group.is_empty() {
			let mut members = std::mem::take(&mut list.arena[i].group);
			sort(&mut members, &list.arena);
			list.arena[i].group = members;
		}
		if !list.arena[i].kids.is_empty() {
			let mut members = std::mem::take(&mut list.arena[i].kids);
			sort(&mut members, &list.arena);
			list.arena[i].kids = members;
		}
	}
	let mut targets = FastMap::default();
	for &i in &list.top {
		collect_targets(&list.arena, i, &mut targets);
	}
	for (name, &i) in &list.targets {
		if list.arena[i].pm {
			targets.entry(name.clone()).or_insert(i);
		}
	}
	list.targets = targets;
}

const SCREEN_WORDS: [&str; 18] = [
	"EAST",
	"WEST",
	"NORTH",
	"SOUTH",
	"CENTER",
	"MIDDLE",
	"LEFT",
	"RIGHT",
	"TOP",
	"BOTTOM",
	"TOPLEFT",
	"TOPRIGHT",
	"BOTTOMLEFT",
	"BOTTOMRIGHT",
	"SOUTHWEST",
	"SOUTHEAST",
	"NORTHWEST",
	"NORTHEAST",
];

fn is_screen_word(word: &str) -> bool {
	let upper = word.to_ascii_uppercase();
	let rest = upper.strip_prefix("SCREEN_").unwrap_or(&upper);
	let Some(name) = SCREEN_WORDS
		.iter()
		.filter(|name| rest.starts_with(**name))
		.max_by_key(|name| name.len())
	else {
		return false;
	};
	let mut tail = &rest[name.len()..];
	while let Some(after) = tail.strip_prefix('-') {
		let digits = after
			.find(|c: char| !(c.is_ascii_digit() || c == '.'))
			.unwrap_or(after.len());
		if digits == 0 {
			return false;
		}
		tail = after[digits..]
			.strip_prefix('%')
			.unwrap_or(&after[digits..]);
	}
	tail.is_empty()
}

pub fn map_of(loc: &str) -> Option<String> {
	let trimmed = loc.trim_start();
	let mut chars = trimmed.char_indices();
	let (_, first) = chars.next()?;
	if !(first.is_ascii_alphabetic() || first == '_') {
		return None;
	}
	let end = trimmed
		.find(|c: char| !(c.is_alphanumeric() || "_.-[]".contains(c)))
		.unwrap_or(trimmed.len());
	let name = &trimmed[..end];
	if !trimmed[end..].trim_start().starts_with(':') || is_screen_word(name) {
		return None;
	}
	Some(name.to_lowercase())
}

pub fn on_map_loc(loc: &str) -> &str {
	if map_of(loc).is_none() {
		return loc;
	}
	loc.split_once(':').map_or(loc, |(_, rest)| rest)
}

struct Part {
	word: Option<String>,
	n: f64,
	pct: f64,
	px: f64,
}

fn parse_part(token: &str) -> Part {
	let s = token.trim();
	let word_end = s
		.find(|c: char| !(c.is_ascii_alphabetic() || c == '_'))
		.unwrap_or(s.len());
	let word = (word_end > 0).then(|| {
		let upper = s[..word_end].to_ascii_uppercase();
		upper
			.strip_prefix("SCREEN_")
			.map_or(upper.clone(), str::to_owned)
	});
	let mut rest = s[word_end..].trim_start();
	let (mut n, mut pct) = (0.0, 0.0);
	loop {
		let signs = rest
			.find(|c: char| !(c == '+' || c == '-' || c.is_whitespace()))
			.unwrap_or(rest.len());
		let after_signs = &rest[signs..];
		let digits = after_signs
			.find(|c: char| !(c.is_ascii_digit() || c == '.'))
			.unwrap_or(after_signs.len());
		if digits == 0 || !after_signs.starts_with(|c: char| c.is_ascii_digit()) {
			break;
		}
		let Ok(value) = after_signs[..digits].parse::<f64>() else {
			break;
		};
		let negative = rest[..signs].matches('-').count() % 2 == 1;
		let value = if negative { -value } else { value };
		let mut tail = after_signs[digits..].trim_start();
		if let Some(after) = tail.strip_prefix('%') {
			pct += value;
			tail = after;
		} else {
			n += value;
		}
		rest = tail.trim_start();
	}
	let px = rest
		.strip_prefix(':')
		.map(str::trim_start)
		.and_then(|tail| {
			let end = tail
				.char_indices()
				.find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && matches!(c, '-' | '+'))))
				.map_or(tail.len(), |(i, _)| i);
			tail[..end].parse::<f64>().ok()
		})
		.unwrap_or(0.0);
	Part { word, n, pct, px }
}

fn screen_pos(loc: &str, view: (i32, i32), tile: (f32, f32), size: (f32, f32)) -> (f32, f32) {
	let mut parts = loc.split(',').take(2).map(parse_part);
	let mut a = parts.next().unwrap_or(Part {
		word: None,
		n: 0.0,
		pct: 0.0,
		px: 0.0,
	});
	let b = parts.next();
	let combined = |word: &str| match word {
		"TOPLEFT" => Some(("LEFT", "TOP")),
		"TOPRIGHT" => Some(("RIGHT", "TOP")),
		"BOTTOMLEFT" => Some(("LEFT", "BOTTOM")),
		"BOTTOMRIGHT" => Some(("RIGHT", "BOTTOM")),
		"NORTHWEST" => Some(("WEST", "NORTH")),
		"NORTHEAST" => Some(("EAST", "NORTH")),
		"SOUTHWEST" => Some(("WEST", "SOUTH")),
		"SOUTHEAST" => Some(("EAST", "SOUTH")),
		"CENTER" => Some(("CENTER", "CENTER")),
		"MIDDLE" => Some(("MIDDLE", "MIDDLE")),
		_ => None,
	};
	let mut b = match b {
		Some(b) => b,
		None => match a.word.as_deref().and_then(combined) {
			Some((x, y)) => {
				let b = Part {
					word: Some(y.to_owned()),
					..a
				};
				a = Part {
					word: Some(x.to_owned()),
					n: b.n,
					pct: b.pct,
					px: b.px,
				};
				b
			}
			None => Part {
				word: None,
				n: 1.0,
				pct: 0.0,
				px: 0.0,
			},
		},
	};
	let is = |part: &Part, words: &[&str]| part.word.as_deref().is_some_and(|w| words.contains(&w));
	if is(&a, &["NORTH", "SOUTH", "TOP", "BOTTOM"]) || is(&b, &["EAST", "WEST", "LEFT", "RIGHT"]) {
		std::mem::swap(&mut a, &mut b);
	}
	let axis = |t: &Part, size: f64, s: f64, icon: f64| {
		let m = size * s;
		let edge = match t.word.as_deref() {
			Some("LEFT" | "BOTTOM") => Some(0.0),
			Some("RIGHT" | "TOP") => Some(m - icon),
			Some("MIDDLE") => Some((m - icon) / 2.0),
			_ => None,
		};
		if let Some(edge) = edge {
			return edge + t.n * s + t.pct / 100.0 * (m - icon) + t.px;
		}
		let tile = match t.word.as_deref() {
			Some(word) => {
				let base = match word {
					"WEST" | "SOUTH" => 1.0,
					"EAST" | "NORTH" => size,
					"CENTER" => (size + 1.0) / 2.0,
					_ => 1.0,
				};
				base + t.n
			}
			None if t.n == 0.0 => 1.0,
			None => t.n,
		};
		(tile - 1.0) * s + t.pct / 100.0 * (size - 1.0) * s + t.px
	};
	let x = axis(&a, f64::from(view.0), f64::from(tile.0), f64::from(size.0)).floor();
	let y = axis(&b, f64::from(view.1), f64::from(tile.1), f64::from(size.1)).floor();
	(x as f32, y as f32)
}

fn split_to(loc: &str) -> Vec<&str> {
	let lower = loc.to_ascii_lowercase();
	let mut parts = Vec::new();
	let mut from = 0;
	let bytes = lower.as_bytes();
	let mut i = 0;
	while i + 2 < bytes.len() {
		if bytes[i].is_ascii_whitespace() && bytes[i + 1..i + 3].eq_ignore_ascii_case(b"to") {
			let mut end = i + 3;
			if end < bytes.len() && bytes[end].is_ascii_whitespace() {
				while end < bytes.len() && bytes[end].is_ascii_whitespace() {
					end += 1;
				}
				let mut start = i;
				while start > from && bytes[start - 1].is_ascii_whitespace() {
					start -= 1;
				}
				parts.push(&loc[from..start]);
				from = end;
				i = end;
				continue;
			}
		}
		i += 1;
	}
	parts.push(&loc[from..]);
	parts
}

pub fn screen_cells(
	loc: &str,
	view: (i32, i32),
	tile: (f32, f32),
	size: (f32, f32),
) -> Vec<(f32, f32)> {
	let ends = split_to(loc);
	let a = screen_pos(ends[0], view, tile, size);
	let Some(end) = ends.get(1) else {
		return vec![a];
	};
	let b = screen_pos(end, view, tile, size);
	let mut out = Vec::new();
	let mut y = a.1.min(b.1);
	while y <= a.1.max(b.1) && out.len() < 4096 {
		let mut x = a.0.min(b.0);
		while x <= a.0.max(b.0) && out.len() < 4096 {
			out.push((x, y));
			x += tile.0;
		}
		y += tile.1;
	}
	out
}

pub fn screen_layout(world: &World, icons: &FastMap<u32, IconSlot>, view: (i32, i32), tile: (f32, f32), map: Option<&str>) -> Option<[i32; 4]> {
	let (mut x0, mut y0, mut x1, mut y1) = if map.is_some() { (i32::MAX, i32::MAX, i32::MIN, i32::MIN) } else { (0, 0, view.0, view.1) };
	let looker = Looker { now: 0.0, clock0: 0.0 };
	let mut sizes = builder(world, icons, &looker, None, &Setup::default(), tile, 0);
	for &(kind, id) in &world.screen {
		let Some(thing) = world.get(kind, id) else { continue };
		let Some(look) = world.app(thing.app) else {
			continue;
		};
		if look.screen_loc.is_empty()
			|| map_of(&look.screen_loc).as_deref() != map
			|| look.appearance_flags() & AF_PLANE_MASTER != 0
		{
			continue;
		}
		let size = if look.appearance_flags() & AF_TILE_BOUND != 0 { tile } else {
			match look.icon.and_then(|id| icons.get(&id)) {
				Some(IconSlot::Ready(sheet)) => (sheet.width as f32, sheet.height as f32),
				_ => tile,
			}
		};
		// stock fits every image cell, not the transformed drawing bounds
		let extent = if map.is_some() { sizes.screen_size(thing, look) } else { size };
		let span = [(extent.0 / tile.0).ceil().max(1.0) as i32, (extent.1 / tile.1).ceil().max(1.0) as i32];
		let loc = strip_pixel_offsets(on_map_loc(&look.screen_loc));
		for (x, y) in screen_cells(&loc, view, tile, size) {
			let (cx, cy) = ((x / tile.0).floor() as i32, (y / tile.1).floor() as i32);
			x0 = x0.min(cx);
			y0 = y0.min(cy);
			x1 = x1.max(cx + span[0]);
			y1 = y1.max(cy + span[1]);
		}
	}
	if map.is_some() {
		return (x0 < x1 && y0 < y1).then_some([x0, y0, x1, y1]);
	}
	(x0 != 0 || y0 != 0 || x1 != view.0 || y1 != view.1).then_some([x0, y0, x1, y1])
}

fn strip_pixel_offsets(loc: &str) -> String {
	let mut out = String::with_capacity(loc.len());
	let mut rest = loc;
	while let Some(at) = rest.find(':') {
		out.push_str(&rest[..at]);
		let tail = rest[at + 1..].trim_start();
		let tail = tail.strip_prefix(['+', '-']).unwrap_or(tail);
		let digits = tail
			.find(|c: char| !c.is_ascii_digit())
			.unwrap_or(tail.len());
		if digits == 0 {
			out.push(':');
			rest = &rest[at + 1..];
			continue;
		}
		rest = &tail[digits..];
	}
	out.push_str(rest);
	out
}

#[cfg(test)]
mod tests {
	use super::*;

	const TILE: (f32, f32) = (32.0, 32.0);
	const VIEW: (i32, i32) = (15, 15);

	fn at(loc: &str) -> (f32, f32) {
		screen_cells(loc, VIEW, TILE, TILE)[0]
	}

	#[test]
	fn plain_tiles_and_pixel_offsets() {
		assert_eq!(at("1,1"), (0.0, 0.0));
		assert_eq!(at("3:5,2:-4"), (69.0, 28.0));
		assert_eq!(at("WEST+1:4, NORTH-2"), (36.0, 384.0));
	}

	#[test]
	fn a_pixel_offset_with_a_plus_counts() {
		assert_eq!(at("CENTER:+173,TOP:-46"), (224.0 + 173.0, 448.0 - 46.0));
		assert_eq!(at("TOP:-147,CENTER:+179"), (224.0 + 179.0, 448.0 - 147.0));
	}

	#[test]
	fn north_or_south_written_first_is_still_the_y() {
		assert_eq!(at("SOUTH:6,CENTER-2:24"), (160.0 + 24.0, 6.0));
	}

	#[test]
	fn signs_multiply() {
		assert_eq!(at("CENTER+-1,CENTER"), (192.0, 224.0));
	}

	#[test]
	fn edge_words_align_the_icon_and_percent_is_of_the_view() {
		let big = |loc| screen_cells(loc, VIEW, TILE, (64.0, 64.0))[0];
		assert_eq!(big("RIGHT,TOP"), (480.0 - 64.0, 480.0 - 64.0));
		assert_eq!(big("TOPLEFT"), (0.0, 416.0));
		assert_eq!(at("WEST+100%,SOUTH"), (448.0, 0.0));
		assert_eq!(at("60%,30%"), (268.0, 134.0));
	}

	#[test]
	fn a_range_fills_every_cell_between() {
		let cells = screen_cells("1,1 to 3,2", VIEW, TILE, TILE);
		assert_eq!(cells.len(), 6);
		assert_eq!(cells[5], (64.0, 32.0));
		assert_eq!(screen_cells("1,1 TO 2,1", VIEW, TILE, TILE).len(), 2);
	}

	#[test]
	fn a_map_control_is_named_only_by_a_word_that_is_no_position() {
		assert_eq!(map_of("map2:1,1"), Some("map2".to_owned()));
		assert_eq!(map_of("CENTER-1:16,SOUTH:5"), None);
		assert_eq!(map_of("WEST:4,NORTH"), None);
		assert_eq!(
			map_of("character_preview_[0x3000123]:1:0,1:0"),
			Some("character_preview_[0x3000123]".to_owned())
		);
		assert_eq!(on_map_loc("map2:1,1"), "1,1");
	}
}
