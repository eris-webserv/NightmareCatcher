use std::collections::BTreeMap;

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};

pub type Props = BTreeMap<String, String>;

#[derive(Clone, Debug)]
pub struct Control {
	pub id: String,
	pub window: String,
	pub props: Props,
}

impl Control {
	pub fn name(&self) -> String {
		if self.id == self.window || self.id.contains('.') { self.id.clone() } else { format!("{}.{}", self.window, self.id) }
	}

	pub fn kind(&self) -> &str {
		self.props.get("type").map_or("", String::as_str)
	}

	pub fn get(&self, key: &str) -> Option<&str> {
		self.props.get(key).map(String::as_str)
	}

	pub fn flag(&self, key: &str, default: bool) -> bool {
		self.get(key).map_or(default, |v| matches!(v, "true" | "1"))
	}

	pub fn visible(&self) -> bool {
		self.flag("is-visible", true)
	}
}

#[derive(Default)]
pub struct Skin {
	pub controls: Vec<Control>,
	pub fit: Option<f32>,
	pub scale: f32,
}

fn unquote(raw: &str) -> String {
	let raw = raw.trim();
	let Some(inner) = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')).or_else(|| raw.strip_prefix('\'').and_then(|r| r.strip_suffix('\''))) else {
		return raw.to_owned();
	};
	let mut out = String::with_capacity(inner.len());
	let mut chars = inner.chars();
	while let Some(c) = chars.next() {
		match c {
			'\\' => match chars.next() {
				Some('n') => out.push('\n'),
				Some(c) => out.push(c),
				None => {}
			},
			c => out.push(c),
		}
	}
	out
}

pub fn pair(value: Option<&str>, sep: char) -> Option<[f32; 2]> {
	let (a, b) = value?.split_once(sep)?;
	Some([a.trim().parse().ok()?, b.trim().parse().ok()?])
}

fn split_top(text: &str, seps: &[char]) -> Vec<String> {
	let (mut out, mut cur, mut quoted, mut escaped) = (Vec::new(), String::new(), false, false);
	for c in text.chars() {
		match c {
			_ if escaped => {
				cur.push(c);
				escaped = false;
				continue;
			}
			'\\' if quoted => escaped = true,
			'"' => quoted = !quoted,
			c if !quoted && seps.contains(&c) => {
				out.push(std::mem::take(&mut cur));
				continue;
			}
			_ => {}
		}
		cur.push(c);
	}
	out.push(cur);
	out.retain(|s| !s.trim().is_empty());
	out
}

pub fn url_decode(s: &str) -> String {
	let b = s.as_bytes();
	let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
	let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
	while i < b.len() {
		match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
			(b'%', Some(h), Some(l)) => {
				out.push(h << 4 | l);
				i += 2;
			}
			(b'+', ..) => out.push(b' '),
			(c, ..) => out.push(c),
		}
		i += 1;
	}
	String::from_utf8_lossy(&out).into_owned()
}

pub fn url_encode(s: &str) -> String {
	s.bytes()
		.map(|b| match b {
			b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
			b' ' => "+".into(),
			b => format!("%{b:02x}"),
		})
		.collect()
}

pub fn params(text: &str, url: bool) -> Vec<(String, String)> {
	split_top(text, &[';', '&'])
		.into_iter()
		.filter_map(|item| {
			let item = if url { url_decode(&item) } else { item };
			let (k, v) = item.split_once('=')?;
			Some((k.trim().to_owned(), unquote(v)))
		})
		.collect()
}

pub struct Assign {
	pub key: String,
	pub value: String,
	pub unequal: bool,
	pub then: char,
}

