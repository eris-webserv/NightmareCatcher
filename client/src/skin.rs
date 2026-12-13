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
				Some('t') => out.push('\t'),
				Some(c) => out.push(c),
				None => {}
			},
			c => out.push(c),
		}
	}
	out
}

// a menu item's name: "&" marks a mnemonic ("&&" is a real one), a tab splits off the shortcut text, which is only a label
pub fn menu_label(name: &str) -> (String, &str) {
	let (label, shortcut) = name.split_once('\t').unwrap_or((name, ""));
	let mut out = String::with_capacity(label.len());
	let mut chars = label.chars().peekable();
	while let Some(c) = chars.next() {
		if c == '&' && chars.next_if_eq(&'&').is_none() {
			continue;
		}
		out.push(c);
	}
	(out, shortcut)
}

pub fn pair(value: Option<&str>, sep: char) -> Option<[f32; 2]> {
	let (a, b) = value?.split_once(sep)?;
	Some([a.trim().parse().ok()?, b.trim().parse().ok()?])
}

// anchor1 and anchor2 as fractions, None when unset or -1 like the skin default
fn anchors(c: &Control) -> (Option<Vec2>, Option<Vec2>) {
	let anchor = |key| pair(c.get(key), ',').filter(|a| a[0] >= 0.0 && a[1] >= 0.0).map(|a| vec2(a[0], a[1]) / 100.0);
	(anchor("anchor1"), anchor("anchor2"))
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
	let mut in_branch = false;
	loop {
		// stray quotes between statements too: tgstation's say button glues them on ("...=false""saybutton...")
		rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || matches!(c, ';' | '&' | '"'));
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
		let at = rest;
		let quoted = matches!(rest.chars().next(), Some('"' | '\''));
		let mut value = match rest.chars().next() {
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
				let end = rest.find(|c| ends(c) || c == '"').unwrap_or(rest.len());
				let value = decode(&rest[..end]);
				rest = &rest[end..];
				value
			}
		};
		// a plain setting's unquoted value takes spaces ("status.text=the floor"), up to the ; or another control's setting.
		// tests and a conditional's branches still split on spaces
		if !quoted && !unequal && !in_branch && !rest.trim_start_matches([' ', '\t']).starts_with('?') {
			let end = at.find(|c| c == ';' || c == '"' || (url && c == '&')).unwrap_or(at.len());
			let end = next_setting(&at[..end]).unwrap_or(end);
			value = decode(at[..end].trim_end());
			rest = &at[end..];
		}
		let after = rest.trim_start_matches([' ', '\t']);
		let spaced = after.len() != rest.len();
		rest = after;
		// ' ' keeps going in a conditional's branch, anything else ends it
		let then = match rest.chars().next() {
			Some(c @ ('?' | ':' | ';' | '&')) => {
				rest = &rest[1..];
				if c == '&' { ';' } else { c }
			}
			None => '\0',
			Some(_) if spaced => ' ',
			Some(_) => ';',
		};
		in_branch = match then {
			'?' => true,
			' ' | ':' => in_branch,
			_ => false,
		};
		out.push(Assign { key: key.trim().to_owned(), value, unequal, then });
	}
	out
}

// where "a.b=true c.d=0,30" starts its second setting: a space, then a dotted key and = or !=
fn next_setting(value: &str) -> Option<usize> {
	value.char_indices().filter(|(_, c)| c.is_ascii_whitespace()).map(|(i, _)| i).find(|&i| {
		let word = value[i..].trim_start();
		let word = word.strip_prefix(':').unwrap_or(word);
		let len = word.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))).unwrap_or(word.len());
		let key = &word[..len];
		let parts_ok = key.split('.').count() > 1 && key.split('.').all(|p| !p.is_empty());
		parts_ok && (word[len..].starts_with('=') || word[len..].starts_with("!="))
	})
}

