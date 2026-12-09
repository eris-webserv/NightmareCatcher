use std::{collections::BTreeMap, sync::Arc};

use dmi::icon::{Icon, IconState};
use image::RgbaImage;
use nc_renderer::{
	compose::{Blend, Composed, Frame, Op, Source},
	gpu::{
		Gpu, Sprite,
		atlas::{Atlas, Upload},
		flags::{LINEAR, PM, SURFACE},
		headless,
		passes::{AUX_ATLAS, AUX_SURFACE, NO_AUX, PassParams, Shader},
	},
	sheets::Sheet,
};

fn identity_step() -> [f32; 20] {
	let mut m = [0.0; 20];
	m[0] = 1.0;
	m[5] = 1.0;
	m[10] = 1.0;
	m[15] = 1.0;
	m
}

fn make_sheet(w: u32, h: u32, pixels: Vec<u8>) -> Arc<Sheet> {
	let img = RgbaImage::from_raw(w, h, pixels).expect("valid rgba buffer");
	let icon = Arc::new(Icon {
		version: dmi::icon::DmiVersion::default(),
		width: w,
		height: h,
		states: vec![IconState {
			name: String::new(),
			dirs: 1,
			frames: 1,
			images: vec![img],
			delay: None,
			loop_flag: Default::default(),
			rewind: false,
			movement: false,
			hotspot: None,
			unknown_settings: None,
		}],
	});
	Arc::new(Sheet::new(icon))
}

fn run_gpu(
	device: &wgpu::Device,
	queue: &wgpu::Queue,
	gpu: &mut Gpu,
	frame: Frame,
	composed: &Composed,
	uploads: &[Upload],
) -> RgbaImage {
	let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
		label: Some("test"),
	});
	let mut early = gpu.run(device, queue, &mut encoder, composed, frame, uploads);
	early.push(encoder.finish());
	queue.submit(early);
	gpu.read(device, queue, 0, 0, frame.w, frame.h)
		.expect("gpu readback")
}

fn composed_base(root: usize, surfaces: usize) -> Composed {
	Composed {
		ops: Vec::new(),
		sprites: Vec::new(),
		particle_textures: Vec::new(),
		steps: vec![identity_step()],
		passes: Vec::new(),
		taps: Vec::new(),
		root,
		surfaces,
		waiting: 0,
		failures: BTreeMap::new(),
		notes: BTreeMap::new(),
		runs: 0,
		picks: Vec::new(),
		required: None,
	}
}

fn assert_close(actual: &RgbaImage, expected: &RgbaImage, tol: u8, context: &str) {
	assert_eq!(actual.dimensions(), expected.dimensions(), "{context}");
	for y in 0..actual.height() {
		for x in 0..actual.width() {
			let a = actual.get_pixel(x, y).0;
			let e = expected.get_pixel(x, y).0;
			for c in 0..4 {
				let diff = a[c].abs_diff(e[c]);
				assert!(
					diff <= tol,
					"{context}: mismatch at ({x}, {y}) channel {c}: actual={a:?}, expected={e:?} (diff={diff} > {tol})"
				);
			}
		}
	}
}

fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
	[
		a[0] + (b[0] - a[0]) * t,
		a[1] + (b[1] - a[1]) * t,
		a[2] + (b[2] - a[2]) * t,
		a[3] + (b[3] - a[3]) * t,
	]
}

fn bilerp(a: [f32; 4], b: [f32; 4], c: [f32; 4], d: [f32; 4], fx: f32, fy: f32) -> [f32; 4] {
	lerp4(lerp4(a, b, fx), lerp4(c, d, fx), fy)
}

fn to_u8_rgba(c: [f32; 4]) -> [u8; 4] {
	[
		(c[0].clamp(0.0, 1.0) * 255.0).round() as u8,
		(c[1].clamp(0.0, 1.0) * 255.0).round() as u8,
		(c[2].clamp(0.0, 1.0) * 255.0).round() as u8,
		(c[3].clamp(0.0, 1.0) * 255.0).round() as u8,
	]
}

