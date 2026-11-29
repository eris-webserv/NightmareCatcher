use super::{
	Applied, Aux, Box4, Ctx, Walk, grow,
	kernel::{Kernel, Line, MAX_TAPS, outline_passes, spread_passes},
	meet, params, rnd, texels, whole,
};
use crate::{
	compose::union,
	filterargs::{Bloom, Blur, DropShadow, Outline},
	gpu::passes::{PassParams, Shader},
};

struct Read {
	surf: usize,
	clip: [i32; 4],
	mode: i32,
	col: [f32; 4],
	thr: [f32; 3],
	shift: [f32; 2],
	plain: bool,
}

impl Read {
	fn new(surf: usize, clip: [i32; 4]) -> Self {
		Self {
			surf,
			clip,
			mode: 0,
			col: [0.0; 4],
			thr: [0.0; 3],
			shift: [0.0; 2],
			plain: false,
		}
	}
}

struct Prepared {
	surf: usize,
	made: Option<usize>,
}

fn premultiplied(c: [u8; 4]) -> [f32; 4] {
	let a = f32::from(c[3]) / 255.0;
	[
		f32::from(c[0]) / 255.0 * a,
		f32::from(c[1]) / 255.0 * a,
		f32::from(c[2]) / 255.0 * a,
		a,
	]
}

fn within(area: Option<Box4>, bx: Box4) -> bool {
	let Some(b) = area.map(rnd) else {
		return true;
	};
	let c = rnd(bx);
	b[0] >= c[0] && b[1] >= c[1] && b[2] <= c[2] && b[3] <= c[3]
}

impl Walk<'_, '_> {
	fn finish(&mut self, t: usize, s: usize, bx: Option<Box4>) -> usize {
		let whole = self.surfs[s].whole;
		self.surfs[t].bounds = if whole { self.surfs[s].bounds } else { bx };
		self.surfs[t].whole = whole;
		t
	}

	fn content_of(&self, s: usize, bx: Box4) -> Option<Box4> {
		self.surfs[s].area.and_then(|area| meet(rnd(area), rnd(bx)))
	}

	fn kernel_of(&mut self, size: f32, what: &str) -> Option<Kernel> {
		if size == 0.0 {
			return None;
		}
		let k = Kernel::of(f64::from(size))?;
		if k.cut {
			self.note(format!("filter {what}: size {size} cut to {MAX_TAPS} taps"));
		}
		Some(k)
	}

	fn add_taps(&mut self, k: &Kernel) -> i32 {
		let start = self.taps.len() as i32;
		self.taps.extend(k.k.iter().map(|&w| w as f32));
		start
	}

	fn prepared(&mut self, src: &Read, from: Box4) -> Prepared {
		if src.plain && src.mode == 0 && src.shift == [0.0, 0.0] {
			return Prepared {
				surf: src.surf,
				made: None,
			};
		}
		let t = self.surface([0.0; 4]);
		if let Some(r) = meet(from, whole(self.env.frame)) {
			let mut p = params(r);
			Self::set_read(&mut p, src);
			p.info[2] = src.mode;
			p.info[3] = i32::from(src.shift.iter().any(|v| v.fract() != 0.0));
			self.queue_pass(t, Shader::BlurPrep, src.surf, Aux::None, p);
		}
		Prepared {
			surf: t,
			made: Some(t),
		}
	}

	fn set_read(p: &mut PassParams, src: &Read) {
		p.ints = src.clip;
		p.v[0] = src.col;
		p.v[1] = [src.thr[0], src.thr[1], src.thr[2], 0.0];
		p.v[2] = [src.shift[0], src.shift[1], 0.0, 0.0];
	}

	fn conv(&mut self, target: usize, src: usize, rect: Box4, dir: [i32; 2], k: &Kernel) {
		let mut p = params(rect);
		p.ints = [dir[0], dir[1], 0, 0];
		p.info[2] = self.add_taps(k);
		p.info[3] = k.k.len() as i32;
		p.v[3] = [0.0, 0.0, -(k.r as f32), 0.0];
		self.queue_pass(target, Shader::BlurConv, src, Aux::None, p);
	}