pub fn assignments(text: &str, url: bool) -> Vec<Assign> {
	let ends = |c: char| c.is_ascii_whitespace() || matches!(c, ';' | '&' | '?' | ':');
	let decode = |s: &str| if url { url_decode(s) } else { s.to_owned() };
	let mut out = Vec::new();
	let mut rest = text;
	loop {
		rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || matches!(c, ';' | '&'));
		if rest.is_empty() {
			break;
		}
		let key_end = rest.find(|c: char| c == '=' || c == '!' || ends(c)).unwrap_or(rest.len());
		let key = decode(&rest[..key_end]);
		rest = &rest[key_end..];
		let unequal = rest.starts_with("!=");
		match rest.strip_prefix("!=").or_else(|| rest.strip_prefix('=')) {
			Some(after) => rest = after,
			None => {
				rest = rest.get(1..).unwrap_or_default();
				continue;
			}
		}
		let value = match rest.chars().next() {
			Some(q @ ('"' | '\'')) => {
				let mut value = String::new();
				let mut chars = rest[1..].char_indices();
				let mut end = rest.len();
				while let Some((at, c)) = chars.next() {
					match c {
						'\\' => value.extend(chars.next().map(|(_, c)| match c {
							'n' => '\n',
							't' => '\t',
							c => c,
						})),
						c if c == q => {
							end = at + 2;
							break;
						}
						c => value.push(c),
					}
				}
				rest = &rest[end.min(rest.len())..];
				value
			}
			_ => {
				let end = rest.find(ends).unwrap_or(rest.len());
				let value = decode(&rest[..end]);
				rest = &rest[end..];
				value
			}
		};
		let then = rest.chars().next().unwrap_or('\0');
		if then != '\0' {
			rest = &rest[then.len_utf8()..];
		}
		out.push(Assign { key: key.trim().to_owned(), value, unequal, then });
	}
	out
}

impl Skin {
	pub fn parse(text: &str) -> Self {
		let mut skin = Self::default();
		let (mut block, mut name, mut current): (&str, String, Option<Props>) = ("", String::new(), None);
		let flush = |skin: &mut Self, block: &str, name: &str, props: Option<Props>| {
			let Some(props) = props else { return };
			let mut props = props;
			let id = props.remove("\0id").unwrap_or_default();
			match block {
				"window" => {}
				"macro" => {
					props.insert("type".into(), "MACRO".into());
				}
				_ => return,
			}
			skin.controls.push(Control { id, window: name.to_owned(), props });
		};
		for line in text.lines() {
			let trimmed = line.trim();
			if trimmed.is_empty() {
				continue;
			}
			let indented = line.starts_with(['\t', ' ']);
			if !indented {
				flush(&mut skin, block, &name, current.take());
				let (kind, rest) = trimmed.split_once(' ').unwrap_or((trimmed, ""));
				block = match kind {
					"window" => "window",
					"macro" => "macro",
					_ => "",
				};
				name = unquote(rest);
			} else if let Some(rest) = trimmed.strip_prefix("elem") {
				flush(&mut skin, block, &name, current.take());
				current = Some(Props::from([("\0id".into(), unquote(rest))]));
			} else if let (Some(props), Some((k, v))) = (current.as_mut(), trimmed.split_once('=')) {
				props.insert(k.trim().to_owned(), unquote(v));
			}
		}
		flush(&mut skin, block, &name, current.take());
		let shared: Vec<usize> = (0..skin.controls.len())
			.filter(|&i| {
				let c = &skin.controls[i];
				c.id != c.window && c.kind() != "MACRO" && skin.controls.iter().any(|o| o.id == c.id && o.window != c.window)
			})
			.collect();
		for i in shared {
			let c = &mut skin.controls[i];
			c.id = format!("{}.{}", c.window, c.id);
		}
		skin
	}

	pub fn find(&self, id: &str) -> Option<&Control> {
		self.index(id).map(|i| &self.controls[i])
	}

	pub fn status_handlers(&self, from: &str) -> Vec<(&str, &str)> {
		let mut out = Vec::new();
		let mut current = self.find(from);
		for _ in 0..self.controls.len() {
			let Some(control) = current else { break };
			if control.kind() == "MAIN" && let Some(command) = control.get("on-status").filter(|s| !s.is_empty()) {
				out.push((control.id.as_str(), command));
			}
			current = if control.id != control.window {
				self.find(&control.window)
			} else if control.flag("is-pane", false) {
				self.controls.iter().find(|c| match c.kind() {
					"CHILD" => [c.get("left"), c.get("right")].into_iter().flatten().any(|p| p.eq_ignore_ascii_case(&control.id)),
					"TAB" => c.get("current-tab").or_else(|| c.get("tabs").and_then(|t| t.split(',').next())).is_some_and(|p| p.eq_ignore_ascii_case(&control.id)),
					_ => false,
				})
			} else { None };
		}
		out
	}

