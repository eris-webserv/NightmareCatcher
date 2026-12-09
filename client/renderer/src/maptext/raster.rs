use image::RgbaImage;

use super::{
	effects,
	markup::Item,
	style::{Outline, Shadow, Style},
};

type GlyphKey = (char, u32, bool, bool, bool);

pub struct Face {
	names: Vec<String>,
	bold: bool,
	italic: bool,
	bytes: std::sync::Arc<[u8]>,
	gasp: Vec<(u16, bool)>,
	glyphs: parking_lot::Mutex<crate::types::FastMap<GlyphKey, Option<std::sync::Arc<super::glyph::Glyph>>>>,
	font: fontdue::Font,
	ascent: f32,
	descent: f32,
}

impl Face {
	pub(super) fn new(bytes: &[u8]) -> Option<Self> {
		let face = ttf_parser::Face::parse(bytes, 0).ok()?;
		let mut names: Vec<String> = face
			.names()
			.into_iter()
			.filter(|n| matches!(n.name_id, ttf_parser::name_id::FAMILY | ttf_parser::name_id::TYPOGRAPHIC_FAMILY))
			.filter_map(|n| n.to_string())
			.map(|n| n.to_ascii_lowercase())
			.collect();
		names.dedup();
		let upem = f32::from(face.units_per_em().max(1));
		let (ascent, descent) = face.tables().os2.map_or((face.ascender(), -face.descender()), |o| (o.windows_ascender(), -o.windows_descender()));
		let (bold, italic) = (face.is_bold(), face.is_italic());
		let font = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).ok()?;
		let gasp = super::glyph::parse_gasp(bytes);
		Some(Self { names, bold, italic, bytes: bytes.into(), gasp, glyphs: parking_lot::Mutex::default(), font, ascent: f32::from(ascent) / upem, descent: f32::from(descent) / upem })
	}

	fn raster(&self, c: char, px: f32, bold: bool, italic: bool) -> Option<std::sync::Arc<super::glyph::Glyph>> {
		let smooth = super::glyph::is_smooth(&self.gasp, px);
		let key = (c, px.to_bits(), bold, italic, smooth);
		if let Some(cached) = self.glyphs.lock().get(&key) {
			return cached.clone();
		}
		let glyph = super::glyph::raster(&self.bytes, c, px, bold, italic, smooth).map(std::sync::Arc::new);
		let mut cache = self.glyphs.lock();
		if cache.len() >= 4096 {
			cache.clear();
		}
		cache.insert(key, glyph.clone());
		glyph
	}
}

pub struct Fonts {
	faces: Vec<Face>,
	sans: Face,
	mono: Face,
	emoji: [Face; 2],
}

impl Default for Fonts {
	fn default() -> Self {
		std::thread::Builder::new().name("nc-fonts".into()).spawn(|| {
			super::linked::system();
		})
		.ok();
		let bundled = |bytes| Face::new(bytes).expect("bundled font");
		Self {
			faces: super::linked::local().into_iter().filter(|f| !f.names.is_empty()).collect(),
			sans: bundled(epaint_default_fonts::UBUNTU_LIGHT),
			mono: bundled(epaint_default_fonts::HACK_REGULAR),
			emoji: [bundled(epaint_default_fonts::NOTO_EMOJI_REGULAR), bundled(epaint_default_fonts::EMOJI_ICON)],
		}
	}
}

impl Fonts {
	pub fn add(&mut self, bytes: &[u8]) -> bool {
		match Face::new(bytes) {
			Some(face) if !face.names.is_empty() => {
				self.faces.insert(0, face);
				true
			}
			_ => false,
		}
	}

	fn pick(&self, families: &[String], bold: bool, italic: bool) -> (&Face, bool, bool) {
		fn generic(f: &str) -> &str {
			match f {
				"serif" => "ms serif",
				"sans-serif" => "ms sans serif",
				"monospace" => "courier",
				"fantasy" | "cursive" => "system",
				other => other,
			}
		}
		for family in families {
			let want = family.to_ascii_lowercase();
			let want = generic(&want);
			let (mut regular, mut first) = (None, None);
			for f in &self.faces {
				if !f.names.iter().any(|n| n == want) {
					continue;
				}
				if f.bold == bold && f.italic == italic {
					return (f, false, false);
				}
				if regular.is_none() && !f.bold && !f.italic {
					regular = Some(f);
				}
				if first.is_none() {
					first = Some(f);
				}
			}
			if let Some(face) = regular.or(first) {
				return (face, bold && !face.bold, italic && !face.italic);
			}
		}
		let mono = families.iter().any(|f| matches!(f.to_ascii_lowercase().as_str(), "monospace" | "courier" | "courier new"));
		(if mono { &self.mono } else { &self.sans }, bold, italic)
	}
}

