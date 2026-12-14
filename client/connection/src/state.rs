use std::{collections::BTreeSet, sync::Arc};

use nc_renderer::{
	anim::{AnimRec, MsgStep},
	map_types::MapType,
	particles::Set,
	types::{AtomKind, FastMap, FastSet, NONE, Ref},
	world::{Delta, FlickInfo, ImageInfo, Look, Member, Rect, Thing, ViewInfo},
};
pub use wire::client::{
	model::{Extra, Eye, Field, Holder, Model, Scope, Screen, StatValue, Stats, Verb},
	mouse::Interest,
	now_ms,
};

const IMAGE: u8 = 0x0D;

#[derive(Clone, Default)]
pub struct Atom {
	pub serial: u16,
	pub pos: Option<(u16, u16, u16)>,
	pub next: u32,
	pub dir: u8,
	pub app: u32,
	pub pixel: [i16; 4],
	pub bounds: Option<[u16; 4]>,
	pub step: [i16; 2],
	pub vis: Vec<(u8, u32)>,
	pub app_t: Option<f64>,
	pub flick: Option<FlickInfo>,
	pub particles: Option<Arc<Set>>,
}

#[derive(Clone)]
pub struct Image {
	order: u64,
	pub app: u32,
	pub loc: (u8, u32),
	pub vis: Vec<(u8, u32)>,
}

#[derive(Clone, Copy, Default)]
pub struct Bounds {
	pub map: [u16; 3],
	pub grid: [u16; 2],
	pub view: [u16; 2],
	pub margins: [u16; 4],
}

#[derive(Clone, Copy)]
struct Grid {
	origin: [i16; 2],
	size: [u16; 2],
	z: u16,
}

impl Grid {
	fn contains(self, (x, y, z): (u16, u16, u16)) -> bool {
		let [ox, oy] = self.origin.map(i32::from);
		z == self.z && i32::from(x) >= ox && i32::from(y) >= oy
			&& i32::from(x) < ox + i32::from(self.size[0]) && i32::from(y) < oy + i32::from(self.size[1])
	}
}

#[derive(Default)]
struct Pending {
	apps: Vec<u32>,
	atoms: BTreeSet<(AtomKind, u32)>,
	gone: Vec<(AtomKind, u32)>,
	cells: BTreeSet<u32>,
	turfs: Vec<(u16, u16, u16)>,
	areas: Vec<(u16, u16, u16)>,
	area_apps: BTreeSet<u32>,
	turfs_cleared: bool,
	turf_vis: BTreeSet<u32>,
	anims: BTreeSet<Ref>,
	screen: bool,
	images: bool,
	map: bool,
}

#[derive(Default)]
pub struct State {
	pub stats: Stats,
	pub verbs: FastMap<u32, Verb>,
	pub client_app: Option<u32>,
	pub contents: FastMap<(u8, u32), u32>,
	pub interest: Interest,
	pending: Pending,
	by_cell: FastMap<u32, BTreeSet<(AtomKind, u32)>>,
	last_rect: Option<Rect>,
	last_view: Option<ViewInfo>,
	grid: Option<Grid>,
	pub appearances: FastMap<u32, Arc<Look>>,
	pub extra: FastMap<u32, Extra>,
	pub objs: FastMap<u32, Atom>,
	pub mobs: FastMap<u32, Atom>,
	pub turfs: FastMap<(u16, u16, u16), u32>,
	pub areas: FastMap<(u16, u16, u16), u32>,
	pub area_apps: FastMap<u32, u32>,
	pub turf_vis: FastMap<u32, Vec<(u8, u32)>>,
	pub turf_apps: FastMap<u32, u32>,
	walk: Vec<(u16, u16, u16)>,
	pub screen: Vec<(AtomKind, u32)>,
	pub images: FastMap<u32, Image>,
	image_order: u64,
	early_flicks: FastMap<(AtomKind, u32), FlickInfo>,
	pub anims: FastMap<Ref, Arc<AnimRec>>,
	pub bounds: Bounds,
	pub icon_size: [u16; 2],
	pub map_type: MapType,
	pub tick_ms: [u32; 2],
	pub player: Option<u32>,
	pub eye: Eye,
	pub resources: Vec<(u32, u8)>,
	pub skin: Option<String>,
	stats_dirty: bool,
	verbs_dirty: bool,
}

