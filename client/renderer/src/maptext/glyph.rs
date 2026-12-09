type P = [f32; 2];

pub struct Glyph {
	pub left: i32,
	pub top: i32,
	pub width: usize,
	pub height: usize,
	pub coverage: Vec<u8>,
}

#[derive(Default)]
struct Contours {
	all: Vec<Vec<(P, u8)>>,
}

impl skrifa::outline::OutlinePen for Contours {
	fn move_to(&mut self, x: f32, y: f32) {
		self.all.push(vec![([x, y], 0)]);
	}
	fn line_to(&mut self, x: f32, y: f32) {
		self.push(&[([x, y], 0)]);
	}
	fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
		self.push(&[([x1, y1], 1), ([x, y], 0)]);
	}
	fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
		self.push(&[([x1, y1], 2), ([x2, y2], 2), ([x, y], 0)]);
	}
	fn close(&mut self) {
		if let Some(c) = self.all.last_mut()
			&& c.len() > 1
			&& c.first().map(|p| p.0) == c.last().map(|p| p.0)
		{
			c.pop();
		}
	}
}

impl Contours {
	fn push(&mut self, points: &[(P, u8)]) {
		if let Some(c) = self.all.last_mut() {
			c.extend_from_slice(points);
		}
	}
}

pub fn parse_gasp(bytes: &[u8]) -> Vec<(u16, bool)> {
	let Some(table) = ttf_parser::RawFace::parse(bytes, 0).ok().and_then(|f| f.table(ttf_parser::Tag::from_bytes(b"gasp"))) else {
		return Vec::new();
	};
	let word = |at: usize| table.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
	let (Some(version), Some(count)) = (word(0), word(2)) else { return Vec::new() };
	if version > 1 {
		return Vec::new();
	}
	let mut out = Vec::with_capacity(usize::from(count));
	for i in 0..usize::from(count) {
		let (Some(max), Some(flags)) = (word(4 + i * 4), word(6 + i * 4)) else { break };
		out.push((max, flags & 0x0a != 0));
	}
	out
}

pub fn is_smooth(gasp: &[(u16, bool)], px: f32) -> bool {
	let px = px.ceil();
	for &(max, smooth) in gasp {
		if px <= f32::from(max) {
			return smooth;
		}
	}
	true
}

pub fn raster(bytes: &[u8], c: char, px: f32, bold: bool, italic: bool, smooth: bool) -> Option<Glyph> {
	use skrifa::{MetadataProvider, instance::{LocationRef, Size}, outline::{DrawSettings, Engine, HintingInstance, HintingOptions, Target}};
	let font = skrifa::FontRef::new(bytes).ok()?;
	let outlines = font.outline_glyphs();
	let glyph = outlines.get(font.charmap().map(c)?)?;
	let mut contours = Contours::default();
	let size = Size::new(px);
	if smooth {
		glyph.draw(DrawSettings::unhinted(size, LocationRef::default()), &mut contours).ok()?;
	} else {
		let hinting = HintingInstance::new(&outlines, size, LocationRef::default(), HintingOptions { engine: Engine::Interpreter, target: Target::Mono }).ok()?;
		glyph.draw(DrawSettings::hinted(&hinting, false), &mut contours).ok()?;
	}
	let mut all = contours.all;
	for p in all.iter_mut().flatten() {
		p.0 = p.0.map(|v| (v * 64.0).round() / 64.0);
	}
	if bold {
		let area: f32 = all.iter().map(|c| c.iter().zip(c.iter().cycle().skip(1)).map(|(a, b)| (b.0[1] - a.0[1]) * (b.0[0] + a.0[0])).sum::<f32>()).sum();
		let strength = (((px * 64.0 / 24.0).round() as i32) / 2) as f32 / 64.0;
		for c in &mut all {
			embolden(c, strength, area < 0.0);
		}
	}
	if italic {
		for p in all.iter_mut().flatten() {
			p.0[0] += p.0[1] * 0.25;
		}
	}
	let mut edges = Vec::new();
	for c in &all {
		segments(c, &mut edges);
	}
	let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
	for (a, _) in &edges {
		for i in 0..2 {
			lo[i] = lo[i].min(a[i]);
			hi[i] = hi[i].max(a[i]);
		}
	}
	if !lo[0].is_finite() {
		return None;
	}
	let (left, top) = (lo[0].floor() as i32, hi[1].ceil() as i32);
	let (width, height) = ((hi[0].ceil() as i32 - left).max(0) as usize, (top - lo[1].floor() as i32).max(0) as usize);
	if width * height > 1 << 20 {
		return None;
	}
	let coverage = fill(&edges, left, top, width, height, smooth);
	Some(Glyph { left, top, width, height, coverage })
}

fn segments(c: &[(P, u8)], edges: &mut Vec<(P, P)>) {
	let n = c.len();
	let mut i = 0;
	while i < n {
		let at = |k: usize| c[(i + k) % n].0;
		let (points, len, step) = match c[(i + 1) % n].1 {
			1 => ([at(0), at(1), at(2), [0.0; 2]], 3, 2),
			2 => ([at(0), at(1), at(2), at(3)], 4, 3),
			_ => ([at(0), at(1), [0.0; 2], [0.0; 2]], 2, 1),
		};
		flatten(&points[..len], 0, edges);
		i += step;
	}
}