	pub fn top(&self, from: &str) -> Option<&Control> {
		let mut current = self.find(from);
		for _ in 0..self.controls.len() {
			let control = current?;
			current = if control.id != control.window {
				self.find(&control.window)
			} else if control.flag("is-pane", false) {
				self.controls.iter().find(|c| match c.kind() {
					"CHILD" => [c.get("left"), c.get("right")].into_iter().flatten().any(|p| p.eq_ignore_ascii_case(&control.id)),
					"TAB" => c.get("tabs").is_some_and(|t| t.split(',').any(|p| p.eq_ignore_ascii_case(&control.id))),
					_ => false,
				})
			} else {
				return Some(control);
			};
		}
		None
	}

	pub fn browse_options(&mut self, window: &str, options: &[(String, String)]) {
		let Some(window) = self.find_mut(window).filter(|c| c.kind() == "MAIN") else { return };
		for (key, value) in options {
			let key = key.replace('_', "-");
			if !matches!(key.as_str(), "title" | "titlebar" | "can-minimize" | "can-close" | "can-resize") {
				continue;
			}
			let value = match (key.as_str(), value.as_str()) {
				("title", value) => value,
				(_, "0") => "false",
				(_, "1") => "true",
				(_, value) => value,
			};
			window.props.insert(key, value.to_owned());
		}
	}

	pub fn find_mut(&mut self, id: &str) -> Option<&mut Control> {
		self.index(id).map(|i| &mut self.controls[i])
	}

	fn index(&self, id: &str) -> Option<usize> {
		let name = Control::name;
		let tail = |n: &str| {
			let (n, id) = (n.as_bytes(), id.as_bytes());
			n.len() > id.len() && n[n.len() - id.len() - 1] == b'.' && n[n.len() - id.len()..].eq_ignore_ascii_case(id)
		};
		self.controls
			.iter()
			.position(|c| name(c).eq_ignore_ascii_case(id))
			.or_else(|| self.controls.iter().position(|c| tail(&name(c))))
	}

	pub fn default_window(&self) -> Option<&Control> {
		self.controls
			.iter()
			.find(|c| c.kind() == "MAIN" && c.id == c.window && c.flag("is-default", false))
			.or_else(|| self.controls.iter().find(|c| c.kind() == "MAIN" && c.id == c.window && !c.flag("is-pane", false)))
	}

	pub fn default_of(&self, kind: &str) -> Option<&Control> {
		let mut of = self.controls.iter().filter(|c| c.kind() == kind);
		of.clone().find(|c| c.flag("is-default", false)).or_else(|| of.next())
	}

	pub fn winset(&mut self, control: &str, pairs: Vec<(String, String)>) -> Vec<String> {
		let mut commands = Vec::new();
		for (key, value) in pairs {
			let (id, prop) = if control.is_empty() {
				match key.rsplit_once('.') {
					Some((id, prop)) if !id.is_empty() => (id.to_owned(), prop.to_owned()),
					Some(_) => break,
					None if key == "command" => {
						commands.push(value);
						continue;
					}
					None => continue,
				}
			} else {
				(control.to_owned(), key)
			};
			if prop == "command" && control.is_empty() && id.is_empty() {
				commands.push(value);
				continue;
			}
			if prop == "parent" {
				let short = id.rsplit('.').next().unwrap_or(&id);
				if value.is_empty() || value == "null" {
					if let Some(i) = self.index(&id) {
						self.controls.remove(i);
					}
				} else if self.find(&id).is_none() {
					let window = self.controls.iter().any(|c| c.window == value && c.kind() == "MAIN");
					let props = if window { Props::new() } else { Props::from([("type".into(), "MACRO".into())]) };
					let taken = self.controls.iter().any(|c| c.id == short);
					let id = if taken && window { format!("{value}.{short}") } else { short.to_owned() };
					self.controls.push(Control { id, window: value.clone(), props });
				}
			}
			let value = if prop == "type" { value.to_ascii_uppercase() } else { value };
			if let Some(c) = self.find_mut(&id) {
				c.props.insert(prop, value);
			}
		}
		commands
	}