impl State {
	pub fn take_stats_dirty(&mut self) -> bool {
		std::mem::take(&mut self.stats_dirty)
	}

	pub fn take_verbs_dirty(&mut self) -> bool {
		std::mem::take(&mut self.verbs_dirty)
	}
}

impl Model for State {
	fn eye(&mut self) -> &mut Eye {
		&mut self.eye
	}

	fn stats(&mut self) -> &mut Stats {
		self.stats_dirty = true;
		&mut self.stats
	}

	fn particles(&self, kind: AtomKind, id: u32, serial: u16) -> Option<Arc<Set>> {
		let atom = if kind == AtomKind::Obj { self.objs.get(&id) } else { self.mobs.get(&id) };
		atom.filter(|a| a.serial == serial).and_then(|a| a.particles.clone())
	}

	fn atom(&mut self, kind: AtomKind, id: u32, serial: u16, field: Field) {
		self.set(kind, id, serial, field);
	}

	fn atom_app(&mut self, kind: u8, id: u32, app: u32) {
		let old = self.atom_mut(kind, id).map(|a| a.app);
		let restart = old.is_none_or(|old| self.restarts(old, app));
		if let Some(atom) = self.atom_mut(kind, id) {
			atom.app = app;
			if restart {
				atom.app_t = Some(now_ms());
			}
		}
	}

	fn area(&mut self, area: u32, app: u32) {
		if area != NONE {
			self.area_apps.insert(area, app);
			self.pending.area_apps.insert(area);
		}
	}

	fn contents(&mut self, kind: u8, id: u32, holder: Option<u32>) {
		match holder {
			Some(holder) => self.contents.insert((kind, id), holder),
			None => self.contents.remove(&(kind, id)),
		};
	}

	fn resources(&mut self, list: Vec<(u32, u8)>) {
		self.resources.extend(list);
	}

	fn clear_grid(&mut self) {
		self.turfs.clear();
		self.areas.clear();
		self.grid = None;
		self.pending.turfs_cleared = true;
	}

	fn turf_grid(&mut self, (x0, y0, z): (u16, u16, u16), full: bool) -> usize {
		let grid = Grid { origin: [x0 as i16, y0 as i16], size: self.bounds.grid, z };
		self.turfs.retain(|&tile, _| grid.contains(tile));
		self.walk = self.grid_tiles(x0, y0, z, !full);
		self.grid = Some(grid);
		self.pending.map = true;
		self.bounds.map[2] = self.bounds.map[2].max(z + 1);
		self.walk.len()
	}

	fn turfs(&mut self, ids: Vec<u32>) {
		for (&tile, id) in self.walk.iter().zip(ids) {
			self.turfs.insert(tile, id);
			self.pending.turfs.push(tile);
		}
	}

	fn walked(&self) -> usize {
		self.walk.len()
	}

	fn areas(&mut self, ids: Vec<u32>) {
		for (tile, id) in std::mem::take(&mut self.walk).into_iter().zip(ids) {
			self.areas.insert(tile, id);
			self.pending.areas.push(tile);
		}
	}

	fn turf_changes(&mut self, turfs: Vec<u32>, apps: Vec<u32>, areas: Vec<u32>) {
		for ((turf, app), area) in turfs.into_iter().zip(apps).zip(areas) {
			if let Some(tile) = self.tile_of(turf) {
				self.turfs.insert(tile, app);
				self.areas.insert(tile, area);
				self.pending.areas.push(tile);
				self.pending.turfs.push(tile);
			}
		}
	}

	fn appearance(&mut self, id: u32, look: Look, extra: Extra) {
		self.appearances.insert(id, Arc::new(look));
		self.extra.insert(id, extra);
		if self.client_app == Some(id) || self.player.and_then(|p| self.mobs.get(&p)).is_some_and(|m| m.app == id) {
			self.verbs_dirty = true;
		}
		self.pending.apps.push(id);
	}

	fn image(&mut self, id: u32, app: u32, loc: (u8, u32), vis: Vec<(u8, u32)>, added: bool) {
		let order = match self.images.get(&id) {
			Some(image) if !added && image.order != 0 => image.order,
			_ => {
				self.image_order += 1;
				self.image_order
			}
		};
		self.images.insert(id, Image { order, app, loc, vis });
		self.pending.images = true;
	}