fn em(style: &Style) -> f32 {
	(style.size * 10.0 * 96.0 / 720.0).round().max(1.0)
}

enum Kind {
	Word(String),
	Space,
	Image(RgbaImage),
}

struct Piece {
	kind: Kind,
	style: usize,
	width: i32,
	ascent: i32,
	descent: i32,
}

struct Line {
	pieces: Vec<(i32, Piece)>,
	width: i32,
	ascent: i32,
	descent: i32,
	advance: i32,
	align: u8,
}

pub struct Rendered {
	pub image: RgbaImage,
	pub origin: [i32; 2],
	pub waiting: bool,
	pub links: Vec<super::Link>,
}

pub type Images<'a> = &'a dyn Fn(&str, &str, u8, u32) -> Option<RgbaImage>;

struct Layout {
	lines: Vec<Line>,
	styles: Vec<Style>,
	valign: Option<Option<u8>>,
	waiting: bool,
	total: i32,
}

pub fn measure_box(fonts: &Fonts, items: &[Item], width: u32) -> [u32; 2] {
	let bw = if width == 0 { i32::MAX } else { width as i32 };
	let l = layout(fonts, items, bw, &|_, _, _, _| None);
	[l.lines.iter().map(|l| l.width).max().unwrap_or(0), l.total].map(|v| v.max(0) as u32)
}

