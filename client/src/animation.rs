use std::{collections::BTreeMap, time::Instant};

use eframe::egui::{self, LayerId, Rect, TextureHandle, emath::TSTransform, epaint::ClippedShape};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Opening {
	None,
	#[default]
	Fade,
	Expand,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Closing {
	None,
	#[default]
	Fade,
	Shrink,
}

impl Opening {
	pub const ALL: [(Self, &str); 3] = [(Self::None, "None"), (Self::Fade, "Fade in"), (Self::Expand, "Expand in")];
}

impl Closing {
	pub const ALL: [(Self, &str); 3] = [(Self::None, "None"), (Self::Fade, "Fade out"), (Self::Shrink, "Shrink out")];
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Animation {
	pub opening: Opening,
	pub closing: Closing,
	pub duration_ms: u32,
}

impl Default for Animation {
	fn default() -> Self {
		Self { opening: Opening::Fade, closing: Closing::Fade, duration_ms: 160 }
	}
}

struct Snapshot {
	rect: Rect,
	shapes: Vec<ClippedShape>,
	_textures: Vec<TextureHandle>,
}

struct Open {
	seen: bool,
	since: Option<Instant>,
	snapshot: Option<Snapshot>,
}

#[derive(Default)]
pub struct Popups {
	open: BTreeMap<String, Open>,
	closing: BTreeMap<String, (Instant, Snapshot)>,
}

fn eased(since: Instant, a: Animation) -> f32 {
	let t = (since.elapsed().as_secs_f32() * 1000.0 / a.duration_ms.max(1) as f32).clamp(0.0, 1.0);
	t * t * (3.0 - 2.0 * t)
}

fn around(rect: Rect, scale: f32) -> TSTransform {
	TSTransform { scaling: scale, translation: rect.center().to_vec2() * (1.0 - scale) }
}

impl Popups {
	pub fn begin(&mut self) {
		for open in self.open.values_mut() {
			open.seen = false;
		}
	}

	pub fn opening(&mut self, id: &str, a: Animation) -> f32 {
		self.closing.remove(id);
		let open = self.open.entry(id.into()).or_insert(Open { seen: true, since: None, snapshot: None });
		open.seen = true;
		match (a.opening, open.since) {
			(Opening::None, _) => 1.0,
			(_, Some(since)) => eased(since, a),
			(_, None) => 0.0,
		}
	}

	pub fn drawn(&mut self, ctx: &egui::Context, id: &str, response: &egui::Response, textures: Vec<TextureHandle>, amount: f32, a: Animation) {
		let Some(open) = self.open.get_mut(id) else { return };
		open.since.get_or_insert_with(Instant::now);
		let (layer, rect) = (response.layer_id, response.rect);
		let scale = if a.opening == Opening::Expand { amount.max(0.001) } else { 1.0 };
		if scale != 1.0 {
			ctx.transform_layer_shapes(layer, around(rect, scale));
		}
		if amount < 1.0 {
			ctx.request_repaint();
		}
		open.snapshot = (a.closing != Closing::None).then(|| Snapshot {
			rect: around(rect, scale) * rect,
			shapes: ctx.graphics(|g| g.get(layer).map(|list| list.all_entries().cloned().collect()).unwrap_or_default()),
			_textures: textures,
		});
	}

	pub fn finish(&mut self, ctx: &egui::Context, a: Animation) {
		let gone: Vec<String> = self.open.iter().filter(|(_, open)| !open.seen).map(|(id, _)| id.clone()).collect();
		for id in gone {
			if let Some(snapshot) = self.open.remove(&id).and_then(|open| open.snapshot) {
				self.closing.insert(id, (Instant::now(), snapshot));
			}
		}
		self.closing.retain(|id, (since, snapshot)| {
			let amount = 1.0 - eased(*since, a);
			if amount <= 0.0 || a.closing == Closing::None {
				return false;
			}
			let scale = if a.closing == Closing::Shrink { amount.max(0.001) } else { 1.0 };
			let t = around(snapshot.rect, scale);
			let mut painter = ctx.layer_painter(LayerId::new(egui::Order::Foreground, egui::Id::unique(("closing-popup", id))));
			if a.closing == Closing::Fade {
				painter.set_opacity(amount);
			}
			for clipped in &snapshot.shapes {
				let mut shape = clipped.shape.clone();
				shape.transform(t);
				painter.with_clip_rect(t * clipped.clip_rect).add(shape);
			}
			ctx.request_repaint();
			true
		});
	}
}
