use super::{Applied, Aux, Box4, Ctx, Walk, kernel::paired_kernel, meet, params, whole};
use crate::{
	compose::union,
	filterargs::{
		Alpha, AngularBlur, Args, Displace, Layer, MotionBlur, RadialBlur, Rays, Ripple, Wave,
	},
	gpu::passes::{PassParams, Shader},
};

const WAVE_SIDEWAYS: u16 = 1;
const WAVE_BOUNDED: u16 = 2;
const FILTER_OVERLAY: u16 = 1;
const FILTER_UNDERLAY: u16 = 2;
const MASK_INVERSE: u16 = 1;

fn put_floats(p: &mut PassParams, base: usize, values: &[f32]) {
	for (i, &v) in values.iter().enumerate() {
		p.v[base + i / 4][i % 4] = v;
	}
}

fn transform_box([x1, y1, x2, y2]: Box4, [a, b, c, d, e, f]: [f32; 6], w: f32, h: f32) -> Box4 {
	let eps = 1e-4_f32;
	let (hw, hh) = (w * 0.5, h * 0.5);
	let (p0x, p0y) = (x1 - hw, y1 - hh);
	let x = (a * p0x - b * p0y + c) + hw;
	let y = (p0y * e - p0x * d - f) + hh;
	let (ax, ay) = (a * (x2 - x1), -(x2 - x1) * d);
	let (bx, by) = (b * (y1 - y2), -(y1 - y2) * e);
	let xmin = x.min(x + ax) + 0.0_f32.min(bx);
	let xmax = x.max(x + ax) + 0.0_f32.max(bx);
	let ymin = y.min(y + ay) + 0.0_f32.min(by);
	let ymax = y.max(y + ay) + 0.0_f32.max(by);
	let (nx1, ny1) = ((xmin + eps).floor(), (ymin + eps).floor());
	let (mut nx2, mut ny2) = ((xmax - eps).ceil(), (ymax - eps).ceil());
	if nx2 <= nx1 {
		nx2 = nx1 + 1.0;
	}
	if ny2 <= ny1 {
		ny2 = ny1 + 1.0;
	}
	if (((x2 - x1) as i32 - (nx2 - nx1) as i32) & 1) != 0 {
		nx2 += 1.0;
	}
	if (((y2 - y1) as i32 - (ny2 - ny1) as i32) & 1) != 0 {
		ny2 += 1.0;
	}
	[nx1, ny1, nx2, ny2]
}

impl Walk<'_, '_> {
	fn src_pass(
		&mut self,
		s: usize,
		bx: Box4,
		out: Box4,
		shader: Shader,
		aux: Aux,
		mut p: PassParams,
	) -> Applied {
		let area = meet(out, whole(self.env.frame));
		let t = self.surface([0.0; 4]);
		let source = &self.surfs[s];
		let (is_whole, bounds) = (source.whole, source.bounds);
		self.surfs[t].whole = is_whole;
		self.surfs[t].bounds = if is_whole {
			bounds
		} else {
			union(bounds, area)
		};
		if let Some(area) = area {
			p.rect = area;
			p.bx = bx;
			self.queue_pass(t, shader, s, aux, p);
		}
		self.surfs[t].area = area;
		Applied {
			s: t,
			bx: Some(out),
		}
	}

	pub(super) fn displace(&mut self, s: usize, p: &Displace, ctx: &mut Ctx) -> Option<Applied> {
		let Some(bx) = ctx.bx.or(self.surfs[s].area) else {
			return Some(Applied { s, bx: ctx.bx });
		};
		if p.size.abs() < 0.001 {
			return Some(Applied { s, bx: ctx.bx });
		}
		let map = self.image_of(&p.map, "displace")?;
		let (w, h) = (bx[2] - bx[0], bx[3] - bx[1]);
		let (mw, mh) = (map.rect[2], map.rect[3]);
		let mx = (w - mw) / 2.0 + p.x;
		let my = (h - mh) / 2.0 - p.y;
		let flags = i32::from(p.flags & FILTER_OVERLAY) | if map.premultiplied { 2 } else { 0 };
		let mut pass = params([0.0; 4]);
		pass.img = map.rect;
		pass.v[0] = [mx, my, mw, mh];
		pass.v[1] = [p.size, flags as f32, 0.0, 0.0];
		Some(self.src_pass(s, bx, bx, Shader::Displace, map.aux, pass))
	}