// winset text with Dream Seeker's conditionals: "a.b=true ? x.y=1 z.w=2 : x.y=0".
// Commit pending settings before a conditional reads them.
pub fn run_winset(assignments: Vec<Assign>, current: impl Fn(&str) -> String, mut apply: impl FnMut(Vec<(String, String)>)) {
	let (mut depth, mut skip) = (0u8, false);
	let mut pending = Vec::new();
	for a in assignments {
		if depth != 0 {
			let was = skip;
			if a.then != ' ' {
				skip = !skip;
				if a.then != ':' || {
					depth += 1;
					depth > 2
				} {
					(skip, depth) = (false, 0);
				}
			}
			if was {
				continue;
			}
		}
		if a.then == '?' && !a.key.is_empty() {
			if !pending.is_empty() { apply(std::mem::take(&mut pending)); }
			let equal = current(&a.key) == a.value;
			(depth, skip) = (1, equal == a.unequal);
			continue;
		}
		pending.push((a.key, a.value));
	}
	if !pending.is_empty() { apply(pending); }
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
				"menu" => {
					props.insert("type".into(), "MENU".into());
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
					"menu" => "menu",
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
				c.id != c.window && !matches!(c.kind(), "MACRO" | "MENU") && skin.controls.iter().any(|o| o.id == c.id && o.window != c.window)
			})
			.collect();
		for i in shared {
			let c = &mut skin.controls[i];
			c.id = format!("{}.{}", c.window, c.id);
		}
		for c in skin.controls.iter_mut().filter(|c| c.kind() == "INPUT" && c.get("text").is_none()) {
			let prompt = input_prompt(c.get("command").unwrap_or_default()).to_owned();
			c.props.insert("text".into(), prompt);
		}
		skin
	}

	// a button click: pushbox and checkbox flip, a radio checks itself and clears the rest of its group in that window
	pub fn press(&mut self, button: &str) {
		if let Some(i) = self.index(button) {
			self.press_at(i);
		}
	}

	// menu items mostly have no id, so the menu bar presses by position
	pub fn press_at(&mut self, i: usize) {
		let (window, group) = (self.controls[i].window.clone(), self.controls[i].get("group").unwrap_or_default().to_owned());
		if self.controls[i].kind() == "MENU" {
			if !self.controls[i].flag("can-check", false) {
				return;
			}
			let category = self.controls[i].get("category").unwrap_or_default().to_owned();
			let on = !self.controls[i].flag("is-checked", false);
			if group.is_empty() {
				self.controls[i].props.insert("is-checked".into(), on.to_string());
				return;
			}
			for (j, c) in self.controls.iter_mut().enumerate() {
				if c.window == window && c.kind() == "MENU" && c.get("group").unwrap_or_default() == group && c.get("category").unwrap_or_default().eq_ignore_ascii_case(&category) {
					c.props.insert("is-checked".into(), (j == i).to_string());
				}
			}
			return;
		}
		match self.controls[i].get("button-type").unwrap_or("pushbutton") {
			"pushbox" | "checkbox" => {
				let on = !self.controls[i].flag("is-checked", false);
				self.controls[i].props.insert("is-checked".into(), on.to_string());
			}
			"radio" => {
				for (j, c) in self.controls.iter_mut().enumerate() {
					if c.window == window && c.kind() == "BUTTON" && c.get("button-type") == Some("radio") && c.get("group").unwrap_or_default() == group {
						c.props.insert("is-checked".into(), (j == i).to_string());
					}
				}
			}
			_ => {}
		}
	}

	pub fn find(&self, id: &str) -> Option<&Control> {
		self.index(id).map(|i| &self.controls[i])
	}

	// stock only counts a macro set once some window uses it
	pub fn macro_sets(&self) -> Vec<&str> {
		let mut sets: Vec<&str> = Vec::new();
		let used = self.controls.iter().filter(|c| c.kind() == "MAIN" && c.id == c.window).filter_map(|c| c.get("macro")).filter(|m| !m.is_empty());
		for set in used {
			if !sets.iter().any(|s| s.eq_ignore_ascii_case(set)) {
				sets.push(set);
			}
		}
		sets
	}

	pub fn exists(&self, id: &str) -> &str {
		match self.find(id) {
			Some(c) => c.kind(),
			None if self.macro_sets().iter().any(|s| s.eq_ignore_ascii_case(id)) => "MACRO",
			None if self.controls.iter().any(|c| c.kind() == "MENU" && c.window.eq_ignore_ascii_case(id)) => "MENU",
			None => "",
		}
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

	// items of a menu, in order, that sit directly under parent (None: the bar itself).
	// a .dmf names its parent by "category" text, runtime winsets use the parent's id
	pub fn menu_children(&self, menu: &str, parent: Option<&Control>) -> Vec<usize> {
		let under = |category: &str| match parent {
			None => category.is_empty(),
			Some(p) => !category.is_empty() && ((!p.id.is_empty() && category.eq_ignore_ascii_case(&p.id)) || category.eq_ignore_ascii_case(p.get("name").unwrap_or_default())),
		};
		let items = self.controls.iter().enumerate().filter(|(_, c)| c.kind() == "MENU" && c.window.eq_ignore_ascii_case(menu));
		items.filter(|(_, c)| under(c.get("category").unwrap_or_default())).map(|(i, _)| i).collect()
	}

	// index= is 1-based among the item's siblings, 0 or less leaves it alone, past the end means last
	fn move_menu_item(&mut self, i: usize, value: &str) {
		let Some(n) = value.trim().parse::<usize>().ok().filter(|&n| n > 0) else { return };
		let item = self.controls.remove(i);
		let category = item.get("category").unwrap_or_default().to_owned();
		let siblings: Vec<usize> = (0..self.controls.len())
			.filter(|&j| {
				let c = &self.controls[j];
				c.kind() == "MENU" && c.window == item.window && c.get("category").unwrap_or_default().eq_ignore_ascii_case(&category)
			})
			.collect();
		let at = siblings.get(n - 1).copied().unwrap_or_else(|| siblings.last().map_or(self.controls.len(), |&last| last + 1));
		self.controls.insert(at, item);
	}

	fn index(&self, id: &str) -> Option<usize> {
		// an id-less control's name ends in "." and would tail-match an empty id
		if id.is_empty() {
			return None;
		}
		// ":map" is the default control of that type
		if let Some(kind) = id.strip_prefix(':') {
			let kind = kind.to_ascii_uppercase();
			let of = |default: bool| self.controls.iter().position(|c| c.kind() == kind && (!default || c.flag("is-default", false)));
			return of(true).or_else(|| of(false));
		}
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
				// stock only deletes what winset/winclone made. tg's login macro wipe leans on that to keep the skin's Shift macros
				if value.is_empty() || value == "null" {
					if let Some(i) = self.index(&id).filter(|&i| self.controls[i].flag("runtime", false)) {
						self.controls.remove(i);
					}
				} else if self.find(&id).is_none() {
					let window = self.controls.iter().any(|c| c.window == value && c.kind() == "MAIN");
					let menu_item = self.find(&value).filter(|c| c.kind() == "MENU").map(|c| (c.window.clone(), c.id.clone()));
					let (home, mut props) = if window {
						(value.clone(), Props::new())
					} else if self.controls.iter().any(|c| c.kind() == "MENU" && c.window.eq_ignore_ascii_case(&value)) {
						(value.clone(), Props::from([("type".into(), "MENU".into())]))
					} else if let Some((menu, parent)) = menu_item {
						(menu, Props::from([("type".into(), "MENU".into()), ("category".into(), parent)]))
					} else {
						(value.clone(), Props::from([("type".into(), "MACRO".into())]))
					};
					let taken = self.controls.iter().any(|c| c.id == short);
					let id = if taken && window { format!("{value}.{short}") } else { short.to_owned() };
					props.insert("runtime".into(), "true".into());
					self.controls.push(Control { id, window: home, props });
				}
			}
			let value = if prop == "type" { value.to_ascii_uppercase() } else { value };
			if prop == "index"
				&& let Some(i) = self.index(&id).filter(|&i| self.controls[i].kind() == "MENU")
			{
				self.move_menu_item(i, &value);
				continue;
			}
			if let Some(c) = self.find_mut(&id) {
				if prop == "command" && c.kind() == "INPUT" && c.get("text").unwrap_or_default() == input_prompt(c.get("command").unwrap_or_default()) {
					c.props.insert("text".into(), input_prompt(&value).to_owned());
				}
				c.props.insert(prop, value);
			}
		}
		commands
	}

	// copies the skin file's version, not the current state
	pub fn winclone(&mut self, template: &[Control], from: &str, to: &str) {
		let mut copies: Vec<Control> = template.iter().filter(|c| c.window == from).cloned().collect();
		if copies.is_empty() {
			let props = match from {
				"window" => Props::from([("type".into(), "MAIN".into())]),
				"pane" => Props::from([("type".into(), "MAIN".into()), ("is-pane".into(), "true".into())]),
				_ => return,
			};
			copies.push(Control { id: from.into(), window: from.into(), props });
		}
		self.controls.retain(|c| c.window != to);
		let prefix = format!("{from}.");
		for mut c in copies {
			if c.id == c.window {
				c.id = to.into();
				if c.kind() == "MAIN" && !c.flag("is-pane", false) {
					c.props.insert("is-visible".into(), "false".into());
				}
			} else if let Some(id) = c.id.strip_prefix(&prefix) {
				c.id = format!("{to}.{id}");
			}
			c.window = to.into();
			c.props.insert("runtime".into(), "true".into());
			self.controls.push(c);
		}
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

pub type Live<'a> = &'a dyn Fn(&Control, &str) -> Option<String>;

// every param winget "*" lists, in Dream Seeker's order, with the value it answers when unset.
// from the ds-skin1 capture (seeker-mcp docs/protocol.md, "The skin")
const COMMON: &[(&str, &str)] = &[
	("runtime", "false"), ("type", ""), ("pos", "0,0"), ("size", "0x0"), ("anchor1", "-1,-1"), ("anchor2", "-1,-1"),
	("font-family", ""), ("font-size", "0"), ("font-style", ""), ("text-color", "#000000"), ("background-color", "none"),
	("is-visible", "true"), ("is-disabled", "false"), ("is-transparent", "false"), ("is-default", "false"), ("border", "none"),
	("drop-zone", "false"), ("right-click", "false"), ("saved-params", ""), ("on-size", ""), ("flash", "0"),
];

const MACRO: &[(&str, &str)] = &[("runtime", "false"), ("name", ""), ("command", ""), ("is-disabled", "false"), ("map-to", ""), ("pass-through", "false")];

const MENU: &[(&str, &str)] = &[
	("runtime", "false"), ("name", ""), ("command", ""), ("category", ""), ("index", "0"), ("is-checked", "false"), ("can-check", "false"), ("group", ""),
	("is-disabled", "false"), ("saved-params", "is-checked"),
];

fn own_params(kind: &str) -> &'static [(&'static str, &'static str)] {
	match kind {
		"MAP" => &[("icon-size", "0"), ("text-mode", "false"), ("letterbox", "true"), ("zoom", "0"), ("zoom-mode", "normal"), ("view-size", "0x0"), ("on-show", ""), ("on-hide", ""), ("style", "")],
		"MAIN" => &[
			("title", ""), ("titlebar", "true"), ("statusbar", "true"), ("can-close", "true"), ("can-minimize", "true"), ("can-resize", "true"),
			("is-pane", "false"), ("is-minimized", "false"), ("is-maximized", "false"), ("is-fullscreen", "false"), ("can-scroll", "none"),
			("icon", ""), ("image", ""), ("image-mode", "stretch"), ("keep-aspect", "false"), ("transparent-color", "none"), ("alpha", "255"),
			("macro", ""), ("menu", ""), ("on-close", ""), ("outer-size", "0x0"), ("outer-pos", "0,0"), ("inner-size", "0x0"), ("inner-pos", "0,0"),
			("screen-size", "0x0"), ("screen-pos", "0,0"), ("on-status", ""),
		],
		"CHILD" => &[("left", ""), ("right", ""), ("is-vert", "false"), ("splitter", "50"), ("show-splitter", "true"), ("lock", "none")],
		"LABEL" => &[("text", ""), ("image", ""), ("image-mode", "center"), ("keep-aspect", "false"), ("align", "center"), ("text-wrap", "false"), ("allow-html", "false"), ("letterbox", "true")],
		"BAR" => &[("bar-color", "#ffffff"), ("is-slider", "false"), ("width", "10"), ("dir", "east"), ("angle1", "0"), ("angle2", "180"), ("value", "0"), ("on-change", "")],
		"GRID" => &[
			("cells", "0x0"), ("current-cell", "0,0"), ("show-lines", "both"), ("small-icons", "false"), ("show-names", "true"), ("enable-http-images", "false"),
			("cell-span", "1x1"), ("link-color", "#0000ff"), ("visited-color", "#ff00ff"), ("line-color", "#c0c0c0"), ("highlight-color", "#000000"), ("style", ""), ("is-list", "false"),
		],
		"INFO" => &[
			("highlight-color", "#00ff00"), ("tab-text-color", "#000000"), ("tab-background-color", "none"), ("tab-font-family", ""), ("tab-font-size", "0"),
			("tab-font-style", ""), ("allow-html", "true"), ("multi-line", "true"), ("on-show", ""), ("on-hide", ""), ("on-tab", ""), ("prefix-color", "none"),
			("suffix-color", "none"), ("has-stats", "true"), ("has-verbs", "true"),
		],
		"INPUT" => &[("command", ""), ("text", ""), ("multi-line", "false"), ("is-password", "false"), ("no-command", "false"), ("on-focus", ""), ("on-blur", "")],
		"TAB" => &[("tabs", ""), ("current-tab", ""), ("multi-line", "true"), ("on-tab", "")],
		"BUTTON" => &[("text", ""), ("image", ""), ("command", ""), ("is-flat", "false"), ("is-checked", "false"), ("group", ""), ("button-type", "pushbutton")],
		"OUTPUT" => &[("link-color", "#0000ff"), ("visited-color", "#ff00ff"), ("style", ""), ("enable-http-images", "false"), ("max-lines", "1000"), ("image", ""), ("legacy-size", "true")],
		"BROWSER" => &[("show-history", "false"), ("show-url", "false"), ("auto-format", "false"), ("use-title", "false"), ("on-show", ""), ("on-hide", ""), ("inner-background-color", "none")],
		_ => &[],
	}
}