fn cpu_gradient_pixel(x: u32, y: u32, w: u32, h: u32) -> [u8; 4] {
	let r = ((x * 220) / w.max(1) + 20).min(255) as u8;
	let g = ((y * 200) / h.max(1) + 30).min(255) as u8;
	let b = (((x + y) * 110) / (w + h).max(1) + 40).min(255) as u8;
	let a = (180 + ((x * 7 + y * 13) % 76)).min(255) as u8;
	[r, g, b, a]
}

fn make_gradient_bytes(w: u32, h: u32) -> Vec<u8> {
	let mut out = Vec::with_capacity((w * h * 4) as usize);
	for y in 0..h {
		for x in 0..w {
			out.extend_from_slice(&cpu_gradient_pixel(x, y, w, h));
		}
	}
	out
}

fn cpu_tex_load(img: &RgbaImage, x: i32, y: i32) -> [f32; 4] {
	if x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 {
		return [0.0; 4];
	}
	let p = img.get_pixel(x as u32, y as u32).0;
	[
		f32::from(p[0]) / 255.0,
		f32::from(p[1]) / 255.0,
		f32::from(p[2]) / 255.0,
		f32::from(p[3]) / 255.0,
	]
}

#[test]
fn all_pipelines_compile() {
	let (device, queue, _) = headless().expect("headless gpu");
	let mut gpu = Gpu::new(&device, &queue, Arc::default());
	let frame = Frame { x0: 0.0, y0: 0.0, w: 4, h: 4 };
	let mut c = composed_base(0, 2);
	c.ops.push(Op::Clear { target: 0, rgba: [0.0; 4] });
	c.ops.push(Op::Clear { target: 1, rgba: [0.0; 4] });

	let shaders = [
		Shader::Mask,
		Shader::Color,
		Shader::BlurPrep,
		Shader::BlurConv,
		Shader::BlurFinal,
		Shader::BlurLine,
		Shader::Displace,
		Shader::Layer,
		Shader::Rays,
		Shader::Wave,
		Shader::Ripple,
		Shader::FxLine,
		Shader::Swap,
	];
	for (i, shader) in shaders.iter().enumerate() {
		let mut p = PassParams::default();
		p.rect = [0.0, 0.0, 4.0, 4.0];
		p.bx = [0.0, 0.0, 4.0, 4.0];
		p.ints = [0, 0, 4, 4];
		c.passes.push(p);
		c.ops.push(Op::Pass {
			target: 0,
			shader: *shader,
			src: 1,
			aux: None,
			index: i as u32,
		});
	}
	let img = run_gpu(&device, &queue, &mut gpu, frame, &c, &[]);
	assert_eq!(img.dimensions(), (4, 4));
}

