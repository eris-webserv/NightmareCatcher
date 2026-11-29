use super::style::{Element, Sheet, Style, color, declarations, legacy_size};

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
	Text(String, Style),
	Break(Style),
	Image { src: String, state: String, dir: u8, frame: u32, style: Style },
}

const BLOCK: &[&str] = &["div", "p", "center", "h1", "h2", "h3", "h4", "h5", "h6", "li", "tr", "ul", "ol", "table", "blockquote", "hr"];

fn entities(text: &str) -> String {
	let mut out = String::with_capacity(text.len());
	let mut rest = text;
	while let Some(at) = rest.find('&') {
		out.push_str(&rest[..at]);
		rest = &rest[at..];
		let Some(end) = rest[1..].find(';').filter(|e| *e <= 8).map(|e| e + 1) else {
			out.push('&');
			rest = &rest[1..];
			continue;
		};
		let name = &rest[1..end];
		let ch = match name.to_ascii_lowercase().as_str() {
			"amp" => Some('&'),
			"lt" => Some('<'),
			"gt" => Some('>'),
			"quot" => Some('"'),
			"apos" => Some('\''),
			"nbsp" => Some('\u{a0}'),
			n => n.strip_prefix("#x").map_or_else(|| n.strip_prefix('#').and_then(|d| d.parse().ok()), |h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32),
		};
		match ch {
			Some(c) => {
				out.push(c);
				rest = &rest[end + 1..];
			}
			None => {
				out.push('&');
				rest = &rest[1..];
			}
		}
	}
	out.push_str(rest);
	out
}

fn attributes(text: &str) -> Vec<(String, String)> {
	let mut out = Vec::new();
	let mut rest = text.trim();
	while !rest.is_empty() {
		let name_end = rest.find(|c: char| c == '=' || c.is_whitespace()).unwrap_or(rest.len());
		let name = rest[..name_end].to_ascii_lowercase();
		rest = rest[name_end..].trim_start();
		let value = if let Some(after) = rest.strip_prefix('=') {
			let after = after.trim_start();
			let (value, next) = match after.chars().next() {
				Some(q @ ('"' | '\'')) => after[1..].find(q).map_or((&after[1..], ""), |e| (&after[1..e + 1], &after[e + 2..])),
				_ => after.find(char::is_whitespace).map_or((after, ""), |e| (&after[..e], &after[e..])),
			};
			rest = next.trim_start();
			entities(value)
		} else {
			String::new()
		};
		if !name.is_empty() {
			out.push((name, value));
		}
	}
	out
}

fn dir_of(value: &str) -> u8 {
	match value.to_ascii_lowercase().as_str() {
		"north" => 1,
		"south" => 2,
		"east" => 4,
		"west" => 8,
		"northeast" => 5,
		"northwest" => 9,
		"southeast" => 6,
		"southwest" => 10,
		n => n.parse().unwrap_or(2),
	}
}

struct Open {
	tag: String,
	style: Style,
	element: Element,
}