fn params_of(kind: &str) -> Vec<(&'static str, &'static str)> {
	match kind {
		"MACRO" => return MACRO.to_vec(),
		"MENU" => return MENU.to_vec(),
		_ => {}
	}
	let common = COMMON.iter().map(|&(p, default)| {
		let default = match (kind, p) {
			("MAP", "text-color") => "none",
			("GRID" | "INFO" | "INPUT" | "OUTPUT", "background-color") => "#ffffff",
			("MAP" | "GRID" | "INFO", "drop-zone") => "true",
			("MAP", "saved-params") => "zoom;letterbox;zoom-mode",
			("MAIN", "saved-params") => "pos;size;is-minimized;is-maximized",
			("CHILD", "saved-params") => "splitter",
			("BUTTON", "saved-params") => "is-checked",
			("OUTPUT", "saved-params") => "max-lines",
			_ => default,
		};
		(p, default)
	});
	common.chain(own_params(kind).iter().copied()).collect()
}

// these answer in DM quotes in a "*" listing
fn is_text(param: &str) -> bool {
	param.starts_with("on-")
		|| matches!(
			param,
			"font-family" | "font-style" | "tab-font-family" | "tab-font-style" | "saved-params" | "title" | "icon" | "image" | "macro" | "menu"
				| "left" | "right" | "text" | "command" | "group" | "style" | "tabs" | "current-tab" | "name" | "map-to" | "category"
		)
}

