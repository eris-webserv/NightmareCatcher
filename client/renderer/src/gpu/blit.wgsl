struct Blit {
	origin: vec2<f32>,
	size: vec2<f32>,
	height: f32,
	srgb: u32,
	pad0: u32,
	pad1: u32,
}

@group(0) @binding(0) var<uniform> blit: Blit;
@group(0) @binding(1) var root: texture_2d<f32>;

struct Out {
	@builtin(position) position: vec4<f32>,
	@location(0) uv: vec2<f32>,
}

@vertex
fn vs(@builtin(vertex_index) vertex: u32) -> Out {
	let corner = vec2<f32>(f32(vertex & 1u), f32((vertex >> 1u) & 1u));
	var out: Out;
	out.position = vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
	out.uv = vec2<f32>(corner.x, 1.0 - corner.y);
	return out;
}

fn decode(c: f32) -> f32 {
	if c <= 0.04045 {
		return c / 12.92;
	}
	return pow((c + 0.055) / 1.055, 2.4);
}

@fragment
fn fs(in: Out) -> @location(0) vec4<f32> {
	let x = i32(floor(blit.origin.x + in.uv.x * blit.size.x));
	let up = i32(floor(blit.origin.y + (1.0 - in.uv.y) * blit.size.y));
	let dims = vec2<i32>(textureDimensions(root));
	let row = i32(blit.height) - 1 - up;
	if x < 0 || row < 0 || x >= dims.x || row >= dims.y {
		return vec4<f32>(0.0, 0.0, 0.0, 1.0);
	}
	var c = textureLoad(root, vec2<i32>(x, row), 0);
	if blit.srgb != 0u {
		c = vec4<f32>(decode(c.r), decode(c.g), decode(c.b), c.a);
	}
	return c;
}