fn layout(fonts: &Fonts, items: &[Item], bw: i32, images: Images) -> Layout {
	let mut styles: Vec<Style> = Vec::new();
	let mut style_of = |s: &Style| styles.iter().position(|x| x == s).unwrap_or_else(|| {
		styles.push(s.clone());
		styles.len() - 1
	});
	let mut waiting = false;
	let mut valign = None;
	let mut tokens: Vec<Option<Piece>> = Vec::new();
	for item in items {
		match item {
			Item::Break(s) => {
				valign.get_or_insert(s.valign);
				tokens.push(None);
			}
			Item::Text(text, s) => {
				valign.get_or_insert(s.valign);
				let i = style_of(s);
				let (face, _, _) = fonts.pick(&s.family, s.bold, s.italic);
				let px = em(s);
				let (ascent, descent) = ((face.ascent * px).round() as i32, (face.descent * px).round() as i32);
				let mut word = String::new();
				let flush = |word: &mut String, tokens: &mut Vec<Option<Piece>>| {
					if !word.is_empty() {
						let width = measure(fonts, s, word);
						tokens.push(Some(Piece { kind: Kind::Word(std::mem::take(word)), style: i, width, ascent, descent }));
					}
				};
				for c in text.chars() {
					if c == ' ' && !s.nowrap {
						flush(&mut word, &mut tokens);
						tokens.push(Some(Piece { kind: Kind::Space, style: i, width: measure(fonts, s, " "), ascent, descent }));
					} else {
						word.push(c);
					}
				}
				flush(&mut word, &mut tokens);
			}
			Item::Image { src, state, dir, frame, style } => {
				valign.get_or_insert(style.valign);
				let i = style_of(style);
				let picture = images(src, state, *dir, *frame);
				waiting |= picture.is_none();
				let natural = picture.as_ref().map_or([16, 16], |p| [p.width(), p.height()]).map(|v| v as f32);
				let (w, h) = match (style.width, style.height) {
					(Some(w), Some(h)) => (w, h),
					(Some(w), None) => (w, natural[1] * w / natural[0].max(1.0)),
					(None, Some(h)) => (natural[0] * h / natural[1].max(1.0), h),
					(None, None) => (natural[0], natural[1]),
				};
				let (w, h) = (w.round().max(1.0) as u32, h.round().max(1.0) as u32);
				let picture = picture.map_or_else(|| RgbaImage::new(w, h), |p| image::imageops::resize(&p, w, h, image::imageops::FilterType::Nearest));
				tokens.push(Some(Piece { kind: Kind::Image(picture), style: i, width: w as i32, ascent: h as i32, descent: 0 }));
			}
		}
	}

	let mut lines: Vec<Line> = Vec::new();
	let mut line = Line { pieces: Vec::new(), width: 0, ascent: 0, descent: 0, advance: 0, align: 0 };
	let finish = |line: &mut Line, lines: &mut Vec<Line>| {
		while line.pieces.last().is_some_and(|(_, p)| matches!(p.kind, Kind::Space)) {
			let (_, p) = line.pieces.pop().expect("checked");
			line.width -= p.width;
		}
		lines.push(std::mem::replace(line, Line { pieces: Vec::new(), width: 0, ascent: 0, descent: 0, advance: 0, align: 0 }));
	};
	let mut last_style = 0;
	for token in tokens {
		let Some(piece) = token else {
			finish(&mut line, &mut lines);
			lines.last_mut().expect("just pushed").align = styles.get(last_style).map_or(0, |s| s.align);
			continue;
		};
		last_style = piece.style;
		let nowrap = styles[piece.style].nowrap;
		if matches!(piece.kind, Kind::Space) && line.pieces.is_empty() {
			continue;
		}
		if !nowrap && !line.pieces.is_empty() && line.width + piece.width > bw && !matches!(piece.kind, Kind::Space) {
			finish(&mut line, &mut lines);
		}
		let pieces = match piece.kind {
			Kind::Word(ref word) if !nowrap && piece.width > bw && line.pieces.is_empty() => split(fonts, &styles[piece.style], word, piece.style, piece.ascent, piece.descent, bw),
			_ => vec![piece],
		};
		let count = pieces.len();
		for (n, piece) in pieces.into_iter().enumerate() {
			if line.pieces.is_empty() {
				line.align = styles[piece.style].align;
			}
			line.pieces.push((line.width, piece));
			line.width += line.pieces.last().expect("pushed").1.width;
			if n + 1 < count {
				finish(&mut line, &mut lines);
			}
		}
	}
	if !line.pieces.is_empty() {
		finish(&mut line, &mut lines);
	}
	let fallback = styles.first().cloned().unwrap_or_default();
	for l in &mut lines {
		let (face, _, _) = fonts.pick(&fallback.family, fallback.bold, fallback.italic);
		let px = em(&fallback);
		let (mut a, mut d) = ((face.ascent * px).round() as i32, (face.descent * px).round() as i32);
		let mut spacing = 0;
		if !l.pieces.is_empty() {
			(a, d) = (0, 0);
		}
		for (_, p) in &l.pieces {
			a = a.max(p.ascent);
			d = d.max(p.descent);
			spacing = spacing.max((p.ascent as f32 * styles[p.style].line_height).round() as i32);
		}
		(l.ascent, l.descent) = (a, d);
		l.advance = (a + d).max(spacing);
	}

	let total: i32 = lines.iter().map(|l| l.advance).sum::<i32>() - lines.last().map_or(0, |l| l.advance - l.ascent - l.descent);
	Layout { lines, styles, valign, waiting, total }
}

