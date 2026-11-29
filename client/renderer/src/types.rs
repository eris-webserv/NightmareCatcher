use std::{
	collections::{HashMap, HashSet},
	hash::BuildHasherDefault,
};

pub type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<rustc_hash::FxHasher>>;
pub type FastSet<T> = HashSet<T, BuildHasherDefault<rustc_hash::FxHasher>>;

pub const NONE: u32 = 0xFFFF;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AtomKind {
	Obj = 2,
	Mob = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Ref {
	pub tag: u8,
	pub id: u32,
}

impl Ref {
	pub const TURF: u8 = 1;

	pub fn atom(kind: AtomKind, id: u32) -> Self {
		Self { tag: kind as u8, id }
	}

	pub fn atom_kind(self) -> Option<AtomKind> {
		match self.tag {
			2 => Some(AtomKind::Obj),
			3 => Some(AtomKind::Mob),
			_ => None,
		}
	}
}

#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
	pub kind: u8,
	pub ordinal: u8,
	pub flags: u16,
	pub fields: u32,
	pub values: [f32; 7],
	pub color: u32,
	pub icon: u32,
	pub render_source: Vec<u8>,
	pub name: u32,
	pub color_matrix: Option<[f32; 20]>,
	pub transform: Option<[f32; 6]>,
	pub blend_mode: u8,
}

impl Filter {
	pub fn matches(&self, other: &Self) -> bool {
		self.kind == other.kind && if self.name != 0 || other.name != 0 {
			self.name == other.name
		} else {
			self.ordinal == other.ordinal
		}
	}

	pub fn icon_used(&self) -> Option<u32> {
		let reads_icon = matches!(self.kind, 7 | 8 | 13);
		(reads_icon && self.render_source.is_empty() && self.icon != NONE).then_some(self.icon)
	}
}
