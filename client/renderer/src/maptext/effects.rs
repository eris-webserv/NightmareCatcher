use super::style::{Outline, Shadow};

fn alpha(img: &[[f32; 4]], w: usize, h: usize, x: f32, y: f32) -> f32 {
	let (x0, y0) = (x.floor(), y.floor());
	let (fx, fy) = (x - x0, y - y0);
	let at = |xi: f32, yi: f32| {
		if xi < 0.0 || yi < 0.0 || xi as usize >= w || yi as usize >= h {
			0.0
		} else {
			img[yi as usize * w + xi as usize][3]
		}
	};
	let top = at(x0, y0) * (1.0 - fx) + at(x0 + 1.0, y0) * fx;
	let bottom = at(x0, y0 + 1.0) * (1.0 - fx) + at(x0 + 1.0, y0 + 1.0) * fx;
	top * (1.0 - fy) + bottom * fy
}

fn pass(img: &mut [[f32; 4]], w: usize, h: usize, r: f32, color: [f32; 4], sharp: bool, square: bool) {
	let d = if square { r } else { r * 0.70710677 };
	let taps = [(0.0, 0.0), (r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r), (d, d), (-d, d), (d, -d), (-d, -d)];
	let src = img.to_vec();
	for y in 0..h {
		for x in 0..w {
			let s: f32 = taps.iter().map(|(dx, dy)| alpha(&src, w, h, x as f32 + dx, y as f32 + dy)).sum();
			let f = if sharp { f32::from(u8::from(s >= 0.75)) } else { s.min(1.0) };
			let c = &mut img[y * w + x];
			let k = (1.0 - c[3]) * f;
			for i in 0..4 {
				c[i] += k * color[i];
			}
		}
	}
}

pub fn outline(img: &mut [[f32; 4]], w: usize, h: usize, o: &Outline) {
	let a = f32::from(o.color[3]) / 255.0;
	let color = [o.color[0], o.color[1], o.color[2]].map(|c| f32::from(c) / 255.0 * a);
	let color = [color[0], color[1], color[2], a];
	let mut remaining = o.width;
	let doubling = |img: &mut [[f32; 4]], mut remaining: f32, sharp: bool| {
		let mut step = 1.0;
		while remaining > step {
			pass(img, w, h, step, color, sharp, true);
			remaining -= step;
			step *= 2.0;
		}
		pass(img, w, h, remaining, color, sharp, true);
	};
	if o.square {
		return doubling(img, remaining, o.sharp);
	}
	if o.sharp && remaining > 1.5 {
		let first = (remaining * 0.5).floor().max(1.0);
		doubling(img, first, true);
		remaining -= first;
	}
	let mut step = 1.0f32;
	while remaining > step {
		if 2.0 * step >= remaining && step > 2.0 {
			step = remaining / 2.0;
		}
		pass(img, w, h, step, color, o.sharp, false);
		remaining -= step;
		step *= 1.75;
	}
	if remaining > 0.001 {
		pass(img, w, h, remaining, color, o.sharp, false);
	}
}

fn taps(sigma: f32) -> Vec<f32> {
	let g = |i: f32| (-i * i / (2.0 * sigma * sigma)).exp() / (2.0 * std::f32::consts::PI * sigma * sigma).sqrt();
	let mut out = vec![g(0.0)];
	for i in 1..=18 {
		let v = g(i as f32);
		if i % 2 == 1 && v < 0.001 {
			break;
		}
		out.push(v);
	}
	let total = out[0] + 2.0 * out[1..].iter().sum::<f32>();
	out.iter().map(|v| v / total).collect()
}

fn blur(img: &[[f32; 4]], w: usize, h: usize, sigma: f32) -> Vec<[f32; 4]> {
	if sigma < 0.001 {
		return img.to_vec();
	}
	if sigma > 6.0 {
		let first = blur(img, w, h, 6.0);
		return blur(&first, w, h, (sigma * sigma - 36.0).sqrt());
	}
	let k = taps(sigma);
	let run = |src: &[[f32; 4]], horizontal: bool| {
		let mut out = vec![[0.0; 4]; w * h];
		for y in 0..h {
			for x in 0..w {
				let mut acc = [0.0; 4];
				for (i, wgt) in k.iter().enumerate() {
					for sign in if i == 0 { &[0i32][..] } else { &[-1, 1][..] } {
						let (sx, sy) = if horizontal { (x as i32 + sign * i as i32, y as i32) } else { (x as i32, y as i32 + sign * i as i32) };
						if sx < 0 || sy < 0 || sx as usize >= w || sy as usize >= h {
							continue;
						}
						let p = src[sy as usize * w + sx as usize];
						for c in 0..4 {
							acc[c] += p[c] * wgt;
						}
					}
				}
				out[y * w + x] = acc;
			}
		}
		out
	};
	let across = run(img, true);
	run(&across, false)
}

pub fn shadow(img: &[[f32; 4]], w: usize, h: usize, s: &Shadow) -> Vec<[f32; 4]> {
	let a = f32::from(s.color[3]) / 255.0;
	let rgb = [s.color[0], s.color[1], s.color[2]].map(|c| f32::from(c) / 255.0);
	let (dx, dy) = (s.x.round() as i32, s.y.round() as i32);
	let mut shade = vec![[0.0; 4]; w * h];
	for y in 0..h as i32 {
		for x in 0..w as i32 {
			let (sx, sy) = (x - dx, y - dy);
			if sx < 0 || sy < 0 || sx >= w as i32 || sy >= h as i32 {
				continue;
			}
			let cov = img[(sy as usize) * w + sx as usize][3] * a;
			shade[y as usize * w + x as usize] = [rgb[0] * cov, rgb[1] * cov, rgb[2] * cov, cov];
		}
	}
	let mut out = blur(&shade, w, h, s.blur);
	for (o, src) in out.iter_mut().zip(img) {
		let k = 1.0 - src[3];
		*o = [src[0] + o[0] * k, src[1] + o[1] * k, src[2] + o[2] * k, src[3] + o[3] * k];
	}
	out
}
