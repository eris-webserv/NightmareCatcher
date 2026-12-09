fn raw(t: vec2<i32>) -> vec4<f32> {
	if t.x < P.ints.x || t.y < P.ints.y || t.x >= P.ints.z || t.y >= P.ints.w {
		return vec4<f32>(0.0);
	}
	return load_src(t);
}

fn bright(c: vec4<f32>) -> vec4<f32> {
	if c.a <= 0.0 {
		return vec4<f32>(0.0);
	}
	let d = c.rgb / c.a - P.v[1].xyz;
	if max(max(d.r, d.g), d.b) > 0.0 {
		return c;
	}
	return vec4<f32>(0.0);
}

fn pre(t: vec2<i32>) -> vec4<f32> {
	if P.info.z == 2 {
		return bright(raw(t));
	}
	return raw(t);
}

fn post(c: vec4<f32>) -> vec4<f32> {
	if P.info.z != 1 {
		return c;
	}
	let col = P.v[0];
	let a = clamp(c.a * col.a, 0.0, 1.0);
	return vec4<f32>(clamp(c.a * col.rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * a, a);
}

fn lin(p: vec2<f32>) -> vec4<f32> {
	if P.info.z == 2 {
		let f = p - 0.5;
		let i0 = floor(f);
		let a = f - i0;
		let q = vec2<i32>(i0);
		return mix(
			mix(pre(q), pre(q + vec2<i32>(1, 0)), a.x),
			mix(pre(q + vec2<i32>(0, 1)), pre(q + vec2<i32>(1, 1)), a.x),
			a.y,
		);
	}
	let dims = vec2<f32>(frame.w, frame.h);
	let lo = max(vec2<f32>(f32(P.ints.x), frame.h - f32(P.ints.w)), vec2<f32>(0.0));
	let hi = min(vec2<f32>(f32(P.ints.z), frame.h - f32(P.ints.y)), dims);
	return sample_rect_2d(src_tex, vec2<f32>(p.x, frame.h - p.y), lo, hi, dims);
}

fn at(t: vec2<i32>) -> vec4<f32> {
	let shift = P.v[2].xy;
	if P.info.w != 0 {
		return post(lin(vec2<f32>(t) + 0.5 - shift));
	}
	return post(pre(t - vec2<i32>(round(shift))));
}

@fragment
fn fs_blur_prep(in: VOut) -> @location(0) vec4<f32> {
	P = passes[in.index];
	return at(texel_of(map_pos(in.position)));
}

@fragment
fn fs_blur_conv(in: VOut) -> @location(0) vec4<f32> {
	P = passes[in.index];
	let o = texel_of(map_pos(in.position));
	let dir = P.ints.xy;
	let lo = i32(P.v[3].z);
	var acc = vec4<f32>(0.0);
	for (var i = 0; i < P.info.w; i++) {
		acc += taps[P.info.z + i] * load_src(o + dir * (i + lo));
	}
	return acc;
}

@fragment
fn fs_blur_final(in: VOut) -> @location(0) vec4<f32> {
	P = passes[in.index];
	let p = texel_of(map_pos(in.position));
	let op = i32(P.v[3].x);
	var b = vec4<f32>(0.0);
	if i32(P.v[3].y) == 1 {
		let lo = i32(P.v[3].z);
		for (var i = 0; i < P.info.w; i++) {
			b += taps[P.info.z + i] * load_aux(p + vec2<i32>(0, i + lo));
		}
	} else {
		b = load_aux(p);
	}
	var img = vec4<f32>(0.0);
	if op != 0 {
		img = raw(p);
	}
	let tint = P.v[2];
	switch op {
		case 1: {
			return img + b * (1.0 - img.a);
		}
		case 2: {
			let k = clamp(1.0 - b.a, 0.0, 1.0) * tint.a;
			if k > 0.0 {
				return vec4<f32>(tint.rgb * k + img.rgb * (1.0 - k), img.a);
			}
			return img;
		}
		case 3: {
			let a = bright(img);
			let g = vec4<f32>(max(b.rgb - a.rgb, vec3<f32>(0.0)), b.a) * tint.a;
			return vec4<f32>(min(img.rgb + g.rgb, vec3<f32>(1.0)), g.a * (1.0 - img.a) + img.a);
		}
		case 4: {
			if b.a > 0.0 {
				return vec4<f32>(b.rgb + img.rgb * (1.0 - b.a), img.a);
			}
			return img;
		}
		default: {
			return b;
		}
	}
}

fn around(p: vec2<f32>) -> vec4<f32> {
	let d = P.v[4].x;
	let dd = P.v[4].y;
	return sample_src(p + vec2<f32>(-dd, -dd))
		+ sample_src(p + vec2<f32>(0.0, -d))
		+ sample_src(p + vec2<f32>(dd, -dd))
		+ sample_src(p + vec2<f32>(-d, 0.0))
		+ sample_src(p + vec2<f32>(d, 0.0))
		+ sample_src(p + vec2<f32>(-dd, dd))
		+ sample_src(p + vec2<f32>(0.0, d))
		+ sample_src(p + vec2<f32>(dd, dd));
}

@fragment
fn fs_blur_line(in: VOut) -> @location(0) vec4<f32> {
	P = passes[in.index];
	let p = vec2<f32>(texel_of(map_pos(in.position))) + 0.5;
	let c = sample_src(p);
	let lc = P.v[5];
	let kind = P.ints.x;
	if kind == 4 {
		var s = c + around(p);
		let a = s.a + 1e-5;
		s = s * (clamp(a, 0.0, 1.0) / a);
		if s.a > 0.0 {
			return clamp(s, vec4<f32>(0.0), vec4<f32>(1.0));
		}
		return vec4<f32>(0.0);
	}
	let a = c.a + around(p).a;
	switch kind {
		case 1: {
			if a - 0.75 >= 0.0 {
				return c + (1.0 - c.a) * lc;
			}
			return c;
		}
		case 2: {
			return clamp(9.0 - a, 0.0, 1.0) * lc;
		}
		case 3: {
			if 9.0 - a >= 0.75 {
				return lc;
			}
			return vec4<f32>(0.0);
		}
		default: {
			return c + (1.0 - c.a) * lc * clamp(a, 0.0, 1.0);
		}
	}
}