#[test]
fn sprite_linear_atlas_and_surface_match_cpu_without_bleed() {
	let (device, queue, _) = headless().expect("headless gpu");
	let mut gpu = Gpu::new(&device, &queue, Arc::default());

	let mut atlas = Atlas::default();
	let grad = make_sheet(4, 4, make_gradient_bytes(4, 4));
	let magenta = make_sheet(4, 4, [255, 0, 255, 255].repeat(16));
	let (layer_g, rect_g) = atlas.cell(1, &grad, 0, 0).unwrap();
	let (_layer_m, _rect_m) = atlas.cell(2, &magenta, 0, 0).unwrap();

	let frame = Frame { x0: 0.0, y0: 0.0, w: 12, h: 12 };
	let mut c = composed_base(0, 2);
	c.ops.push(Op::Clear { target: 0, rgba: [0.0; 4] });
	c.ops.push(Op::Clear { target: 1, rgba: [0.0; 4] });

	// Draw rotated/scaled atlas sprite into surface 1 (1.5x scale + offset)
	c.sprites.push(Sprite {
		origin: [1.0, 1.0],
		axis_a: [6.0, 1.0],
		axis_b: [-1.0, 6.0],
		layer: layer_g,
		flags: LINEAR,
		rect: rect_g,
		step: 0,
		pad: [0; 3],
		warp: [0.0; 2],
		warp_pad: [0.0; 2],
	});
	c.ops.push(Op::Run {
		target: 1,
		blend: Blend::Default,
		source: Source::Atlas,
		from: 0,
		n: 1,
	});

	// Draw surface 1 into root 0 with LINEAR | PM | SURFACE and subpixel shift
	c.sprites.push(Sprite {
		origin: [0.35, 0.25],
		axis_a: [10.0, 0.0],
		axis_b: [0.0, 10.0],
		layer: 0,
		flags: LINEAR | PM | SURFACE,
		rect: [1.0, 1.0, 10.0, 10.0],
		step: 0,
		pad: [0; 3],
		warp: [0.0; 2],
		warp_pad: [0.0; 2],
	});
	c.ops.push(Op::Run {
		target: 0,
		blend: Blend::Default,
		source: Source::Surface(1),
		from: 1,
		n: 1,
	});

	let out = run_gpu(&device, &queue, &mut gpu, frame, &c, &atlas.uploads);

	// Verify no magenta bleed anywhere in the output
	for y in 0..out.height() {
		for x in 0..out.width() {
			let p = out.get_pixel(x, y).0;
			assert!(!(p[0] > 230 && p[1] < 20 && p[2] > 230), "atlas bleed at ({x},{y}): {p:?}");
		}
	}

	// Verify an interior pixel of a simpler axis-aligned scaled atlas sprite matches CPU 4-tap
	let mut c2 = composed_base(0, 1);
	c2.ops.push(Op::Clear { target: 0, rgba: [0.0; 4] });
	c2.sprites.push(Sprite {
		origin: [1.0, 1.0],
		axis_a: [10.0, 0.0],
		axis_b: [0.0, 10.0],
		layer: layer_g,
		flags: LINEAR,
		rect: rect_g,
		step: 0,
		pad: [0; 3],
		warp: [0.0; 2],
		warp_pad: [0.0; 2],
	});
	c2.ops.push(Op::Run {
		target: 0,
		blend: Blend::Default,
		source: Source::Atlas,
		from: 0,
		n: 1,
	});
	let out2 = run_gpu(&device, &queue, &mut gpu, frame, &c2, &[]);
	let grad_img = RgbaImage::from_raw(4, 4, make_gradient_bytes(4, 4)).unwrap();

	for py in 1..11 {
		for px in 1..11 {
			let cx = px as f32 + 0.5;
			let cy = frame.h as f32 - (py as f32 + 0.5);
			let u = (cx - 1.0) / 10.0 * 4.0;
			let v = (1.0 - (cy - 1.0) / 10.0) * 4.0;
			let tx = u - 0.5;
			let ty = v - 0.5;
			let ix = tx.floor() as i32;
			let iy = ty.floor() as i32;
			let fx = tx - ix as f32;
			let fy = ty - iy as f32;
			let a = cpu_tex_load(&grad_img, ix.clamp(0, 3), iy.clamp(0, 3));
			let b = cpu_tex_load(&grad_img, (ix + 1).clamp(0, 3), iy.clamp(0, 3));
			let cc = cpu_tex_load(&grad_img, ix.clamp(0, 3), (iy + 1).clamp(0, 3));
			let d = cpu_tex_load(&grad_img, (ix + 1).clamp(0, 3), (iy + 1).clamp(0, 3));
			let mut rgba = bilerp(a, b, cc, d, fx, fy);
			// Sprite shader premultiplies straight alpha
			rgba[0] *= rgba[3];
			rgba[1] *= rgba[3];
			rgba[2] *= rgba[3];
			let exp = to_u8_rgba(rgba);
			let act = out2.get_pixel(px, py).0;
			for ch in 0..4 {
				assert!(
					act[ch].abs_diff(exp[ch]) <= 1,
					"sprite LINEAR mismatch at ({px},{py}) ch {ch}: actual={act:?}, expected={exp:?}"
				);
			}
		}
	}
}

