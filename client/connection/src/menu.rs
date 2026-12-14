use std::collections::BTreeMap;

use wire::client::{
	Call,
	mouse::{Arg, tag::{self, CLIENT, MOB, OBJ, TURF, TURF_CELL}},
};

use crate::state::{Scope, State};

pub struct Entry {
	pub name: String,
	pub call: Call,
}

impl State {
	fn player_tile(&self) -> Option<(u16, u16, u16)> {
		self.mobs.get(&self.player?)?.pos
	}

	// a mob inside a bag has no tile of its own, but its eye still sits on the turf outside,
	// so ranges count from there. usr.loc checks keep using player_tile: the bag isn't the floor
	fn reach_tile(&self) -> Option<(u16, u16, u16)> {
		self.player_tile().or_else(|| Some((self.eye.eye[0], self.eye.eye[1], self.grid_z()?)))
	}

	fn tile(&self, (kind, id): (u8, u32)) -> Option<(u16, u16, u16)> {
		match kind {
			OBJ => self.objs.get(&id)?.pos,
			MOB => self.mobs.get(&id)?.pos,
			TURF_CELL => self.tile_of(id),
			TURF => {
				let (x, y) = tag::turf_xy(id);
				Some((x, y, self.reach_tile()?.2))
			}
			_ => None,
		}
	}

	fn carried(&self, target: (u8, u32)) -> bool {
		self.contents.contains_key(&target)
	}

	fn near(&self, target: (u8, u32), range: u8) -> bool {
		let reach = match range {
			125 | 126 => self.bounds.view.map(|v| i32::from(v) / 2),
			255 => return false,
			n => [i32::from(n); 2],
		};
		let (Some(a), Some(p)) = (self.tile(target), self.reach_tile()) else { return false };
		a.2 == p.2 && (i32::from(a.0) - i32::from(p.0)).abs() <= reach[0] && (i32::from(a.1) - i32::from(p.1)).abs() <= reach[1]
	}

	fn in_scope(&self, target: (u8, u32), s: Scope) -> bool {
		let player = (MOB, self.player.unwrap_or(u32::MAX));
		let carried = self.carried(target);
		match s.kind {
			0 if target.0 == MOB => target == player,
			0 if matches!(target.0, TURF | TURF_CELL) => self.tile(target) == self.player_tile(),
			0 | 8 => carried,
			1 | 5 => carried || self.near(target, s.range),
			2 | 6 => target != player && !carried && self.near(target, s.range),
			3 => target != player && self.tile(target).is_some() && self.tile(target) == self.player_tile(),
			0x10 | 0x40 | 0x80 => true,
			0x20 => target == player,
			_ => false,
		}
	}

	pub fn in_view(&self, bits: u32, scope: Scope) -> Vec<(String, (u8, u32))> {
		let mut out = Vec::new();
		for (kind, bit, atoms) in [(MOB, 0x1, &self.mobs), (OBJ, 0x2, &self.objs)] {
			if bits & (bit | 0x1000) == 0 {
				continue;
			}
			for (id, atom) in atoms {
				if self.carried((kind, *id)) { continue; }
				let name = self.name_of(atom.app);
				if !name.is_empty() && self.in_scope((kind, *id), scope) {
					out.push((name.to_owned(), (kind, *id)));
				}
			}
		}
		for (&target, &app) in &self.contents {
			let bit = if target.0 == MOB { 0x1 } else { 0x2 };
			let name = self.name_of(app);
			if bits & (bit | 0x1000) != 0 && !name.is_empty() && self.in_scope(target, scope) {
				out.push((name.to_owned(), target));
			}
		}
		out.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));
		out
	}

	pub fn name_of(&self, app: u32) -> &str {
		self.extra.get(&app).map_or("", |e| &e.name)
	}

	pub fn menu(&self, target: (u8, u32), app: u32) -> Vec<Entry> {
		let verbs_of = |app: Option<u32>| app.and_then(|a| self.extra.get(&a)).map(|e| e.verbs.clone()).unwrap_or_default();
		let player = self.player.unwrap_or(u32::MAX);
		let mut found: BTreeMap<u32, (u8, u32)> = BTreeMap::new();
		for (verbs, source) in [
			(verbs_of(self.client_app), (CLIENT, 0)),
			(verbs_of(self.mobs.get(&player).map(|m| m.app)), (MOB, player)),
			(verbs_of(Some(app)), target),
			(verbs_of(self.contents.get(&target).copied()), target),
		] {
			for id in verbs {
				found.entry(id).or_insert(source);
			}
		}
		let named = !self.name_of(app).is_empty();
		let mut out: Vec<Entry> = found
			.into_iter()
			.filter_map(|(id, source)| {
				let verb = self.verbs.get(&id)?;
				if verb.flags & 0x41 != 0 || verb.name.is_empty() || verb.name.starts_with('.') {
					return None;
				}
				let fixed = verb.src.kind == 0x20 || verb.src.kind == 0 && source.0 == MOB;
				if source == target && (fixed || !self.in_scope(source, verb.src)) {
					return None;
				}
				if let Some(scope) = verb.scopes.first()
					&& scope.kind != 0
					&& !self.in_scope(target, *scope)
				{
					return None;
				}
				let takes = match target.0 {
					OBJ => 0x1002,
					MOB => 0x1001,
					TURF | TURF_CELL => 0x1020,
					_ => 0,
				};
				let arg = match verb.args.as_slice() {
					[] if source == target => false,
					[mask] if named && mask & takes != 0 => true,
					_ => return None,
				};
				let args = if arg { vec![Arg::Ref(target)] } else { Vec::new() };
				let call = Call::new(id, verb.name.clone(), source, verb.args.clone(), verb.scopes.clone(), args);
				Some(Entry { name: verb.name.clone(), call })
			})
			.collect();
		out.sort_by_key(|e| e.name.to_ascii_lowercase());
		out
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::state::{Atom, Model};

	#[test]
	fn floor_is_in_reach_from_inside_a_bag() {
		let mut state = State::new();
		state.player = Some(7);
		state.mobs.insert(7, Atom::default());
		state.objs.insert(3, Atom { pos: Some((11, 10, 2)), ..Atom::default() });
		state.eye.eye = [10, 10];
		state.turf_grid((0, 0, 2), true);
		let view = Scope { kind: 1, range: 1 };
		assert!(state.in_scope((OBJ, 3), view));
		assert!(state.in_scope(tag::turf(11, 10), view));
		// usr.loc is the bag, not the floor under it
		assert!(!state.in_scope(tag::turf(10, 10), Scope { kind: 0, range: 0 }));
	}
}