// an input command starting with ! puts the rest in the box as editable text instead of prefixing what's typed
pub fn input_prompt(command: &str) -> &str {
	command.strip_prefix('!').unwrap_or("")
}

fn dm_quote(v: &str) -> String {
	format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t"))
}

// one param as winget answers it: live state, then the skin, then the type's default. booleans come back true/false
pub fn param(c: &Control, p: &str, live: Live) -> Option<String> {
	let default = params_of(c.kind()).into_iter().find(|(name, _)| *name == p).map(|(_, d)| d);
	let value = live(c, p).or_else(|| c.get(p).map(str::to_owned)).or_else(|| default.map(str::to_owned))?;
	Some(if matches!(default, Some("true" | "false")) { matches!(value.as_str(), "true" | "1").to_string() } else { value })
}

pub fn star(c: &Control, live: Live) -> Vec<(&'static str, String)> {
	params_of(c.kind())
		.into_iter()
		.map(|(p, _)| {
			let value = param(c, p, live).unwrap_or_default();
			(p, if is_text(p) { dm_quote(&value) } else { value })
		})
		.collect()
}

impl Skin {
	pub fn winget(&self, ids: &str, props: &str, live: Live) -> String {
		let ids: Vec<&str> = ids.split([';', ',']).filter(|s| !s.is_empty()).collect();
		let props: Vec<&str> = props.split([';', ',']).filter(|s| !s.is_empty()).collect();
		let pairs = |c: &Control| -> Vec<(String, String)> {
			if props == ["*"] {
				star(c, live).into_iter().map(|(p, v)| (p.to_owned(), v)).collect()
			} else {
				props.iter().filter_map(|p| Some((p.to_string(), param(c, p, live)?))).collect()
			}
		};
		match (ids.as_slice(), props.as_slice()) {
			([id], [p]) if !id.contains('*') && *p != "*" => self.find(id).and_then(|c| param(c, p, live)).unwrap_or_default(),
			([id], _) if !id.contains('*') => {
				let Some(c) = self.find(id) else { return String::new() };
				pairs(c).iter().map(|(p, v)| format!("{p}={}", url_encode(v))).collect::<Vec<_>>().join(";")
			}
			// tgstation indexes these keys: "mainwindow.split.size", "default.say.command"
			_ => ids
				.iter()
				.flat_map(|id| match id.strip_suffix(".*") {
					// stock puts the window in front of every id but the window's own (case-insensitive), dots or not.
					// tgstation has a macro whose id is ".winset :map.right-click=false", and erase_all_macros takes the
					// first two dot parts of each key as the macro, so without the window it deleted :map and the map went black.
					// ids that already start with "window." are ours: parse, winclone and parent= store shared ids that way
					Some(window) => self
						.controls
						.iter()
						.filter(|c| c.window == window && !c.id.is_empty())
						.map(|c| (if c.id.eq_ignore_ascii_case(window) || c.id.starts_with(&format!("{window}.")) { c.id.clone() } else { format!("{window}.{}", c.id) }, c))
						.collect::<Vec<_>>(),
					None => self.find(id).map(|c| (id.to_string(), c)).into_iter().collect(),
				})
				// stock writes the key raw and only encodes the value (IFace::ParamsToString)
				.flat_map(|(key, c)| pairs(c).into_iter().map(move |(p, v)| format!("{key}.{p}={}", url_encode(&v))))
				.collect::<Vec<_>>()
				.join(";"),
		}
	}