#[test]
fn blur_line_sample_src_matches_cpu() {
	let (device, queue, _) = headless().expect("headless gpu");
	let mut gpu = Gpu::new(&device, &queue, Arc::default());
	let mut atlas = Atlas::default();
	let grad = make_sheet(6, 6, make_gradient_bytes(6, 6));
	let (layer, rect) = atlas.cell(1, &grad, 0, 0).unwrap();

	let frame = Frame { x0: 0.0, y0: 0.0, w: 10, h: 10 };
	let mut c = composed_base(0, 2);
	c.ops.push(Op::Clear { target: 0, rgba: [0.0; 4] });
	c.ops.push(Op::Clear { target: 1, rgba: [0.0; 4] });
	c.sprites.push(Sprite {
		origin: [0.0, 2.0],
		axis_a: [6.0, 0.0],
		axis_b: [0.0, 6.0],
		layer,
		flags: 0,
		rect,
		step: 0,
		pad: [0; 3],
		warp: [0.0; 2],
		warp_pad: [0.0; 2],
	});
	c.ops.push(Op::Run {
		target: 1,
		blend: Blend::Default,
		source: Source::Atlas,
		from: 0,
		n: 1,
	});
	let mut p = PassParams::default();
	p.rect = [0.0, 0.0, 10.0, 10.0];
	p.ints = [4, 0, 0, 0];
	p.v[4] = [0.75, 0.75, 0.0, 0.0];
	c.passes.push(p);
	c.ops.push(Op::Pass {
		target: 0,
		shader: Shader::BlurLine,
		src: 1,
		aux: None,
		index: 0,
	});

	let actual = run_gpu(&device, &queue, &mut gpu, frame, &c, &atlas.uploads);

	// Read back source surface 1 to run CPU reference of fs_blur_line
	let mut c_src = composed_base(1, 2);
	c_src.ops = c.ops[..3].to_vec();
	c_src.sprites = c.sprites.clone();
	let src_img = run_gpu(&device, &queue, &mut gpu, frame, &c_src, &[]);

	let cpu_sample_src = |px: f32, py: f32| -> [f32; 4] {
		let fx = px - 0.5;
		let fy = py - 0.5;
		let i0x = fx.floor() as i32;
		let i0y = fy.floor() as i32;
		let ax = fx - i0x as f32;
		let ay = fy - i0y as f32;
		let hi_x = frame.w as i32 - 1;
		let hi_y = frame.h as i32 - 1;
		let load = |tx: i32, ty: i32| -> [f32; 4] {
			let cx = tx.clamp(0, hi_x);
			let cy = ty.clamp(0, hi_y);
			cpu_tex_load(&src_img, cx, hi_y - cy)
		};
		bilerp(
			load(i0x, i0y),
			load(i0x + 1, i0y),
			load(i0x, i0y + 1),
			load(i0x + 1, i0y + 1),
			ax,
			ay,
		)
	};

	let mut expected = RgbaImage::new(frame.w, frame.h);
	let d = 0.75_f32;
	let offsets = [
		(-d, -d),
		(0.0, -d),
		(d, -d),
		(-d, 0.0),
		(d, 0.0),
		(-d, d),
		(0.0, d),
		(d, d),
	];
	for y in 0..frame.h {
		for x in 0..frame.w {
			let px = x as f32 + 0.5;
			let py = (frame.h - 1 - y) as f32 + 0.5;
			let mut s = cpu_sample_src(px, py);
			for &(ox, oy) in &offsets {
				let n = cpu_sample_src(px + ox, py + oy);
				for ch in 0..4 {
					s[ch] += n[ch];
				}
			}
			let a = s[3] + 1e-5;
			let k = a.clamp(0.0, 1.0) / a;
			for ch in 0..4 {
				s[ch] *= k;
			}
			let out = if s[3] > 0.0 { to_u8_rgba(s) } else { [0; 4] };
			expected.put_pixel(x, y, image::Rgba(out));
		}
	}

	assert_close(&actual, &expected, 2, "fs_blur_line sample_src");
}