	pub(super) fn layer(&mut self, s: usize, p: &Layer, ctx: &mut Ctx) -> Option<Applied> {
		let found = self.image_of(&p.image, "layer")?;
		let Some(bx) = ctx.bx.or(self.surfs[s].area) else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let (w, h) = (bx[2] - bx[0], bx[3] - bx[1]);
		let (lw, lh) = (found.rect[2], found.rect[3]);
		let [gl, gb, gr, gt] = ctx.grown;
		let mut tint = [1.0; 4];
		let mut matrix = None;
		if let Some(m) = p.color {
			let diagonal = [m[0], m[5], m[10], m[15]];
			let off = [1, 2, 3, 4, 6, 7, 8, 9, 11, 12, 13, 14, 16, 17, 18, 19]
				.iter()
				.any(|&i| m[i] != 0.0);
			if !off && diagonal.iter().all(|v| (0.0..=1.0).contains(v)) {
				tint = diagonal;
			} else {
				matrix = Some(m);
			}
		}
		let lx = ((w - gr + gl - lw) / 2.0).trunc() + p.x.trunc();
		let ly = ((h - gb + gt - lh) / 2.0).trunc() - p.y.trunc();
		let (bx1, by1) = (lx - gt, ly - gl);
		let mut grown_box = [bx1, by1, bx1 + lw, by1 + lh];
		if let Some(t) = p.transform {
			grown_box = transform_box(grown_box, t, lw, lh);
		}
		let [bx1, by1, bx2, by2] = grown_box;
		let blend = i32::from(p.blend_mode);
		let under = p.flags & 3 == FILTER_UNDERLAY;
		let grows = blend < 4;
		if !grows && under {
			return Some(Applied { s, bx: ctx.bx });
		}
		let (left, top, right, bottom) = if grows {
			(
				bx1.min(0.0),
				by1.min(0.0),
				(bx2 - w).max(0.0),
				(by2 - h).max(0.0),
			)
		} else {
			(0.0, 0.0, 0.0, 0.0)
		};
		let out = [bx[0] + left, bx[1] - bottom, bx[2] + right, bx[3] - top];
		ctx.grew([-left, bottom, right, -top]);
		let (mut inverse, mut offset) = ([1.0, 0.0, 0.0, 1.0], [0.0, 0.0]);
		if let Some([a, b, c, d, e, f]) = p.transform {
			let det = a * e - b * d;
			inverse = if det.abs() < 1e-9 {
				[0.0; 4]
			} else {
				[e / det, -b / det, -d / det, a / det]
			};
			offset = [c, f];
		}
		let mut pass = params([0.0; 4]);
		pass.img = found.rect;
		pass.v[0] = [lx + lw / 2.0, ly + lh / 2.0, lw, lh];
		pass.v[1] = inverse;
		pass.v[2] = [offset[0], offset[1], 0.0, 0.0];
		pass.v[3] = tint;
		if let Some(m) = matrix {
			put_floats(&mut pass, 4, &m);
		}
		pass.ints = [
			blend,
			i32::from(under),
			i32::from(matrix.is_some()),
			i32::from(found.premultiplied),
		];
		Some(self.src_pass(s, bx, out, Shader::Layer, found.aux, pass))
	}

	pub(super) fn rays(&mut self, s: usize, p: &Rays, ctx: &mut Ctx) -> Option<Applied> {
		let size = p.size.abs();
		let Some(bx) = ctx.bx.or(self.surfs[s].area) else {
			return Some(Applied { s, bx: ctx.bx });
		};
		if size < 0.01 || p.threshold > 1.0 {
			return Some(Applied { s, bx: ctx.bx });
		}
		let threshold = p.threshold.max(0.0);
		let period = p.density.abs().floor().max(1.0);
		let factor = p.factor.clamp(0.0, 1.0);
		let mut flags = p.flags & 3;
		if flags == FILTER_OVERLAY | FILTER_UNDERLAY {
			flags = if ctx.plane { 1 } else { 2 };
		}
		let (w, h) = (bx[2] - bx[0], bx[3] - bx[1]);
		let (cx, cy) = (w * 0.5 + p.x, h * 0.5 - p.y);
		let (mut gx, mut gy) = (0.0_f32, 0.0_f32);
		if cx >= 0.0 && cx < w && cy >= 0.0 && cy <= h {
			let reach = |a: f32, b: f32| {
				((size - a) - 0.0625)
					.ceil()
					.max(((size - b) - 0.0625).ceil())
					.clamp(0.0, 100.0)
			};
			gx = reach(cx, w - cx);
			gy = reach(cy, h - cy);
		}
		let color = p.color.map_or([1.0; 4], |m| [m[0], m[5], m[10], m[15]]);
		let out = [bx[0] - gx, bx[1] - gy, bx[2] + gx, bx[3] + gy];
		ctx.grew([gx, gy, gx, gy]);
		let mut pass = params([0.0; 4]);
		pass.v[0] = [cx, cy, size, threshold];
		pass.v[1] = [period, factor, p.offset, f32::from(flags)];
		pass.v[2] = color;
		Some(self.src_pass(s, bx, out, Shader::Rays, Aux::None, pass))
	}

