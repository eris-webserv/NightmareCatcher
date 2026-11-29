#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outline {
	pub width: f32,
	pub color: [u8; 4],
	pub sharp: bool,
	pub square: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
	pub x: f32,
	pub y: f32,
	pub blur: f32,
	pub color: [u8; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Style {
	pub href: Option<std::sync::Arc<str>>,
	pub link_id: u32,
	pub family: Vec<String>,
	pub size: f32,
	pub bold: bool,
	pub italic: bool,
	pub underline: bool,
	pub strike: bool,
	pub color: [u8; 4],
	pub align: u8,
	pub valign: Option<u8>,
	pub line_height: f32,
	pub outline: Option<Outline>,
	pub shadow: Option<Shadow>,
	pub width: Option<f32>,
	pub height: Option<f32>,
	pub nowrap: bool,
	pub pre: bool,
}

impl Default for Style {
	fn default() -> Self {
		Self {
			href: None,
			link_id: 0,
			family: Vec::new(),
			size: 8.0,
			bold: false,
			italic: false,
			underline: false,
			strike: false,
			color: [0, 0, 0, 255],
			align: 0,
			valign: None,
			line_height: 1.2,
			outline: None,
			shadow: None,
			width: None,
			height: None,
			nowrap: false,
			pre: false,
		}
	}
}

const NAMED: &[(&str, u32)] = &[
	("black", 0x000000),
	("silver", 0xc0c0c0),
	("gray", 0x808080),
	("grey", 0x808080),
	("white", 0xffffff),
	("maroon", 0x800000),
	("red", 0xff0000),
	("purple", 0x800080),
	("fuchsia", 0xff00ff),
	("magenta", 0xff00ff),
	("green", 0x008000),
	("lime", 0x00ff00),
	("olive", 0x808000),
	("yellow", 0xffff00),
	("navy", 0x000080),
	("blue", 0x0000ff),
	("teal", 0x008080),
	("aqua", 0x00ffff),
	("cyan", 0x00ffff),
	("orange", 0xffa500),
];

pub fn color(text: &str) -> Option<[u8; 4]> {
	let t = text.trim().to_ascii_lowercase();
	if t == "none" || t == "transparent" {
		return Some([0; 4]);
	}
	if let Some(hex) = t.strip_prefix('#') {
		let n = |s: &str| u8::from_str_radix(s, 16).ok();
		let digits: Vec<String> = match hex.len() {
			3 | 4 => hex.chars().map(|c| format!("{c}{c}")).collect(),
			6 | 8 => hex.as_bytes().chunks(2).map(|p| String::from_utf8_lossy(p).into_owned()).collect(),
			_ => return None,
		};
		let mut out = [255; 4];
		for (slot, d) in out.iter_mut().zip(&digits) {
			*slot = n(d)?;
		}
		return Some(out);
	}
	if let Some(args) = t.strip_prefix("rgba(").or_else(|| t.strip_prefix("rgb(")).and_then(|a| a.strip_suffix(')')) {
		let parts: Vec<&str> = args.split(',').map(str::trim).collect();
		let channel = |p: &str| match p.strip_suffix('%') {
			Some(pc) => pc.parse::<f32>().ok().map(|v| (v * 2.55).round().clamp(0.0, 255.0) as u8),
			None => p.parse::<f32>().ok().map(|v| v.round().clamp(0.0, 255.0) as u8),
		};
		let alpha = parts.get(3).map_or(Some(255), |a| a.parse::<f32>().ok().map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8));
		return Some([channel(parts.first()?)?, channel(parts.get(1)?)?, channel(parts.get(2)?)?, alpha?]);
	}
	NAMED.iter().find(|(name, _)| *name == t).map(|(_, v)| [(v >> 16) as u8, (v >> 8) as u8, *v as u8, 255])
}

fn length(value: &str, parent: f32) -> Option<f32> {
	let v = value.trim().to_ascii_lowercase();
	let num = |s: &str| s.trim().parse::<f32>().ok();
	if let Some(n) = v.strip_suffix("px").or_else(|| v.strip_suffix("pt")) {
		return num(n);
	}
	if let Some(n) = v.strip_suffix('%') {
		return num(n).map(|n| parent * n / 100.0);
	}
	if let Some(n) = v.strip_suffix("em") {
		return num(n).map(|n| parent * n);
	}
	if let Some(n) = v.strip_suffix("ex") {
		return num(n).map(|n| parent * n / 2.0);
	}
	if let Some(n) = v.strip_suffix("in") {
		return num(n).map(|n| n * 72.0);
	}
	num(&v)
}