#[test]
fn fx_line_lin_b_and_lin_c_match_cpu_and_isolate_subrect() {
	let (device, queue, _) = headless().expect("headless gpu");
	let mut gpu = Gpu::new(&device, &queue, Arc::default());
	let mut atlas = Atlas::default();

	let bg_sheet = make_sheet(16, 16, [255, 0, 255, 255].repeat(256));
	let grad_sheet = make_sheet(6, 6, make_gradient_bytes(6, 6));
	let (l_bg, r_bg) = atlas.cell(1, &bg_sheet, 0, 0).unwrap();
	let (l_gr, r_gr) = atlas.cell(2, &grad_sheet, 0, 0).unwrap();

	let frame = Frame { x0: 0.0, y0: 0.0, w: 16, h: 16 };
	for kind in [0_i32, 1_i32] {
		let mut c = composed_base(0, 2);
		c.ops.push(Op::Clear { target: 0, rgba: [0.0; 4] });
		c.ops.push(Op::Clear { target: 1, rgba: [0.0; 4] });
		// Fill surface 1 with bright magenta outside P.bx = [4, 4, 10, 10]
		c.sprites.push(Sprite {
			origin: [0.0, 0.0],
			axis_a: [16.0, 0.0],
			axis_b: [0.0, 16.0],
			layer: l_bg,
			flags: 0,
			rect: r_bg,
			step: 0,
			pad: [0; 3],
			warp: [0.0; 2],
			warp_pad: [0.0; 2],
		});
		c.sprites.push(Sprite {
			origin: [4.0, 4.0],
			axis_a: [6.0, 0.0],
			axis_b: [0.0, 6.0],
			layer: l_gr,
			flags: 0,
			rect: r_gr,
			step: 0,
			pad: [0; 3],
			warp: [0.0; 2],
			warp_pad: [0.0; 2],
		});
		c.ops.push(Op::Run {
			target: 1,
			blend: Blend::Replace,
			source: Source::Atlas,
			from: 0,
			n: 2,
		});

		let mut p = PassParams::default();
		p.rect = [2.0, 2.0, 12.0, 12.0];
		p.bx = [4.0, 4.0, 10.0, 10.0];
		p.ints = [2, kind, 0, 0];
		p.v[0] = [0.0, 0.65, 0.0, 0.0];
		p.v[2] = [0.0, 0.0, 0.5, 0.25]; // nth(0, 10) = 0.5, nth(0, 11) = 0.25
		p.v[11] = [1.0, 0.5, 0.0, 0.0];
		if kind == 1 {
			p.v[11] = [3.0, 3.0, 0.0, 0.0];
		}
		c.passes.push(p);
		c.ops.push(Op::Pass {
			target: 0,
			shader: Shader::FxLine,
			src: 1,
			aux: None,
			index: 0,
		});

		let actual = run_gpu(&device, &queue, &mut gpu, frame, &c, &atlas.uploads);

		let grad_img = RgbaImage::from_raw(6, 6, make_gradient_bytes(6, 6)).unwrap();
		let src_texel = |cx: i32, cy: i32| -> [f32; 4] {
			if cx < 0 || cy < 0 || cx >= 6 || cy >= 6 {
				return [0.0; 4];
			}
			let mut px = cpu_tex_load(&grad_img, cx, cy);
			px[0] *= px[3];
			px[1] *= px[3];
			px[2] *= px[3];
			px
		};
		let cpu_lin_b = |u: f32, v: f32| -> [f32; 4] {
			let fx = u - 0.5;
			let fy = v - 0.5;
			let i0x = fx.floor() as i32;
			let i0y = fy.floor() as i32;
			bilerp(
				src_texel(i0x, i0y),
				src_texel(i0x + 1, i0y),
				src_texel(i0x, i0y + 1),
				src_texel(i0x + 1, i0y + 1),
				fx - i0x as f32,
				fy - i0y as f32,
			)
		};
		let cpu_lin_c = |u: f32, v: f32| -> [f32; 4] {
			let uc = u.clamp(0.5, 5.5);
			let vc = v.clamp(0.5, 5.5);
			cpu_lin_b(uc, vc)
		};

		let mut expected = RgbaImage::new(frame.w, frame.h);
		for y in 0..frame.h {
			for x in 0..frame.w {
				let mx = x as f32 + 0.5;
				let my = (frame.h - 1 - y) as f32 + 0.5;
				if mx < 2.0 || mx > 12.0 || my < 2.0 || my > 12.0 {
					continue;
				}
				let u = mx - 4.0;
				let v = 10.0 - my;
				let res = if kind == 0 {
					let dx = 1.0 * 0.65;
					let dy = 0.5 * 0.65;
					let c0 = cpu_lin_b(u, v);
					let cm = cpu_lin_b(u - dx, v - dy);
					let cp = cpu_lin_b(u + dx, v + dy);
					[
						c0[0] * 0.5 + (cm[0] + cp[0]) * 0.25,
						c0[1] * 0.5 + (cm[1] + cp[1]) * 0.25,
						c0[2] * 0.5 + (cm[2] + cp[2]) * 0.25,
						c0[3] * 0.5 + (cm[3] + cp[3]) * 0.25,
					]
				} else {
					let dx = u - 3.0;
					let dy = v - 3.0;
					let c0 = cpu_lin_c(u, v);
					let cm = cpu_lin_c(u - dx * 0.65, v - dy * 0.65);
					let cp = cpu_lin_c(u + dx * 0.65, v + dy * 0.65);
					[
						c0[0] * 0.5 + (cm[0] + cp[0]) * 0.25,
						c0[1] * 0.5 + (cm[1] + cp[1]) * 0.25,
						c0[2] * 0.5 + (cm[2] + cp[2]) * 0.25,
						c0[3] * 0.5 + (cm[3] + cp[3]) * 0.25,
					]
				};
				expected.put_pixel(x, y, image::Rgba(to_u8_rgba(res)));
			}
		}

		assert_close(&actual, &expected, 1, &format!("fs_fx_line kind={kind}"));
	}
}

