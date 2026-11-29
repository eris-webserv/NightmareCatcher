const PM: u32 = 64u;
const STRAIGHT: u32 = 256u;
const LINEAR: u32 = 512u;
const UNPM: u32 = 1024u;
const FILL: u32 = 2048u;
const SURFACE: u32 = 4096u;
const CLEAR: u32 = 8192u;
const ANISOTROPIC: u32 = 16384u;

struct View {
	origin: vec2<f32>,
	scale: vec2<f32>,
}

struct Sprite {
	origin: vec2<f32>,
	axis_a: vec2<f32>,
	axis_b: vec2<f32>,
	layer: u32,
	flags: u32,
	rect: vec4<f32>,
	step: u32,
	pad0: u32,
	pad1: u32,
	pad2: u32,
	warp: vec2<f32>,
	warp_pad: vec2<f32>,
}

struct Step {
	m: array<vec4<f32>, 5>,
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<storage, read> sprites: array<Sprite>;
@group(0) @binding(2) var<storage, read> steps: array<Step>;
@group(1) @binding(0) var atlas: texture_2d_array<f32>;
@group(1) @binding(2) var particle_sampler: sampler;

struct Out {
	@builtin(position) position: vec4<f32>,
	@location(0) uv: vec2<f32>,
	@location(1) @interpolate(flat) index: u32,
}

@vertex
fn vs(@builtin(vertex_index) vertex: u32, @builtin(instance_index) index: u32) -> Out {
	let corner = vec2<f32>(f32(vertex & 1u), f32((vertex >> 1u) & 1u));
	let s = sprites[index];
	let p = s.origin + s.axis_a * corner.x + s.axis_b * corner.y + s.warp * corner.x * corner.y;
	var out: Out;
	out.position = vec4<f32>((p - view.origin) * view.scale - 1.0, 0.0, 1.0);
	out.uv = vec2<f32>(s.rect.x + corner.x * s.rect.z, s.rect.y + (1.0 - corner.y) * s.rect.w);
	out.index = index;
	return out;
}

fn fetch(s: Sprite, p: vec2<i32>) -> vec4<f32> {
	let layer = select(i32(s.layer), 0, (s.flags & SURFACE) != 0u);
	return textureLoad(atlas, p, layer, 0);
}

fn sample_at(s: Sprite, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
	if (s.flags & ANISOTROPIC) != 0u {
		let size = vec2<f32>(textureDimensions(atlas));
		return textureSampleGrad(atlas, particle_sampler, uv / size, i32(s.layer), dx / size, dy / size);
	}
	let lo = vec2<i32>(s.rect.xy);
	let hi = vec2<i32>(s.rect.xy + s.rect.zw) - vec2<i32>(1, 1);
	if (s.flags & LINEAR) == 0u {
		return fetch(s, clamp(vec2<i32>(floor(uv)), lo, hi));
	}
	let t = uv - 0.5;
	let f0 = floor(t);
	let f = t - f0;
	let i = vec2<i32>(f0);
	let a = fetch(s, clamp(i, lo, hi));
	let b = fetch(s, clamp(i + vec2<i32>(1, 0), lo, hi));
	let c = fetch(s, clamp(i + vec2<i32>(0, 1), lo, hi));
	let d = fetch(s, clamp(i + vec2<i32>(1, 1), lo, hi));
	return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

@fragment
fn fs(in: Out) -> @location(0) vec4<f32> {
	let dx = dpdx(in.uv);
	let dy = dpdy(in.uv);
	let s = sprites[in.index];
	if (s.flags & CLEAR) != 0u {
		return vec4<f32>(0.0);
	}
	var c = vec4<f32>(1.0);
	if (s.flags & FILL) == 0u {
		c = sample_at(s, in.uv, dx, dy);
	}
	let unpm = (s.flags & UNPM) != 0u;
	if unpm && c.a > 0.0 {
		c = vec4<f32>(c.rgb / c.a, c.a);
	}
	let m = steps[s.step].m;
	var n = clamp(c.r * m[0] + c.g * m[1] + c.b * m[2] + c.a * m[3] + m[4], vec4<f32>(0.0), vec4<f32>(1.0));
	if n.a <= 0.0 {
		discard;
	}
	if unpm || ((s.flags & PM) == 0u && (s.flags & STRAIGHT) == 0u) {
		n = vec4<f32>(n.rgb * n.a, n.a);
	}
	return n;
}
