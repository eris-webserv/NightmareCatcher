const GRAY: vec3<f32> = vec3<f32>(0.299, 0.587, 0.114);

fn hcv(c: vec3<f32>) -> vec3<f32> {
	let p = select(vec4<f32>(c.b, c.g, 2.0 / 3.0, -1.0), vec4<f32>(c.g, c.b, -1.0 / 3.0, 0.0), c.g - c.b >= 0.0);
	let q = select(vec4<f32>(p.x, p.y, p.z, c.r), vec4<f32>(c.r, p.y, p.w, p.x), c.r - p.x >= 0.0);
	let d = q.x - min(q.y, q.w);
	return vec3<f32>(abs((q.w - q.y) / (d * 6.0 + 1e-10) + q.z), d, q.x);
}

fn hue(h: f32) -> vec3<f32> {
	return clamp(abs(fract(h + vec3<f32>(1.0, 2.0 / 3.0, 1.0 / 3.0)) * 6.0 - 3.0) - 1.0, vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_color(in: VOut) -> @location(0) vec4<f32> {
	P = passes[in.index];
	var c = load_src(texel_of(map_pos(in.position)));
	if c.a > 0.0 {
		c = vec4<f32>(c.rgb / c.a, c.a);
	}
	let space = P.ints.x;
	if space == 1 {
		let h = hcv(c.rgb);
		c = vec4<f32>(h.x, h.y / (h.z + 1e-10), h.z, c.a);
	} else if space == 2 {
		let h = hcv(c.rgb);
		let l = h.z - h.y * 0.5;
		let den = max(1.0 - abs(l * 2.0 - 1.0), 1e-10);
		c = vec4<f32>(h.x, h.y / den, l, c.a);
	} else if space == 3 {
		let y = dot(c.rgb, GRAY);
		let h = hcv(c.rgb);
		let z = dot(hue(h.x), GRAY);
		if y - z >= 0.0 {
			if 1.0 - y == 0.0 {
				return vec4<f32>(0.0);
			}
			c = vec4<f32>(h.x, (1.0 - z) / (1.0 - y) * h.y, y, c.a);
		} else {
			c = vec4<f32>(h.x, z / (y + 1e-10) * h.y, y, c.a);
		}
	}
	let m = mat4x4<f32>(P.v[0], P.v[1], P.v[2], P.v[3]);
	var n = clamp(m * c + P.v[4], vec4<f32>(0.0), vec4<f32>(1.0));
	if space == 1 {
		n = vec4<f32>(n.z * (1.0 + n.y * (hue(n.x) - 1.0)), n.a);
	} else if space == 2 {
		n = vec4<f32>((hue(n.x) - 0.5) * (n.y * (1.0 - abs(n.z * 2.0 - 1.0))) + n.z, n.a);
	} else if space == 3 {
		let k = hue(n.x);
		let z = dot(k, GRAY);
		let y = n.z;
		let ch = n.y;
		var mm: f32;
		if y - z >= 0.0 {
			mm = select(ch * (1.0 - y) / (1.0 - z), ch, z - 1.0 >= 0.0);
		} else {
			mm = ch * y / z;
		}
		n = vec4<f32>((k - z) * mm + y, n.a);
	}
	if n.a <= 0.0 {
		return vec4<f32>(0.0);
	}
	return vec4<f32>(clamp(n.rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * n.a, n.a);
}