pub fn render(fonts: &Fonts, items: &[Item], size: [u32; 2], images: Images) -> Rendered {
	let [bw, bh] = size.map(|v| v as i32);
	let Layout { lines, styles, valign, waiting, total } = layout(fonts, items, bw, images);
	// byond bottom-aligns maptext unless told otherwise, because of course it does
	let top = match valign.flatten().unwrap_or(2) {
		0 => 0,
		1 => (bh - total) / 2,
		_ => bh - total,
	};
	let margin = styles.iter().map(effect_reach).max().unwrap_or(0).min(64);
	let (cw, ch) = ((bw + 2 * margin) as usize, (bh + 2 * margin) as usize);
	let mut layers: Vec<(Option<Outline>, Option<Shadow>, Vec<[f32; 4]>)> = Vec::new();
	let mut y = top;
	let mut links: Vec<super::Link> = Vec::new();
	for l in &lines {
		let free = bw - l.width;
		let spaces = l.pieces.iter().filter(|(_, p)| matches!(p.kind, Kind::Space)).count() as i32;
		let justify = l.align == 3 && !std::ptr::eq(l, lines.last().expect("nonempty")) && spaces > 0;
		let shift = match l.align {
			1 => free / 2,
			2 => free,
			_ => 0,
		};
		let baseline = y + l.ascent;
		let mut extra = 0;
		let mut gap = 0;
		for (x, piece) in &l.pieces {
			let style = &styles[piece.style];
			let key = (style.outline, style.shadow);
			let layer = match layers.iter().position(|(o, s, _)| (*o, *s) == key) {
				Some(at) => at,
				None => {
					layers.push((key.0, key.1, vec![[0.0; 4]; cw * ch]));
					layers.len() - 1
				}
			};
			let px = x + shift + extra + margin;
			let before = extra;
			let canvas = (&mut layers[layer].2, cw, ch);
			match &piece.kind {
				Kind::Word(word) => draw_word(fonts, style, word, px, baseline + margin, canvas),
				Kind::Image(picture) => draw_image(picture, px, baseline + margin - picture.height() as i32, canvas),
				Kind::Space => {
					if justify {
						gap += 1;
						extra = (free * gap) / spaces;
					}
				}
			}
			if let Some(href) = &style.href {
				let bounds = [
					(px - margin).max(0), (baseline - piece.ascent).max(0),
					(px - margin + piece.width + extra - before).min(bw), (baseline + piece.descent).min(bh),
				];
				if bounds[0] < bounds[2] && bounds[1] < bounds[3] {
					if let Some(last) = links.last_mut().filter(|l| l.id == style.link_id && l.bounds[1] == bounds[1] && l.bounds[3] == bounds[3] && l.bounds[2] == bounds[0]) {
						last.bounds[2] = bounds[2];
					} else { links.push(super::Link { id: style.link_id, href: href.clone(), bounds }); }
				}
			}
		}
		y += l.advance;
	}

	let (mut lo, mut hi) = ([cw, ch], [0, 0]);
	for (_, _, layer) in &layers {
		for (i, p) in layer.iter().enumerate() {
			if p[3] > 0.0 {
				let (x, y) = (i % cw, i / cw);
				lo = [lo[0].min(x), lo[1].min(y)];
				hi = [hi[0].max(x + 1), hi[1].max(y + 1)];
			}
		}
	}
	if lo[0] >= hi[0] {
		return Rendered { image: RgbaImage::new(1, 1), origin: [0, 0], waiting, links };
	}
	let m = margin as usize;
	let (x0, y0) = (lo[0].saturating_sub(m), lo[1].saturating_sub(m));
	let (rw, rh) = ((hi[0] + m).min(cw) - x0, (hi[1] + m).min(ch) - y0);
	let mut out = vec![[0.0f32; 4]; rw * rh];
	for (outline, shadow, layer) in layers {
		let mut part: Vec<[f32; 4]> = (0..rh).flat_map(|y| layer[(y0 + y) * cw + x0..][..rw].iter().copied()).collect();
		if let Some(o) = outline {
			effects::outline(&mut part, rw, rh, &o);
		}
		if let Some(s) = shadow {
			part = effects::shadow(&part, rw, rh, &s);
		}
		for (d, s) in out.iter_mut().zip(&part) {
			let k = 1.0 - s[3];
			*d = [s[0] + d[0] * k, s[1] + d[1] * k, s[2] + d[2] * k, s[3] + d[3] * k];
		}
	}
	let mut image = RgbaImage::new(rw as u32, rh as u32);
	for (texel, p) in image.pixels_mut().zip(&out) {
		let a = p[3].clamp(0.0, 1.0);
		let un = |c: f32| if a > 0.0 { (c / a * 255.0).round().clamp(0.0, 255.0) as u8 } else { 0 };
		*texel = image::Rgba([un(p[0]), un(p[1]), un(p[2]), (a * 255.0).round() as u8]);
	}
	Rendered { image, origin: [x0 as i32 - margin, y0 as i32 - margin], waiting, links }
}

fn effect_reach(s: &Style) -> i32 {
	let outline = s.outline.map_or(0.0, |o| o.width.ceil());
	let shadow = s.shadow.map_or(0.0, |sh| sh.x.abs().max(sh.y.abs()) + (sh.blur * 3.0).ceil());
	(outline + shadow).ceil() as i32
}

fn advance(face: &Face, c: char, px: f32) -> i32 {
	face.font.metrics(c, px).advance_width.round() as i32
}

