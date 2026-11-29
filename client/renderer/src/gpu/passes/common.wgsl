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
	let f = p - 0.5;
	let i0 = floor(f);
	let a = f - i0;
	let hi = vec2<i32>(i32(frame.w) - 1, i32(frame.h) - 1);
	let c = clamp(vec2<i32>(i0), vec2<i32>(0), hi);
	let d = clamp(vec2<i32>(i0) + vec2<i32>(1), vec2<i32>(0), hi);
	return mix(
		mix(load_src(c), load_src(vec2<i32>(d.x, c.y)), a.x),
		mix(load_src(vec2<i32>(c.x, d.y)), load_src(d), a.x),
		a.y,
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
	let f = uv - 0.5;
	let i0 = floor(f);
	let a = f - i0;
	let c = vec2<i32>(i0);
	return mix(
		mix(src_texel(c), src_texel(c + vec2<i32>(1, 0)), a.x),
		mix(src_texel(c + vec2<i32>(0, 1)), src_texel(c + vec2<i32>(1, 1)), a.x),
		a.y,
	);
}

fn lin_c(uv: vec2<f32>) -> vec4<f32> {
	let size = P.bx.zw - P.bx.xy;
	let f = clamp(uv, vec2<f32>(0.5), max(size - 0.5, vec2<f32>(0.5))) - 0.5;
	let i0 = floor(f);
	let a = f - i0;
	let c = vec2<i32>(i0);
	let m = max(vec2<i32>(size) - vec2<i32>(1), vec2<i32>(0));
	let c1 = min(c + vec2<i32>(1), m);
	return mix(
		mix(src_texel(c), src_texel(vec2<i32>(c1.x, c.y)), a.x),
		mix(src_texel(vec2<i32>(c.x, c1.y)), src_texel(c1), a.x),
		a.y,
	);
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
	let f = uv - 0.5;
	let i0 = floor(f);
	let a = f - i0;
	let c = vec2<i32>(i0);
	return mix(
		mix(img_texel(c), img_texel(c + vec2<i32>(1, 0)), a.x),
		mix(img_texel(c + vec2<i32>(0, 1)), img_texel(c + vec2<i32>(1, 1)), a.x),
		a.y,
	);
}