	pub(super) fn waves(&mut self, s: usize, batch: &[Args], ctx: &mut Ctx) -> Option<Applied> {
		let waves: Vec<&Wave> = batch
			.iter()
			.filter_map(|a| match a {
				Args::Wave(w) => Some(w),
				_ => None,
			})
			.collect();
		let Some(mut bx) = ctx.bx.or(self.surfs[s].area) else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let mut cur = s;
		let mut i = 0;
		while i < waves.len() {
			let mut j = i + 1;
			while j < waves.len()
				&& waves[j].flags & !WAVE_SIDEWAYS == waves[i].flags & !WAVE_SIDEWAYS
			{
				j += 1;
			}
			let (next, next_box) = self.wave_pass(cur, &waves[i..j], bx, ctx);
			if next != cur && cur != s {
				self.release(cur);
			}
			cur = next;
			bx = next_box;
			i = j;
		}
		Some(Applied {
			s: cur,
			bx: Some(bx),
		})
	}

	fn wave_pass(&mut self, s: usize, list: &[&Wave], bx: Box4, ctx: &mut Ctx) -> (usize, Box4) {
		struct One {
			dir: [f64; 2],
			push: [f64; 2],
			offset: f64,
			bounded: bool,
		}
		let mut waves = Vec::new();
		for p in list {
			let (size, x, y) = (f64::from(p.size), f64::from(p.x), f64::from(-p.y));
			if size.abs() < 0.001 {
				continue;
			}
			let d2 = x * x + y * y;
			if d2 < 1e-6 {
				continue;
			}
			let k = 1.0 / d2;
			let q = k.sqrt() * size;
			let push = if p.flags & WAVE_SIDEWAYS != 0 {
				[-y * q, x * q]
			} else {
				[x * q, y * q]
			};
			waves.push(One {
				dir: [k * x, k * y],
				push,
				offset: f64::from(p.offset) % 1.0,
				bounded: p.flags & WAVE_BOUNDED != 0,
			});
		}
		let Some(first) = waves.first() else {
			return (s, bx);
		};
		let bounded = first.bounded;
		let (mut gx, mut gy) = (0.0_f32, 0.0_f32);
		if !bounded {
			let reach = |axis: usize| {
				waves
					.iter()
					.map(|w| f64::from(w.push[axis] as f32).abs())
					.sum::<f64>()
					.ceil()
					.min(32.0) as f32
			};
			gx = reach(0);
			gy = reach(1);
		}
		let (w, h) = (bx[2] - bx[0], bx[3] - bx[1]);
		let out = [bx[0] - gx, bx[1] - gy, bx[2] + gx, bx[3] + gy];
		ctx.grew([gx, gy, gx, gy]);
		let mut pass = params([0.0; 4]);
		for (i, wave) in waves.iter().enumerate() {
			pass.v[i] = [
				wave.dir[0] as f32,
				wave.dir[1] as f32,
				wave.push[0] as f32,
				wave.push[1] as f32,
			];
		}
		let offsets: Vec<f32> = waves.iter().map(|w| w.offset as f32).collect();
		put_floats(&mut pass, 10, &offsets);
		pass.v[13] = [w, h, (w + 2.0 * gx) / w, (h + 2.0 * gy) / h];
		pass.ints = [waves.len() as i32, i32::from(bounded), 0, 0];
		let applied = self.src_pass(s, bx, out, Shader::Wave, Aux::None, pass);
		(applied.s, out)
	}

	pub(super) fn ripples(&mut self, s: usize, batch: &[Args], ctx: &mut Ctx) -> Option<Applied> {
		let ripples: Vec<&Ripple> = batch
			.iter()
			.filter_map(|a| match a {
				Args::Ripple(r) => Some(r),
				_ => None,
			})
			.collect();
		let Some(mut bx) = ctx.bx.or(self.surfs[s].area) else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let mut cur = s;
		let mut i = 0;
		while i < ripples.len() {
			let mut j = i + 1;
			while j < ripples.len() && ripples[j].flags == ripples[i].flags {
				j += 1;
			}
			let (next, next_box) = self.ripple_pass(cur, &ripples[i..j], bx, ctx);
			if next != cur && cur != s {
				self.release(cur);
			}
			cur = next;
			bx = next_box;
			i = j;
		}
		Some(Applied {
			s: cur,
			bx: Some(bx),
		})
	}