	// winget "set.*" with property "*" from a page. stock leaves out elements with no id
	pub fn winget_all(&self, window: &str, live: Live) -> Vec<(String, String)> {
		let named = self.controls.iter().filter(|c| c.window == window && c.id != c.window).filter_map(|c| Some((c, c.id.rsplit('.').next().filter(|id| !id.is_empty())?)));
		named.flat_map(|(c, id)| star(c, live).into_iter().map(move |(p, v)| (format!("{window}.{id}.{p}"), v))).collect()
	}

	// skin pos and size are physical pixels, egui rects are points
	fn ppp(&self) -> f32 {
		if self.scale > 0.0 { self.scale } else { 1.0 }
	}

	// the window's skin-file size, or the area it has now when the skin doesn't say
	fn design(&self, c: &Control, area: Vec2) -> [f32; 2] {
		self.controls
			.iter()
			.find(|w| w.id == c.window && w.window == c.window)
			.and_then(|w| pair(w.get("size"), 'x'))
			.unwrap_or([area.x, area.y])
	}

	pub fn place(&self, c: &Control, rect: Rect) -> Rect {
		let s = self.ppp();
		let area = rect.size() * s;
		let design = self.design(c, area);
		let grow = vec2(area.x - design[0], area.y - design[1]);
		let pos = pair(c.get("pos"), ',').unwrap_or_default();
		let mut size = pair(c.get("size"), 'x').unwrap_or_default();
		for i in 0..2 {
			if size[i] == 0.0 {
				size[i] = design[i] - pos[i];
			}
		}
		let (a1, a2) = anchors(c);
		let tl = Vec2::from(pos) + a1.map_or(Vec2::ZERO, |a| a * grow);
		let br = match (a1, a2) {
			(_, Some(a)) => Vec2::from(pos) + Vec2::from(size) + a * grow,
			(Some(_), None) => tl + Vec2::from(size),
			(None, None) => Vec2::from(pos) + Vec2::from(size),
		};
		Rect::from_min_max(rect.min + tl / s, rect.min + br / s).intersect(rect)
	}