fn glyph_face<'a>(fonts: &'a Fonts, face: &'a Face, c: char) -> &'a Face {
	if face.font.lookup_glyph_index(c) != 0 || c == ' ' {
		return face;
	}
	[&fonts.sans, &fonts.mono, &fonts.emoji[0], &fonts.emoji[1]]
		.into_iter()
		.find(|f| f.font.lookup_glyph_index(c) != 0)
		.or_else(|| super::linked::find(c))
		.unwrap_or(face)
}

fn measure(fonts: &Fonts, style: &Style, text: &str) -> i32 {
	let (face, bold, _) = fonts.pick(&style.family, style.bold, style.italic);
	let px = em(style);
	text.chars().filter(|c| !ignorable(*c)).map(|c| advance(glyph_face(fonts, face, c), c, px) + i32::from(bold)).sum()
}

fn ignorable(c: char) -> bool {
	matches!(c, '\u{AD}' | '\u{34F}' | '\u{61C}' | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}')
}

fn split(fonts: &Fonts, style: &Style, word: &str, index: usize, ascent: i32, descent: i32, width: i32) -> Vec<Piece> {
	let mut out = Vec::new();
	let mut current = String::new();
	for c in word.chars() {
		if !current.is_empty() && measure(fonts, style, &format!("{current}{c}")) > width {
			let cut = current.rfind(['-', '\u{ad}']).map_or(current.len(), |at| at + 1);
			let tail = current.split_off(cut);
			out.push(Piece { width: measure(fonts, style, &current), kind: Kind::Word(std::mem::replace(&mut current, tail)), style: index, ascent, descent });
		}
		current.push(c);
	}
	if !current.is_empty() {
		out.push(Piece { width: measure(fonts, style, &current), kind: Kind::Word(current), style: index, ascent, descent });
	}
	out
}

fn blend(canvas: &mut [[f32; 4]], cw: usize, ch: usize, x: i32, y: i32, color: [f32; 4]) {
	if x < 0 || y < 0 || x as usize >= cw || y as usize >= ch {
		return;
	}
	let d = &mut canvas[y as usize * cw + x as usize];
	let k = 1.0 - color[3];
	*d = [color[0] + d[0] * k, color[1] + d[1] * k, color[2] + d[2] * k, color[3] + d[3] * k];
}

fn draw_word(fonts: &Fonts, style: &Style, word: &str, x: i32, baseline: i32, (canvas, cw, ch): (&mut Vec<[f32; 4]>, usize, usize)) {
	let (face, bold, italic) = fonts.pick(&style.family, style.bold, style.italic);
	let px = em(style);
	let [r, g_, b, a] = style.color.map(|v| f32::from(v) / 255.0);
	let mut pen = x;
	for c in word.chars().filter(|c| !ignorable(*c)) {
		let face = glyph_face(fonts, face, c);
		if let Some(g) = face.raster(c, px, bold, italic) {
			for row in 0..g.height {
				for col in 0..g.width {
					let cov = f32::from(g.coverage[row * g.width + col]) / 255.0 * a;
					if cov > 0.0 {
						blend(canvas, cw, ch, pen + g.left + col as i32, baseline - g.top + row as i32, [r * cov, g_ * cov, b * cov, cov]);
					}
				}
			}
		}
		pen += advance(face, c, px) + i32::from(bold);
	}
	let thickness = (px / 14.0).round().max(1.0) as i32;
	let mut line_at = |row: i32| {
		for t in 0..thickness {
			for col in x..pen {
				blend(canvas, cw, ch, col, row + t, [r * a, g_ * a, b * a, a]);
			}
		}
	};
	if style.underline {
		line_at(baseline + 1);
	}
	if style.strike {
		line_at(baseline - (face.ascent * px * 0.35).round() as i32);
	}
}

fn draw_image(picture: &RgbaImage, x: i32, y: i32, (canvas, cw, ch): (&mut Vec<[f32; 4]>, usize, usize)) {
	for (px, py, p) in picture.enumerate_pixels() {
		let a = f32::from(p[3]) / 255.0;
		if a > 0.0 {
			let [r, g, b] = [p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0 * a);
			blend(canvas, cw, ch, x + px as i32, y + py as i32, [r, g, b, a]);
		}
	}
}