	fn ripple_pass(
		&mut self,
		s: usize,
		list: &[&Ripple],
		bx: Box4,
		ctx: &mut Ctx,
	) -> (usize, Box4) {
		struct One {
			centre: [f32; 2],
			repeat: f32,
			falloff: f32,
			size: f32,
			radius: f32,
			bounded: bool,
		}
		let (w, h) = (bx[2] - bx[0], bx[3] - bx[1]);
		let mut ripples = Vec::new();
		for p in list {
			let repeat = p.repeat.abs();
			if !(p.size.abs() > 0.001 && repeat > 0.001 && p.falloff >= 0.0) {
				continue;
			}
			ripples.push(One {
				centre: [w * 0.5 + p.x, h * 0.5 - p.y],
				repeat,
				falloff: p.falloff * 2.5,
				size: p.size,
				radius: p.radius / p.repeat,
				bounded: p.flags & WAVE_BOUNDED != 0,
			});
		}
		let Some(first) = ripples.first() else {
			return (s, bx);
		};
		let bounded = first.bounded;
		let g = if bounded {
			0.0
		} else {
			ripples.iter().map(|r| r.size).sum::<f32>().ceil().min(32.0)
		};
		let out = [bx[0] - g, bx[1] - g, bx[2] + g, bx[3] + g];
		ctx.grew([g; 4]);
		let mut pass = params([0.0; 4]);
		for (i, r) in ripples.iter().enumerate() {
			pass.v[i] = [r.centre[0], r.centre[1], r.repeat, r.falloff];
			let slot = &mut pass.v[10 + i / 2];
			let at = (i % 2) * 2;
			slot[at] = r.size;
			slot[at + 1] = r.radius;
		}
		pass.ints = [ripples.len() as i32, i32::from(bounded), 0, 0];
		let applied = self.src_pass(s, bx, out, Shader::Ripple, Aux::None, pass);
		(applied.s, out)
	}

	#[allow(clippy::too_many_arguments)]
	fn line_pass(
		&mut self,
		s: usize,
		bx: Box4,
		out: Box4,
		kind: i32,
		kernel: (&[f64], &[f64]),
		v: [f32; 3],
		angles: Option<([f32; 10], [f32; 10])>,
	) -> Applied {
		let (offset, weight) = kernel;
		let n = weight.len().min(10);
		let mut pass = params([0.0; 4]);
		let mut taps = [0.0_f32; 20];
		for (i, &o) in offset.iter().take(10).enumerate() {
			taps[i] = o as f32;
		}
		for (i, &w) in weight.iter().take(10).enumerate() {
			taps[10 + i] = w as f32;
		}
		put_floats(&mut pass, 0, &taps);
		if let Some((cos, sin)) = angles {
			put_floats(&mut pass, 5, &cos);
			put_floats(&mut pass, 8, &sin);
		}
		pass.v[11] = [v[0], v[1], v[2], 0.0];
		pass.ints = [n as i32, kind, 0, 0];
		self.src_pass(s, bx, out, Shader::FxLine, Aux::None, pass)
	}