	// a winset pos/size means "this, right now", the same thing winget answers. place() reads them as skin-file
	// values and adds anchor growth on top, so take off the growth this control has inside parent (its window's
	// current rect). tgstation sizes the chat browser to its pane this way, and it came out too small.
	// None leaves the value alone: windows, unparsable values, or no anchor2 for size
	pub fn unplace(&self, c: &Control, prop: &str, value: &str, parent: Rect) -> Option<String> {
		if c.id == c.window || c.kind() == "MAIN" {
			return None;
		}
		let area = parent.size() * self.ppp();
		let design = self.design(c, area);
		let grow = vec2(area.x - design[0], area.y - design[1]);
		let (a1, a2) = anchors(c);
		let a1 = a1.unwrap_or(Vec2::ZERO);
		match prop {
			"pos" => {
				let [x, y] = pair(Some(value), ',')?;
				let at = vec2(x, y) - a1 * grow;
				Some(format!("{},{}", at.x.round(), at.y.round()))
			}
			"size" => {
				let [w, h] = pair(Some(value), 'x')?;
				let extra = (a2? - a1) * grow;
				// 0 means "to the window edge" in place(), not a size
				let fix = |v: f32, d: f32| if v == 0.0 { 0.0 } else { (v - d).round() };
				Some(format!("{}x{}", fix(w, extra.x), fix(h, extra.y)))
			}
			_ => None,
		}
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
		let all: BTreeMap<_, _> = skin.winget_all("default", &|_, _| None).into_iter().collect();
		assert_eq!(all.len(), 6);
		assert_eq!(all["default.say.name"], "\"1\"");
		assert_eq!(all["default.say.command"], "\"say \\\"hi\\\"\"");
		assert_eq!(all["default.say.map-to"], "\"\"");
		assert_eq!(all["default.say.is-disabled"], "false");
	}

	#[test]
	fn multi_control_winget_keys_match_what_tgstation_indexes() {
		let mut skin = Skin::parse(
			"macro \"default\"\n\telem\n\t\tname = \"F1\"\n\t\tcommand = \"x\"\nwindow \"mainwindow\"\n\telem \"mainwindow\"\n\t\ttype = MAIN\n\t\tsize = 640x480\n\telem \"split\"\n\t\ttype = CHILD\n\t\tsize = 640x480\nwindow \"mapwindow\"\n\telem \"mapwindow\"\n\t\ttype = MAIN\n\t\tsize = 320x480\n\t\tis-pane = true\n",
		);
		let none = |_: &Control, _: &str| None;
		let sizes: BTreeMap<_, _> = params(&skin.winget("mainwindow.split;mapwindow", "size", &none), true).into_iter().collect();
		assert_eq!(sizes["mainwindow.split.size"], "640x480");
		assert_eq!(sizes["mapwindow.size"], "320x480");

		skin.winset("default-[0x6000001]", vec![("parent".into(), "default".into()), ("name".into(), "W".into()), ("command".into(), "north".into())]);
		let macros = params(&skin.winget("default.*", "command", &none), true);
		assert_eq!(macros, vec![("default.default-[0x6000001].command".into(), "north".into())]);
	}

	// a winset pos/size has to come back out of layout as exactly that, even after the window grew or shrank
	#[test]
	fn winset_geometry_is_where_the_control_ends_up() {
		let mut skin = Skin::parse(
			"window \"w\"\n\telem \"w\"\n\t\ttype = MAIN\n\t\tsize = 640x480\n\telem \"out\"\n\t\ttype = BROWSER\n\t\tpos = 100,0\n\t\tsize = 540x480\n\t\tanchor1 = 50,0\n\t\tanchor2 = 100,100\n",
		);
		let parent = Rect::from_min_size(Pos2::ZERO, vec2(500.0, 400.0));
		let c = skin.find("out").unwrap().clone();
		let pos = skin.unplace(&c, "pos", "120,10", parent).unwrap();
		let size = skin.unplace(&c, "size", "300x200", parent).unwrap();
		skin.winset("out", vec![("pos".into(), pos), ("size".into(), size)]);
		let placed = skin.place(skin.find("out").unwrap(), parent);
		assert_eq!((placed.min, placed.size()), (pos2(120.0, 10.0), vec2(300.0, 200.0)));
	}

	// tgstation's erase_all_macros splits each key on '.' and deletes "[1].[2]", which has to stay inside the macro set
	#[test]
	fn dotted_macro_ids_keep_their_window_in_winget_keys() {
		let skin = Skin::parse("macro \"default\"\n\telem \".winset :map.right-click=false\"\n\t\tname = \"SHIFT+UP\"\n\t\tcommand = \".winset :map.right-click=false\"\n");
		let none = |_: &Control, _: &str| None;
		// compared as text, since our params() decodes before splitting on '=' and params2list doesn't.
		// the key stays raw like stock's, so the '=' in it is what params2list splits on
		assert_eq!(skin.winget("default.*", "command", &none), "default..winset :map.right-click=false.command=.winset+%3amap.right-click%3dfalse");
	}

