use std::sync::Arc;

use crate::types::Filter;

#[derive(Clone, Debug, PartialEq)]
pub struct Image {
	pub render_source: Option<Arc<str>>,
	pub icon: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Args {
	Blur(Blur),
	Outline(Outline),
	DropShadow(DropShadow),
	MotionBlur(MotionBlur),
	Wave(Wave),
	Ripple(Ripple),
	Alpha(Alpha),
	Displace(Displace),
	Color(Color),
	RadialBlur(RadialBlur),
	AngularBlur(AngularBlur),
	Rays(Rays),
	Layer(Layer),
	Bloom(Bloom),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Blur {
	pub size: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
	pub size: f32,
	pub color: [u8; 4],
	pub flags: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DropShadow {
	pub x: f32,
	pub y: f32,
	pub size: f32,
	pub offset: f32,
	pub color: [u8; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct MotionBlur {
	pub x: f32,
	pub y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wave {
	pub x: f32,
	pub y: f32,
	pub size: f32,
	pub offset: f32,
	pub flags: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ripple {
	pub x: f32,
	pub y: f32,
	pub size: f32,
	pub repeat: f32,
	pub radius: f32,
	pub falloff: f32,
	pub flags: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Alpha {
	pub x: f32,
	pub y: f32,
	pub mask: Image,
	pub flags: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Displace {
	pub x: f32,
	pub y: f32,
	pub size: f32,
	pub map: Image,
	pub flags: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Color {
	pub matrix: Option<[f32; 20]>,
	pub space: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RadialBlur {
	pub x: f32,
	pub y: f32,
	pub size: f32,
	pub offset: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AngularBlur {
	pub x: f32,
	pub y: f32,
	pub size: f32,
	pub offset: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rays {
	pub x: f32,
	pub y: f32,
	pub size: f32,
	pub color: Option<[f32; 20]>,
	pub offset: f32,
	pub density: f32,
	pub threshold: f32,
	pub factor: f32,
	pub flags: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
	pub x: f32,
	pub y: f32,
	pub image: Image,
	pub flags: u16,
	pub color: Option<[f32; 20]>,
	pub transform: Option<[f32; 6]>,
	pub blend_mode: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bloom {
	pub threshold: [u8; 3],
	pub alpha: u8,
	pub size: f32,
	pub offset: f32,
}

impl Args {
	pub fn of(f: &Filter) -> Option<Self> {
		let [
			size,
			offset,
			x,
			y,
			repeat_or_density,
			falloff_or_threshold,
			factor,
		] = f.values;
		let image = || Image {
			render_source: (!f.render_source.is_empty())
				.then(|| String::from_utf8_lossy(&f.render_source).into()),
			icon: f.icon_used(),
		};
		let [r, g, b, a] = f.color.to_le_bytes();
		Some(match f.kind {
			1 => Self::Blur(Blur { size }),
			2 => Self::Outline(Outline {
				size,
				color: [r, g, b, a],
				flags: f.flags,
			}),
			3 => Self::DropShadow(DropShadow {
				x,
				y,
				size,
				offset,
				color: [r, g, b, a],
			}),
			4 => Self::MotionBlur(MotionBlur { x, y }),
			5 => Self::Wave(Wave {
				x,
				y,
				size,
				offset,
				flags: f.flags,
			}),
			6 => Self::Ripple(Ripple {
				x,
				y,
				size,
				repeat: repeat_or_density,
				radius: offset,
				falloff: falloff_or_threshold,
				flags: f.flags,
			}),
			7 => Self::Alpha(Alpha {
				x,
				y,
				mask: image(),
				flags: f.flags,
			}),
			8 => Self::Displace(Displace {
				x,
				y,
				size,
				map: image(),
				flags: f.flags,
			}),
			9 => Self::Color(Color {
				matrix: f.color_matrix,
				space: f.flags,
			}),
			10 => Self::RadialBlur(RadialBlur { x, y, size, offset }),
			11 => Self::AngularBlur(AngularBlur { x, y, size, offset }),
			12 => Self::Rays(Rays {
				x,
				y,
				size,
				color: f.color_matrix,
				offset,
				density: repeat_or_density,
				threshold: falloff_or_threshold,
				factor,
				flags: f.flags,
			}),
			13 => Self::Layer(Layer {
				x,
				y,
				image: image(),
				flags: f.flags,
				color: f.color_matrix,
				transform: f.transform,
				blend_mode: f.blend_mode,
			}),
			14 => Self::Bloom(Bloom {
				threshold: [r, g, b],
				alpha: a,
				size,
				offset,
			}),
			_ => return None,
		})
	}

	pub fn name(&self) -> &'static str {
		match self {
			Self::Blur(_) => "blur",
			Self::Outline(_) => "outline",
			Self::DropShadow(_) => "drop_shadow",
			Self::MotionBlur(_) => "motion_blur",
			Self::Wave(_) => "wave",
			Self::Ripple(_) => "ripple",
			Self::Alpha(_) => "alpha",
			Self::Displace(_) => "displace",
			Self::Color(_) => "color",
			Self::RadialBlur(_) => "radial_blur",
			Self::AngularBlur(_) => "angular_blur",
			Self::Rays(_) => "rays",
			Self::Layer(_) => "layer",
			Self::Bloom(_) => "bloom",
		}
	}
}

pub struct Blended {
	pub values: &'static [usize],
	pub color: bool,
	pub matrix: bool,
	pub transform: bool,
}

pub fn blended(kind: u8) -> Option<Blended> {
	const SIZE: usize = 0;
	const OFFSET: usize = 1;
	const X: usize = 2;
	const Y: usize = 3;
	const REPEAT_OR_DENSITY: usize = 4;
	const FALLOFF_OR_THRESHOLD: usize = 5;
	const FACTOR: usize = 6;
	let values: &'static [usize] = match kind {
		1 | 2 => &[SIZE],
		3 | 5 | 10 | 11 => &[X, Y, SIZE, OFFSET],
		4 | 7 | 13 => &[X, Y],
		6 => &[X, Y, SIZE, REPEAT_OR_DENSITY, OFFSET, FALLOFF_OR_THRESHOLD],
		8 => &[X, Y, SIZE],
		9 => &[],
		12 => &[
			X,
			Y,
			SIZE,
			OFFSET,
			REPEAT_OR_DENSITY,
			FALLOFF_OR_THRESHOLD,
			FACTOR,
		],
		14 => &[SIZE, OFFSET],
		_ => return None,
	};
	Some(Blended {
		values,
		color: matches!(kind, 2 | 3 | 14),
		matrix: matches!(kind, 9 | 12 | 13),
		transform: kind == 13,
	})
}