	pub fn macro_for(&self, set: &str, key: &str, mods: [bool; 3], suffix: &str) -> Vec<&str> {
		let (up, rep) = (suffix == "+UP", suffix == "+REP");
		let mods = if key.eq_ignore_ascii_case("Shift") || key.eq_ignore_ascii_case("Ctrl") || key.eq_ignore_ascii_case("Alt") { [false; 3] } else { mods };
		let find = |key: &str, mods: [bool; 3]| {
			let combo = Combo { key: key.to_ascii_uppercase(), mods, up, rep };
			self.controls
				.iter()
				.filter(|c| c.window == set && c.kind() == "MACRO" && !c.flag("is-disabled", false))
				.filter(|c| c.get("name").map(Combo::parse) == Some(combo.clone()))
				.find_map(|c| c.get("command").filter(|c| !c.is_empty()))
		};
		let own = find(key, mods).or_else(|| if mods == [false; 3] { None } else { find(key, [false; 3]) });
		find("ANY", [false; 3]).into_iter().chain(own).collect()
	}
}

#[derive(Clone, Debug, PartialEq)]
struct Combo {
	key: String,
	mods: [bool; 3],
	up: bool,
	rep: bool,
}

impl Combo {
	fn parse(name: &str) -> Self {
		let mut combo = Combo { key: String::new(), mods: [false; 3], up: false, rep: false };
		let mut last_mod = None;
		for word in name.split(['+', ' ']).filter(|w| !w.is_empty()).map(str::to_ascii_uppercase) {
			match word.as_str() {
				"SHIFT" | "CTRL" | "ALT" => {
					let i = ["SHIFT", "CTRL", "ALT"].iter().position(|m| *m == word).unwrap_or(0);
					combo.mods[i] = true;
					last_mod = Some(i);
				}
				"UP" => combo.up = true,
				"REP" => combo.rep = true,
				_ => combo.key = word,
			}
		}
		if combo.key.is_empty()
			&& let Some(i) = last_mod
		{
			combo.mods[i] = false;
			combo.key = ["SHIFT", "CTRL", "ALT"][i].into();
		}
		combo
	}
}

impl Skin {

	pub fn winget(&self, ids: &str, props: &str, live: &dyn Fn(&Control, &str) -> Option<String>) -> String {
		let ids: Vec<&str> = ids.split([';', ',']).filter(|s| !s.is_empty()).collect();
		let props: Vec<&str> = props.split([';', ',']).filter(|s| !s.is_empty()).collect();
		let value = |c: &Control, p: &str| live(c, p).or_else(|| c.props.get(p).cloned());
		match (ids.as_slice(), props.as_slice()) {
			([id], [p]) if !id.contains('*') && *p != "*" => self.find(id).and_then(|c| value(c, p)).unwrap_or_default(),
			([id], ps) if !id.contains('*') => {
				let Some(c) = self.find(id) else { return String::new() };
				let ps: Vec<String> = if ps == ["*"] { c.props.keys().filter(|k| *k != "type").cloned().collect() } else { ps.iter().map(|p| p.to_string()).collect() };
				ps.iter().filter_map(|p| Some(format!("{p}={}", url_encode(&value(c, p)?)))).collect::<Vec<_>>().join(";")
			}
			_ => ids
				.iter()
				.flat_map(|id| match id.strip_suffix(".*") {
					Some(window) => self.controls.iter().filter(|c| c.window == window).collect::<Vec<_>>(),
					None => self.find(id).into_iter().collect(),
				})
				.flat_map(|c| props.iter().filter_map(move |p| Some(format!("{}.{p}={}", c.id, url_encode(&value(c, p)?)))))
				.collect::<Vec<_>>()
				.join(";"),
		}
	}

	// winget "set.*" with property "*": every named element under it, values as IString::Format writes them.
	// stock leaves out elements with no id
	pub fn winget_all(&self, window: &str) -> Vec<(String, String)> {
		let quoted = |v: &str| format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t"));
		let named = self.controls.iter().filter(|c| c.window == window && c.id != c.window).filter_map(|c| Some((c, c.id.rsplit('.').next().filter(|id| !id.is_empty())?)));
		named.flat_map(|(c, id)| {
			let get = |k: &str| c.get(k).unwrap_or_default();
			let fields: Vec<(String, String)> = if c.kind() == "MACRO" {
				let flag = |k: &str| c.flag(k, false).to_string();
				vec![("name".into(), quoted(get("name"))), ("command".into(), quoted(get("command"))), ("is-disabled".into(), flag("is-disabled")),
					("map-to".into(), quoted(get("map-to"))), ("pass-through".into(), flag("pass-through"))]
			} else {
				c.props.iter().filter(|(k, _)| *k != "type").map(|(k, v)| (k.clone(), if matches!(v.as_str(), "true" | "false") || v.parse::<f64>().is_ok() { v.clone() } else { quoted(v) })).collect()
			};
			fields.into_iter().map(move |(k, v)| (format!("{window}.{id}.{k}"), v))
		}).collect()
	}

