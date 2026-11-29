mod effects;
mod glyph;
mod linked;
mod markup;
mod raster;
mod style;

use std::{
	hash::{Hash, Hasher},
	sync::Arc,
};

use dmi::icon::{Icon, IconState};
pub use markup::{Item, parse as markup};
pub use raster::Images;
pub use style::{Sheet as StyleSheet, Style};

use crate::{
	sheets::Sheet,
	types::{FastMap, FastSet},
};

#[derive(Clone, Debug)]
pub struct Link {
	pub id: u32,
	pub href: Arc<str>,
	pub bounds: [i32; 4],
}

#[derive(Clone)]
pub struct Text {
	pub id: u32,
	pub sheet: Arc<Sheet>,
	pub origin: [i32; 2],
	pub links: Arc<[Link]>,
}

#[derive(Default)]
pub struct Maptext {
	fonts: raster::Fonts,
	css: String,
	sheet: style::Sheet,
	cache: FastMap<u64, Text>,
	waiting: FastSet<u64>,
	next: u32,
}

pub fn size(boxed: [i16; 4]) -> [u32; 2] {
	[boxed[0], boxed[1]].map(|v| if v <= 0 { 32 } else { v as u32 })
}

pub fn key(text: &str, size: [u32; 2]) -> u64 {
	let mut h = rustc_hash::FxHasher::default();
	text.hash(&mut h);
	size.hash(&mut h);
	h.finish()
}

impl Maptext {
	pub fn stylesheet(&self) -> &str { &self.css }

	pub fn set_stylesheet(&mut self, css: &str) -> bool {
		if self.css == css {
			return false;
		}
		self.css = css.to_owned();
		self.sheet = style::Sheet::parse(css);
		self.clear();
		true
	}

	pub fn add_font(&mut self, bytes: &[u8]) -> bool {
		let font = bytes.starts_with(&[0, 1, 0, 0]) || bytes.starts_with(b"OTTO") || bytes.starts_with(b"true");
		if font && self.fonts.add(bytes) {
			self.clear();
			return true;
		}
		false
	}

	pub fn retry(&mut self) {
		for key in self.waiting.drain() {
			self.cache.remove(&key);
		}
	}

	fn clear(&mut self) {
		self.cache.clear();
		self.waiting.clear();
	}

	pub fn get(&self, key: u64) -> Option<&Text> {
		self.cache.get(&key)
	}

	pub fn ensure(&mut self, text: &str, size: [u32; 2], images: Images) {
		let key = key(text, size);
		if self.cache.contains_key(&key) {
			return;
		}
		nc_tracy::zone!("maptext::render");
		let items = markup::parse(text, &self.sheet);
		let rendered = raster::render(&self.fonts, &items, size, images);
		let icon = Icon {
			width: rendered.image.width(),
			height: rendered.image.height(),
			states: vec![IconState { images: vec![rendered.image], ..IconState::default() }],
			..Icon::default()
		};
		self.next = self.next.wrapping_add(1);
		let id = 0x8000_0000 | (self.next & 0x7FFF_FFFF);
		if rendered.waiting {
			self.waiting.insert(key);
		}
		self.cache.insert(key, Text { id, sheet: Arc::new(Sheet::new(Arc::new(icon))), origin: rendered.origin, links: rendered.links.into() });
	}

	pub fn measure(&self, text: &str, style: &str, width: u32) -> [u32; 2] {
		let sheet = if style.is_empty() { None } else { Some(style::Sheet::parse(&format!("{}\n{style}", self.css))) };
		let items = markup::parse(text, sheet.as_ref().unwrap_or(&self.sheet));
		raster::measure_box(&self.fonts, &items, width)
	}
}
