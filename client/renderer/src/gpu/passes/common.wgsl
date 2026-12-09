struct Frame {
	x0: f32,
	y0: f32,
	w: f32,
	h: f32,
}

struct Pass {
	rect: vec4<f32>,
	bx: vec4<f32>,
	img: vec4<f32>,
	info: vec4<i32>,
	ints: vec4<i32>,
	v: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> passes: array<Pass>;
@group(0) @binding(2) var<storage, read> taps: array<f32>;
@group(0) @binding(3) var linear_sampler: sampler;
@group(1) @binding(0) var src_tex: texture_2d<f32>;
@group(1) @binding(1) var aux_tex: texture_2d<f32>;
@group(1) @binding(2) var atlas: texture_2d_array<f32>;

var<private> P: Pass;

struct VOut {
	@builtin(position) position: vec4<f32>,
	@location(0) @interpolate(flat) index: u32,
}

@vertex
fn vs(@builtin(vertex_index) vertex: u32, @builtin(instance_index) index: u32) -> VOut {
	let corner = vec2<f32>(f32(vertex & 1u), f32((vertex >> 1u) & 1u));
	let r = passes[index].rect;
	let p = mix(r.xy, r.zw, corner);
	var out: VOut;
	out.position = vec4<f32>(
		(p.x - frame.x0) * 2.0 / frame.w - 1.0,
		(p.y - frame.y0) * 2.0 / frame.h - 1.0,
		0.0,
		1.0,
	);
	out.index = index;
	return out;
}

fn map_pos(position: vec4<f32>) -> vec2<f32> {
	return vec2<f32>(frame.x0 + position.x, frame.y0 + frame.h - position.y);
}

fn texel_of(p: vec2<f32>) -> vec2<i32> {
	return vec2<i32>(floor(p - vec2<f32>(frame.x0, frame.y0)));
}

fn in_frame(t: vec2<i32>) -> bool {
	return t.x >= 0 && t.y >= 0 && f32(t.x) < frame.w && f32(t.y) < frame.h;
}

fn load_src(t: vec2<i32>) -> vec4<f32> {
	if !in_frame(t) {
		return vec4<f32>(0.0);
	}
	return textureLoad(src_tex, vec2<i32>(t.x, i32(frame.h) - 1 - t.y), 0);
}

fn load_aux(t: vec2<i32>) -> vec4<f32> {
	if P.info.x == 2 {
		return textureLoad(atlas, t, P.info.y, 0);
	}
	if !in_frame(t) {
		return vec4<f32>(0.0);
	}
	return textureLoad(aux_tex, vec2<i32>(t.x, i32(frame.h) - 1 - t.y), 0);
}

fn sample_src(p: vec2<f32>) -> vec4<f32> {
	let dims = vec2<f32>(frame.w, frame.h);
	return textureSampleLevel(src_tex, linear_sampler, vec2<f32>(p.x, frame.h - p.y) / dims, 0.0);
}

fn sample_rect_2d(tex: texture_2d<f32>, p: vec2<f32>, lo: vec2<f32>, hi: vec2<f32>, dims: vec2<f32>) -> vec4<f32> {
	if lo.x >= hi.x || lo.y >= hi.y {
		return vec4<f32>(0.0);
	}
	let w = clamp(min(p - lo + 0.5, hi - p + 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
	let cov = w.x * w.y;
	if cov <= 0.0 {
		return vec4<f32>(0.0);
	}
	let clamped = clamp(p, lo + 0.5, hi - 0.5);
	return textureSampleLevel(tex, linear_sampler, clamped / dims, 0.0) * cov;
}

fn bx_origin() -> vec2<f32> {
	return vec2<f32>(
		floor(P.bx.x - frame.x0 + 0.5),
		frame.h - 1.0 - floor(P.bx.w - frame.y0 - 0.5),
	);
}


fn cut_of(p: vec2<f32>) -> vec2<f32> {
	return vec2<f32>(p.x - P.bx.x, P.bx.w - p.y);
}

fn src_texel(c: vec2<i32>) -> vec4<f32> {
	let size = P.bx.zw - P.bx.xy;
	if c.x < 0 || c.y < 0 || f32(c.x) >= size.x || f32(c.y) >= size.y {
		return vec4<f32>(0.0);
	}
	let t = vec2<i32>(floor(vec2<f32>(P.bx.x + f32(c.x) + 0.5, P.bx.w - f32(c.y) - 0.5) - vec2<f32>(frame.x0, frame.y0)));
	return load_src(t);
}

fn lin_b(uv: vec2<f32>) -> vec4<f32> {
	let dims = vec2<f32>(frame.w, frame.h);
	let origin = bx_origin();
	let size = P.bx.zw - P.bx.xy;
	let lo = max(origin, vec2<f32>(0.0));
	let hi = min(origin + ceil(size), dims);
	return sample_rect_2d(src_tex, origin + uv, lo, hi, dims);
}

fn lin_c(uv: vec2<f32>) -> vec4<f32> {
	let dims = vec2<f32>(frame.w, frame.h);
	let origin = bx_origin();
	let size = P.bx.zw - P.bx.xy;
	let lo = max(origin, vec2<f32>(0.0));
	let hi = min(origin + ceil(size), dims);
	let uv_c = clamp(uv, vec2<f32>(0.5), max(floor(size) - 0.5, vec2<f32>(0.5)));
	return sample_rect_2d(src_tex, origin + uv_c, lo, hi, dims);
}

fn img_texel(c: vec2<i32>) -> vec4<f32> {
	if c.x < 0 || c.y < 0 || f32(c.x) >= P.img.z || f32(c.y) >= P.img.w {
		return vec4<f32>(0.0);
	}
	let x = i32(P.img.x) + c.x;
	if P.info.x == 2 {
		return load_aux(vec2<i32>(x, i32(P.img.y) + c.y));
	}
	return load_aux(vec2<i32>(x, i32(P.img.y + P.img.w) - 1 - c.y));
}

fn img_lin(uv: vec2<f32>) -> vec4<f32> {
	if P.info.x == 2 {
		let dims = vec2<f32>(textureDimensions(atlas));
		let origin = vec2<f32>(f32(i32(P.img.x)), f32(i32(P.img.y)));
		let lo = max(origin, vec2<f32>(0.0));
		let hi = min(origin + ceil(P.img.zw), dims);
		if lo.x >= hi.x || lo.y >= hi.y {
			return vec4<f32>(0.0);
		}
		let p = origin + uv;
		let w = clamp(min(p - lo + 0.5, hi - p + 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
		let cov = w.x * w.y;
		if cov <= 0.0 {
			return vec4<f32>(0.0);
		}
		let clamped = clamp(p, lo + 0.5, hi - 0.5);
		return textureSampleLevel(atlas, linear_sampler, clamped / dims, P.info.y, 0.0) * cov;
	}
	if P.info.x == 0 {
		return vec4<f32>(0.0);
	}
	let dims = vec2<f32>(frame.w, frame.h);
	let origin = vec2<f32>(f32(i32(P.img.x)), f32(i32(frame.h) - i32(P.img.y + P.img.w)));
	let lo = max(origin, vec2<f32>(0.0));
	let hi = min(origin + ceil(P.img.zw), dims);
	return sample_rect_2d(aux_tex, origin + uv, lo, hi, dims);
}