	// skin pos and size are physical pixels, egui rects are points
	fn ppp(&self) -> f32 {
		if self.scale > 0.0 { self.scale } else { 1.0 }
	}

	pub fn place(&self, c: &Control, rect: Rect) -> Rect {
		let s = self.ppp();
		let area = rect.size() * s;
		let design = self
			.controls
			.iter()
			.find(|w| w.id == c.window && w.window == c.window)
			.and_then(|w| pair(w.get("size"), 'x'))
			.unwrap_or([area.x, area.y]);
		let grow = vec2(area.x - design[0], area.y - design[1]);
		let pos = pair(c.get("pos"), ',').unwrap_or_default();
		let mut size = pair(c.get("size"), 'x').unwrap_or_default();
		for i in 0..2 {
			if size[i] == 0.0 {
				size[i] = design[i] - pos[i];
			}
		}
		let anchor = |key| pair(c.get(key), ',').filter(|a| a[0] >= 0.0 && a[1] >= 0.0).map(|a| vec2(a[0], a[1]) / 100.0);
		let (a1, a2) = (anchor("anchor1"), anchor("anchor2"));
		let tl = Vec2::from(pos) + a1.map_or(Vec2::ZERO, |a| a * grow);
		let br = match (a1, a2) {
			(_, Some(a)) => Vec2::from(pos) + Vec2::from(size) + a * grow,
			(Some(_), None) => tl + Vec2::from(size),
			(None, None) => Vec2::from(pos) + Vec2::from(size),
		};
		Rect::from_min_max(rect.min + tl / s, rect.min + br / s).intersect(rect)
	}

	pub fn layout(&self, window: &str, rect: Rect, out: &mut Vec<(String, Rect)>) {
		nc_tracy::zone!("UI::skin layout");
		if !self.controls.iter().any(|c| c.id == window && c.window == window) {
			return;
		}
		for c in self.controls.iter().filter(|c| c.window == window && c.id != window && c.visible()) {
			let placed = self.place(c, rect);
			out.push((c.id.clone(), placed));
			match c.kind() {
				"CHILD" => self.child(c, placed, out),
				"TAB" => {
					if let Some(tab) = c.get("current-tab").or_else(|| c.get("tabs").and_then(|t| t.split(',').next())) {
						self.layout(tab, placed, out);
					}
				}
				_ => {}
			}
		}
	}

	fn child(&self, c: &Control, rect: Rect, out: &mut Vec<(String, Rect)>) {
		let vertical = c.flag("is-vert", false);
		let bar = if c.flag("show-splitter", true) { 4.0 } else { 0.0 };
		let (left, right) = (c.get("left").filter(|s| !s.is_empty()), c.get("right").filter(|s| !s.is_empty()));
		let (a, b) = match (left, right) {
			(Some(l), Some(r)) => {
				let first = self.first(c, rect);
				let (ra, rb) = if vertical {
					(
						Rect::from_min_size(rect.min, vec2(first, rect.height())),
						Rect::from_min_max(pos2(rect.min.x + first + bar, rect.min.y), rect.max),
					)
				} else {
					(
						Rect::from_min_size(rect.min, vec2(rect.width(), first)),
						Rect::from_min_max(pos2(rect.min.x, rect.min.y + first + bar), rect.max),
					)
				};
				(Some((l, ra)), Some((r, rb)))
			}
			(Some(only), None) | (None, Some(only)) => (Some((only, rect)), None),
			(None, None) => (None, None),
		};
		for (pane, area) in [a, b].into_iter().flatten() {
			out.push((pane.to_owned(), area));
			self.layout(pane, area, out);
		}
	}

