// one atom flattened into a still picture, for browser <img src='\ref[atom]'>.
// base icon, underlays and overlays with their color; filters, transforms, color matrices and blend modes are skipped
use std::sync::Arc;

use image::{Rgba, RgbaImage, imageops};

use crate::{
	drawlist::{AF_RESET_ALPHA, AF_RESET_COLOR, color_of},
	sheets::{Sheet, cell_of},
	types::FastMap,
	world::Look,
};

const STATE_SET: u64 = 0x10000;

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
	pub icon: u32,
	pub state: Arc<str>,
	pub dir: u8,
	pub x: i32,
	pub y: i32,
	pub color: [f32; 4],
	plane: i32,
	layer: f32,
}

struct Up {
	icon: Option<u32>,
	state: Arc<str>,
	dir: u8,
	x: i32,
	y: i32,
	color: [f32; 4],
	plane: i32,
	layer: f32,
}

// the same inheritance drawlist's part() does for overlays, minus vis_contents and keep-together
fn inherit(p: &Up, a: &Look) -> Up {
	let af = a.appearance_flags();
	let own = color_of(a).unwrap_or([1.0; 4]);
	let rgb = if af & AF_RESET_COLOR != 0 { [1.0; 3] } else { [p.color[0], p.color[1], p.color[2]] };
	let alpha = if af & AF_RESET_ALPHA != 0 { 1.0 } else { p.color[3] };
	Up {
		icon: a.icon.or(if a.icon_state.is_empty() { None } else { p.icon }),
		state: if a.icon_state.is_empty() && a.flags & STATE_SET == 0 { p.state.clone() } else { a.icon_state.clone() },
		dir: if a.dir_set() && a.dir != 0 { a.dir } else { p.dir },
		x: p.x + a.offset[0] + a.offset[2],
		y: p.y + a.offset[1] + a.offset[3],
		color: [rgb[0] * own[0], rgb[1] * own[1], rgb[2] * own[2], alpha * own[3]],
		plane: if a.plane < -16384 { p.plane + (a.plane + 32767) } else { a.plane },
		layer: if a.layer < 0.0 { p.layer } else { a.layer },
	}
}

fn walk(a: &Look, p: &Up, apps: &FastMap<u32, Arc<Look>>, depth: u32, out: &mut Vec<Part>) {
	if depth > 8 {
		return;
	}
	for b in a.underlays.iter().filter_map(|id| apps.get(id)) {
		walk(b, &inherit(p, b), apps, depth + 1, out);
	}
	if let Some(icon) = p.icon {
		out.push(Part { icon, state: p.state.clone(), dir: p.dir, x: p.x, y: p.y, color: p.color, plane: p.plane, layer: p.layer });
	}
	for b in a.overlays.iter().filter_map(|id| apps.get(id)) {
		walk(b, &inherit(p, b), apps, depth + 1, out);
	}
}

// bottom to top. the root's own pixel offset is left out so it sits at 0,0
pub fn parts(root: &Look, dir: u8, apps: &FastMap<u32, Arc<Look>>) -> Vec<Part> {
	let top = Up {
		icon: root.icon,
		state: root.icon_state.clone(),
		dir,
		x: 0,
		y: 0,
		color: color_of(root).unwrap_or([1.0; 4]),
		plane: root.plane,
		layer: root.layer,
	};
	let mut out = Vec::new();
	walk(root, &top, apps, 0, &mut out);
	// stable, so equal layers (float-layer overlays) keep list order
	out.sort_by(|a, b| a.plane.cmp(&b.plane).then(a.layer.total_cmp(&b.layer)));
	out
}

// first frame, like a still picture should be
pub fn cell<'a>(sheet: &'a Sheet, part: &Part) -> Option<&'a RgbaImage> {
	let state = sheet.state_of(&part.state)?;
	sheet.cells(state).get(cell_of(&sheet.states[state], part.dir, None, Some(0)))
}