fn flatten(points: &[P], depth: u8, edges: &mut Vec<(P, P)>) {
	let n = points.len();
	let (a, b) = (points[0], points[n - 1]);
	let d = [b[0] - a[0], b[1] - a[1]];
	let length = d[0].hypot(d[1]);
	let flat = points[1..n - 1].iter().all(|p| {
		if length < 1e-4 { (p[0] - a[0]).hypot(p[1] - a[1]) <= 1.0 / 256.0 } else { ((p[0] - a[0]) * d[1] - (p[1] - a[1]) * d[0]).abs() <= length / 256.0 }
	});
	if flat || depth == 12 {
		edges.push((a, b));
		return;
	}
	let mut work = [[0.0; 2]; 4];
	work[..n].copy_from_slice(points);
	let mut left = [[0.0; 2]; 4];
	let mut right = [[0.0; 2]; 4];
	left[0] = a;
	right[n - 1] = b;
	for step in 1..n {
		let remaining = n - step;
		for i in 0..remaining {
			work[i] = [(work[i][0] + work[i + 1][0]) * 0.5, (work[i][1] + work[i + 1][1]) * 0.5];
		}
		left[step] = work[0];
		right[remaining - 1] = work[remaining - 1];
	}
	flatten(&left[..n], depth + 1, edges);
	flatten(&right[..n], depth + 1, edges);
}

fn fill(edges: &[(P, P)], left: i32, top: i32, width: usize, height: usize, smooth: bool) -> Vec<u8> {
	let rows = if smooth { 16 } else { 1 };
	let mut acc = vec![0f32; width * height];
	let mut cross: Vec<(f32, i32)> = Vec::new();
	for y in 0..height {
		for sub in 0..rows {
			let scan = top as f32 - y as f32 - (sub as f32 + 0.5) / rows as f32;
			cross.clear();
			cross.extend(
				edges
					.iter()
					.filter(|(a, b)| (a[1] <= scan) != (b[1] <= scan))
					.map(|(a, b)| (a[0] + (scan - a[1]) * (b[0] - a[0]) / (b[1] - a[1]) - left as f32, if b[1] > a[1] { 1 } else { -1 })),
			);
			cross.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
			let mut winding = 0;
			let mut start = 0.0;
			for &(x, dir) in &cross {
				let was = winding;
				winding += dir;
				if was == 0 && winding != 0 {
					start = x;
				} else if was != 0 && winding == 0 {
					let row = &mut acc[y * width..(y + 1) * width];
					if smooth {
						for (col, cell) in row.iter_mut().enumerate().take((x.ceil().max(0.0) as usize).min(width)).skip(start.floor().max(0.0) as usize) {
							let c = col as f32;
							*cell += (x.min(c + 1.0) - start.max(c)).max(0.0) / rows as f32;
						}
					} else {
						for (col, cell) in row.iter_mut().enumerate() {
							let c = col as f32 + 0.5;
							if c >= start && c < x {
								*cell = 1.0;
							}
						}
					}
				}
			}
		}
	}
	acc.into_iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect()
}

fn embolden(points: &mut [(P, u8)], strength: f32, truetype: bool) {
	let mut original: Vec<P> = Vec::new();
	let mut index = Vec::with_capacity(points.len());
	for (p, _) in points.iter() {
		if original.last() != Some(p) {
			original.push(*p);
		}
		index.push(original.len() - 1);
	}
	if original.len() > 1 && original.first() == original.last() {
		original.pop();
		for i in &mut index {
			if *i == original.len() {
				*i = 0;
			}
		}
	}
	let n = original.len();
	if n < 2 {
		return;
	}
	let sign = if truetype { -1.0 } else { 1.0 };
	let moved: Vec<P> = (0..n)
		.map(|i| {
			let (p, prev, next) = (original[i], original[(i + n - 1) % n], original[(i + 1) % n]);
			let (a, b) = ([p[0] - prev[0], p[1] - prev[1]], [next[0] - p[0], next[1] - p[1]]);
			let (la, lb) = (a[0].hypot(a[1]), b[0].hypot(b[1]));
			let (a, b) = ([a[0] / la, a[1] / la], [b[0] / lb, b[1] / lb]);
			let dot = a[0] * b[0] + a[1] * b[1];
			let shift = if dot > -0.9375 {
				let cross = (b[0] * a[1] - b[1] * a[0]) * sign;
				let distance = la.min(lb);
				let k = if strength * cross <= distance * (1.0 + dot) { strength / (1.0 + dot) } else { distance / cross };
				[(a[1] + b[1]) * k * sign, -(a[0] + b[0]) * k * sign]
			} else {
				[0.0, 0.0]
			};
			[p[0] + strength + shift[0], p[1] + strength + shift[1]]
		})
		.collect();
	for ((p, _), i) in points.iter_mut().zip(index) {
		*p = moved[i];
	}
}