	fn images_gone(&mut self, ids: Vec<u32>) {
		for id in ids {
			self.images.remove(&id);
			self.drop_anim(Ref { tag: IMAGE, id });
		}
		self.pending.images = true;
	}

	fn vis(&mut self, holder: Holder, list: Vec<(u8, u32)>) {
		match holder {
			Holder::Turf(tile, app) => {
				let cell = self.cell(tile);
				if app == NONE && list.is_empty() {
					self.turf_apps.remove(&cell);
				} else {
					self.turf_apps.insert(cell, app);
				}
				self.turf_vis.insert(cell, list);
				self.pending.turf_vis.insert(cell);
			}
			Holder::Image(id) => {
				self.images.entry(id).or_insert(Image { order: 0, app: NONE, loc: (0, 0), vis: Vec::new() }).vis = list;
				self.pending.images = true;
			}
			Holder::Atom(kind, id) => {
				let serial = if kind == AtomKind::Obj { self.objs.get(&id) } else { self.mobs.get(&id) }.map_or(0, |a| a.serial);
				self.set(kind, id, serial, Field::Vis(list));
			}
		}
	}

	fn verb(&mut self, id: u32, verb: Verb) {
		self.verbs.insert(id, verb);
		self.verbs_dirty = true;
	}

	fn ticks(&mut self, ms: [u32; 2]) {
		self.tick_ms = ms;
	}

	fn client_app(&mut self, app: u32) {
		if self.client_app != Some(app) {
			self.client_app = Some(app);
			self.verbs_dirty = true;
		}
	}

	fn interest(&mut self, interest: Interest) {
		self.interest = interest;
	}

	fn bounds(&mut self, [mx, my]: [u16; 2], grid: [u16; 2], view: [u16; 2], margins: [u16; 4]) {
		self.bounds = Bounds { map: [mx, my, self.bounds.map[2]], grid, view, margins };
		self.clear_grid();
		self.pending.map = true;
	}

	fn icons(&mut self, size: [u16; 2], map_format: u16) {
		self.icon_size = size;
		self.map_type = MapType::from_format(map_format);
		self.pending.map = true;
	}

	fn flick(&mut self, kind: u8, id: u32, flick: FlickInfo) {
		let key = match kind {
			2 => (AtomKind::Obj, id),
			3 => (AtomKind::Mob, id),
			_ => return,
		};
		match self.atom_mut(kind, id) {
			Some(atom) => atom.flick = Some(flick),
			None => {
				self.early_flicks.insert(key, flick);
			}
		}
	}

	fn player(&mut self, id: u32) {
		if self.player != Some(id) {
			self.player = Some(id);
			self.verbs_dirty = true;
		}
	}

	fn screen(&mut self, edits: Vec<Screen>) {
		self.pending.screen = true;
		for edit in edits {
			match edit {
				Screen::Cut(at, n) => {
					let end = at.saturating_add(n).min(self.screen.len());
					self.screen.drain(at.min(end)..end);
				}
				Screen::Add(kind, id) => self.screen.push((kind, id)),
			}
		}
	}

	fn skin(&mut self, text: String) {
		self.skin = Some(text);
	}

	fn animation(&mut self, target: Ref, t0: f64, append: bool, mut steps: Vec<MsgStep>) {
		if steps.is_empty() {
			self.drop_anim(target);
			return;
		}
		self.pending.anims.insert(target);
		let now = now_ms();
		let rec = match self.anims.get(&target) {
			Some(old) if append => {
				let shift = ((now - old.t) / 100.0) as f32;
				for step in &mut steps {
					step.delay = step.delay.map(|d| d + f64::from(shift));
				}
				AnimRec::new(old.t, old.t0, old.steps.iter().cloned().chain(steps).collect())
			}
			_ => AnimRec::new(now, t0, steps),
		};
		self.anims.insert(target, Arc::new(rec));
	}
}

impl State {
	pub fn new() -> Self {
		Self { icon_size: [32, 32], tick_ms: [100, 100], ..Self::default() }
	}

	pub(crate) fn grid_z(&self) -> Option<u16> {
		self.grid.as_ref().map(|g| g.z)
	}

	fn drop_anim(&mut self, target: Ref) {
		if self.anims.remove(&target).is_some() {
			self.pending.anims.insert(target);
		}
	}

