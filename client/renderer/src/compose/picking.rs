use super::*;
use crate::types::{FastSet, NONE};

const PASS_MOUSE: u32 = 1024;
type Transform = [f32; 6];
const IDENTITY: Transform = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

fn opacity(flags: u64) -> u8 {
	match (flags >> 12) & 3 { 1 => 2, 3 => 0, _ => 1 }
}

fn point([x, y]: [f32; 2], t: &Transform) -> [f32; 2] {
	[t[0] * x + t[1] * y + t[2], t[3] * x + t[4] * y + t[5]]
}

fn geometry(at: [f32; 2], size: [f32; 2], transforms: &Transform) -> ([f32; 2], [f32; 2], [f32; 2]) {
	let o = point(at, transforms);
	let a = point([at[0] + size[0], at[1]], transforms);
	let b = point([at[0], at[1] + size[1]], transforms);
	(o, [a[0] - o[0], a[1] - o[1]], [b[0] - o[0], b[1] - o[1]])
}

impl<'a> Walk<'a, '_> {
	fn pick_cell(&mut self, e: &Entry, entry: Option<usize>) -> Option<Cell<'a>> {
		let ResolvedCell { sheet, state, index } = self.resolve_cell(e, entry)?;
		Some(Cell { layer: 0, rect: [0.0; 4], w: sheet.width as f32, h: sheet.height as f32, sheet, state, index })
	}

	fn pick_props(&self, e: &Entry) -> Option<(Member, u32, u64)> {
		let (atom, app) = e.src.atom?;
		let look = self.env.world.app(app)?;
		(!e.cover && (!look.name.is_empty() || e.src.screen || e.src.vis) && opacity(look.flags) != 0).then_some((atom, app, look.flags))
	}

	fn pick_frame(&self, e: &Entry) -> ([f32; 2], [f32; 2]) {
		if e.pm {
			let v = self.env.view;
			([v[0], v[1]], [v[2] - v[0], v[3] - v[1]])
		} else {
			let (w, h) = self.size_of(e);
			(self.pos(e), [w, h])
		}
	}

	fn pick_transform(&self, e: &Entry, parent: &Transform) -> Transform {
		let Some(mut t) = e.transform else { return *parent };
		let (at, [w, h]) = self.pick_frame(e);
		let [cx, cy] = [at[0] + w / 2.0, at[1] + h / 2.0];
		t[2] += cx - t[0] * cx - t[1] * cy;
		t[5] += cy - t[3] * cx - t[4] * cy;
		crate::drawlist::tx_compose(&t, parent)
	}

	fn pick_shape(&mut self, index: usize, e: &Entry, transforms: &Transform, owner: &Entry, force_pixels: bool, mask_source: bool) -> Option<Pick> {
		let (atom, app, flags) = if mask_source {
			let (atom, app) = owner.src.atom.unwrap_or((Member::Turf { cell: 0, x: 0, y: 0, z: 0 }, NONE));
			(atom, app, 0)
		} else { self.pick_props(owner)? };
		let cell = self.pick_cell(e, Some(index));
		let mut at = self.pos(e);
		let base = at;
		let size = if let Some(c) = &cell { [c.w, c.h] } else {
			if force_pixels || opacity(flags) != 2 { return None; }
			let (_, boxed, wz) = e.text.as_ref()?;
			at[0] += (wz[0] + i32::from(boxed[2])) as f32;
			at[1] += (wz[1] + i32::from(boxed[3])) as f32;
			maptext::size(*boxed).map(|v| v as f32)
		};
		let (origin, a, b) = geometry(at, size, transforms);
		let shift = (self.env.offset)(owner).unwrap_or_default().map(f32::round);
		let anchor = owner.src.anchor.unwrap_or([owner.x, owner.y]);
		Some(Pick {
			atom, app, flags, opacity: if force_pixels { 1 } else { opacity(flags) }, screen: owner.src.screen,
			plane: owner.plane, layer: owner.layer, anchor: [anchor[0] + shift[0], anchor[1] + shift[1]],
			origin, a, b, size, sheet: cell.as_ref().map(|c| c.sheet.clone()),
			state: cell.as_ref().map_or(0, |c| c.state), cell: cell.as_ref().map_or(0, |c| c.index),
			icon_offset: [e.x - e.src.anchor.unwrap_or([e.x, e.y])[0] + at[0] - base[0], e.y - e.src.anchor.unwrap_or([e.x, e.y])[1] + at[1] - base[1]],
			coordinates: None, href: None, link_id: None,
			own_turf: !e.src.vis && !e.src.screen && matches!(atom, Member::Turf { .. }), masks: Vec::new(),
		})
	}

	fn pick_links(&self, e: &Entry, transforms: &Transform, owner: &Entry, out: &mut Vec<Pick>) {
		let Some((text, boxed, wz)) = &e.text else { return };
		let text_key = maptext::key(text, maptext::size(*boxed));
		let Some(text) = self.env.maptext.get(text_key) else { return };
		if text.links.is_empty() { return; }
		let Some((atom, app, flags)) = self.pick_props(owner) else { return };
		let at = self.pos(e);
		let size = maptext::size(*boxed);
		let base = [at[0] + (wz[0] + i32::from(boxed[2])) as f32, at[1] + (wz[1] + i32::from(boxed[3])) as f32];
		for link in text.links.iter().rev() {
			let [x0, y0, x1, y1] = link.bounds.map(|v| v as f32);
			let at = [base[0] + x0, base[1] + size[1] as f32 - y1];
			let size = [x1 - x0, y1 - y0];
			let (origin, a, b) = geometry(at, size, transforms);
			out.push(Pick {
				atom, app, flags, opacity: 2, screen: owner.src.screen, plane: owner.plane, layer: owner.layer,
				origin, a, b, size, sheet: None, state: 0, cell: 0, anchor: owner.src.anchor.unwrap_or([owner.x, owner.y]),
				icon_offset: [at[0] - self.pos(owner)[0], at[1] - self.pos(owner)[1]], coordinates: None, href: Some(link.href.clone()), link_id: Some((text.id, link.id)),
				own_turf: !e.src.vis && !e.src.screen && matches!(atom, Member::Turf { .. }), masks: Vec::new(),
			});
		}
	}

	fn pick_masks(&mut self, e: &Entry, transforms: &Transform, depth: u8) -> Vec<Arc<PickMask>> {
		let list = self.list;
		let mut masks = Vec::new();
		if depth >= 8 || !e.filters.iter().any(|f| f.kind == 7) { return masks; }
		let (at, [w, h]) = self.pick_frame(e);
		let (origin, a, b) = geometry(at, [w, h], transforms);
		for f in e.filters.iter().filter(|f| f.kind == 7) {
			let (source, size, source_at) = if f.icon == NONE && !f.render_source.is_empty() {
				let name = String::from_utf8_lossy(&f.render_source);
				if let Some(&target) = list.targets.get(name.as_ref()) {
					let t = &list.arena[target];
					let mut source = Vec::new();
					self.pick_entry(target, &IDENTITY, None, true, depth + 1, &mut source);
					if t.pm {
						let v = self.env.view;
						(source, [v[2] - v[0], v[3] - v[1]], [v[0], v[1]])
					} else {
						let (w, h) = self.size_of(&t);
						(source, [w, h], self.pos(&t))
					}
				} else { (Vec::new(), [w, h], [0.0; 2]) }
			} else if f.icon != NONE {
				let mut mask = e.clone();
				mask.icon = Some(f.icon);
				mask.state = Arc::from("");
				mask.dir = 2;
				mask.prev_dir = None;
				mask.timing = crate::sheets::Timing::default();
				let cell = self.pick_cell(&mask, None);
				let (atom, app) = e.src.atom.unwrap_or((Member::Turf { cell: 0, x: 0, y: 0, z: 0 }, NONE));
				if let Some(c) = cell {
					let size = [c.w, c.h];
					let source = Pick { atom, app, flags: 0, opacity: 1, screen: false, plane: 0, layer: 0.0, anchor: [0.0; 2],
						origin: [0.0; 2], a: [c.w, 0.0], b: [0.0, c.h], sheet: Some(c.sheet.clone()), size, state: c.state, cell: c.index, icon_offset: [0.0; 2], coordinates: None, href: None, link_id: None, own_turf: false, masks: Vec::new() };
					(vec![source], size, [0.0; 2])
				} else { (Vec::new(), [w, h], [0.0; 2]) }
			} else { (Vec::new(), [w, h], [0.0; 2]) };
			masks.push(Arc::new(PickMask {
				origin, a, b, size: [w, h], inverse: f.flags & 1 != 0, source: source.into(),
				offset: [source_at[0] - (w - size[0]).mul_add(0.5, 0.0).trunc() - f.values[2].trunc(), source_at[1] - (h - size[1]).mul_add(0.5, 0.0).trunc() - f.values[3].trunc()],
			}));
		}
		masks
	}

	fn pick_entry(&mut self, index: usize, parents: &Transform, owner: Option<&Entry>, mask_source: bool, depth: u8, out: &mut Vec<Pick>) {
		if depth > 8 { return; }
		let list = self.list;
		let e = &list.arena[index];
		if e.cover { return; }
		if !mask_source && self.pick_props(owner.unwrap_or(e)).is_none() { return; }
		let transforms = self.pick_transform(e, parents);
		let start = out.len();
		if e.pm || !e.group.is_empty() {
			let members = if e.pm { &e.kids } else { &e.group };
			for &child in members {
				if child == index {
					if let Some(p) = self.pick_shape(index, &e, &transforms, owner.unwrap_or(&e), owner.is_some(), mask_source) { out.push(p); }
				} else {
					self.pick_entry(child, &transforms, owner, mask_source, depth + 1, out);
				}
			}
		} else if let Some(rs) = &e.rs {
			if let Some(&target) = list.targets.get(rs) {
				let t = &list.arena[target];
				if !t.pm {
					let source_at = self.pos(&t);
					let at = self.pos(&e);
					let shifted = crate::drawlist::tx_compose(&[1.0, 0.0, at[0] - source_at[0], 0.0, 1.0, at[1] - source_at[1]], &transforms);
					let picked_as = if e.aflags & PASS_MOUSE != 0 { &t } else { owner.unwrap_or(&e) };
					self.pick_entry(target, &shifted, Some(picked_as), mask_source, depth + 1, out);
				}
			}
		} else if mask_source || owner.is_some() || !e.rt.as_deref().is_some_and(|rt| rt.starts_with('*')) {
			if let Some(p) = self.pick_shape(index, &e, &transforms, owner.unwrap_or(&e), owner.is_some(), mask_source) { out.push(p); }
		}
		if !mask_source && (owner.is_some() || !e.rt.as_deref().is_some_and(|rt| rt.starts_with('*'))) {
			self.pick_links(e, &transforms, owner.unwrap_or(e), out);
		}
		let masks = self.pick_masks(&e, &transforms, depth);
		for pick in &mut out[start..] { pick.masks.extend(masks.iter().cloned()); }
	}

	pub(super) fn pick_list(&mut self) -> Vec<Pick> {
		nc_tracy::zone!("compose::picking");
		let list = self.list;
		let mut transparent = FastSet::default();
		let mut planes = FastMap::default();
		for &i in &self.list.top {
			let e = &self.list.arena[i];
			if !e.pm { continue; }
			let flags = e.src.atom.and_then(|(_, app)| self.env.world.app(app)).map_or(3 << 12, |a| a.flags);
			if opacity(flags) == 0 { transparent.insert(e.plane); }
			if let Some(rt) = &e.rt { planes.insert(rt.clone(), e.plane); }
		}
		let mut relays = FastMap::default();
		for e in &list.arena {
			if !e.gone && e.src.screen && !e.pm && e.aflags & PASS_MOUSE == 0 && self.pick_props(e).is_some()
				&& let Some(plane) = e.rs.as_ref().and_then(|rs| planes.get(rs))
			{ relays.insert(*plane, e); }
		}
		let mut out = Vec::new();
		for &i in &list.top {
			let e = &list.arena[i];
			if transparent.contains(&e.plane) { continue; }
			if e.pm && let Some((atom, app, flags)) = self.pick_props(&e)
				&& opacity(flags) == 2
			{
				let v = self.env.view;
				let transforms = self.pick_transform(&e, &IDENTITY);
				let masks = self.pick_masks(&e, &transforms, 0);
				out.push(Pick { atom, app, flags, opacity: 2, screen: true, plane: e.plane, layer: e.layer,
					anchor: [e.x, e.y], origin: [v[0], v[1]], a: [v[2] - v[0], 0.0], b: [0.0, v[3] - v[1]],
					size: [v[2] - v[0], v[3] - v[1]], sheet: None, state: 0, cell: 0, icon_offset: [0.0; 2], coordinates: None, href: None, link_id: None, own_turf: false, masks });
			}
			self.pick_entry(i, &IDENTITY, None, false, 0, &mut out);
		}
		let turf_plane = out.iter().filter(|p| p.own_turf).map(|p| p.plane).min()
			.or_else(|| out.iter().filter(|p| !p.screen && matches!(p.atom, Member::Turf { .. })).map(|p| p.plane).min())
			.unwrap_or(i32::MIN);
		// A vis_contents turf takes precedence over its holder turf, but its
		// overlays must still yield to movables, even on a higher plane.
		let (mut low, mut turfs, mut vis_turfs, mut rest) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
		for p in out {
			if p.screen && p.plane < turf_plane { low.push(p); }
			else if p.own_turf { turfs.push(p); }
			else if !p.screen && matches!(p.atom, Member::Turf { .. }) { vis_turfs.push(p); }
			else { rest.push(p); }
		}
		low.extend(turfs);
		low.extend(vis_turfs);
		low.extend(rest);
		let mut out = low;
		for p in &mut out {
			if !p.screen && let Some(relay) = relays.get(&p.plane)
				&& let Some((atom, app, flags)) = self.pick_props(relay)
			{
				p.atom = atom; p.app = app; p.flags = flags; p.screen = true;
				p.anchor = self.pos(relay);
				let (w, h) = self.size_of(relay);
				let transforms = self.pick_transform(relay, &IDENTITY);
				let (origin, a, b) = geometry(p.anchor, [w, h], &transforms);
				p.coordinates = Some(PickCoordinates { origin, a, b, size: [w, h] });
				p.icon_offset = [relay.x - relay.src.anchor.unwrap_or([relay.x, relay.y])[0], relay.y - relay.src.anchor.unwrap_or([relay.x, relay.y])[1]];
			}
		}
		out
	}
}