	fn first(&self, c: &Control, rect: Rect) -> f32 {
		let vertical = c.flag("is-vert", false);
		let bar = if c.flag("show-splitter", true) { 4.0 } else { 0.0 };
		let total = if vertical { rect.width() } else { rect.height() } - bar;
		if let Some(aspect) = self.fit.filter(|_| vertical && self.holds_map(c.get("left").unwrap_or_default())) {
			let most = (total - 220.0).max(64.0);
			return (rect.height() * aspect).round().clamp(64.0_f32.min(most), most);
		}
		let split = c.get("splitter").and_then(|s| s.parse::<f32>().ok()).unwrap_or(50.0) / 100.0;
		let first = (total * split).round();
		let design = self.find(c.get("left").unwrap_or_default()).and_then(|p| pair(p.get("size"), 'x')).map(|s| (if vertical { s[0] } else { s[1] }) / self.ppp());
		match design {
			Some(d) if bar == 0.0 && d < total / 4.0 => first.max(d),
			_ => first,
		}
	}

	fn holds_map(&self, pane: &str) -> bool {
		self.holds_map_within(pane, 8)
	}

	fn holds_map_within(&self, pane: &str, depth: u8) -> bool {
		self.controls.iter().filter(|c| c.window == pane && c.id != pane).any(|c| match c.kind() {
			"MAP" => true,
			"CHILD" if depth > 0 => [c.get("left"), c.get("right")].into_iter().flatten().any(|p| !p.is_empty() && self.holds_map_within(p, depth - 1)),
			_ => false,
		})
	}

	pub fn fitted(&self, child: &str) -> bool {
		self.find(child).is_some_and(|c| self.fit.is_some() && c.flag("is-vert", false) && self.holds_map(c.get("left").unwrap_or_default()))
	}

	pub fn splitter_rect(&self, child: &str, rect: Rect) -> Option<Rect> {
		let c = self.find(child)?;
		if !c.flag("show-splitter", true) || c.get("left").is_none_or(str::is_empty) || c.get("right").is_none_or(str::is_empty) {
			return None;
		}
		let first = self.first(c, rect);
		Some(if c.flag("is-vert", false) {
			Rect::from_min_size(pos2(rect.min.x + first, rect.min.y), vec2(4.0, rect.height()))
		} else {
			Rect::from_min_size(pos2(rect.min.x, rect.min.y + first), vec2(rect.width(), 4.0))
		})
	}

	pub fn set_splitter(&mut self, child: &str, rect: Rect, at: Pos2) {
		let Some(c) = self.find_mut(child) else { return };
		let vertical = c.props.get("is-vert").is_some_and(|v| v == "true");
		let frac = if vertical { (at.x - rect.min.x) / (rect.width() - 4.0) } else { (at.y - rect.min.y) / (rect.height() - 4.0) };
		c.props.insert("splitter".into(), format!("{}", (frac * 100.0).clamp(1.0, 99.0).round()));
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parses_and_lays_out_a_split() {
		let skin = Skin::parse(
			"window \"main\"\n\telem \"main\"\n\t\ttype = MAIN\n\t\tsize = 640x440\n\telem \"split\"\n\t\ttype = CHILD\n\t\tpos = 0,0\n\t\tsize = 640x440\n\t\tanchor1 = 0,0\n\t\tanchor2 = 100,100\n\t\tleft = \"a\"\n\t\tright = \"b\"\n\t\tis-vert = true\n\t\tsplitter = 50\n",
		);
		let mut out = Vec::new();
		skin.layout("main", Rect::from_min_size(Pos2::ZERO, vec2(1004.0, 500.0)), &mut out);
		let a = out.iter().find(|(id, _)| id == "a").unwrap().1;
		assert_eq!(a.width(), 500.0);
		assert_eq!(params("a=\"x;y\";b=2", false), vec![("a".into(), "x;y".into()), ("b".into(), "2".into())]);
	}

	#[test]
	fn lists_a_macro_set_the_way_tgui_reads_it() {
		let skin = Skin::parse("macro \"default\"\n\telem\n\t\tname = \"F1\"\n\telem \"say\"\n\t\tname = \"1\"\n\t\tcommand = \"say \\\"hi\\\"\"\n");
		let all: BTreeMap<_, _> = skin.winget_all("default").into_iter().collect();
		assert_eq!(all.len(), 5);
		assert_eq!(all["default.say.name"], "\"1\"");
		assert_eq!(all["default.say.command"], "\"say \\\"hi\\\"\"");
		assert_eq!(all["default.say.map-to"], "\"\"");
		assert_eq!(all["default.say.is-disabled"], "false");
	}
}