// canvas is the biggest cell, anchored bottom-left like a big icon on the map; offsets past it get cut off
pub fn paint<'a>(parts: &[Part], pick: &dyn Fn(&Part) -> Option<&'a RgbaImage>) -> Option<RgbaImage> {
	let cells: Vec<_> = parts.iter().filter_map(|p| Some((p, pick(p)?))).collect();
	let w = cells.iter().map(|(_, c)| c.width()).max()?;
	let h = cells.iter().map(|(_, c)| c.height()).max()?;
	let mut canvas = RgbaImage::new(w, h);
	for (part, cell) in cells {
		let (x, y) = (i64::from(part.x), i64::from(h) - i64::from(cell.height()) - i64::from(part.y));
		if part.color == [1.0; 4] {
			imageops::overlay(&mut canvas, cell, x, y);
			continue;
		}
		let mut tinted = cell.clone();
		for Rgba(px) in tinted.pixels_mut() {
			for (channel, scale) in px.iter_mut().zip(part.color) {
				*channel = (f32::from(*channel) * scale).round() as u8;
			}
		}
		imageops::overlay(&mut canvas, &tinted, x, y);
	}
	Some(canvas)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::world::WHITE;

	fn look(icon: Option<u32>, state: &str) -> Look {
		Look {
			name: "".into(),
			icon,
			icon_state: state.into(),
			maptext: "".into(),
			maptext_box: [0; 4],
			dir: 0,
			flags: 0,
			layer: 3.0,
			plane: 0,
			overlays: Arc::new([]),
			underlays: Arc::new([]),
			screen_loc: "".into(),
			invisibility: 0,
			rgba: WHITE,
			cm: None,
			offset: [0; 4],
			icon_wz: [0; 2],
			transform: None,
			blend_mode: 0,
			glide_size: 0.0,
			render_source: None,
			render_target: None,
			filters: Arc::new([]),
			vis_flags: 0,
		}
	}

	fn solid(w: u32, h: u32, px: [u8; 4]) -> RgbaImage {
		RgbaImage::from_pixel(w, h, Rgba(px))
	}

	#[test]
	fn overlays_stack_by_layer_and_inherit_from_the_parent() {
		let mut root = look(Some(1), "beaker");
		root.underlays = Arc::new([10]);
		root.overlays = Arc::new([20, 21, 22]);
		let mut under = look(Some(2), "shadow");
		under.layer = -1.0;
		let mut fill = look(Some(3), "fill");
		fill.layer = -1.0;
		fill.rgba = 0xFF00_00FF;
		let mut lid = look(Some(4), "lid");
		lid.layer = 5.0;
		let mut glint = look(None, "glint");
		glint.layer = -1.0;
		glint.offset = [2, 3, 0, 0];
		let apps = [(10, under), (20, fill), (21, lid), (22, glint)].into_iter().map(|(id, l)| (id, Arc::new(l))).collect();
		let parts = parts(&root, 4, &apps);
		let order: Vec<_> = parts.iter().map(|p| (p.icon, &*p.state)).collect();
		assert_eq!(order, [(2, "shadow"), (1, "beaker"), (3, "fill"), (1, "glint"), (4, "lid")]);
		assert_eq!(parts[2].color, [1.0, 0.0, 0.0, 1.0]);
		assert_eq!((parts[3].x, parts[3].y), (2, 3));
		assert!(parts.iter().all(|p| p.dir == 4));
	}

	#[test]
	fn paint_puts_y_up_and_tints() {
		let base = solid(4, 4, [10, 20, 30, 255]);
		let dot = solid(1, 1, [200, 200, 200, 255]);
		let part = |icon, x, y, color| Part { icon, state: "".into(), dir: 2, x, y, color, plane: 0, layer: 0.0 };
		let parts = [part(1, 0, 0, [1.0; 4]), part(2, 3, 3, [0.5, 1.0, 0.0, 1.0])];
		let picture = paint(&parts, &|p| Some(if p.icon == 1 { &base } else { &dot })).unwrap();
		assert_eq!(picture.dimensions(), (4, 4));
		assert_eq!(picture.get_pixel(3, 0).0, [100, 200, 0, 255]);
		assert_eq!(picture.get_pixel(0, 3).0, [10, 20, 30, 255]);
	}
}