impl Pick {
	pub fn hit(&self, p: [f32; 2]) -> Option<[f32; 2]> { self.test(p, 1) }

	fn test(&self, p: [f32; 2], threshold: u8) -> Option<[f32; 2]> {
		let local = self.local(p)?;
		if self.opacity != 2 && self.alpha(local) < threshold { return None; }
		for mask in &self.masks {
			let local = map_local(p, mask.origin, mask.a, mask.b, mask.size)?;
			let sample = [local[0] + mask.offset[0], local[1] + mask.offset[1]];
			let alpha = mask.source.iter().rev().any(|s| s.test(sample, if mask.inverse { 255 } else { 1 }).is_some());
			if alpha == mask.inverse { return None; }
		}
		if let Some(c) = &self.coordinates { map_local(p, c.origin, c.a, c.b, c.size) } else { Some(local) }
	}
}

fn map_local(p: [f32; 2], origin: [f32; 2], a: [f32; 2], b: [f32; 2], size: [f32; 2]) -> Option<[f32; 2]> {
	let det = a[0] * b[1] - a[1] * b[0];
	if det.abs() < 1e-6 { return None; }
	let [x, y] = [p[0] - origin[0], p[1] - origin[1]];
	Some([(x * b[1] - y * b[0]) / det * size[0], (a[0] * y - a[1] * x) / det * size[1]])
}
