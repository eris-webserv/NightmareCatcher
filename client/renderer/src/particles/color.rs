fn clamp(v: f32) -> f32 { v.clamp(0.0, 1.0) }
fn byte(v: f32) -> u8 { v.clamp(0.0, 255.0) as u8 }

fn hcv([r, g, b, _]: [u8; 4]) -> [f32; 3] {
	let [r, g, b] = [r, g, b].map(f32::from);
	let (h, c, max) = if g < b {
		if r < b {
			if g < r { (240.0 + (r - g) * 60.0 / (b - g), b - g, b) }
			else { (240.0 - (g - r) * 60.0 / (b - r), b - r, b) }
		} else { (360.0 - (b - g) * 60.0 / (r - g), r - g, r) }
	} else if r < g {
		if b < r { (120.0 - (r - b) * 60.0 / (g - b), g - b, g) }
		else { ((b - r) * 60.0 / (g - r) + 120.0, g - r, g) }
	} else { ((g - b) * 60.0 / (1e-20 + (r - b)), r - b, r) };
	[h, c, max]
}

fn pure(h: f32) -> [f32; 3] {
	let x = h / 60.0 - (h / 360.0).floor() * 6.0;
	[clamp((x - 3.0).abs() - 1.0), clamp(2.0 - (x - 2.0).abs()), clamp(2.0 - (x - 4.0).abs())]
}

fn to_space(space: u8, c: [u8; 4]) -> [f32; 4] {
	let [h, ch, max] = hcv(c);
	match space {
		1 => [h, if max != 0.0 { ch / max } else { 0.0 }, max / 255.0, max],
		2 => {
			let chroma = 0.5 * (ch / 255.0);
			let light = max / 255.0 - chroma;
			let denominator = if (0.0..=1.0).contains(&light) { 0.5 - (light - 0.5).abs() + 1e-20 } else { 1e-20 };
			[h, clamp(chroma / denominator), clamp(light), 0.0]
		}
		_ => {
			let [r, g, b] = pure(h);
			let z = 0.299 * r + 0.587 * g + 0.114 * b;
			let y = (f32::from(c[2]) * 0.114 + f32::from(c[1]) * 0.587 + f32::from(c[0]) * 0.299) / 255.0;
			let k = if z <= y { (1.0 - z) / (1.0 - y + 1e-20) } else { z / (1e-20 + y) };
			[h, clamp(k * clamp(ch / 255.0)), clamp(y), 0.0]
		}
	}
}

fn from_space(space: u8, [h, s, v]: [f32; 3], alpha: u8) -> [u8; 4] {
	let rgb = pure(h);
	let color = match space {
		1 => {
			let v = clamp(v) * 255.0;
			let c = clamp(s) * v;
			let base = v - c + 0.5;
			rgb.map(|x| byte(x * c + base))
		}
		2 => {
			let c = if (0.0..=1.0).contains(&v) { 127.5 - (v * 255.0 - 127.5).abs() } else { 0.0 };
			let base = if v < 0.0 { 0.5 } else if v <= 1.0 { v * 255.0 + 0.5 } else { 255.5 };
			let c = clamp(s) * c * 2.0;
			rgb.map(|x| byte((x - 0.5) * c + base))
		}
		_ => {
			let z = 0.299 * rgb[0] + 0.557 * rgb[1] + 0.114 * rgb[2];
			let c = if z <= v { if z < 1.0 { (1.0 - v) / (1.0 - z + 1e-20) * s } else { s } } else { v / (1e-20 + z) * s } * 255.0;
			let base = 0.5 + (v * 255.0 - z * c);
			rgb.map(|x| byte(x * c + base))
		}
	};
	[color[0], color[1], color[2], alpha]
}

pub(super) fn interpolate(space: u8, ca: [u8; 4], cb: [u8; 4], t: f32) -> [u8; 4] {
	if !(1..=3).contains(&space) { return super::mix(ca, cb, t); }
	let (a, b) = (to_space(space, ca), to_space(space, cb));
	let (mut h0, mut h1, mut s0, mut s1) = (b[0], b[0], a[1], b[1]);
	if space == 1 && a[3] == 0.0 {
		s0 = b[1];
	} else if space == 1 && b[3] == 0.0 {
		h0 = a[0]; h1 = a[0]; s1 = a[1];
	} else if a[1] != 0.0 {
		h0 = a[0];
		h1 = if b[1] != 0.0 { b[0] } else { a[0] };
	}
	let d = (h1 - h0 + 180.0).rem_euclid(360.0) - 180.0;
	from_space(space, [h0 + d * t, s0 + (s1 - s0) * t, a[2] + (b[2] - a[2]) * t], byte(f32::from(ca[3]) + f32::from(i16::from(cb[3]) - i16::from(ca[3])) * t + 1e-6))
}