	fn restarts(&self, old: u32, new: u32) -> bool {
		match (self.appearances.get(&old), self.appearances.get(&new)) {
			(Some(a), Some(b)) => a.icon != b.icon || a.icon_state != b.icon_state,
			_ => true,
		}
	}

	fn atom_mut(&mut self, kind: u8, id: u32) -> Option<&mut Atom> {
		let kind = match kind {
			2 => AtomKind::Obj,
			3 => AtomKind::Mob,
			_ => return None,
		};
		self.pending.atoms.insert((kind, id));
		match kind {
			AtomKind::Obj => self.objs.get_mut(&id),
			AtomKind::Mob => self.mobs.get_mut(&id),
		}
	}

	fn place(&mut self, key: (AtomKind, u32), from: Option<(u16, u16, u16)>, to: Option<(u16, u16, u16)>) {
		if from == to {
			return;
		}
		if let Some(p) = from {
			let c = self.cell(p);
			if let Some(set) = self.by_cell.get_mut(&c) {
				set.remove(&key);
			}
			self.pending.cells.insert(c);
		}
		if let Some(p) = to {
			let c = self.cell(p);
			self.by_cell.entry(c).or_default().insert(key);
			self.pending.cells.insert(c);
		}
	}

	fn set(&mut self, kind: AtomKind, id: u32, serial: u16, field: Field) {
		let key = (kind, id);
		let target = Ref::atom(kind, id);
		let restart = match &field {
			Field::App(app) => {
				let old = if kind == AtomKind::Obj { self.objs.get(&id) } else { self.mobs.get(&id) }.map(|a| a.app);
				old.is_none_or(|old| self.restarts(old, *app))
			}
			_ => false,
		};
		let list = if kind == AtomKind::Obj { &mut self.objs } else { &mut self.mobs };
		if let Field::Gone = field {
			if let Some(atom) = list.remove(&id) {
				self.place(key, atom.pos, None);
			}
			self.drop_anim(target);
			self.pending.atoms.remove(&key);
			self.pending.gone.push(key);
			return;
		}
		let atom = list.entry(id).or_default();
		let fresh = atom.serial != serial;
		let old_pos = atom.pos;
		if fresh {
			*atom = Atom { serial, flick: self.early_flicks.remove(&key), ..Atom::default() };
		}
		let mut moved = None;
		let mut reordered = fresh;
		let mut app_changed = fresh;
		match field {
			Field::Pos(p) => {
				atom.pos = p;
				moved = Some(p);
			}
			Field::Next(next) => {
				if atom.next != next {
					atom.next = next;
					reordered = true;
				}
			}
			Field::Dir(dir) => atom.dir = dir,
			Field::App(app) if app != atom.app => {
				atom.app = app;
				app_changed = true;
				if restart || fresh {
					atom.app_t = Some(now_ms());
				}
			}
			Field::Pixel(p) => atom.pixel = p,
			Field::Bounds(b) => atom.bounds = Some(b),
			Field::Step(s) => atom.step = s,
			Field::Vis(v) => atom.vis = v,
			Field::Particles(v) => atom.particles = v,
			_ => {}
		}
		if app_changed && kind == AtomKind::Mob && self.player == Some(id) {
			self.verbs_dirty = true;
		}
		if reordered && let Some(pos) = atom.pos {
			self.pending.cells.insert(self.cell(pos));
		}
		if fresh {
			self.drop_anim(target);
		}
		let to = if fresh { moved.flatten() } else { moved.unwrap_or(old_pos) };
		self.place(key, old_pos, to);
		self.pending.atoms.insert(key);
	}

	fn grid_tiles(&self, x0: u16, y0: u16, z: u16, skip_old: bool) -> Vec<(u16, u16, u16)> {
		let [gw, gh] = self.bounds.grid.map(i32::from);
		let [mx, my, _] = self.bounds.map.map(i32::from);
		let (x0, y0) = (i32::from(x0 as i16), i32::from(y0 as i16));
		let mut out = Vec::new();
		for y in y0..y0 + gh {
			for x in x0..x0 + gw {
				if x < 0 || y < 0 || x >= mx || y >= my || (skip_old && self.grid.is_some_and(|g| g.contains((x as u16, y as u16, z)))) {
					continue;
				}
				out.push((x as u16, y as u16, z));
			}
		}
		out
	}