pub fn legacy_size(value: &str, parent: f32) -> Option<f32> {
	const SIZES: [f32; 7] = [8.0, 10.0, 12.0, 14.0, 18.0, 24.0, 36.0];
	let v = value.trim();
	let base = SIZES.iter().position(|s| (*s - parent).abs() < 0.5).unwrap_or(2) as i32;
	let n = if let Some(rel) = v.strip_prefix('+') {
		base + 1 + rel.parse::<i32>().ok()?
	} else if v.starts_with('-') {
		base + 1 + v.parse::<i32>().ok()?
	} else {
		v.parse::<i32>().ok()?
	};
	Some(SIZES[(n.clamp(1, 7) - 1) as usize])
}

fn families(value: &str) -> Vec<String> {
	value.split(',').map(|f| f.trim().trim_matches(['"', '\'']).to_owned()).filter(|f| !f.is_empty()).collect()
}

fn effect_color(words: &[&str]) -> Option<[u8; 4]> {
	words.iter().find_map(|w| color(w))
}

pub fn declarations(style: &mut Style, css: &str, parent_size: f32) {
	for decl in css.split(';') {
		let Some((name, value)) = decl.split_once(':') else { continue };
		let name = name.trim().to_ascii_lowercase();
		let value = value.trim().trim_end_matches("!important").trim();
		apply(style, &name, value, parent_size);
	}
}

fn apply(style: &mut Style, name: &str, value: &str, parent_size: f32) {
	let lower = value.to_ascii_lowercase();
	match name {
		"color" => style.color = color(value).unwrap_or(style.color),
		"font-family" => style.family = families(value),
		"font-size" => style.size = length(value, parent_size).unwrap_or(style.size),
		"font-weight" => style.bold = match lower.as_str() {
			"bold" | "bolder" => true,
			"normal" | "lighter" => false,
			n => n.parse::<u32>().map_or(style.bold, |n| n >= 700),
		},
		"font-style" => style.italic = lower == "italic" || lower == "oblique",
		"text-decoration" => {
			style.underline = lower.contains("underline");
			style.strike = lower.contains("line-through");
		}
		"text-align" => {
			style.align = match lower.as_str() {
				"center" => 1,
				"right" => 2,
				"justify" => 3,
				_ => 0,
			}
		}
		"vertical-align" => {
			style.valign = match lower.as_str() {
				"top" => Some(0),
				"middle" => Some(1),
				"bottom" => Some(2),
				_ => style.valign,
			}
		}
		"line-height" => {
			if let Ok(f) = lower.parse::<f32>() {
				style.line_height = f;
			} else if let Some(pt) = length(value, parent_size) {
				style.line_height = pt / style.size.max(1.0);
			}
		}
		"white-space" => {
			style.nowrap = matches!(lower.as_str(), "nowrap" | "pre");
			style.pre = lower.starts_with("pre");
		}
		"width" => style.width = length(value, parent_size),
		"height" => style.height = length(value, parent_size),
		"font" => {
			let words: Vec<&str> = value.split_whitespace().collect();
			for (i, w) in words.iter().enumerate() {
				let wl = w.to_ascii_lowercase();
				match wl.as_str() {
					"bold" | "bolder" => style.bold = true,
					"italic" | "oblique" => style.italic = true,
					"normal" => {}
					_ if wl.starts_with(|c: char| c.is_ascii_digit()) => {
						let (size, lh) = w.split_once('/').map_or((*w, None), |(s, l)| (s, Some(l)));
						if let Some(pt) = length(size, parent_size) {
							style.size = pt;
						}
						if let Some(lh) = lh.and_then(|l| l.parse::<f32>().ok()) {
							style.line_height = lh;
						}
						let family = words[i + 1..].join(" ");
						style.family = match family.chars().next() {
							Some(quote @ ('\'' | '"')) => {
								let rest = &family[1..];
								vec![rest[..rest.find(quote).unwrap_or(rest.len())].to_owned()]
							}
							_ => families(&family),
						};
						break;
					}
					_ => {}
				}
			}
		}
		"-dm-text-outline" => {
			let words: Vec<&str> = lower.split_whitespace().collect();
			let width = words.iter().find_map(|w| length(w, parent_size)).unwrap_or(1.0);
			style.outline = match effect_color(&words) {
				Some(c) if c[3] > 0 && width.abs() >= 0.001 => Some(Outline {
					width: width.abs(),
					color: c,
					sharp: words.contains(&"sharp"),
					square: words.contains(&"square"),
				}),
				_ => None,
			};
		}
		"-dm-text-outline-width" => {
			if let (Some(o), Some(w)) = (style.outline.as_mut(), length(value, parent_size)) {
				o.width = w.abs();
			}
		}
		"-dm-text-outline-color" => {
			if let (Some(o), Some(c)) = (style.outline.as_mut(), color(value)) {
				o.color = c;
			}
		}
		"text-shadow" => {
			let words: Vec<&str> = lower.split_whitespace().collect();
			let nums: Vec<f32> = words.iter().filter_map(|w| length(w, parent_size)).collect();
			style.shadow = match (nums.first(), nums.get(1)) {
				_ if lower == "none" => None,
				(Some(&x), Some(&y)) => Some(Shadow {
					x,
					y,
					blur: nums.get(2).copied().unwrap_or(0.0),
					color: effect_color(&words).unwrap_or(style.color),
				}),
				_ => style.shadow,
			};
		}
		_ => {}
	}
}

