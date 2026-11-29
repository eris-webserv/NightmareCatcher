use std::sync::Arc;

use etagere::{AtlasAllocator, size2};

use crate::{sheets::Sheet, types::FastMap};

pub const LAYER_SIZE: u32 = 4096;
pub const LAYERS: u32 = 4;

struct Layer {
	alloc: AtlasAllocator,
	generation: u64,
	used: u64,
}

struct Placed {
	layer: u32,
	generation: u64,
	x: u32,
	y: u32,
	cols: u32,
	w: u32,
	h: u32,
}

pub struct Upload {
	pub layer: u32,
	pub x: u32,
	pub y: u32,
	pub cols: u32,
	pub sheet: Arc<Sheet>,
	pub state: usize,
}

pub struct Atlas {
	layers: Vec<Layer>,
	states: FastMap<(u32, usize), Placed>,
	pub uploads: Vec<Upload>,
	frame: u64,
	pub uploaded_bytes: usize,
	pub resets: u64,
}

impl Default for Atlas {
	fn default() -> Self {
		Self {
			layers: (0..LAYERS)
				.map(|_| Layer {
					alloc: AtlasAllocator::new(size2(LAYER_SIZE as i32, LAYER_SIZE as i32)),
					generation: 0,
					used: 0,
				})
				.collect(),
			states: FastMap::default(),
			uploads: Vec::new(),
			frame: 1,
			uploaded_bytes: 0,
			resets: 0,
		}
	}
}

impl Atlas {
	pub fn begin_frame(&mut self) {
		self.frame += 1;
		self.uploaded_bytes = 0;
	}

	pub fn clear(&mut self) {
		*self = Self::default();
	}

	pub fn layers_in_use(&self) -> usize {
		self.layers
			.iter()
			.filter(|layer| !layer.alloc.is_empty())
			.count()
	}

	pub fn cell(
		&mut self,
		icon: u32,
		sheet: &Arc<Sheet>,
		state: usize,
		index: usize,
	) -> Result<(u32, [f32; 4]), String> {
		let placed = match self.states.get(&(icon, state)) {
			Some(placed) if self.layers[placed.layer as usize].generation == placed.generation => {
				placed
			}
			_ => {
				let placed = self.place(sheet, state)?;
				self.states.insert((icon, state), placed);
				&self.states[&(icon, state)]
			}
		};
		let layer = placed.layer;
		let (col, row) = (index as u32 % placed.cols, index as u32 / placed.cols);
		let rect = [
			(placed.x + col * placed.w) as f32,
			(placed.y + row * placed.h) as f32,
			placed.w as f32,
			placed.h as f32,
		];
		self.layers[layer as usize].used = self.frame;
		Ok((layer, rect))
	}

	fn place(&mut self, sheet: &Arc<Sheet>, state: usize) -> Result<Placed, String> {
		let (w, h) = (sheet.width, sheet.height);
		let n = sheet.cells(state).len().max(1) as u32;
		if w == 0 || h == 0 || w > LAYER_SIZE || h > LAYER_SIZE {
			return Err(format!("a {w}x{h} cell is bigger than an atlas layer"));
		}
		let cols = n.min(LAYER_SIZE / w).max(1);
		let rows = n.div_ceil(cols);
		if rows * h > LAYER_SIZE {
			return Err(format!(
				"a state of {n} {w}x{h} cells is bigger than an atlas layer"
			));
		}
		let size = size2((cols * w) as i32, (rows * h) as i32);
		let found = self
			.layers
			.iter_mut()
			.enumerate()
			.find_map(|(i, layer)| Some((i, layer.alloc.allocate(size)?)));
		let (layer, allocation) = match found {
			Some(found) => found,
			None => {
				let frame = self.frame;
				let Some((i, layer)) = self
					.layers
					.iter_mut()
					.enumerate()
					.filter(|(_, layer)| layer.used < frame)
					.min_by_key(|(_, layer)| layer.used)
				else {
					return Err("the atlas is full of cells this frame draws".to_owned());
				};
				layer.alloc.clear();
				layer.generation += 1;
				self.resets += 1;
				let allocation = layer
					.alloc
					.allocate(size)
					.ok_or("a state bigger than an emptied atlas layer")?;
				(i, allocation)
			}
		};
		let (x, y) = (
			allocation.rectangle.min.x as u32,
			allocation.rectangle.min.y as u32,
		);
		self.uploads.push(Upload {
			layer: layer as u32,
			x,
			y,
			cols,
			sheet: sheet.clone(),
			state,
		});
		self.uploaded_bytes += (n * w * h * 4) as usize;
		Ok(Placed {
			layer: layer as u32,
			generation: self.layers[layer].generation,
			x,
			y,
			cols,
			w,
			h,
		})
	}
}
