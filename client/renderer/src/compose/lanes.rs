use super::{Blend, Box4, Cell, LANES, Lane, Mode, Op, Props, Quad, Source, Walk, is_identity, union};
use crate::{gpu::flags::CLEAR, types::Filter};

// the emissive blockers chain 2 deep; the cap mostly keeps a render_source loop from spinning forever
const SOURCE_LINKS: usize = 4;

impl Walk<'_, '_> {
	pub(super) fn lane_surf(&mut self, pool: usize) -> usize {
		self.surfs.push(super::Surf { pool: Some(pool), area: None, bounds: None, whole: false, kept: true });
		self.surfs.len() - 1
	}

	pub(super) fn lane_place(&mut self, w: f32, h: f32) -> Option<(usize, [u32; 2])> {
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

	pub(super) fn hoisted(&mut self, dst: usize, (lane, [lx, ly]): (usize, [u32; 2]), at: [f32; 2], c: &Cell, list: &[Filter], o: Props) -> Option<Box4> {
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

	// where a group lands when every member is one plain sprite, None when any member could
	// make a surface of its own (that would step the lane stage mid-group and wreck the layout)
	pub(super) fn plain_group_box(&self, index: usize) -> Option<Box4> {
		let arena = &self.list.arena;
		let e = &arena[index];
		let mut b = None;
		// fwiw the leader is drawn plain, so its own transform and filters never reach it
		for &m in &e.group {
			let member = &arena[m];
			let fine = if m == index {
				member.rs.is_none() && member.particles.is_none() && member.text.is_none() && !member.cover
			} else {
				!member.pm
					&& member.rs.is_none()
					&& member.group.is_empty()
					&& member.filters.is_empty()
					&& member.particles.is_none()
					&& member.text.is_none()
					&& !member.cover
					&& is_identity(&member.transform)
			};
			if !fine {
				return None;
			}
			let [x, y] = self.pos(member);
			let (w, h) = self.size_of(member);
			b = union(b, Some([x, y, x + w, y + h]));
		}
		b
	}

	// the group branch of draw_entry, drawn into a lane slot instead of its own full-frame surface
	pub(super) fn hoisted_group(&mut self, dst: usize, (lane, [lx, ly]): (usize, [u32; 2]), index: usize, bx: Box4, list: &[Filter], o: Props) -> Option<Box4> {
		let f = self.env.frame;
		let drawlist = self.list;
		let e = &drawlist.arena[index];
		let d = [(f.x0 + lx as f32 - bx[0]).ceil() + 1.0, (f.y0 + ly as f32 - bx[1]).ceil() + 1.0];
		let was = self.moved;
		self.moved = [was[0] + d[0], was[1] + d[1]];
		self.lane = Some((lane, 0));
		self.swap_stage(0);
		let s = self.lane_surf(self.lanes[lane].pools[0]);
		for &m in &e.group {
			let mode = if m == index { Mode { plain: true, slating: true, ..Mode::default() } } else { Mode::default() };
			self.draw_entry(s, m, mode);
		}
		let area = self.surfs[s].area;
		self.surfs[s].bounds = area;
		let [x, y] = self.pos(e);
		let (cw, ch) = self.size_of(e);
		self.moved = was;
		let r = self.run_filters(s, list, area, false, Some([x, y, x + cw, y + ch]));
		let (_, stage) = self.lane.take().expect("drawing in a lane");
		self.swap_stage(stage);
		let centre = Some([x + cw / 2.0, y + ch / 2.0]);
		self.put(dst, r, &Props { centre, ..o }, [-d[0], -d[1]])
	}

	// the render_source links from t down to a plain sprite (outer first) when draw_entry would
	// make one full-frame surface per link for them, None when any level would draw differently
	pub(super) fn source_chain(&self, t: usize) -> Option<(Vec<usize>, usize)> {
		let list = self.list;
		let mut links = Vec::new();
		let mut at = t;
		loop {
			let e = &list.arena[at];
			let plain = !e.pm
				&& e.filters.is_empty()
				&& e.group.is_empty()
				&& e.particles.is_none()
				&& e.text.is_none()
				&& !e.cover
				&& is_identity(&e.transform);
			if !plain {
				return None;
			}
			let Some(rs) = &e.rs else {
				return e.icon.is_some().then_some((links, at));
			};
			// a lifting matrix paints the whole bounds, which for an empty slot is the whole lane
			if links.len() == SOURCE_LINKS || e.matrix.is_some_and(|m| m[19] > 0.0) {
				return None;
			}
			let next = *list.targets.get(rs)?;
			if list.arena[next].pm || self.inlinable(&list.arena[next], &Props { blend: 0, ..Props::of(e) }, false) {
				return None;
			}
			links.push(at);
			at = next;
		}
	}

	// the MADE_SOURCE recursion of draw_entry, one lane stage per link instead of a surface each
	pub(super) fn hoisted_source(&mut self, dst: usize, (lane, [lx, ly]): (usize, [u32; 2]), index: usize, links: &[usize], leaf: usize, o: Props) -> Option<Box4> {
		let f = self.env.frame;
		let list = self.list;
		let at = self.pos(&list.arena[index]);
		let d = [(f.x0 + lx as f32 - at[0]).ceil() + 1.0, (f.y0 + ly as f32 - at[1]).ceil() + 1.0];
		self.lane = Some((lane, 0));
		self.swap_stage(0);
		let mut s = self.lane_surf(self.lanes[lane].pools[0]);
		let was = self.moved;
		let [px, py] = self.pos(&list.arena[leaf]);
		self.moved = [was[0] + at[0] + d[0] - px, was[1] + at[1] + d[1] - py];
		self.draw_entry(s, leaf, Mode { slating: true, blend0: true, ..Mode::default() });
		self.moved = was;
		let (w, h) = self.size_of(&list.arena[leaf]);
		let slot = Quad {
			x: f.x0 + lx as f32,
			y: f.y0 + ly as f32,
			w: w.ceil() + 3.0,
			h: h.ceil() + 3.0,
			tf: None,
			centre: None,
			rect: [0.0, 0.0, 1.0, 1.0],
			layer: 0,
			step: None,
			flags: CLEAR,
		};
		for (stage, &link) in (1..).zip(links.iter().rev()) {
			let below = s;
			s = self.surface([0.0; 4]);
			// lanes ping-pong between two textures, so from stage 2 this slot still holds what was
			// drawn two stages back, and the put below blends over it
			if stage >= 2 {
				self.emit(s, Source::Atlas, Blend::Replace, Quad { ..slot });
				self.surfs[s].area = None;
			}
			let centre = self.surfs[below].area.map(|a| [(a[0] + a[2]) / 2.0, (a[1] + a[3]) / 2.0]);
			self.put(s, below, &Props { centre, blend: 0, ..Props::of(&list.arena[link]) }, [0.0, 0.0]);
			if let Some(area) = self.surfs[s].area {
				self.surfs[s].bounds = Some(area);
			}
		}
		let (_, stage) = self.lane.take().expect("drawing in a lane");
		self.swap_stage(stage);
		let centre = self.surfs[s].area.map(|a| [(a[0] + a[2]) / 2.0, (a[1] + a[3]) / 2.0]);
		self.put(dst, s, &Props { centre, ..o }, [-d[0], -d[1]])
	}
}