#[test]
fn layer_img_lin_atlas_and_surface_match_cpu() {
	let (device, queue, _) = headless().expect("headless gpu");
	let mut gpu = Gpu::new(&device, &queue, Arc::default());
	let mut atlas = Atlas::default();

	let grad = make_sheet(6, 6, make_gradient_bytes(6, 6));
	let magenta = make_sheet(6, 6, [255, 0, 255, 255].repeat(36));
	let (l_gr, r_gr) = atlas.cell(1, &grad, 0, 0).unwrap();
	let (_l_mg, _r_mg) = atlas.cell(2, &magenta, 0, 0).unwrap();

	let frame = Frame { x0: 0.0, y0: 0.0, w: 10, h: 10 };

	// Test AUX_ATLAS (P.info.x == 2) and AUX_SURFACE (P.info.x == 1)
	for aux_mode in [AUX_ATLAS, AUX_SURFACE] {
		let mut c = composed_base(0, 3);
		c.ops.push(Op::Clear { target: 0, rgba: [0.0; 4] });
		c.ops.push(Op::Clear { target: 1, rgba: [0.0; 4] });
		c.ops.push(Op::Clear { target: 2, rgba: [0.0; 4] });

		if aux_mode == AUX_SURFACE {
			c.sprites.push(Sprite {
				origin: [2.0, 2.0],
				axis_a: [6.0, 0.0],
				axis_b: [0.0, 6.0],
				layer: l_gr,
				flags: 0,
				rect: r_gr,
				step: 0,
				pad: [0; 3],
				warp: [0.0; 2],
				warp_pad: [0.0; 2],
			});
			c.ops.push(Op::Run {
				target: 2,
				blend: Blend::Replace,
				source: Source::Atlas,
				from: 0,
				n: 1,
			});
		}

		let mut p = PassParams::default();
		p.rect = [0.0, 0.0, 10.0, 10.0];
		p.bx = [0.0, 0.0, 10.0, 10.0];
		p.img = if aux_mode == AUX_ATLAS {
			r_gr
		} else {
			[2.0, 2.0, 6.0, 6.0]
		};
		p.info = if aux_mode == AUX_ATLAS {
			[AUX_ATLAS, l_gr as i32, 0, 0]
		} else {
			[AUX_SURFACE, 0, 0, 0]
		};
		// Center at (5, 5), size 6x6, identity inverse transform, fractional offset (0.35, 0.25)
		p.v[0] = [5.0, 5.0, 6.0, 6.0];
		p.v[1] = [1.0, 0.0, 0.0, 1.0];
		p.v[2] = [0.35, 0.25, 0.0, 0.0];
		p.v[3] = [1.0; 4];
		p.ints = [0, 0, 0, i32::from(aux_mode == AUX_SURFACE)];
		c.passes.push(p);
		c.ops.push(Op::Pass {
			target: 0,
			shader: Shader::Layer,
			src: 1,
			aux: (aux_mode == AUX_SURFACE).then_some(2),
			index: 0,
		});

		let uploads = if aux_mode == AUX_ATLAS { &atlas.uploads[..] } else { &[] };
		let actual = run_gpu(&device, &queue, &mut gpu, frame, &c, uploads);

		let grad_img = RgbaImage::from_raw(6, 6, make_gradient_bytes(6, 6)).unwrap();
		let mut expected = RgbaImage::new(frame.w, frame.h);
		for y in 0..frame.h {
			for x in 0..frame.w {
				let mx = x as f32 + 0.5;
				let my = (frame.h - 1 - y) as f32 + 0.5;
				let u = mx;
				let v = 10.0 - my;
				let qx = (u - 5.0) - 0.35;
				let qy = (5.0 - v) - 0.25;
				let lcx = qx + 3.0;
				let lcy = 3.0 - qy;
				let mut out = [0u8; 4];
				if lcx >= 0.0 && lcy >= 0.0 && lcx <= 6.0 && lcy <= 6.0 {
					let cx = lcx.clamp(0.5, 5.5);
					let cy = lcy.clamp(0.5, 5.5);
					let fx = cx - 0.5;
					let fy = cy - 0.5;
					let i0x = fx.floor() as i32;
					let i0y = fy.floor() as i32;
					let load = |tx: i32, ty: i32| -> [f32; 4] {
						let mut px = cpu_tex_load(&grad_img, tx, ty);
						if aux_mode == AUX_SURFACE {
							px[0] *= px[3];
							px[1] *= px[3];
							px[2] *= px[3];
						}
						px
					};
					let mut raw = bilerp(
						load(i0x, i0y),
						load(i0x + 1, i0y),
						load(i0x, i0y + 1),
						load(i0x + 1, i0y + 1),
						fx - i0x as f32,
						fy - i0y as f32,
					);
					if aux_mode == AUX_ATLAS {
						raw[0] *= raw[3];
						raw[1] *= raw[3];
						raw[2] *= raw[3];
					}
					out = to_u8_rgba(raw);
				}
				expected.put_pixel(x, y, image::Rgba(out));
			}
		}

		assert_close(&actual, &expected, 1, &format!("fs_layer img_lin mode={aux_mode}"));
	}
}