	#[allow(clippy::too_many_arguments)]
	fn finish_pass(
		&mut self,
		target: usize,
		img: &Read,
		b: usize,
		rect: Box4,
		op: i32,
		k: Option<&Kernel>,
		tint: [f32; 4],
	) {
		let mut p = params(rect);
		Self::set_read(&mut p, img);
		p.v[2] = tint;
		p.v[3] = [op as f32, f32::from(u8::from(k.is_some())), 0.0, 0.0];
		if let Some(k) = k {
			p.info[2] = self.add_taps(k);
			p.info[3] = k.k.len() as i32;
			p.v[3][2] = -(k.r as f32);
		}
		self.queue_pass(target, Shader::BlurFinal, img.surf, Aux::Surface(b), p);
	}

	#[allow(clippy::too_many_arguments)]
	fn blur_and_finish(
		&mut self,
		src: &Read,
		from: Box4,
		k: &Kernel,
		out: Box4,
		op: i32,
		img: &Read,
		tint: [f32; 4],
	) -> usize {
		let w = whole(self.env.frame);
		let pre = self.prepared(src, from);
		let r = k.r as f32;
		let r1 = meet(grow(from, r, r, r, r), w);
		let t1 = self.surface([0.0; 4]);
		if let Some(r1) = r1 {
			self.conv(t1, pre.surf, r1, [1, 0], k);
		}
		if let Some(made) = pre.made {
			self.release(made);
		}
		let t = self.surface([0.0; 4]);
		let ro = meet(out, w);
		if let Some(ro) = ro {
			self.finish_pass(t, img, t1, ro, op, Some(k), tint);
		}
		self.release(t1);
		self.surfs[t].area = ro;
		t
	}

	fn finish_only(&mut self, b: usize, out: Box4, op: i32, img: &Read, tint: [f32; 4]) -> usize {
		let t = self.surface([0.0; 4]);
		let ro = meet(out, whole(self.env.frame));
		if let Some(ro) = ro {
			self.finish_pass(t, img, b, ro, op, None, tint);
		}
		self.surfs[t].area = ro;
		t
	}

	fn line_passes(
		&mut self,
		src: &Read,
		from: Box4,
		passes: &[Line],
		colour: [f32; 4],
	) -> (usize, Box4, f32) {
		let w = whole(self.env.frame);
		let pre = self.prepared(src, from);
		let mut cur: Option<usize> = None;
		let mut bx = from;
		let mut g = 0.0;
		for ps in passes {
			let t = self.surface([0.0; 4]);
			let r = ps.r as f32;
			bx = grow(bx, r, r, r, r);
			let rr = meet(
				if ps.inv {
					bx
				} else {
					grow(bx, 1.0, 1.0, 1.0, 1.0)
				},
				w,
			);
			let stex = cur.unwrap_or(pre.surf);
			let kind = if ps.spread {
				4
			} else if ps.inv {
				if ps.sharp { 3 } else { 2 }
			} else if ps.sharp {
				1
			} else {
				0
			};
			let size = ps.size as f32;
			let dd = if ps.diag {
				(ps.size * 0.7071067690849304) as f32
			} else {
				size
			};
			if let Some(rr) = rr {
				let mut p = params(rr);
				p.ints[0] = kind;
				p.v[4] = [size, dd, 0.0, 0.0];
				p.v[5] = colour;
				self.queue_pass(t, Shader::BlurLine, stex, Aux::None, p);
			}
			match cur {
				Some(cur) => self.release(cur),
				None => {
					if let Some(made) = pre.made {
						self.release(made);
					}
				}
			}
			cur = Some(t);
			self.surfs[t].area = rr;
			g += r;
		}
		(cur.expect("an outline has a pass"), bx, g)
	}