pub fn parse(text: &str, sheet: &Sheet) -> Vec<Item> {
	let body = Element { tag: "body".into(), ..Default::default() };
	let mut base = Style::default();
	let size = base.size;
	sheet.apply(&mut base, std::slice::from_ref(&body), size);
	let mut stack = vec![Open { tag: "body".into(), style: base, element: body }];
	let mut items = Vec::new();
	let mut link_id = 0;
	let mut rest = text;
	let line_open = |items: &Vec<Item>| matches!(items.last(), Some(Item::Text(..) | Item::Image { .. }));
	while !rest.is_empty() {
		let Some(lt) = rest.find('<') else {
			push_text(&mut items, rest, &stack.last().expect("body stays").style);
			break;
		};
		push_text(&mut items, &rest[..lt], &stack.last().expect("body stays").style);
		rest = &rest[lt..];
		let Some(gt) = rest.find('>') else {
			push_text(&mut items, rest, &stack.last().expect("body stays").style);
			break;
		};
		let inner = rest[1..gt].trim();
		rest = &rest[gt + 1..];
		if inner.starts_with('!') {
			continue;
		}
		if let Some(name) = inner.strip_prefix('/') {
			let name = name.trim().to_ascii_lowercase();
			if let Some(at) = stack.iter().rposition(|o| o.tag == name).filter(|at| *at > 0) {
				stack.truncate(at);
				if BLOCK.contains(&name.as_str()) && line_open(&items) {
					items.push(Item::Break(stack.last().expect("body stays").style.clone()));
				}
			}
			continue;
		}
		let inner = inner.trim_end_matches('/');
		let name_end = inner.find(char::is_whitespace).unwrap_or(inner.len());
		let tag = inner[..name_end].to_ascii_lowercase();
		let attrs = attributes(&inner[name_end..]);
		let attr = |n: &str| attrs.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
		if matches!(tag.as_str(), "script" | "style") {
			let close = format!("</{tag}");
			rest = rest.to_ascii_lowercase().find(&close).map_or("", |at| &rest[at..]);
			continue;
		}
		let parent = &stack.last().expect("body stays").style;
		let mut style = parent.clone();
		style.width = None;
		style.height = None;
		let element = Element {
			tag: tag.clone(),
			classes: attr("class").map(|c| c.split_whitespace().map(str::to_ascii_lowercase).collect()).unwrap_or_default(),
			id: attr("id").map(str::to_ascii_lowercase),
		};
		match tag.as_str() {
			"a" => {
				link_id += 1;
				style.link_id = link_id;
				style.href = attr("href").filter(|h| !h.is_empty()).map(std::sync::Arc::from);
			}
			"b" | "strong" => style.bold = true,
			"i" | "em" | "cite" | "var" => style.italic = true,
			"u" => style.underline = true,
			"s" | "strike" | "del" => style.strike = true,
			"big" => style.size = legacy_size("+1", parent.size).unwrap_or(parent.size),
			"small" => style.size = legacy_size("-1", parent.size).unwrap_or(parent.size),
			"center" => style.align = 1,
			"tt" | "code" | "pre" => {
				style.family = vec!["monospace".into()];
				style.pre |= tag == "pre";
			}
			"h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
				style.bold = true;
				style.size = [24.0, 18.0, 14.0, 12.0, 10.0, 8.0][usize::from(tag.as_bytes()[1] - b'1')];
			}
			"font" => {
				if let Some(face) = attr("face") {
					style.family = face.split(',').map(|f| f.trim().to_owned()).collect();
				}
				if let Some(size) = attr("size").and_then(|s| legacy_size(s, parent.size)) {
					style.size = size;
				}
				if let Some(c) = attr("color").and_then(color) {
					style.color = c;
				}
			}
			_ => {}
		}
		if let Some(align) = attr("align") {
			declarations(&mut style, &format!("text-align:{align}"), parent.size);
		}
		if let Some(align) = attr("valign") {
			declarations(&mut style, &format!("vertical-align:{align}"), parent.size);
		}
		for side in ["width", "height"] {
			if let Some(v) = attr(side) {
				declarations(&mut style, &format!("{side}:{v}"), parent.size);
			}
		}
		let mut path: Vec<Element> = stack.iter().map(|o| o.element.clone()).collect();
		path.push(element.clone());
		sheet.apply(&mut style, &path, parent.size);
		if let Some(inline) = attr("style") {
			declarations(&mut style, inline, parent.size);
		}
		if BLOCK.contains(&tag.as_str()) && line_open(&items) {
			items.push(Item::Break(style.clone()));
		}
		match tag.as_str() {
			"br" => items.push(Item::Break(style)),
			"img" => items.push(Item::Image {
				src: attr("src").unwrap_or_default().to_owned(),
				state: attr("iconstate").unwrap_or_default().to_owned(),
				dir: attr("icondir").map_or(2, dir_of),
				frame: attr("iconframe").and_then(|f| f.parse().ok()).unwrap_or(0),
				style,
			}),
			"hr" | "input" | "meta" | "link" => {}
			_ => stack.push(Open { tag, style, element }),
		}
	}
	items
}

fn push_text(items: &mut Vec<Item>, raw: &str, style: &Style) {
	if raw.is_empty() {
		return;
	}
	let text = entities(raw);
	if style.pre {
		for (i, line) in text.split('\n').enumerate() {
			if i > 0 {
				items.push(Item::Break(style.clone()));
			}
			if !line.is_empty() {
				items.push(Item::Text(line.replace('\t', "    "), style.clone()));
			}
		}
		return;
	}
	let mut line_start = items.last().is_none_or(|item| matches!(item, Item::Break(_)));
	let mut run = String::with_capacity(text.len());
	let flush = |items: &mut Vec<Item>, run: &mut String| {
		if run.is_empty() {
			return;
		}
		match items.last_mut() {
			Some(Item::Text(prev, prev_style)) if prev_style == style => prev.push_str(run),
			_ => items.push(Item::Text(std::mem::take(run), style.clone())),
		}
		run.clear();
	};
	for c in text.chars() {
		match c {
			'\n' => {
				flush(items, &mut run);
				items.push(Item::Break(style.clone()));
				line_start = true;
			}
			'\r' => {}
			c if c.is_ascii_whitespace() => {
				if !line_start {
					run.push(' ');
				}
			}
			c => {
				run.push(c);
				line_start = false;
			}
		}
	}
	flush(items, &mut run);
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn runs_breaks_and_images() {
		let sheet = Sheet::parse("body {color: #ffffff} .red {color: #ff0000}");
		let items = parse("a&amp;b <b>bold</b><br><span class='red'>x</span><IMG CLASS=icon SRC=[0xc000ed2] ICONSTATE='RMB'>", &sheet);
		assert!(matches!(&items[0], Item::Text(t, s) if t == "a&b " && s.color == [255, 255, 255, 255]));
		assert!(matches!(&items[1], Item::Text(t, s) if t == "bold" && s.bold));
		assert!(matches!(items[2], Item::Break(_)));
		assert!(matches!(&items[3], Item::Text(t, s) if t == "x" && s.color == [255, 0, 0, 255]));
		assert!(matches!(&items[4], Item::Image { src, state, .. } if src == "[0xc000ed2]" && state == "RMB"));
	}
}