#[derive(Clone, Debug, Default)]
pub struct Element {
	pub tag: String,
	pub classes: Vec<String>,
	pub id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Compound {
	tag: Option<String>,
	classes: Vec<String>,
	id: Option<String>,
}

impl Compound {
	fn parse(text: &str) -> Self {
		let mut c = Compound::default();
		let mut rest = text;
		let head_end = rest.find(['.', '#', ':']).unwrap_or(rest.len());
		let head = &rest[..head_end];
		if !head.is_empty() && head != "*" {
			c.tag = Some(head.to_ascii_lowercase());
		}
		rest = &rest[head_end..];
		while let Some(kind) = rest.chars().next() {
			let end = rest[1..].find(['.', '#', ':']).map_or(rest.len(), |e| e + 1);
			let name = rest[1..end].to_ascii_lowercase();
			match kind {
				'.' => c.classes.push(name),
				'#' => c.id = Some(name),
				_ => {}
			}
			rest = &rest[end..];
		}
		c
	}

	fn matches(&self, e: &Element) -> bool {
		self.tag.as_ref().is_none_or(|t| *t == e.tag)
			&& self.id.as_ref().is_none_or(|i| e.id.as_deref() == Some(i.as_str()))
			&& self.classes.iter().all(|c| e.classes.contains(c))
	}
}

#[derive(Clone, Debug)]
struct Rule {
	selector: Vec<Compound>,
	specificity: (u32, u32, u32),
	order: usize,
	decls: String,
}

#[derive(Clone, Debug, Default)]
pub struct Sheet {
	rules: Vec<Rule>,
}

impl Sheet {
	pub fn parse(css: &str) -> Self {
		let mut text = String::with_capacity(css.len());
		let mut rest = css;
		while let Some(start) = rest.find("/*") {
			text.push_str(&rest[..start]);
			rest = rest[start..].find("*/").map_or("", |end| &rest[start + end + 2..]);
		}
		text.push_str(rest);
		let mut rules = Vec::new();
		for block in text.split('}') {
			let Some((selectors, decls)) = block.split_once('{') else { continue };
			for selector in selectors.split(',') {
				let selector: Vec<Compound> = selector.split([' ', '>', '\t', '\n']).filter(|s| !s.is_empty()).map(Compound::parse).collect();
				if selector.is_empty() {
					continue;
				}
				let specificity = selector.iter().fold((0, 0, 0), |(a, b, c), s| {
					(a + u32::from(s.id.is_some()), b + s.classes.len() as u32, c + u32::from(s.tag.is_some()))
				});
				rules.push(Rule { selector, specificity, order: rules.len(), decls: decls.trim().to_owned() });
			}
		}
		rules.sort_by_key(|r| (r.specificity, r.order));
		Self { rules }
	}

	pub fn apply(&self, style: &mut Style, path: &[Element], parent_size: f32) {
		let Some((last, ancestors)) = path.split_last() else { return };
		for rule in &self.rules {
			let Some((target, before)) = rule.selector.split_last() else { continue };
			if !target.matches(last) {
				continue;
			}
			let mut at = ancestors.len();
			let ok = before.iter().rev().all(|c| {
				while at > 0 {
					at -= 1;
					if c.matches(&ancestors[at]) {
						return true;
					}
				}
				false
			});
			if ok {
				declarations(style, &rule.decls, parent_size);
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn colours_and_sizes() {
		assert_eq!(color("#fa0"), Some([255, 170, 0, 255]));
		assert_eq!(color("#11223344"), Some([0x11, 0x22, 0x33, 0x44]));
		assert_eq!(color("rgba(255, 0, 0, 0.5)"), Some([255, 0, 0, 128]));
		let mut s = Style::default();
		declarations(&mut s, "font-size: 12px; font-weight: 600", 8.0);
		assert_eq!((s.size, s.bold), (12.0, false));
	}

	#[test]
	fn specificity_beats_order() {
		let sheet = Sheet::parse(".maptext {color: #fff} span {color: #f00} body .maptext {font-size: 6pt}");
		let path = [Element { tag: "body".into(), ..Default::default() }, Element { tag: "span".into(), classes: vec!["maptext".into()], id: None }];
		let mut s = Style::default();
		sheet.apply(&mut s, &path, 8.0);
		assert_eq!((s.color, s.size), ([255, 255, 255, 255], 6.0));
	}
}