	pub(super) fn blur(&mut self, s: usize, p: &Blur, ctx: &mut Ctx) -> Option<Applied> {
		let Some(k) = self.kernel_of(p.size, "blur") else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let Some(ib) = ctx.bx.or(self.surfs[s].area) else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let g = k.g as f32;
		let bx = grow(ib, g, g, g, g);
		ctx.grew([g; 4]);
		let Some(c) = self.content_of(s, ib) else {
			return Some(Applied { s, bx: Some(bx) });
		};
		let mut src = Read::new(s, texels(self.env.frame, rnd(ib)));
		src.plain = within(self.surfs[s].area, ib);
		let img = Read::new(s, [0; 4]);
		let r = k.r as f32;
		let t = self.blur_and_finish(&src, c, &k, grow(c, r, r, r, r), 0, &img, [0.0; 4]);
		let t = self.finish(t, s, Some(bx));
		Some(Applied { s: t, bx: Some(bx) })
	}

	pub(super) fn outline(&mut self, s: usize, p: &Outline, ctx: &mut Ctx) -> Option<Applied> {
		if p.size == 0.0 {
			return Some(Applied { s, bx: ctx.bx });
		}
		let passes = outline_passes(f64::from(p.size), u32::from(p.flags));
		let col = premultiplied(p.color);
		let Some(ib) = ctx.bx.or(self.surfs[s].area) else {
			return Some(Applied { s, bx: None });
		};
		let clip = texels(self.env.frame, rnd(ib));
		let mut src = Read::new(s, clip);
		src.plain = within(self.surfs[s].area, ib);
		if p.size > 0.0 {
			let g = passes.iter().map(|q| q.r).sum::<f64>() as f32;
			let bx = grow(ib, g, g, g, g);
			ctx.grew([g; 4]);
			let Some(c) = self.content_of(s, ib) else {
				return Some(Applied { s, bx: Some(bx) });
			};
			let (last, ..) = self.line_passes(&src, c, &passes, col);
			let t = self.finish(last, s, Some(bx));
			return Some(Applied { s: t, bx: Some(bx) });
		}
		if self.surfs[s].area.is_none() {
			return Some(Applied { s, bx: ctx.bx });
		}
		let (last, ..) = self.line_passes(&src, rnd(ib), &passes, col);
		let img = Read::new(s, clip);
		let t = self.finish_only(last, rnd(ib), 4, &img, [0.0; 4]);
		self.release(last);
		let t = self.finish(t, s, ctx.bx);
		Some(Applied { s: t, bx: ctx.bx })
	}