	pub(crate) fn tile_of(&self, number: u32) -> Option<(u16, u16, u16)> {
		let [mx, my, _] = self.bounds.map.map(u32::from);
		(mx > 0 && my > 0).then(|| ((number % mx) as u16, (number / mx % my) as u16, (number / (mx * my)) as u16))
	}

	fn cell(&self, (x, y, z): (u16, u16, u16)) -> u32 {
		let [mx, my, _] = self.bounds.map.map(u32::from);
		u32::from(x) + mx * (u32::from(y) + my * u32::from(z))
	}

	fn member(&self, (kind, id): (u8, u32)) -> Option<Member> {
		match kind {
			2 => Some(Member::Atom(AtomKind::Obj, id)),
			3 => Some(Member::Atom(AtomKind::Mob, id)),
			1 => self.tile_of(id).map(|(x, y, z)| Member::Turf { cell: id, x: x.into(), y: y.into(), z: z.into() }),
			_ => None,
		}
	}

	fn thing(&self, kind: AtomKind, id: u32) -> Option<Thing> {
		let a = if kind == AtomKind::Obj { self.objs.get(&id) } else { self.mobs.get(&id) }?;
		Some(Thing {
			kind,
			id,
			app: a.app,
			dir: a.dir,
			pixel: a.pixel.map(i32::from),
			step: a.step.map(f32::from),
			bounds: a.bounds.map(|b| b.map(i32::from)),
			app_t: a.app_t,
			tile: a.pos.map(|(x, y, z)| (x.into(), y.into(), z.into())),
			vis: a.vis.iter().filter_map(|&m| self.member(m)).collect(),
			flick: a.flick.clone(),
			particles: a.particles.clone(),
			glide: None,
		})
	}

	fn on_cell(&self, cell: u32) -> Vec<(AtomKind, u32)> {
		let Some(set) = self.by_cell.get(&cell) else { return Vec::new() };
		let mut out = Vec::new();
		for (kind, list) in [(AtomKind::Obj, &self.objs), (AtomKind::Mob, &self.mobs)] {
			let items: Vec<(u32, &Atom)> =
				set.iter().filter(|(k, _)| *k == kind).filter_map(|&(_, id)| Some((id, list.get(&id)?))).collect();
			out.extend(chain(&items).into_iter().map(|id| (kind, id)));
		}
		out
	}

	fn images(&self) -> Vec<ImageInfo> {
		let mut images: Vec<_> = self.images.iter().collect();
		images.sort_unstable_by_key(|(_, image)| image.order);
		images
			.into_iter()
			.filter_map(|(&id, image)| {
				let loc = match image.loc {
					(1, id) => Member::Atom(AtomKind::Obj, id),
					(2, id) => Member::Atom(AtomKind::Mob, id),
					(7, n) => self.member((1, n))?,
					_ => return None,
				};
				Some(ImageInfo { id, app: image.app, loc, vis: image.vis.iter().filter_map(|&m| self.member(m)).collect() })
			})
			.collect()
	}

	pub fn add_particles(&mut self, target: Ref, count: f64) {
		if !count.is_finite() { return; }
		if let Some(atom) = self.atom_mut(target.tag, target.id)
			&& let Some(set) = &mut atom.particles
		{
			Arc::make_mut(set).added += count;
		}
	}