#[test]
fn blur_prep_lin_matches_cpu_and_respects_clip() {
	let (device, queue, _) = headless().expect("headless gpu");
	let mut gpu = Gpu::new(&device, &queue, Arc::default());
	let mut atlas = Atlas::default();

	let bg_sheet = make_sheet(14, 14, [255, 0, 255, 255].repeat(196));
	let grad_sheet = make_sheet(6, 6, make_gradient_bytes(6, 6));
	let (l_bg, r_bg) = atlas.cell(1, &bg_sheet, 0, 0).unwrap();
	let (l_gr, r_gr) = atlas.cell(2, &grad_sheet, 0, 0).unwrap();

	let frame = Frame { x0: 0.0, y0: 0.0, w: 14, h: 14 };
	let mut c = composed_base(0, 2);
	c.ops.push(Op::Clear { target: 0, rgba: [0.0; 4] });
	c.ops.push(Op::Clear { target: 1, rgba: [0.0; 4] });
	c.sprites.push(Sprite {
		origin: [0.0, 0.0],
		axis_a: [14.0, 0.0],
		axis_b: [0.0, 14.0],
		layer: l_bg,
		flags: 0,
		rect: r_bg,
		step: 0,
		pad: [0; 3],
		warp: [0.0; 2],
		warp_pad: [0.0; 2],
	});
	c.sprites.push(Sprite {
		origin: [4.0, 4.0],
		axis_a: [6.0, 0.0],
		axis_b: [0.0, 6.0],
		layer: l_gr,
		flags: 0,
		rect: r_gr,
		step: 0,
		pad: [0; 3],
		warp: [0.0; 2],
		warp_pad: [0.0; 2],
	});
	c.ops.push(Op::Run {
		target: 1,
		blend: Blend::Replace,
		source: Source::Atlas,
		from: 0,
		n: 2,
	});

	let mut p = PassParams::default();
	p.rect = [2.0, 2.0, 12.0, 12.0];
	p.ints = [4, 4, 10, 10];
	p.info = [NO_AUX, 0, 0, 1];
	p.v[2] = [0.25, 0.75, 0.0, 0.0];
	c.passes.push(p);
	c.ops.push(Op::Pass {
		target: 0,
		shader: Shader::BlurPrep,
		src: 1,
		aux: None,
		index: 0,
	});

	let actual = run_gpu(&device, &queue, &mut gpu, frame, &c, &atlas.uploads);

	let grad_img = RgbaImage::from_raw(6, 6, make_gradient_bytes(6, 6)).unwrap();
	let mut expected = RgbaImage::new(frame.w, frame.h);
	let load_clipped = |tx: i32, ty: i32| -> [f32; 4] {
		if !(4..10).contains(&tx) || !(4..10).contains(&ty) {
			return [0.0; 4];
		}
		let mut px = cpu_tex_load(&grad_img, tx - 4, 9 - ty);
		px[0] *= px[3];
		px[1] *= px[3];
		px[2] *= px[3];
		px
	};
	for y in 0..frame.h {
		for x in 0..frame.w {
			let mx = x as f32 + 0.5;
			let my = (frame.h - 1 - y) as f32 + 0.5;
			if mx < 2.0 || mx > 12.0 || my < 2.0 || my > 12.0 {
				continue;
			}
			let px = x as f32 + 0.5 - 0.25;
			let py = (frame.h - 1 - y) as f32 + 0.5 - 0.75;
			let fx = px - 0.5;
			let fy = py - 0.5;
			let i0x = fx.floor() as i32;
			let i0y = fy.floor() as i32;
			let res = bilerp(
				load_clipped(i0x, i0y),
				load_clipped(i0x + 1, i0y),
				load_clipped(i0x, i0y + 1),
				load_clipped(i0x + 1, i0y + 1),
				fx - i0x as f32,
				fy - i0y as f32,
			);
			expected.put_pixel(x, y, image::Rgba(to_u8_rgba(res)));
		}
	}

	assert_close(&actual, &expected, 1, "fs_blur_prep lin");
}
