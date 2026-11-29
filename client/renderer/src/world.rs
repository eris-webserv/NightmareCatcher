use std::{collections::BTreeSet, sync::Arc};

use crate::{
	anim::AnimRec,
	glide::Glide,
	map_types::MapType,
	types::{AtomKind, FastMap, Filter, NONE, Ref},
};

const DIR_SET: u64 = 0x200;
const OVERRIDE: u64 = 0x40000;
pub const OPAQUE: u64 = 0x1;
pub const WHITE: u32 = 0xFFFF_FFFF;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
	pub x0: u32,
	pub y0: u32,
	pub x1: u32,
	pub y1: u32,
	pub z: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
	pub name: Arc<str>,
	pub icon: Option<u32>,
	pub icon_state: Arc<str>,
	pub maptext: Arc<str>,
	pub maptext_box: [i16; 4],
	pub dir: u8,
	pub flags: u64,
	pub layer: f32,
	pub plane: i32,
	pub overlays: Arc<[u32]>,
	pub underlays: Arc<[u32]>,
	pub screen_loc: Arc<str>,
	pub invisibility: i32,
	// 0xAABBGGRR, yes really
	pub rgba: u32,
	pub cm: Option<[f32; 20]>,
	pub offset: [i32; 4],
	pub icon_wz: [i32; 2],
	pub transform: Option<[f32; 6]>,
	pub blend_mode: u8,
	pub glide_size: f32,
	pub render_source: Option<Arc<str>>,
	pub render_target: Option<Arc<str>>,
	pub filters: Arc<[Filter]>,
	pub vis_flags: u16,
}

impl Look {
	pub fn appearance_flags(&self) -> u32 {
		((self.flags as u32) >> 21) | (((self.flags >> 32) as u32) << 11)
	}

	pub fn dir_set(&self) -> bool {
		self.flags & DIR_SET != 0
	}