	pub fn take_delta(&mut self) -> Delta {
		nc_tracy::zone!("State::take_delta");
		let pending = std::mem::take(&mut self.pending);
		let now = now_ms();
		self.early_flicks.retain(|_, flick| now - flick.t < 1000.0);
		let [mx, my, mz] = self.bounds.map.map(u32::from);
		let mut delta = Delta {
			time_ms: now_ms(),
			map: pending.map.then_some((mx, my, mz.max(1))),
			map_type: pending.map.then_some(self.map_type),
			client_app: Some(self.client_app),
			appearances: pending.apps.iter().filter_map(|id| Some((*id, self.appearances.get(id)?.clone()))).collect(),
			cells: pending
				.turfs
				.iter()
				.filter_map(|&t| Some((self.cell(t), *self.turfs.get(&t)?)))
				.collect(),
			areas: pending.areas.iter().filter_map(|&t| Some((self.cell(t), *self.areas.get(&t)?))).collect(),
			area_apps: pending.area_apps.iter().filter_map(|&id| Some((id, *self.area_apps.get(&id)?))).collect(),
			cells_cleared: pending.turfs_cleared,
			turf_apps: pending.turf_vis.iter().map(|&cell| (cell, self.turf_apps.get(&cell).copied())).collect(),
			turf_vis: pending
				.turf_vis
				.iter()
				.map(|&c| (c, self.turf_vis.get(&c).map_or_else(Vec::new, |l| l.iter().filter_map(|&m| self.member(m)).collect())))
				.collect(),
			things: pending.atoms.iter().filter_map(|&(k, id)| self.thing(k, id)).collect(),
			gone: pending.gone,
			on_cell: pending.cells.iter().map(|&c| (c, self.on_cell(c))).collect(),
			anims: pending.anims.iter().map(|&t| (t, self.anims.get(&t).cloned())).collect(),
			screen: pending.screen.then(|| self.screen.clone()),
			images: pending.images.then(|| self.images()),
			..Delta::default()
		};
		let (rect, view) = self.view();
		if self.last_rect != Some(rect) {
			self.last_rect = Some(rect);
			delta.rect = Some(rect);
		}
		if self.last_view != view {
			self.last_view = view.clone();
			delta.view = Some(view);
		}
		delta
	}

	fn view(&self) -> (Rect, Option<ViewInfo>) {
		let [mx, my, _] = self.bounds.map.map(u32::from);
		let player = self.player.and_then(|id| self.mobs.get(&id).map(|m| (id, m)));
		let z = match self.eye.target {
			Some((k, id)) if !self.eye.own => match k {
				2 => self.objs.get(&id),
				3 => self.mobs.get(&id),
				_ => None,
			}
			.and_then(|a| a.pos)
			.map(|p| p.2),
			_ => player.and_then(|(_, m)| m.pos).map(|p| p.2),
		}
		.or_else(|| self.grid_z())
		.unwrap_or(0);
		let [vw, vh] = self.bounds.view.map(u32::from);
		let [ml, mb, mr, mt] = self.bounds.margins.map(u32::from);
		let [cx, cy] = self.eye.center.map(u32::from);
		let rect = Rect {
			x0: cx.saturating_sub(vw / 2 + ml),
			y0: cy.saturating_sub(vh / 2 + mb),
			x1: (cx + vw / 2 + mr).min(mx.saturating_sub(1)),
			y1: (cy + vh / 2 + mt).min(my.saturating_sub(1)),
			z: u32::from(z),
		};
		let eye = match (self.eye.own, self.eye.target, self.player) {
			(false, Some((k, id)), _) => Ref { tag: k, id },
			(_, _, Some(id)) => Ref::atom(AtomKind::Mob, id),
			_ => Ref { tag: 0, id: 0 },
		};
		let view = self.player.map(|mob| ViewInfo {
			mob,
			eye,
			virtual_eye: eye,
			virtual_eye_tile: Some((cx, cy, u32::from(z))),
			size: self.bounds.view,
			margins: self.bounds.margins,
			pixel: self.eye.pixel,
			flags: self.eye.flags,
			glide: self.eye.glide,
			perspective: u8::from(self.interest.perspective()),
			sight: self.eye.sight as u16,
			see_invisible: self.eye.see_invisible,
		});
		(rect, view)
	}
}

fn chain(items: &[(u32, &Atom)]) -> Vec<u32> {
	match items {
		[] => return Vec::new(),
		[(id, _)] => return vec![*id],
		[(a, aa), (b, ba)] => {
			return if ba.next == *a && aa.next != *b { vec![*b, *a] } else { vec![*a, *b] };
		}
		_ => {}
	}
	let ids: FastSet<u32> = items.iter().map(|(id, _)| *id).collect();
	let named: FastSet<u32> = items.iter().map(|(_, a)| a.next).filter(|n| ids.contains(n)).collect();
	let next: FastMap<u32, u32> = items.iter().map(|(id, a)| (*id, a.next)).collect();
	let mut out = Vec::with_capacity(items.len());
	let mut seen = FastSet::default();
	for &(head, _) in items.iter().filter(|(id, _)| !named.contains(id)) {
		let mut at = Some(head);
		while let Some(id) = at.filter(|id| ids.contains(id) && seen.insert(*id)) {
			out.push(id);
			at = next.get(&id).copied();
		}
	}
	out.extend(items.iter().map(|(id, _)| *id).filter(|id| !seen.contains(id)));
	out
}