	// expected strings are Dream Seeker's answers from seeker-mcp's ds-skin1 capture, for the same .dmf controls
	#[test]
	fn star_matches_what_stock_answered() {
		let skin = Skin::parse(
			"window \"mainwindow\"\n\telem \"mainwindow\"\n\t\ttype = MAIN\n\telem \"split\"\n\t\ttype = CHILD\n\t\tpos = 0,0\n\t\tsize = 800x570\n\t\tanchor1 = 0,0\n\t\tanchor2 = 100,100\n\t\tleft = \"mappane\"\n\t\tright = \"sidepane\"\n\t\tis-vert = true\n\t\tsplitter = 60\nwindow \"mappane\"\n\telem \"mappane\"\n\t\ttype = MAIN\n\t\tis-pane = true\n\telem \"map\"\n\t\ttype = MAP\n\t\tpos = 0,0\n\t\tsize = 480x520\n\t\tanchor1 = 0,0\n\t\tanchor2 = 100,100\n\t\tis-default = true\n\t\ton-show = \"skin-ping \\\"map shown\\\"\"\n",
		);
		let live = |c: &Control, p: &str| match (c.id.as_str(), p) {
			("map", "size") => Some("478x520".to_owned()),
			("map", "view-size") => Some("478x478".to_owned()),
			_ => None,
		};
		assert_eq!(
			skin.winget("map", "*", &live),
			"runtime=false;type=MAP;pos=0%2c0;size=478x520;anchor1=0%2c0;anchor2=100%2c100;font-family=%22%22;font-size=0;font-style=%22%22;text-color=none;background-color=none;is-visible=true;is-disabled=false;is-transparent=false;is-default=true;border=none;drop-zone=true;right-click=false;saved-params=%22zoom%3bletterbox%3bzoom-mode%22;on-size=%22%22;flash=0;icon-size=0;text-mode=false;letterbox=true;zoom=0;zoom-mode=normal;view-size=478x478;on-show=%22skin-ping+%5c%22map+shown%5c%22%22;on-hide=%22%22;style=%22%22"
		);
		assert_eq!(
			skin.winget("split", "*", &live),
			"runtime=false;type=CHILD;pos=0%2c0;size=800x570;anchor1=0%2c0;anchor2=100%2c100;font-family=%22%22;font-size=0;font-style=%22%22;text-color=%23000000;background-color=none;is-visible=true;is-disabled=false;is-transparent=false;is-default=false;border=none;drop-zone=false;right-click=false;saved-params=%22splitter%22;on-size=%22%22;flash=0;left=%22mappane%22;right=%22sidepane%22;is-vert=true;splitter=60;show-splitter=true;lock=none"
		);
	}

	// Monkestation's input bar and say/me buttons, straight from its skin.dmf
	#[test]
	fn say_and_me_buttons_switch_the_input_prompt() {
		let skin = std::cell::RefCell::new(Skin::parse(
			r#"window "inputwindow"
	elem "input"
		type = INPUT
		is-default = true
window "inputbuttons"
	elem "saybutton"
		type = BUTTON
		command = ".winset \"saybutton.is-checked=true ? input.command=\"!say \\\"\" : input.command=\"\"saybutton.is-checked=true ? mebutton.is-checked=false\"\"saybutton.is-checked=true ? oocbutton.is-checked=false\""
		button-type = pushbox
	elem "mebutton"
		type = BUTTON
		command = ".winset \"mebutton.is-checked=true ? input.command=\"!me \\\"\" : input.command=\"\"mebutton.is-checked=true ? saybutton.is-checked=false\"\"mebutton.is-checked=true ? oocbutton.is-checked=false\""
		button-type = pushbox
"#,
		));
		let click = |button: &str| {
			skin.borrow_mut().press(button);
			let command = skin.borrow().find(button).and_then(|c| c.get("command")).unwrap_or_default().to_owned();
			let script = command.strip_prefix(".winset \"").and_then(|s| s.strip_suffix('"')).unwrap_or_default().to_owned();
			let current = |key: &str| {
				let (id, prop) = key.rsplit_once('.').unwrap_or_default();
				skin.borrow().find(id).and_then(|c| c.get(prop)).unwrap_or_default().to_owned()
			};
			run_winset(assignments(&script, false), current, |pairs| {
				skin.borrow_mut().winset("", pairs);
			});
		};
		let state = || {
			let skin = skin.borrow();
			let get = |id: &str, p: &str| skin.find(id).and_then(|c| c.get(p)).unwrap_or_default().to_owned();
			(get("saybutton", "is-checked"), get("mebutton", "is-checked"), get("input", "command"), get("input", "text"))
		};

		click("saybutton");
		assert_eq!(state(), ("true".into(), "false".into(), "!say \"".into(), "say \"".into()));
		click("mebutton");
		assert_eq!(state(), ("false".into(), "true".into(), "!me \"".into(), "me \"".into()));
		click("mebutton");
		assert_eq!(state(), ("false".into(), "false".into(), "".into(), "".into()));
	}

	#[test]
	fn unquoted_values_run_to_the_semicolon_outside_conditionals() {
		let run = |text: &str, url: bool| {
			let mut out = Vec::new();
			run_winset(assignments(text, url), |_| "true".into(), |pairs| out.extend(pairs));
			out
		};
		let pairs = |list: &[(&str, &str)]| list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
		assert_eq!(run("status.text=the floor", false), pairs(&[("status.text", "the floor")]));
		assert_eq!(run("goldlabel.text=Gold: 5;hpbar.value=80", false), pairs(&[("goldlabel.text", "Gold: 5"), ("hpbar.value", "80")]));
		assert_eq!(run("a.b=true c.d=0,30", false), pairs(&[("a.b", "true"), ("c.d", "0,30")]));
		assert_eq!(run("input.focus=true ; input.text=t", true), pairs(&[("input.focus", "true"), ("input.text", "t")]));
		assert_eq!(run("t.is-checked=true ? g.text=On x.y=1 : g.text=Off", false), pairs(&[("g.text", "On"), ("x.y", "1")]));
	}