	pub fn overrides(&self) -> bool {
		self.flags & OVERRIDE != 0
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Member {
	Atom(AtomKind, u32),
	Turf { cell: u32, x: u32, y: u32, z: u32 },
}

#[derive(Clone, Debug)]
pub struct FlickInfo {
	pub state: Arc<str>,
	pub icon: Option<u32>,
	pub t: f64,
}

#[derive(Clone, Debug)]
pub struct Thing {
	pub kind: AtomKind,
	pub id: u32,
	pub app: u32,
	pub dir: u8,
	pub pixel: [i32; 4],
	pub step: [f32; 2],
	pub bounds: Option<[i32; 4]>,
	pub app_t: Option<f64>,
	pub tile: Option<(u32, u32, u32)>,
	pub vis: Vec<Member>,
	pub flick: Option<FlickInfo>,
	pub glide: Option<Glide>,
	pub particles: Option<Arc<crate::particles::Set>>,
}

impl Thing {
	pub fn cardinal(&self) -> Option<u8> {
		(self.dir != 0 && self.dir & (self.dir - 1) == 0).then_some(self.dir)
	}
}

#[derive(Clone, Debug)]
pub struct ImageInfo {
	pub id: u32,
	pub app: u32,
	pub loc: Member,
	pub vis: Vec<Member>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ViewInfo {
	pub mob: u32,
	pub eye: Ref,
	pub virtual_eye: Ref,
	pub virtual_eye_tile: Option<(u32, u32, u32)>,
	pub size: [u16; 2],
	pub margins: [u16; 4],
	pub pixel: [i16; 4],
	pub flags: u64,
	pub glide: [f32; 2],
	pub perspective: u8,
	pub sight: u16,
	pub see_invisible: u8,
}

#[derive(Default)]
pub struct World {
	pub time_ms: f64,
	pub map: (u32, u32, u32),
	pub map_type: MapType,
	pub rect: Rect,
	pub appearances: FastMap<u32, Arc<Look>>,
	pub client_app: Option<u32>,
	pub cells: FastMap<u32, u32>,
	pub areas: FastMap<u32, u32>,
	pub area_apps: FastMap<u32, u32>,
	pub turf_vis: FastMap<u32, Vec<Member>>,
	pub turf_apps: FastMap<u32, u32>,
	pub objs: FastMap<u32, Thing>,
	pub mobs: FastMap<u32, Thing>,
	pub on_cell: FastMap<u32, Vec<(AtomKind, u32)>>,
	pub images: Vec<ImageInfo>,
	pub images_on: FastMap<(AtomKind, u32), Vec<usize>>,
	pub turf_images: FastMap<u32, Vec<usize>>,
	pub anims: FastMap<Ref, Arc<AnimRec>>,
	pub screen: Vec<(AtomKind, u32)>,
	pub view: Option<ViewInfo>,
	pub camera: Option<Glide>,
	pub icons: BTreeSet<u32>,
}

#[derive(Default)]
pub struct Delta {
	pub time_ms: f64,
	pub map: Option<(u32, u32, u32)>,
	pub map_type: Option<MapType>,
	pub rect: Option<Rect>,
	pub view: Option<Option<ViewInfo>>,
	pub appearances: Vec<(u32, Arc<Look>)>,
	pub client_app: Option<Option<u32>>,
	pub cells: Vec<(u32, u32)>,
	pub areas: Vec<(u32, u32)>,
	pub area_apps: Vec<(u32, u32)>,
	pub cells_cleared: bool,
	pub turf_vis: Vec<(u32, Vec<Member>)>,
	pub turf_apps: Vec<(u32, Option<u32>)>,
	pub things: Vec<Thing>,
	pub gone: Vec<(AtomKind, u32)>,
	pub on_cell: Vec<(u32, Vec<(AtomKind, u32)>)>,
	pub anims: Vec<(Ref, Option<Arc<AnimRec>>)>,
	pub screen: Option<Vec<(AtomKind, u32)>>,
	pub images: Option<Vec<ImageInfo>>,
}

impl World {
	pub fn apply(&mut self, delta: Delta, tile: f32, tick_ms: f64) -> bool {
		nc_tracy::zone!("World::apply");
		let changed = delta.map.is_some() || delta.map_type.is_some() || delta.rect.is_some() || delta.view.is_some()
			|| delta.client_app.is_some_and(|app| app != self.client_app)
			|| delta.cells_cleared || delta.screen.is_some() || delta.images.is_some()
			|| !delta.appearances.is_empty() || !delta.cells.is_empty() || !delta.areas.is_empty()
			|| !delta.area_apps.is_empty() || !delta.turf_vis.is_empty() || !delta.turf_apps.is_empty()
			|| !delta.things.is_empty() || !delta.gone.is_empty() || !delta.on_cell.is_empty() || !delta.anims.is_empty();
		self.time_ms = delta.time_ms;
		if let Some(map) = delta.map {
			self.map = map;
		}
		if let Some(map_type) = delta.map_type {
			self.map_type = map_type;
		}
		if let Some(rect) = delta.rect {
			self.rect = rect;
		}
		if let Some(view) = delta.view {
			let from = self.view.as_ref().and_then(|v| v.virtual_eye_tile);
			if let (Some((fx, fy, fz)), Some(v)) = (from, &view)
				&& let Some((tx, ty, tz)) = v.virtual_eye_tile
				&& (fx, fy) != (tx, ty)
			{
				let d = [fx as i32 - tx as i32, fy as i32 - ty as i32];
				self.camera = (fz == tz && d[0].abs() <= 1 && d[1].abs() <= 1)
					.then(|| crate::glide::camera_move(self.camera.as_ref(), d, v.flags, v.glide, delta.time_ms, tile, tick_ms))
					.flatten();
			}
			self.view = view;
		}
		if let Some(app) = delta.client_app { self.client_app = app; }
		for (id, look) in delta.appearances {
			if let Some(icon) = look.icon {
				self.icons.insert(icon);
			}
			self.appearances.insert(id, look);
		}
		if delta.cells_cleared {
			self.cells.clear();
			self.areas.clear();
		}
		self.cells.extend(delta.cells);
		self.areas.extend(delta.areas);
		self.area_apps.extend(delta.area_apps);
		for (cell, app) in delta.turf_apps {
			if let Some(app) = app { self.turf_apps.insert(cell, app); } else { self.turf_apps.remove(&cell); }
		}
		self.turf_vis.extend(delta.turf_vis);
		for (kind, id) in delta.gone {
			match kind {
				AtomKind::Obj => self.objs.remove(&id),
				AtomKind::Mob => self.mobs.remove(&id),
			};
		}
		for mut thing in delta.things {
			if let Some(set) = &thing.particles {
				self.icons.extend(set.icons());
			}
			if let Some(before) = self.get(thing.kind, thing.id) {
				thing.glide = crate::glide::moved(self, before, &thing, delta.time_ms, tile, tick_ms);
			}
			match thing.kind {
				AtomKind::Obj => self.objs.insert(thing.id, thing),
				AtomKind::Mob => self.mobs.insert(thing.id, thing),
			};
		}
		for (cell, list) in delta.on_cell {
			if list.is_empty() {
				self.on_cell.remove(&cell);
			} else {
				self.on_cell.insert(cell, list);
			}
		}
		for (target, rec) in delta.anims {
			match rec {
				Some(rec) => self.anims.insert(target, rec),
				None => self.anims.remove(&target),
			};
		}
		if let Some(screen) = delta.screen {
			self.screen = screen;
		}
		if let Some(images) = delta.images {
			self.images_on.clear();
			self.turf_images.clear();
			for (index, image) in images.iter().enumerate() {
				match image.loc {
					Member::Atom(kind, id) => self.images_on.entry((kind, id)).or_default().push(index),
					Member::Turf { cell, .. } => self.turf_images.entry(cell).or_default().push(index),
				}
			}
			self.images = images;
		}
		changed
	}

	pub fn get(&self, kind: AtomKind, id: u32) -> Option<&Thing> {
		match kind {
			AtomKind::Obj => self.objs.get(&id),
			AtomKind::Mob => self.mobs.get(&id),
		}
	}

	pub fn get_mut(&mut self, kind: AtomKind, id: u32) -> Option<&mut Thing> {
		match kind {
			AtomKind::Obj => self.objs.get_mut(&id),
			AtomKind::Mob => self.mobs.get_mut(&id),
		}
	}

	pub fn app(&self, id: u32) -> Option<&Arc<Look>> {
		self.appearances.get(&id)
	}

	pub fn cell(&self, x: u32, y: u32, z: u32) -> u32 {
		x + self.map.0 * (y + self.map.1 * z)
	}

	pub fn turf_at(&self, x: u32, y: u32, z: u32) -> Option<u32> {
		let cell = self.cell(x, y, z);
		self.turf_apps.get(&cell).or_else(|| self.cells.get(&cell)).copied().filter(|&app| app != NONE)
	}

	pub fn name_of(&self, member: Member) -> Arc<str> {
		let (app, images) = match member {
			Member::Atom(kind, id) => (self.get(kind, id).map(|t| t.app), self.images_on.get(&(kind, id))),
			Member::Turf { cell, .. } => (self.cells.get(&cell).copied(), self.turf_images.get(&cell)),
		};
		images.into_iter().flatten().filter_map(|&i| self.app(self.images[i].app))
			.find(|a| a.overrides() && !a.name.is_empty())
			.or_else(|| app.and_then(|id| self.app(id)))
			.map_or_else(|| Arc::from(""), |a| a.name.clone())
	}

	pub fn view_size(&self) -> (i32, i32) {
		match &self.view {
			Some(view) => (i32::from(view.size[0]), i32::from(view.size[1])),
			None => ((self.rect.x1 - self.rect.x0 + 1) as i32, (self.rect.y1 - self.rect.y0 + 1) as i32),
		}
	}

	pub fn things(&self) -> impl Iterator<Item = &Thing> {
		self.objs.values().chain(self.mobs.values())
	}
}