	pub(super) fn motion_blur(
		&mut self,
		s: usize,
		p: &MotionBlur,
		ctx: &mut Ctx,
	) -> Option<Applied> {
		let Some(mut bx) = ctx.bx.or(self.surfs[s].area) else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let fr = |v: f64| f64::from(v as f32);
		let (mut x, mut y) = (f64::from(p.x), f64::from(p.y));
		let mut k2 = x * x + y * y;
		if k2 < 1e-6 {
			return Some(Applied { s, bx: ctx.bx });
		}
		let mut cur = s;
		let mut one = |this: &mut Self, a: f64, b: f64, l2: f64| {
			let l = l2.sqrt();
			let mut k = paired_kernel(if l <= 6.0 { fr(l) } else { 6.0 });
			if l > 6.0 {
				let st = fr(fr(l) / 7.0);
				for o in &mut k.offset {
					*o = fr(*o * st);
				}
			}
			let r = k.offset[k.offset.len() - 1].ceil() as f32;
			let out = [bx[0] - r, bx[1] - r, bx[2] + r, bx[3] + r];
			ctx.grew([r; 4]);
			let res = this.line_pass(
				cur,
				bx,
				out,
				0,
				(&k.offset, &k.weight),
				[(a / l) as f32, (-b / l) as f32, 0.0],
				None,
			);
			if cur != s {
				this.release(cur);
			}
			cur = res.s;
			bx = out;
		};
		while k2 > 36.0 {
			one(self, x, y, x * x + y * y);
			if k2 <= 72.0 {
				let k = fr(6.0 / fr(k2.sqrt()));
				let (kx, ky) = (fr(k * x), fr(k * y));
				one(self, kx, ky, kx * kx + ky * ky);
				let q = fr(((k2 - 36.0) / k2).sqrt());
				k2 -= 36.0;
				x = fr(q * x);
				y = fr(q * y);
				break;
			}
			one(self, x, y, x * x + y * y);
			k2 *= 0.25;
			x = fr(x * 0.5);
			y = fr(y * 0.5);
		}
		one(self, x, y, k2);
		Some(Applied {
			s: cur,
			bx: Some(bx),
		})
	}

	pub(super) fn radial_blur(
		&mut self,
		s: usize,
		p: &RadialBlur,
		ctx: &mut Ctx,
	) -> Option<Applied> {
		let bx = ctx.bx.or(self.surfs[s].area);
		let size = p.size.abs();
		let Some(bx) = bx.filter(|_| size >= 1e-6) else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let kernel = paired_kernel(6.0);
		let st = f64::from(size / 6.0);
		let offsets: Vec<f64> = kernel
			.offset
			.iter()
			.map(|o| f64::from((o * st) as f32))
			.collect();
		let (w, h) = (bx[2] - bx[0], bx[3] - bx[1]);
		Some(self.line_pass(
			s,
			bx,
			bx,
			1,
			(&offsets, &kernel.weight),
			[w / 2.0 + p.x, h / 2.0 - p.y, p.offset.max(0.0)],
			None,
		))
	}

	pub(super) fn angular_blur(
		&mut self,
		s: usize,
		p: &AngularBlur,
		ctx: &mut Ctx,
	) -> Option<Applied> {
		let bx = ctx.bx.or(self.surfs[s].area);
		let size = p.size.abs();
		let Some(bx) = bx.filter(|_| size >= 1e-6) else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let kernel = paired_kernel(6.0);
		let a = f64::from((f64::from(size) * 0.002908881986513734) as f32);
		let mut cos = [0.0_f32; 10];
		let mut sin = [0.0_f32; 10];
		for (i, o) in kernel.offset.iter().take(10).enumerate() {
			cos[i] = (a * o).cos() as f32;
			sin[i] = (a * o).sin() as f32;
		}
		let (w, h) = (bx[2] - bx[0], bx[3] - bx[1]);
		Some(self.line_pass(
			s,
			bx,
			bx,
			2,
			(&kernel.offset, &kernel.weight),
			[w / 2.0 + p.x, h / 2.0 - p.y, p.offset.max(0.0)],
			Some((cos, sin)),
		))
	}

	pub(super) fn mask_swap(&mut self, s: usize, p: &Alpha, ctx: &mut Ctx) -> Option<Applied> {
		let mask = self.image_of(&p.mask, "alpha")?;
		let Some(bx) = ctx.bx.or(self.surfs[s].area) else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let g = ctx.grown;
		let (iw, ih) = (bx[2] - bx[0], bx[3] - bx[1]);
		let (mw, mh) = (mask.rect[2].max(1.0), mask.rect[3].max(1.0));
		if iw <= 0.0 || ih <= 0.0 {
			return Some(Applied { s, bx: ctx.bx });
		}
		let (left, top) = (bx[0] + g[0], bx[3] - g[3]);
		let off_x = ((mw - iw) * 0.5 - g[0]) + p.x;
		let off_y = ((mh - ih) * 0.5 - g[3]) - p.y;
		let out = [left, top - mh, left + mw, top];
		ctx.grown = [0.0; 4];
		let mut pass = params([0.0; 4]);
		pass.img = mask.rect;
		pass.v[0] = [left, top, off_x, off_y];
		pass.ints = [
			i32::from(p.flags & MASK_INVERSE != 0),
			i32::from(mask.premultiplied),
			0,
			0,
		];
		let applied = self.src_pass(s, bx, out, Shader::Swap, mask.aux, pass);
		self.surfs[applied.s].bounds = self.surfs[applied.s].area;
		Some(applied)
	}
}