	pub(super) fn drop_shadow(
		&mut self,
		s: usize,
		p: &DropShadow,
		ctx: &mut Ctx,
	) -> Option<Applied> {
		let Some(ib) = ctx.bx.or(self.surfs[s].area) else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let (x, y) = (p.x, p.y);
		let frame = self.env.frame;
		let clip = texels(frame, rnd(ib));
		let c = self.content_of(s, ib);
		let k = self.kernel_of(p.size, "drop_shadow");
		let lines = if p.offset > 0.0 {
			outline_passes(f64::from(p.offset), 0)
		} else {
			Vec::new()
		};
		let img = Read::new(s, clip);
		let mut from = c.map(|c| rnd([c[0] + x, c[1] + y, c[2] + x, c[3] + y]));
		let mut src = Read::new(s, clip);
		src.shift = [x, y];
		src.plain = within(self.surfs[s].area, ib);
		let mut tmp = None;
		if let Some(f) = from
			&& !lines.is_empty()
		{
			let (last, bx, _) = self.line_passes(&src, f, &lines, [1.0; 4]);
			tmp = Some(last);
			from = Some(bx);
			src = Read::new(last, [0, 0, frame.w as i32, frame.h as i32]);
			src.plain = true;
		}
		let one = Kernel::one();
		if p.size < 0.0 {
			if self.surfs[s].area.is_none() {
				if let Some(tmp) = tmp {
					self.release(tmp);
				}
				return Some(Applied { s, bx: ctx.bx });
			}
			let tint = [
				f32::from(p.color[0]) / 255.0,
				f32::from(p.color[1]) / 255.0,
				f32::from(p.color[2]) / 255.0,
				f32::from(p.color[3]) / 255.0,
			];
			let k = k.as_ref().unwrap_or(&one);
			let t = match from {
				Some(from) => self.blur_and_finish(&src, from, k, rnd(ib), 2, &img, tint),
				None => {
					let z = self.surface([0.0; 4]);
					let t = self.finish_only(z, rnd(ib), 2, &img, tint);
					self.release(z);
					t
				}
			};
			if let Some(tmp) = tmp {
				self.release(tmp);
			}
			let t = self.finish(t, s, ctx.bx);
			return Some(Applied { s: t, bx: ctx.bx });
		}
		let k = k.as_ref().unwrap_or(&one);
		let away = |v: f32| if v <= 0.0 { v.floor() } else { v.ceil() };
		let (ex, ey) = (away(x), away(y));
		let g = (lines.iter().map(|q| q.r).sum::<f64>() + k.g) as f32;
		let (l, d, r, u) = (
			(-ex).max(0.0) + g,
			(-ey).max(0.0) + g,
			ex.max(0.0) + g,
			ey.max(0.0) + g,
		);
		let bx = grow(ib, l, d, r, u);
		ctx.grew([l, d, r, u]);
		let (Some(c), Some(from)) = (c, from) else {
			if let Some(tmp) = tmp {
				self.release(tmp);
			}
			return Some(Applied { s, bx: Some(bx) });
		};
		src.mode = 1;
		src.col = premultiplied(p.color);
		let kr = k.r as f32;
		let out = union(Some(c), Some(grow(from, kr, kr, kr, kr))).expect("two boxes have a union");
		let t = self.blur_and_finish(&src, from, k, out, 1, &img, [0.0; 4]);
		if let Some(tmp) = tmp {
			self.release(tmp);
		}
		let t = self.finish(t, s, Some(bx));
		Some(Applied { s: t, bx: Some(bx) })
	}

	pub(super) fn bloom(&mut self, s: usize, p: &Bloom, ctx: &mut Ctx) -> Option<Applied> {
		let (alpha, size, off) = (p.alpha, p.size, p.offset);
		if alpha == 0 || !(size >= 0.001 || off >= 0.001) {
			return Some(Applied { s, bx: ctx.bx });
		}
		let Some(ib) = ctx.bx.or(self.surfs[s].area) else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let frame = self.env.frame;
		let clip = texels(frame, rnd(ib));
		let Some(c) = self.content_of(s, ib) else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let thr = p.threshold.map(|v| f32::from(v) / 255.0);
		let mut src = Read::new(s, clip);
		src.mode = 2;
		src.thr = thr;
		let mut from = c;
		let mut tmp = None;
		if off > 0.0 {
			let passes = spread_passes(f64::from(off));
			let (last, bx, _) = self.line_passes(&src, c, &passes, [0.0; 4]);
			tmp = Some(last);
			from = bx;
			src = Read::new(last, [0, 0, frame.w as i32, frame.h as i32]);
			src.plain = true;
		}
		let one = Kernel::one();
		let k = if size > 0.001 {
			self.kernel_of(size, "bloom")
		} else {
			None
		};
		let k = k.as_ref().unwrap_or(&one);
		let mut img = Read::new(s, clip);
		img.thr = thr;
		let tint = [0.0, 0.0, 0.0, f32::from(alpha) / 255.0];
		let t = self.blur_and_finish(&src, from, k, rnd(ib), 3, &img, tint);
		if let Some(tmp) = tmp {
			self.release(tmp);
		}
		let t = self.finish(t, s, ctx.bx);
		Some(Applied { s: t, bx: ctx.bx })
	}
}