	#[test]
	fn winset_batches_geometry_and_visibility_before_the_next_test() {
		let batches = std::cell::RefCell::<Vec<Vec<(String, String)>>>::default();
		run_winset(
			assignments("size=184x52;pos=422,62;is-visible=true;is-visible=true ? focus=true", true),
			|key| {
				let batches = batches.borrow();
				assert_eq!(batches.len(), 1);
				batches[0].iter().find(|(k, _)| k == key).unwrap().1.clone()
			},
			|pairs| batches.borrow_mut().push(pairs),
		);
		assert_eq!(batches.into_inner(), [
			vec![("size".into(), "184x52".into()), ("pos".into(), "422,62".into()), ("is-visible".into(), "true".into())],
			vec![("focus".into(), "true".into())],
		]);
	}

	// Monkestation's menu block, then the winsets its initialize_menus runs for the Admin menu and for Help's position
	#[test]
	fn monkestation_menu_bar() {
		let mut skin = Skin::parse(
			r#"menu "menu"
	elem
		name = "&File"
		command = ""
	elem
		name = "&Quick screenshot\tF2"
		command = ".screenshot auto"
		category = "&File"
	elem
		name = ""
		category = "&File"
	elem "help-menu"
		name = "&Help"
		command = ""
	elem
		name = "&Hotkeys"
		command = "Hotkeys-Help"
		category = "&Help"
	elem  "Use Internet Routing Relay"
		name = "Internet Routing Relays"
		command = "internet-routing-relays"
window "mainwindow"
	elem "mainwindow"
		type = MAIN
		menu = "menu"
"#,
		);
		skin.winset("/datum/verbs/menu/Admin", vec![("parent".into(), "menu".into()), ("name".into(), "Admin".into())]);
		skin.winset("/datum/verbs/menu/Admin/verb", vec![("parent".into(), "/datum/verbs/menu/Admin".into()), ("name".into(), "Player Panel".into())]);
		skin.winset("help-menu", vec![("index".into(), "1000".into())]);

		let name = |skin: &Skin, i: usize| skin.controls[i].get("name").unwrap_or_default().to_owned();
		let bar = skin.menu_children("menu", None);
		let labels: Vec<String> = bar.iter().map(|&i| menu_label(&name(&skin, i)).0).collect();
		assert_eq!(labels, ["File", "Internet Routing Relays", "Admin", "Help"]);

		let file = skin.menu_children("menu", Some(&skin.controls[bar[0]]));
		assert_eq!(menu_label(&name(&skin, file[0])), ("Quick screenshot".to_owned(), "F2"));
		assert_eq!(name(&skin, file[1]), "");

		let admin = skin.menu_children("menu", Some(&skin.controls[bar[2]]));
		assert_eq!(admin.iter().map(|&i| name(&skin, i)).collect::<Vec<_>>(), ["Player Panel"]);
		assert_eq!(skin.exists("menu"), "MENU");
	}

	#[test]
	fn colon_type_finds_the_default_control() {
		let mut skin = Skin::parse("window \"w\"\n\telem \"small\"\n\t\ttype = MAP\n\telem \"main\"\n\t\ttype = MAP\n\t\tis-default = true\n");
		// what the default macro set's Shift runs: .winset :map.right-click=true
		skin.winset("", vec![(":map.right-click".into(), "true".into())]);
		assert_eq!(skin.find("main").and_then(|c| c.get("right-click")), Some("true"));
		assert_eq!(skin.exists(":map"), "MAP");
	}

	#[test]
	fn a_macro_set_exists_once_a_window_uses_it() {
		let mut skin = Skin::parse("macro \"default\"\n\telem \"k\"\n\t\tname = \"F\"\nmacro \"alt\"\n\telem \"a\"\n\t\tname = \"F\"\nwindow \"mainwindow\"\n\telem \"mainwindow\"\n\t\ttype = MAIN\n\t\tmacro = \"default\"\n");
		assert_eq!((skin.exists("default"), skin.exists("alt"), skin.exists("default.k")), ("MACRO", "", "MACRO"));
		skin.winset("mainwindow", vec![("macro".into(), "alt".into())]);
		assert_eq!(skin.exists("alt"), "MACRO");
	}

	#[test]
	fn winclone_copies_the_skin_file_window_like_create_popup_uses_it() {
		let mut skin = Skin::parse("window \"popupwindow\"\n\telem \"popupwindow\"\n\t\ttype = MAIN\n\t\tsize = 120x120\n\t\tis-visible = false\n");
		let file = skin.controls.clone();
		skin.winset("popupwindow", vec![("size".into(), "999x999".into())]);
		skin.winclone(&file, "popupwindow", "camera");
		skin.winset("camera", vec![("size".into(), "576x576".into()), ("is-visible".into(), "true".into())]);
		skin.winset("camera_map", vec![("parent".into(), "camera".into()), ("type".into(), "map".into())]);

		let none = |_: &Control, _: &str| None;
		assert_eq!(skin.winget("camera", "size;is-visible", &none), "size=576x576;is-visible=true");
		assert_eq!(skin.find("camera_map").map(|c| (c.window.as_str(), c.kind())), Some(("camera", "MAP")));
		assert_eq!(skin.winget("popupwindow", "size", &none), "999x999");
	}
}
