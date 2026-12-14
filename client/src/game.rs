use std::{
	collections::{BTreeMap, BTreeSet},
	path::PathBuf,
	sync::{
		Arc, mpsc,
		atomic::{AtomicU64, Ordering},
	},
	thread,
};

use eframe::egui::{self, Rect};
use nc_connection::{
	Alert, Ask, Cancel, Handler, Message,
	mouse::{NULL, tag},
	resources::{self, Chunk, Entry, Preload, Resources},
	session::Sender,
	sound::Sound,
	state::State,
};
use nc_renderer::{
	ddmi, ddmi_ops, icons, picture,
	sheets::IconSlot,
	types::{AtomKind, FastMap, FastSet},
};
use nc_webview::{Asset, Host};
use parking_lot::Mutex;

use crate::{
	map::Feed,
	prompt::{Kind, Prompt},
	skin::{self, Skin},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
	pub file: String,
	// Inline pages have a different URL for every edit. Keep their bytes only
	// while a control still uses them, separate from named browse_rsc assets.
	inline: Option<Arc<[u8]>>,
	pub revision: u64,
	pub popup: Option<PopupInfo>,
}

// Dream Seeker 516.1688, 0x4374F0: CacheList::GetCRC plus the process id.
fn inline_filename(html: &[u8], pid: u32) -> String {
	format!("{:x}.htm", resources::uid(html).wrapping_add(pid))
}

#[test]
fn inline_pages_use_dream_seeker_cache_names() {
	assert_eq!(inline_filename(b"hello", 404), "afa311d.htm");
	assert_eq!(inline_filename(b"<p>test</p>", 404), "5a1291f7.htm");
	assert_eq!(inline_filename(b"", 2), "1.htm");
}

#[derive(Clone, Debug, PartialEq)]
pub struct PopupInfo {
	// none: the page's own title, like stock's OnTitleChange
	pub title: Option<String>,
	pub size: [f32; 2],
}

pub struct Menu {
	pub at: egui::Pos2,
	pub targets: Vec<Stack>,
}

pub struct Stack {
	pub name: String,
	pub app: u32,
	pub members: Vec<Vec<nc_connection::menu::Entry>>,
}

// \ref text is [0xTTIIIIII]: the value type in the top byte, the id under it
fn parse_ref(path: &str) -> Option<(u8, u32)> {
	let raw = u32::from_str_radix(path.strip_prefix("[0x")?.strip_suffix(']')?, 16).ok()?;
	Some(((raw >> 24) as u8, raw & 0x00FF_FFFF))
}

fn leading_int(value: &str) -> i32 {
	let end = value.char_indices().skip(usize::from(value.starts_with(['+', '-']))).find(|(_, c)| !c.is_ascii_digit()).map_or(value.len(), |(at, _)| at);
	value[..end].parse().unwrap_or(0)
}

fn icon_frame(bytes: &Arc<[u8]>, state: &str, moving: i32, dir: i32, frame: i32) -> Option<Arc<[u8]>> {
	let nc_renderer::sheets::IconSlot::Ready(sheet) = icons::slot(icons::decode(0, &|_| Some(bytes.clone()), &icons::IconCache::default())) else { return None };
	let index = if moving >= 0 { sheet.state_moving(state, moving != 0) } else { sheet.state_named(state) };
	let image = match index {
		Some(i) => sheet.cells(i).get(nc_renderer::sheets::cell_of(&sheet.states[i], if dir < 0 { 2 } else { dir as u8 }, None, Some(frame.max(0) as u32)))?,
		None => sheet.cells(0).first()?,
	};
	let mut png = std::io::Cursor::new(Vec::new());
	image.write_to(&mut png, image::ImageFormat::Png).ok()?;
	Some(png.into_inner().into())
}

pub struct Pages {
	pub skin: Mutex<Skin>,
	pub assets: Mutex<FastMap<String, Arc<[u8]>>>,
	pub awaited: Mutex<BTreeSet<String>>,
	asked: Mutex<BTreeSet<String>>,
	// atom pictures for <img src='\ref[atom]'>: the world thread answers into pictures, None when it can't draw one
	pictures: Mutex<FastMap<nc_renderer::types::Ref, Option<Arc<[u8]>>>>,
	drawing: Mutex<FastSet<nc_renderer::types::Ref>>,
	pub docs: Mutex<BTreeMap<String, Doc>>,
	pub calls: Mutex<Vec<(String, String, String)>>,
	pub text: Mutex<BTreeMap<String, Vec<String>>>,
	pub options: Mutex<BTreeMap<String, u32>>,
	pub popups: Mutex<BTreeSet<String>>,
	pub config: Mutex<BTreeMap<String, String>>,
	pub placed: Mutex<BTreeMap<String, Rect>>,
	// every winset bumps layout_wanted; the UI stores the value its latest layout pass saw in layout_done
	pub layout_wanted: AtomicU64,
	pub layout_done: AtomicU64,
	pub pointer: Mutex<Option<egui::Pos2>>,
	pub focus: Mutex<String>,
	pub screen: Mutex<Option<egui::Vec2>>,
	pub views: Mutex<BTreeMap<String, Rect>>,
	pub interest: Mutex<nc_connection::mouse::Interest>,
	pub pointers: Mutex<FastMap<u32, [(u8, u32); 3]>>,
	pub client_pointer: Mutex<(u8, u32)>,
	pub ticks: Mutex<[u32; 2]>,
	pub redirect: Mutex<Option<String>>,
	shown: Mutex<BTreeMap<&'static str, bool>>,
	pub stats: Mutex<nc_connection::state::Stats>,
	pub status_text: Mutex<BTreeMap<String, String>>,
	pub frames: Mutex<BTreeMap<String, Rect>>,
	pub verb_tabs: Mutex<Vec<(String, Vec<String>)>>,
	pub menu: Mutex<Option<Menu>>,
	pub prompts: Mutex<Vec<crate::prompt::Prompt>>,
	pub downloads: Mutex<Option<(f32, String)>>,
	pub revision: AtomicU64,
	pub scale: std::sync::atomic::AtomicU32,
	pub sender: Sender,
	world: mpsc::Sender<Input>,
	pub address: String,
	pub hub: Mutex<String>,
	// the OS window title when the skin leaves it blank, like stock
	pub world_name: Mutex<String>,
	pub storage_dir: Option<PathBuf>,
	ctx: egui::Context,
}

impl Pages {
	pub fn browser_options(&self, id: &str) -> u32 {
		let options = self.options.lock();
		options.get("").copied().unwrap_or(0) | options.get(id).copied().unwrap_or(0)
	}

	pub fn quit(&self) {
		let _ = self.world.send(Input::Quit);
	}

	pub fn changed(&self) {
		self.revision.fetch_add(1, Ordering::Relaxed);
		self.ctx.request_repaint();
	}

	pub fn scale(&self) -> f32 {
		f32::from_bits(self.scale.load(Ordering::Relaxed)).max(0.01)
	}

	// placed only updates when the UI lays out, but games winget right after a winset and expect the new layout,
	// like stock answers: tgstation's fit_viewport pushed the splitter past 100% on stale map sizes, and its chat
	// copied a pane's skin-file size onto browseroutput. while a winset hasn't been laid out yet, run the same
	// Skin::layout the UI does on the main window's last rect. other windows and popups keep their last rect
	fn rects(&self, skin: &Skin) -> BTreeMap<String, Rect> {
		let mut rects = self.placed.lock().clone();
		if self.layout_done.load(Ordering::Acquire) >= self.layout_wanted.load(Ordering::Acquire) {
			return rects;
		}
		let Some(main) = skin.default_window().map(|c| c.id.clone()) else { return rects };
		let Some(area) = rects.get(&main).copied() else { return rects };
		let mut fresh = Vec::new();
		skin.layout(&main, area, &mut fresh);
		rects.extend(fresh);
		rects
	}

	fn live(&self, control: &skin::Control, prop: &str, rects: &BTreeMap<String, Rect>) -> Option<String> {
		if prop == "focus" {
			return Some(self.focus.lock().eq_ignore_ascii_case(&control.name()).to_string());
		}
		if matches!(prop, "screen-size" | "screen-pos") && control.kind() == "MAIN" && control.id == control.window && !control.flag("is-pane", false) {
			return Some(self.global(prop));
		}
		let Some(&rect) = rects.get(&control.id) else {
			return (prop == "mouse-pos" && control.kind() == "MAP").then(|| "0,0".to_owned());
		};
		let s = self.scale();
		let size = |r: Rect| Some(format!("{}x{}", (r.width() * s).round(), (r.height() * s).round()));
		match prop {
			"view-size" => size(self.views.lock().get(&control.id).copied().unwrap_or(rect)),
			"size" | "outer-size" | "inner-size" => size(rect),
			"pos" if control.id == control.window && !control.flag("is-pane", false) => {
				let at = self.frames.lock().get(&control.id)?.min.to_vec2() * s;
				Some(format!("{},{}", at.x.round(), at.y.round()))
			}
			"pos" => {
				let at = (rect.min - rects.get(&control.window)?.min) * s;
				Some(format!("{},{}", at.x.round(), at.y.round()))
			}
			"mouse-pos" => {
				let at = (self.pointer.lock().unwrap_or(rect.min) - rect.min) * s;
				Some(format!("{},{}", at.x.round(), at.y.round()))
			}
			_ => None,
		}
	}

	pub fn expand(&self, command: &str, own: Option<&str>, special: &dyn Fn(&str) -> Option<String>) -> String {
		let mut out = String::with_capacity(command.len());
		let mut rest = command;
		while let Some(start) = rest.find("[[") {
			let Some(len) = rest[start..].find("]]") else { break };
			let inner = rest[start + 2..start + len].trim();
			let quoted = rest[..start].ends_with('"') && rest[start + len + 2..].starts_with('"');
			let (path, kind) = inner.split_once(" as ").map_or((inner, None), |(p, k)| (p.trim(), Some(k.trim())));
			let (path, axis) = match path.rsplit_once('.') {
				Some((p, a @ ("x" | "y"))) => (p, Some(a)),
				_ => (path, None),
			};
			let param = path.rsplit('.').next().unwrap_or(path);
			let raw = special(path).or_else(|| {
				let (id, prop) = match path.rsplit_once('.') {
					Some(split) => split,
					None => (own?, path),
				};
				Some(self.winget(id, prop))
			});
			out.push_str(&rest[..start]);
			out.push_str(&format_value(param, &raw.unwrap_or_default(), axis, kind.unwrap_or(if quoted { "escaped" } else { "arg" })));
			rest = &rest[start + len + 2..];
		}
		out.push_str(rest);
		out
	}

	pub fn status(&self, from: &str, text: &str) {
		if let Some(top) = self.skin.lock().top(from).map(|c| c.id.clone()) {
			self.status_text.lock().insert(top, text.to_owned());
		}
		let handlers: Vec<_> = self.skin.lock().status_handlers(from).into_iter().map(|(id, command)| (id.to_owned(), command.to_owned())).collect();
		for (id, command) in handlers {
			let command = self.expand(&command, Some(&id), &|p| match p {
				"*" => Some(text.to_owned()),
				"from" => Some(from.to_owned()),
				_ => None,
			});
			self.command(&command);
		}
	}

	pub fn mouse(&self, msg: crate::mouse::Msg) {
		let _ = self.world.send(Input::Mouse(msg));
	}

	fn icon_ref(&self, request: &str, id: u32, query: &str) -> Asset {
		if let Some(done) = self.assets.lock().get(request) {
			return Asset::Ready(done.clone());
		}
		let name = format!("rsc:{id}");
		let Some(bytes) = self.assets.lock().get(&name).cloned() else {
			if self.asked.lock().insert(name) {
				let _ = self.world.send(Input::Icon(id));
			}
			return Asset::Pending;
		};
		let params = skin::params(query, true);
		let get = |key: &str| params.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
		let int = |key: &str, default: i32| get(key).map_or(default, leading_int);
		let state = get("state");
		let (moving, dir, frame) = (int("moving", -1), int("dir", -1), int("frame", 0) - 1);
		if state.is_none() && get("moving").is_none() && dir < 0 && frame < 0 {
			return Asset::Ready(bytes);
		}
		let Some(png) = icon_frame(&bytes, state.unwrap_or_default(), moving, dir, frame) else { return Asset::Missing };
		self.assets.lock().insert(request.to_owned(), png.clone());
		Asset::Ready(png)
	}

	// an atom's look changes, so a picture is handed out once and every <img> load draws it fresh
	fn atom_picture(&self, target: nc_renderer::types::Ref) -> Asset {
		if let Some(picture) = self.pictures.lock().remove(&target) {
			self.drawing.lock().remove(&target);
			return picture.map_or(Asset::Missing, Asset::Ready);
		}
		if self.drawing.lock().insert(target) {
			let _ = self.world.send(Input::Picture(target));
		}
		Asset::Pending
	}

	pub fn open_menu(&self, at: egui::Pos2, under: Vec<(nc_connection::mouse::Ref, u32)>) {
		let _ = self.world.send(Input::Menu(at, under));
	}

	pub fn answer(&self, reply: crate::prompt::Reply) {
		use crate::prompt::{LOCAL, Reply};
		let id = reply.id();
		let mut prompts = self.prompts.lock();
		match &reply {
			Reply::Pick(..) | Reply::File(..) => prompts.iter_mut().filter(|p| p.id == id).for_each(|p| p.resolving = true),
			_ => prompts.retain(|p| p.id != id),
		}
		drop(prompts);
		if matches!(reply, Reply::File(..)) || id & LOCAL != 0 {
			let _ = self.world.send(Input::Answer(reply));
			return;
		}
		if let Some(answer) = crate::prompt::answer(&reply) {
			let _ = self.sender.answer(id, &answer);
		}
	}

	pub fn macro_command(&self, key: &str, mods: eframe::egui::Modifiers, suffix: &str) -> Vec<String> {
		let commands: Vec<String> = {
			let skin = self.skin.lock();
			let Some(set) = skin.default_window().and_then(|w| w.get("macro")).map(str::to_owned) else { return Vec::new() };
			skin.macro_for(&set, key, [mods.shift, mods.ctrl, mods.alt], suffix).into_iter().map(str::to_owned).collect()
		};
		commands.iter().map(|c| self.expand(c, None, &|p| (p == "*").then(|| key.to_owned()))).collect()
	}

	pub fn winget(&self, ids: &str, props: &str) -> String {
		if ids.is_empty() {
			return props.split([';', ',']).map(|p| self.global(p)).collect::<Vec<_>>().join(";");
		}
		let skin = self.skin.lock();
		let rects = self.rects(&skin);
		skin.winget(ids, props, &|c, p| self.live(c, p, &rects))
	}

	fn global(&self, name: &str) -> String {
		let on = |v: Option<&String>| v.is_none_or(|v| matches!(v.as_str(), "on" | "true" | "1"));
		match name {
			"hwmode" => on(self.config.lock().get("graphics-hwmode")).to_string(),
			"sound" => "true".into(),
			"url" => format!("byond://{}", self.address),
			"dpi" => "1".into(),
			"focus" => self.focus.lock().clone(),
			"macros" => self.skin.lock().macro_sets().join(";"),
			"screen-size" => self.screen.lock().map(|s| format!("{}x{}", s.x.round(), s.y.round())).unwrap_or_default(),
			"screen-pos" => "0,0".into(),
			"num-lock" | "caps-lock" => "false".into(),
			"windows" => {
				let skin = self.skin.lock();
				let windows = skin.controls.iter().filter(|c| c.kind() == "MAIN" && c.id == c.window && !c.flag("is-pane", false));
				windows.map(|c| c.id.as_str()).collect::<Vec<_>>().join(";")
			}
			"panes" | "menus" => {
				let skin = self.skin.lock();
				let panes = skin.controls.iter().filter(|c| c.kind() == "MAIN" && c.flag("is-pane", false));
				panes.map(|c| c.id.as_str()).collect::<Vec<_>>().join(";")
			}
			_ => String::new(),
		}
	}

	pub fn winset_text(&self, control: &str, text: &str, url: bool) {
		self.winset_assignments(control, skin::assignments(text, url));
	}

	fn winset_assignments(&self, control: &str, assignments: Vec<skin::Assign>) {
		skin::run_winset(assignments, |key| self.current(control, key), |pairs| {
			if control.is_empty() {
				for pair in pairs { self.winset(control, vec![pair]); }
			} else {
				self.winset(control, pairs);
			}
		});
	}

	fn current(&self, control: &str, key: &str) -> String {
		let (id, prop) = match key.rsplit_once('.') {
			Some((id, prop)) if control.is_empty() => (id, prop),
			_ => (control, key),
		};
		let skin = self.skin.lock();
		let rects = self.rects(&skin);
		skin.find(id).map(|c| self.live(c, prop, &rects).or_else(|| c.get(prop).map(str::to_owned)).unwrap_or_default()).unwrap_or_default()
	}

	pub fn winset(&self, control: &str, pairs: Vec<(String, String)>) {
		for (key, value) in &pairs {
			let (id, prop) = match key.rsplit_once('.') {
				Some((id, prop)) if control.is_empty() => (id, prop),
				_ => (control, key.as_str()),
			};
			// browser-options with no control is client-wide, kept under ""
			if prop == "browser-options" {
				let target = if id.is_empty() { String::new() } else { self.resolve(id, "") };
				let mut options = self.options.lock();
				let bits = options.entry(target).or_default();
				*bits = browser_options(*bits, value);
			}
		}
		let commands = {
			let mut skin = self.skin.lock();
			let pairs = self.unplace(&skin, control, pairs);
			let commands = skin.winset(control, pairs);
			self.layout_wanted.fetch_add(1, Ordering::AcqRel);
			commands
		};
		for command in commands {
			self.command(&self.expand(&command, None, &|_| None));
		}
		self.changed();
	}

	// see Skin::unplace
	fn unplace(&self, skin: &Skin, control: &str, pairs: Vec<(String, String)>) -> Vec<(String, String)> {
		let placed = self.rects(skin);
		let mut anchored = None;
		pairs
			.into_iter()
			.map(|(key, value)| {
				let (id, prop) = match key.rsplit_once('.') {
					Some((id, prop)) if control.is_empty() => (id, prop),
					_ => (control, key.as_str()),
				};
				if !control.is_empty() && matches!(prop, "anchor1" | "anchor2") {
					if anchored.is_none() { anchored = skin.find(control).cloned(); }
					if let Some(c) = &mut anchored { c.props.insert(key.clone(), value.clone()); }
				}
				let converted = anchored.as_ref().or_else(|| skin.find(id)).filter(|_| matches!(prop, "size" | "pos"))
					.and_then(|c| skin.unplace(c, prop, &value, *placed.get(&c.window)?));
				(key, converted.unwrap_or(value))
			})
			.collect()
	}

	pub fn resolve(&self, control: &str, kind: &str) -> String {
		if let Some(window) = control.strip_suffix(".browser")
			&& self.popups.lock().contains(window)
		{
			return window.to_owned();
		}
		let skin = self.skin.lock();
		if control.is_empty() {
			skin.default_of(kind).map(|c| c.id.clone()).unwrap_or_default()
		} else {
			skin.find(control).map_or_else(|| control.to_owned(), |c| c.id.clone())
		}
	}

	pub fn output(&self, control: &str, text: String) {
		match control.split_once(':') {
			Some((id, function)) if !function.is_empty() => {
				let id = self.resolve(id, "BROWSER");
				self.calls.lock().push((id, function.to_owned(), text));
			}
			_ => {
				let id = self.resolve(control, "OUTPUT");
				self.text.lock().entry(id).or_default().push(text);
			}
		}
		self.changed();
	}

	pub fn link(&self, control: &str, url: &str) {
		let byond = url.get(..8).filter(|s| s.eq_ignore_ascii_case("byond://")).map(|_| &url[8..]);
		if let Some(query) = byond.and_then(|s| s.strip_prefix("winset?")) {
			<Self as Host>::winset(self, control, query);
		} else if let Some(query) = url.strip_prefix('?').or_else(|| byond.and_then(|s| s.trim_start_matches('/').strip_prefix(['?', '#']))) {
			let _ = self.sender.topic(query);
		} else if !self.redirect(url) {
			nc_webview::external(url);
		}
	}

	fn has_info(&self) -> bool {
		!self.stats.lock().panels.is_empty() || !self.verb_tabs.lock().is_empty()
	}

	pub fn stat_tab(&self, index: u16, name: &str) {
		let _ = self.sender.stat_tab(index, name);
	}

	pub fn tab_event(&self, control: &str, tab: &str) {
		let command = self.skin.lock().find(control).and_then(|c| c.get("on-tab")).filter(|c| !c.is_empty()).map(str::to_owned);
		if let Some(command) = command {
			let quoted = format!("\"{tab}\"");
			self.command(&self.expand(&command, Some(control), &|p| (p == "*").then(|| quoted.clone())));
		}
	}

	fn shown(&self, kind: &'static str, show: bool) {
		if self.shown.lock().insert(kind, show) == Some(show) {
			return;
		}
		let key = if show { "on-show" } else { "on-hide" };
		let command = self.skin.lock().default_of(kind).and_then(|c| c.get(key)).filter(|c| !c.is_empty()).map(str::to_owned);
		if let Some(command) = command {
			self.command(&self.expand(&command, None, &|_| None));
		}
	}

	pub fn redirect(&self, url: &str) -> bool {
		let Some(rest) = url.get(..8).filter(|s| s.eq_ignore_ascii_case("byond://")).map(|_| &url[8..]) else { return false };
		let host = rest.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/');
		if host.rsplit_once(':').is_some_and(|(name, port)| !name.is_empty() && port.parse::<u16>().is_ok()) {
			*self.redirect.lock() = Some(host.to_owned());
			self.ctx.request_repaint();
		}
		!host.is_empty()
	}

	pub fn command(&self, text: &str) {
		if text.contains('\n') {
			text.lines().for_each(|line| self.command(line));
			return;
		}
		let text = text.trim();
		let end = text.char_indices().skip(1).find(|&(_, c)| c.is_whitespace() || c == '"').map_or(text.len(), |(i, _)| i);
		let (word, rest) = text.split_at(end);
		let rest = rest.trim();
		match word.to_ascii_lowercase().as_str() {
			".output" => {
				let (control, body) = split_arg(rest);
				self.output(&control, unquote_arg(body).to_owned());
			}
			".add-particles" => {
				if let Some((reference, count)) = rest.split_once(']')
					&& let Some(hex) = reference.strip_prefix("[0x")
					&& let Ok(raw) = u64::from_str_radix(hex, 16)
				{
					let (tag, id) = if raw >> 32 == 0 { ((raw >> 24) as u8, raw as u32 & 0xFFFFFF) } else { ((raw >> 32) as u8, raw as u32) };
					let target = nc_renderer::types::Ref { tag, id };
					let _ = self.world.send(Input::ParticleBatch(target, leading_int(count.trim())));
				}
			}
			".screenshot" => {}
			".url" => self.link("", unquote_arg(rest)),
			".reconnect" => {
				*self.redirect.lock() = Some(self.address.clone());
				self.ctx.request_repaint();
			}
			// a relaunch navigates to byond://server first, which nc follows in place
			".quit" if self.redirect.lock().is_none() => self.ctx.send_viewport_cmd(egui::ViewportCommand::Close),
			".quit" => {}
			".winset" => self.winset_text("", unquote_arg(rest), false),
			".configure" => {
				let (key, value) = split_arg(rest);
				self.config.lock().insert(key, unquote_arg(value).to_owned());
			}
			"" => {}
			_ => {
				let _ = self.world.send(Input::Command(text.to_owned()));
			}
		}
	}

	fn storage_path(&self, scope: &str) -> Option<PathBuf> {
		let key = match scope {
			"hub" => self.hub.lock().clone(),
			"server" => self.address.clone(),
			"domain" => self.address.rsplit_once(':').map_or(self.address.clone(), |(h, _)| h.to_owned()),
			_ => return None,
		};
		let safe: String = key.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { '_' }).collect();
		Some(self.storage_dir.as_ref()?.join(format!("{scope}-{safe}.json")))
	}
}

fn browser_options(bits: u32, value: &str) -> u32 {
	let bit = |name: &str| match name.trim() {
		"devtools" => nc_webview::OPT_DEVTOOLS,
		"find" => nc_webview::OPT_FIND,
		"byondstorage" => nc_webview::OPT_STORAGE,
		"zoom" => nc_webview::OPT_ZOOM,
		"refresh" => nc_webview::OPT_REFRESH,
		_ => 0,
	};
	// BrowserOptions::ApplyString: any plain item starts from nothing, then every item applies in order
	let items: Vec<&str> = value.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
	let start = if items.is_empty() || items.iter().any(|i| !i.starts_with(['+', '-'])) { 0 } else { bits };
	items.iter().fold(start, |b, i| match i.strip_prefix('-') {
		Some(name) => b & !bit(name),
		None => b | bit(i.trim_start_matches('+')),
	})
}

#[test]
fn browser_options_are_independent() {
	use nc_webview::{OPT_DEVTOOLS, OPT_FIND, OPT_REFRESH, OPT_ZOOM};

	let login = browser_options(0, "find,refresh");
	assert_eq!(login, OPT_FIND | OPT_REFRESH);
	assert_eq!(browser_options(login, "+zoom,-refresh"), OPT_FIND | OPT_ZOOM);
	let admin = browser_options(login, "+devtools");
	assert_eq!(admin, login | OPT_DEVTOOLS);
	assert_eq!(browser_options(admin, "-devtools"), login);
	assert_eq!(browser_options(admin, "devtools"), OPT_DEVTOOLS);
}

fn dm_escape(text: &str) -> String {
	text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

fn format_value(param: &str, raw: &str, axis: Option<&str>, kind: &str) -> String {
	let pair = (param.ends_with("pos") || param.ends_with("size"))
		.then(|| raw.split_once([',', 'x']).and_then(|(a, b)| Some((a.trim().parse::<f64>().ok()?, b.trim().parse::<f64>().ok()?))))
		.flatten();
	if let (Some((x, y)), Some(axis)) = (pair, axis) {
		return if axis == "x" { x } else { y }.to_string();
	}
	let text = matches!(param, "*" | "from");
	let number = !text && raw.parse::<f64>().is_ok();
	let boolean = !text && matches!(raw, "true" | "false");
	match kind {
		"raw" => raw.to_owned(),
		"params" => skin::url_encode(raw),
		"string" => format!("\"{}\"", dm_escape(raw)),
		"escaped" => pair.map_or_else(|| dm_escape(raw), |(x, y)| format!("{x},{y}")),
		"json" | "json-dm" => {
			let json = match pair {
				Some((x, y)) => format!("{{\"x\":{x},\"y\":{y}}}"),
				None if number || boolean => raw.to_owned(),
				None => serde_json::to_string(raw).unwrap_or_default(),
			};
			if kind == "json" { json } else { dm_escape(&json) }
		}
		_ => match pair {
			Some((x, y)) => format!("{x} {y}"),
			None if number => raw.to_owned(),
			None if boolean => if raw == "true" { "1" } else { "0" }.into(),
			None => format!("\"{}\"", dm_escape(raw)),
		},
	}
}

fn split_arg(text: &str) -> (String, &str) {
	let text = text.trim_start();
	if let Some(inner) = text.strip_prefix('"') {
		let end = inner.find('"').unwrap_or(inner.len());
		return (inner[..end].to_owned(), inner.get(end + 1..).unwrap_or_default().trim_start());
	}
	let (first, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
	(first.to_owned(), rest.trim_start())
}

fn unquote_arg(text: &str) -> &str {
	let text = text.trim();
	text.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(text)
}

fn js_literal(text: &str) -> String {
	let mut out = String::from("'");
	for c in text.chars() {
		match c {
			'\'' => out.push_str("\\'"),
			'\\' => out.push_str("\\\\"),
			'\n' => out.push_str("\\n"),
			'<' => out.push_str("\\x3c"),
			c => out.push(c),
		}
	}
	out.push('\'');
	out
}

impl Host for Pages {
	fn topic(&self, _view: &str, query: &str) {
		let host = query.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/');
		let server = host.rsplit_once(':').is_some_and(|(name, port)| !name.is_empty() && !name.contains(['=', '&', ';']) && port.parse::<u16>().is_ok());
		if server {
			self.redirect(&format!("byond://{host}"));
		} else {
			let _ = self.sender.topic(query);
		}
	}

	fn winset(&self, _view: &str, query: &str) {
		let mut assignments = skin::assignments(query, true);
		let id = assignments.iter().find(|a| a.key == "id").map(|a| a.value.clone()).unwrap_or_default();
		assignments.retain(|a| a.key != "id");
		self.winset_assignments(&id, assignments);
	}

	fn winget(&self, _view: &str, query: &str) -> String {
		let pairs: BTreeMap<String, String> = skin::params(query, true).into_iter().collect();
		let id = pairs.get("id").map_or("", String::as_str);
		let props: Vec<&str> = pairs.get("property").map_or("", String::as_str).split(',').filter(|p| !p.is_empty()).collect();
		if id.is_empty() {
			let fields: Vec<String> = props.iter().map(|p| format!("{}:{}", js_literal(p), js_literal(&self.global(p)))).collect();
			return format!("{{{}}}", fields.join(","));
		}
		let skin = self.skin.lock();
		let rects = self.rects(&skin);
		let live = |c: &skin::Control, p: &str| self.live(c, p, &rects);
		let object = |fields: Vec<(String, String)>| format!("{{{}}}", fields.iter().map(|(k, v)| format!("{}:{}", js_literal(k), js_literal(v))).collect::<Vec<_>>().join(","));
		if let Some(window) = id.strip_suffix(".*") {
			return object(skin.winget_all(window, &live));
		}
		let Some(control) = skin.find(id) else { return "{}".into() };
		// pos and size stay plain text here, only a named one becomes {x,y}
		if props == ["*"] {
			return object(skin::star(control, &live).into_iter().map(|(p, v)| (p.to_owned(), v)).collect());
		}
		let fields: Vec<String> = props
			.iter()
			.map(|p| {
				let value = skin::param(control, p, &live).unwrap_or_default();
				let sep = if *p == "pos" { ',' } else { 'x' };
				let rendered = match skin::pair(Some(&value), sep) {
					Some([x, y]) if matches!(*p, "pos" | "size" | "view-size" | "outer-size") => format!("{{x:{x},y:{y}}}"),
					None if matches!(*p, "pos" | "size" | "view-size" | "outer-size") => "{x:0,y:0}".into(),
					_ => js_literal(&value),
				};
				format!("{}:{rendered}", js_literal(p))
			})
			.collect();
		format!("{{{}}}", fields.join(","))
	}

	fn asset(&self, request: &str) -> Asset {
		let (path, query) = request.split_once('?').unwrap_or((request, ""));
		match parse_ref(path) {
			Some((0x0C, id)) => return self.icon_ref(request, id, query),
			Some((tag @ (0x02 | 0x03), id)) => return self.atom_picture(nc_renderer::types::Ref { tag, id }),
			_ => {}
		}
		if path.ends_with(".htm")
			&& let Some(bytes) = self.docs.lock().values().find(|doc| doc.file == path).and_then(|doc| doc.inline.clone())
		{
			return Asset::Ready(bytes);
		}
		if let Some(bytes) = self.assets.lock().get(path) {
			return Asset::Ready(bytes.clone());
		}
		if self.awaited.lock().contains(path) {
			return Asset::Pending;
		}
		if self.asked.lock().insert(path.to_owned()) && self.sender.asset(path).is_ok() {
			self.awaited.lock().insert(path.to_owned());
			return Asset::Pending;
		}
		Asset::Missing
	}

	fn storage(&self, scope: &str) -> String {
		self.storage_path(scope).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default()
	}

	fn wake(&self) {
		self.ctx.request_repaint();
	}

	fn store(&self, scope: &str, json: &str) {
		if let Some(path) = self.storage_path(scope) {
			if let Some(dir) = path.parent() {
				let _ = std::fs::create_dir_all(dir);
			}
			let _ = std::fs::write(path, json);
		}
	}
}

pub enum Input {
	Hello,
	Message(Message),
	Command(String),
	ParticleBatch(nc_renderer::types::Ref, i32),
	Want(Vec<u32>),
	Mouse(crate::mouse::Msg),
	Measured(u32, [u16; 2]),
	Menu(egui::Pos2, Vec<(nc_connection::mouse::Ref, u32)>),
	Answer(crate::prompt::Reply),
	Icon(u32),
	Picture(nc_renderer::types::Ref),
	Package(String, Result<Vec<Entry>, String>),
	Flush,
	Quit,
}

pub fn start(pages: Arc<Pages>, rx: mpsc::Receiver<Input>, resources: Resources, map: mpsc::Sender<Feed>) {
	thread::Builder::new()
		.name("nc-world".into())
		.spawn(move || {
			let mut world = World {
				pages,
				state: State::new(),
				resources,
				aliases: FastMap::default(),
				revision: 0,
				audio: crate::audio::start(),
				sounds: BTreeSet::new(),
				map,
				icons: icons::IconCache::default(),
				unbuilt: Vec::new(),
				unlisted: Vec::new(),
				pictures_waiting: Vec::new(),
				images: BTreeSet::new(),
				images_at: usize::MAX,
				skin_file: Vec::new(),
				calls: FastMap::default(),
				next_local: 0,
				upload: None,
				holding: false,
				joined: false,
				fetching: BTreeSet::new(),
			};
			nc_tracy::thread!("nc-world");
			while let Ok(first) = rx.recv() {
				nc_tracy::zone!("world batch");
				for input in std::iter::once(first).chain(rx.try_iter()) {
					if matches!(input, Input::Quit) {
						return;
					}
					world.input(input);
				}
				if let Some(ids) = world.resources.request() {
					let _ = world.pages.sender.want(&ids);
				}
			}
		})
		.expect("world thread starts");
}

pub fn pages(sender: Sender, world: mpsc::Sender<Input>, address: String, ctx: egui::Context, storage_dir: Option<PathBuf>) -> Arc<Pages> {
	Arc::new(Pages {
		skin: Mutex::new(Skin::default()),
		assets: Mutex::default(),
		awaited: Mutex::default(),
		asked: Mutex::default(),
		pictures: Mutex::default(),
		drawing: Mutex::default(),
		docs: Mutex::default(),
		calls: Mutex::default(),
		text: Mutex::default(),
		options: Mutex::default(),
		popups: Mutex::default(),
		config: Mutex::default(),
		placed: Mutex::default(),
		layout_wanted: AtomicU64::new(0),
		layout_done: AtomicU64::new(0),
		pointer: Mutex::default(),
		focus: Mutex::default(),
		screen: Mutex::default(),
		views: Mutex::default(),
		interest: Mutex::default(),
		pointers: Mutex::default(),
		client_pointer: Mutex::default(),
		ticks: Mutex::new([100, 100]),
		redirect: Mutex::default(),
		shown: Mutex::default(),
		stats: Mutex::default(),
		status_text: Mutex::default(),
		frames: Mutex::default(),
		verb_tabs: Mutex::default(),
		menu: Mutex::default(),
		prompts: Mutex::default(),
		downloads: Mutex::default(),
		revision: AtomicU64::new(0),
		scale: std::sync::atomic::AtomicU32::new(1.0f32.to_bits()),
		sender,
		world,
		address,
		hub: Mutex::default(),
		world_name: Mutex::default(),
		storage_dir,
		ctx,
	})
}

struct World {
	pages: Arc<Pages>,
	state: State,
	resources: Resources,
	aliases: FastMap<u32, BTreeSet<String>>,
	revision: u64,
	audio: mpsc::Sender<crate::audio::Cmd>,
	sounds: BTreeSet<u32>,
	map: mpsc::Sender<Feed>,
	icons: icons::IconCache,
	unbuilt: Vec<(String, Arc<[u8]>)>,
	unlisted: Vec<(String, u32)>,
	// atom pictures held back until their icon files download
	pictures_waiting: Vec<nc_renderer::types::Ref>,
	images: BTreeSet<String>,
	images_at: usize,
	skin_file: Vec<skin::Control>,
	calls: FastMap<u32, nc_connection::verbs::Call>,
	next_local: u32,
	upload: Option<Upload>,
	holding: bool,
	joined: bool,
	fetching: BTreeSet<String>,
}

struct Upload {
	prompt: u32,
	uid: u32,
	bytes: Vec<u8>,
	frames: u32,
}

const UPLOAD_CHUNK: usize = 32 * 1024;

impl World {
	fn call(&mut self, call: nc_connection::verbs::Call) {
		let Some((bits, scope)) = call.missing() else {
			let _ = self.pages.sender.call(&call);
			return;
		};
		let id = crate::prompt::LOCAL | self.next_local;
		self.next_local = self.next_local.wrapping_add(1) & !crate::prompt::LOCAL;
		let choices = (scope.kind != 0).then(|| self.state.in_view(bits, scope).into_iter().map(|(n, at)| (n, Some(at))).collect());
		self.pages.prompts.lock().push(Prompt::argument(id, &call.name, bits, choices));
		self.calls.insert(id, call);
		self.pages.changed();
	}

	fn answered(&mut self, reply: crate::prompt::Reply) {
		use crate::prompt::Reply;
		use nc_connection::verbs::Arg;
		if let Reply::File(id, path) = reply {
			self.upload(id, &path);
			return;
		}
		let Some(mut call) = self.calls.remove(&reply.id()) else { return };
		let arg = match reply {
			Reply::Text(_, t) | Reply::Pick(_, t) | Reply::Alert(_, t) => Arg::Text(t),
			Reply::Num(_, n) => Arg::Num(n),
			Reply::Ref(_, at) if at == NULL => return,
			Reply::Ref(_, at) => Arg::Ref(at),
			Reply::File(..) => return,
		};
		call.args.push(arg);
		self.call(call);
	}

	fn upload(&mut self, prompt: u32, path: &std::path::Path) {
		let Ok(bytes) = std::fs::read(path).map_err(|e| eprintln!("[upload] {}: {e}", path.display())) else {
			self.answer_file(prompt, None);
			return;
		};
		let uid = resources::uid(&bytes);
		if let Some(id) = self.resources.list.iter().position(|(u, _)| *u == uid) {
			self.answer_file(prompt, Some(id as u32));
			return;
		}
		let frames = 1 + bytes.len().div_ceil(UPLOAD_CHUNK) as u32;
		let _ = self.pages.sender.upload_offer(uid, frames, bytes.len() as u32, path);
		self.upload = Some(Upload { prompt, uid, bytes, frames });
	}

	fn answer_file(&mut self, prompt: u32, id: Option<u32>) {
		self.upload = None;
		self.pages.answer(crate::prompt::Reply::Ref(prompt, tag::resource(id)));
		self.pages.changed();
	}

	fn input(&mut self, input: Input) {
		match input {
			Input::Hello => self.state = State::new(),
			Input::Message(message) => self.message(message),
			Input::Flush => self.flush(),
			Input::Quit => {}
			Input::ParticleBatch(target, count) => {
				self.state.add_particles(target, f64::from(count));
				self.flush();
			}
			Input::Command(line) => match self.state.verb_call(&line) {
				Ok(call) => self.call(call),
				Err(error) => eprintln!("[command] {error}"),
			},
			Input::Answer(reply) => self.answered(reply),
			Input::Icon(id) => self.named(format!("rsc:{id}"), id),
			Input::Picture(target) => self.picture(target),
			Input::Package(url, result) => {
				self.fetching.remove(&url);
				self.resources.fetching = !self.fetching.is_empty();
				match result {
					Ok(entries) => {
						let filled = self.resources.import(entries);
						self.filled(filled);
						self.fetched(url);
					}
					Err(error) => eprintln!("[preload] {url}: {error}"),
				}
				if self.holding {
					self.join();
				}
			}
			Input::Mouse((kind, verb, src, args)) => {
				let _ = self.pages.sender.mouse(kind, verb, src, &args);
			}
			Input::Measured(id, size) => {
				let _ = self.pages.sender.measured(id, size);
			}
			Input::Menu(at, under) => {
				let mut targets: Vec<Stack> = Vec::new();
				for (target, app) in under {
					let entries = self.state.menu(target, app);
					if entries.is_empty() {
						continue;
					}
					let name = self.state.name_of(app).to_owned();
					let same = |s: &&mut Stack| s.name == name && s.members[0].iter().map(|e| &e.name).eq(entries.iter().map(|e| &e.name));
					match targets.iter_mut().find(|s| same(s)) {
						Some(stack) => stack.members.push(entries),
						None => targets.push(Stack { name, app, members: vec![entries] }),
					}
				}
				*self.pages.menu.lock() = (!targets.is_empty()).then_some(Menu { at, targets });
				self.pages.changed();
			}
			Input::Want(mut ids) => {
				let mut sent = BTreeSet::new();
				while let Some(id) = ids.pop() {
					if !sent.insert(id) {
						continue;
					}
					match self.resources.files.get(&id) {
						Some(bytes) => {
							ids.extend(nc_renderer::icons::needs(bytes));
							let _ = self.map.send(Feed::File(id, bytes.clone()));
						}
						None => self.resources.want(id),
					}
				}
			}
		}
	}

	fn join(&mut self) {
		if self.resources.fetching {
			return;
		}
		let (done, total) = self.resources.startup();
		*self.pages.downloads.lock() = (done < total).then(|| (done as f32 / total as f32, format!("{done} / {total}")));
		self.pages.ctx.request_repaint();
		if done == total {
			(self.holding, self.joined) = (false, true);
			let _ = self.pages.sender.ready();
		}
	}

	fn filled(&mut self, ids: Vec<u32>) {
		for id in ids {
			let _ = self.map.send(Feed::File(id, self.resources.files[&id].clone()));
			if self.sounds.remove(&id) {
				let _ = self.audio.send(crate::audio::Cmd::File(id, self.resources.files[&id].clone()));
			}
			let names: Vec<String> = self.aliases.get(&id).into_iter().flatten().cloned().collect();
			for name in names {
				self.publish(name, self.resources.files[&id].clone());
			}
		}
		for (name, bytes) in std::mem::take(&mut self.unbuilt) {
			self.publish(name, bytes);
		}
		for target in std::mem::take(&mut self.pictures_waiting) {
			self.picture(target);
		}
	}

	fn picture(&mut self, target: nc_renderer::types::Ref) {
		match self.draw(target) {
			Ok(png) => {
				self.pages.pictures.lock().insert(target, png);
			}
			Err(missing) => {
				missing.into_iter().for_each(|id| self.resources.want(id));
				self.pictures_waiting.push(target);
			}
		}
	}

	// Err is the icon files still to download, counting the ones a runtime-built icon is made from
	fn draw(&self, target: nc_renderer::types::Ref) -> Result<Option<Arc<[u8]>>, Vec<u32>> {
		let atoms = if target.tag == AtomKind::Obj as u8 { &self.state.objs } else { &self.state.mobs };
		let Some(atom) = atoms.get(&target.id) else { return Ok(None) };
		let Some(root) = self.state.appearances.get(&atom.app) else { return Ok(None) };
		let dir = [atom.dir, root.dir].into_iter().find(|&d| d != 0).unwrap_or(2);
		let parts = picture::parts(root, dir, &self.state.appearances);
		let files = &self.resources.files;
		let used: FastSet<u32> = parts.iter().map(|p| p.icon).collect();
		let (mut check, mut seen, mut missing) = (used.iter().copied().collect::<Vec<_>>(), FastSet::default(), Vec::new());
		while let Some(id) = check.pop() {
			if !seen.insert(id) {
				continue;
			}
			match files.get(&id) {
				Some(bytes) => check.extend(icons::needs(bytes)),
				None => missing.push(id),
			}
		}
		if !missing.is_empty() {
			return Err(missing);
		}
		let bytes_of = |id| files.get(&id).cloned();
		let sheets: FastMap<u32, _> = used
			.into_iter()
			.filter_map(|id| match icons::slot(icons::decode(id, &bytes_of, &self.icons)) {
				IconSlot::Ready(sheet) => Some((id, sheet)),
				_ => None,
			})
			.collect();
		let Some(image) = picture::paint(&parts, &|p| picture::cell(sheets.get(&p.icon)?, p)) else { return Ok(None) };
		let mut png = std::io::Cursor::new(Vec::new());
		Ok(image.write_to(&mut png, image::ImageFormat::Png).ok().map(|_| png.into_inner().into()))
	}

	fn fetch(&mut self, url: String) {
		if self.fetching.contains(&url) || self.preloaded().contains(&url) {
			return;
		}
		self.fetching.insert(url.clone());
		self.resources.fetching = true;
		let pages = self.pages.clone();
		let _ = thread::Builder::new().name("nc-preload".into()).spawn(move || {
			let result = nc_connection::package::fetch(&url, |done, total| {
				let mib = |n: u64| n as f64 / 1048576.0;
				*pages.downloads.lock() = Some(match total {
					Some(total) => (done as f32 / total as f32, format!("{:.1} / {:.1} MiB", mib(done), mib(total))),
					None => (0.0, format!("{:.1} MiB", mib(done))),
				});
				pages.ctx.request_repaint();
			});
			let _ = pages.world.send(Input::Package(url, result.map_err(|e| e.to_string())));
		});
	}

	fn preloaded(&self) -> Vec<String> {
		let path = self.resources.cache.as_ref().map(|c| c.with_file_name("preloaded.txt"));
		path.and_then(|p| std::fs::read_to_string(p).ok()).map(|s| s.lines().map(str::to_owned).collect()).unwrap_or_default()
	}

	fn fetched(&mut self, url: String) {
		let Some(path) = self.resources.cache.as_ref().map(|c| c.with_file_name("preloaded.txt")) else { return };
		let mut urls = self.preloaded();
		urls.push(url);
		let _ = std::fs::write(path, urls.join("\n"));
	}

	fn message(&mut self, message: Message) {
		nc_tracy::zone!("World::handle");
		message.handle(self);
		message.apply(&mut self.state);
	}
}

impl Handler for World {
	fn preload(&mut self, mut preload: Preload) {
		let local = self.pages.address.parse::<std::net::SocketAddr>().is_ok_and(|a| a.ip() == std::net::Ipv4Addr::LOCALHOST);
		if !preload.url.is_empty() {
			if local {
				(preload.on, preload.all) = (true, false);
			} else {
				self.fetch(preload.url.clone());
			}
		}
		self.resources.policy = preload;
	}

	fn ready(&mut self) {
		if !self.holding && !self.joined {
			self.holding = true;
			self.join();
		}
	}

	fn listed(&mut self, list: Vec<(u32, u8)>) {
		let start = self.resources.list.len();
		self.resources.listed(list);
		let len = self.resources.list.len() as u32;
		let (listed, unlisted) = std::mem::take(&mut self.unlisted).into_iter().partition(|(_, id)| *id < len);
		self.unlisted = unlisted;
		for (name, id) in listed {
			self.named(name, id);
		}
		for id in start as u32..self.resources.list.len() as u32 {
			if resources::kind(self.resources.list[id as usize].1) == resources::EAGER
				&& let Some(bytes) = self.resources.files.get(&id)
			{
				let _ = self.map.send(Feed::File(id, bytes.clone()));
			}
		}
	}

	fn transfer(&mut self, chunk: Chunk) {
		let p = &self.pages.clone();
		match self.resources.frame(&chunk) {
			Ok((pull, file)) => {
				if let Some(pull) = pull {
					let _ = p.sender.pull(&pull);
				}
				if let Some(file) = file {
					let params: BTreeMap<String, String> = skin::params(file.params.trim_start_matches('#'), false).into_iter().collect();
					let (name, bytes) = (file.name.clone(), file.bytes.clone());
					let filled = self.resources.arrived(file);
					self.filled(filled);
					if self.holding {
						self.join();
					}
					match params.get("action").map(String::as_str) {
						Some("browse_file") => {
							let options = skin::url_decode(params.get("options").map_or("", String::as_str));
							self.browse(Some(&name), bytes, &options, false);
						}
						Some("output_file") => {
							let window = params.get("window").cloned().unwrap_or_default();
							self.browse(Some(&name), bytes, &format!("window={window}"), false);
						}
						Some("ftp") => save_as(p.clone(), name.clone(), bytes.clone()),
						Some("load_rsc") | None => {}
						Some(_) => self.publish(name.clone(), bytes.into()),
					}
					p.changed();
				}
			}
			Err(error) => eprintln!("transfer: {error}"),
		}
	}

	fn browse(&mut self, html: Vec<u8>, target: String, close: bool) {
		World::browse(self, None, html, &target, close);
	}

	fn output(&mut self, control: String, text: String) {
		self.pages.output(&control, text);
	}

	fn winset(&mut self, control: String, params: String) {
		self.pages.winset_text(&control, &params, true);
	}

	fn winget(&mut self, id: u32, ids: String, props: String, exists: bool) {
		let p = &self.pages;
		let answer = if exists {
			p.skin.lock().exists(&ids).to_owned()
		} else {
			p.winget(&ids, &props)
		};
		let _ = p.sender.winget(id, &answer);
	}

	fn show(&mut self, window: String, show: bool) {
		self.pages.winset(&window, vec![("is-visible".into(), show.to_string())]);
	}

	fn winclone(&mut self, template: String, name: String) {
		self.pages.skin.lock().winclone(&self.skin_file, &template, &name);
		self.pages.changed();
	}

	fn skin(&mut self, text: String) {
		let p = &self.pages.clone();
		*p.skin.lock() = Skin::parse(&text);
		self.skin_file = p.skin.lock().controls.clone();
		p.shown.lock().clear();
		let browser = p.skin.lock().default_of("BROWSER").map(|c| c.id.clone());
		p.shown("BROWSER", browser.is_some_and(|b| p.docs.lock().contains_key(&b)));
		p.shown("INFO", p.has_info());
		p.shown("MAP", self.state.player.is_some());
		self.images = p.skin.lock().controls.iter().flat_map(|c| [c.get("image"), c.get("icon")]).flatten().filter(|i| !i.is_empty()).map(str::to_owned).collect();
		self.images_at = usize::MAX;
		self.skin_images();
		p.changed();
	}

	fn sound(&mut self, sound: Sound) {
		let file = sound.file;
		if let Some(bytes) = self.resources.files.get(&file) {
			let _ = self.audio.send(crate::audio::Cmd::File(file, bytes.clone()));
		} else if (file as usize) < self.resources.list.len() && self.sounds.insert(file) {
			self.resources.want(file);
		}
		let _ = self.audio.send(crate::audio::Cmd::Sound(sound));
	}

	fn hub(&mut self, path: String) {
		*self.pages.hub.lock() = path;
	}

	fn world_name(&mut self, name: String) {
		*self.pages.world_name.lock() = name;
		self.pages.changed();
	}

	fn link(&mut self, url: String) {
		let p = &self.pages;
		match url.strip_prefix('?') {
			Some(query) => {
				let _ = p.sender.topic(query);
			}
			None if p.redirect(&url) => {}
			None => nc_webview::external(&url),
		}
	}

	fn alert(&mut self, alert: Alert) {
		self.pages.prompts.lock().push(Prompt::alert(alert));
		self.pages.changed();
	}

	fn upload_wants(&mut self, uid: u32, n: u32) {
		let Some(up) = self.upload.as_ref().filter(|u| u.uid == uid) else { return };
		let offset = (n.saturating_sub(1) as usize * UPLOAD_CHUNK).min(up.bytes.len());
		let data = &up.bytes[offset..(offset + UPLOAD_CHUNK).min(up.bytes.len())];
		let _ = self.pages.sender.upload_chunk(up.uid, n, up.frames, offset as u32, data);
	}

	fn uploaded(&mut self, id: u32) {
		if let Some(prompt) = self.upload.as_ref().map(|u| u.prompt) {
			self.answer_file(prompt, Some(id));
		}
	}

	fn ask(&mut self, ask: Ask) {
		let p = &self.pages.clone();
		let (mut prompt, place, range) = Prompt::input(ask);
		if Prompt::wants_list(place) {
			let _ = p.sender.ask_names(prompt.id);
		} else if place != 0
			&& let Kind::Input(bits, choices) = &mut prompt.kind
		{
			let found = self.state.in_view(*bits, nc_connection::state::Scope { kind: place, range });
			*choices = Some(found.into_iter().map(|(n, at)| (n, Some(at))).collect());
		}
		p.prompts.lock().push(prompt);
		p.changed();
	}

	fn choices(&mut self, names: Vec<String>) {
		let p = &self.pages;
		let names: Vec<_> = names.into_iter().map(|n| (n, None)).collect();
		if let Some(Kind::Input(_, choices)) = p.prompts.lock().iter_mut().map(|p| &mut p.kind).find(|k| matches!(k, Kind::Input(_, None))) {
			*choices = Some(names);
		}
		p.changed();
	}

	fn picked(&mut self, at: nc_connection::mouse::Ref) {
		let p = &self.pages;
		let id = p.prompts.lock().iter().find(|p| p.resolving).map(|p| p.id);
		if let Some(id) = id {
			p.answer(crate::prompt::Reply::Ref(id, at));
		}
		p.changed();
	}

	fn cancel(&mut self, id: u32, what: Cancel) {
		let p = &self.pages;
		p.prompts.lock().retain(|q| q.id != id || !matches!((&what, &q.kind), (Cancel::Input, Kind::Input(..)) | (Cancel::Alert, Kind::Alert(_))));
		p.changed();
	}

	fn measure(&mut self, id: u32, text: String, style: String, width: u16) {
		let _ = self.map.send(Feed::Measure { text, style, width, id });
	}

	fn named(&mut self, names: Vec<(u32, String)>) {
		for (id, name) in names {
			World::named(self, name, id);
		}
	}

	fn assets(&mut self, names: Vec<(String, u32)>) {
		for (name, id) in names {
			if (id as usize) < self.resources.list.len() {
				World::named(self, name, id);
			} else {
				self.unlisted.push((name, id));
			}
		}
		self.pages.changed();
	}
}

impl World {
	fn publish(&mut self, name: String, bytes: Arc<[u8]>) {
		let ready = if ddmi_ops::is_ddmi(&bytes) {
			let files = &self.resources.files;
			let bytes_of = |id| files.get(&id).cloned();
			let built = ddmi_ops::parse(&bytes).ok().and_then(|ops| {
				ddmi::run(&ops, &mut |used| icons::decode(used, &bytes_of, &self.icons).ok())
			});
			built.and_then(|icon| {
				let mut png = Vec::new();
				icon.save(&mut png).ok().map(|_| Arc::from(png))
			})
		} else {
			Some(bytes.clone())
		};
		match ready {
			Some(ready) => {
				self.pages.assets.lock().insert(name.clone(), ready);
				self.pages.awaited.lock().remove(&name);
			}
			None => {
				self.pages.awaited.lock().insert(name.clone());
				self.unbuilt.push((name, bytes));
			}
		}
	}

	fn has_atoms(value: &nc_connection::state::StatValue) -> bool {
		use nc_connection::state::StatValue;
		match value {
			StatValue::Atom(_, _) => true,
			StatValue::List(items) => items.iter().any(Self::has_atoms),
			_ => false,
		}
	}

	fn name_atoms(&self, value: &mut nc_connection::state::StatValue) {
		use nc_connection::state::StatValue;
		match value {
			StatValue::Atom(kind, id) => {
				let atoms = if *kind == nc_renderer::types::AtomKind::Obj { &self.state.objs } else { &self.state.mobs };
				let name = atoms.get(id).and_then(|a| self.state.appearances.get(&a.app)).map(|l| l.name.to_string()).unwrap_or_default();
				*value = StatValue::Text(name);
			}
			StatValue::List(items) => items.iter_mut().for_each(|v| self.name_atoms(v)),
			_ => {}
		}
	}

	fn verb_tabs(&self) -> Vec<(String, Vec<String>)> {
		let mut tabs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
		let mob = self.state.player.and_then(|m| self.state.mobs.get(&m)).map(|m| m.app);
		for app in [self.state.client_app, mob].into_iter().flatten() {
			for vid in self.state.extra.get(&app).map(|e| e.verbs.as_slice()).unwrap_or_default() {
				let Some(verb) = self.state.verbs.get(vid).filter(|v| v.flags & 0x21 == 0) else { continue };
				let category = if verb.category.is_empty() { "Commands".to_owned() } else { verb.category.clone() };
				tabs.entry(category).or_default().insert(verb.name.clone());
			}
		}
		tabs.into_iter().map(|(k, v)| (k, v.into_iter().collect())).collect()
	}

	fn skin_images(&mut self) {
		if self.images.is_empty() || self.images_at == self.resources.files.len() {
			return;
		}
		self.images_at = self.resources.files.len();
		let norm = |s: &str| s.split(['/', '\\']).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/").to_ascii_lowercase();
		let by_name: BTreeMap<String, u32> = self.resources.names.iter().map(|(&id, n)| (norm(n), id)).collect();
		let mut found = false;
		self.images.retain(|image| {
			let Some(bytes) = by_name.get(&norm(image)).and_then(|id| self.resources.files.get(id)) else { return true };
			self.pages.assets.lock().insert(image.clone(), bytes.clone());
			found = true;
			false
		});
		if found {
			self.pages.changed();
		}
	}

	fn named(&mut self, name: String, id: u32) {
		let name = name.trim().trim_matches('"');
		let name = name.rsplit(['/', '\\']).next().unwrap_or(name).to_owned();
		if name.is_empty() {
			return;
		}
		self.aliases.entry(id).or_default().insert(name.clone());
		match self.resources.files.get(&id).cloned() {
			Some(bytes) => self.publish(name, bytes),
			None => {
				self.pages.awaited.lock().insert(name.clone());
				if (id as usize) < self.resources.list.len() {
					self.resources.want(id);
				} else {
					self.unlisted.push((name, id));
				}
			}
		}
	}

	fn resolve(&self, control: &str, kind: &str) -> String {
		self.pages.resolve(control, kind)
	}

	fn browse(&mut self, file: Option<&str>, html: Vec<u8>, target: &str, close: bool) {
		let options = skin::params(&target.replace(',', ";"), false);
		let get = |k: &str| options.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
		let window = get("window").unwrap_or("").to_owned();
		let named = get("file").filter(|f| !f.is_empty()).map(str::to_owned);
		let p = &self.pages;
		if window.is_empty() && (get("display") == Some("0") || named.is_some()) {
			if let Some(name) = named {
				p.assets.lock().insert(name.clone(), html.into());
				p.awaited.lock().remove(&name);
			}
			return;
		}
		let file = file.map(str::to_owned).or(named);
		let control = self.resolve(&window, "BROWSER");
		let control = {
			let skin = p.skin.lock();
			let inside = skin.find(&control).filter(|c| c.kind() == "MAIN").and_then(|w| skin.controls.iter().find(|c| c.window == w.id && c.kind() == "BROWSER"));
			inside.map_or(control, |b| b.id.clone())
		};
		let default = p.skin.lock().default_of("BROWSER").is_some_and(|c| c.id == control);
		if close || (html.is_empty() && !window.is_empty()) {
			p.docs.lock().remove(&control);
			p.calls.lock().retain(|(id, _, _)| id != &control);
			if let Some(c) = p.skin.lock().find_mut(&control).filter(|_| p.popups.lock().contains(&control)) {
				c.props.insert("is-visible".into(), "false".into());
			}
			if default {
				p.shown("BROWSER", false);
			}
			p.changed();
			return;
		}
		self.revision += 1;
		let (file, inline) = match file {
			Some(file) => {
				p.assets.lock().insert(file.clone(), html.into());
				(file, None)
			}
			None => (inline_filename(&html, std::process::id()), Some(html.into())),
		};
		let mut skin = p.skin.lock();
		let fresh = skin.find(&control).is_none();
		if p.popups.lock().contains(&control) {
			if let Some(c) = skin.find_mut(&control) {
				c.props.insert("is-visible".into(), "true".into());
			}
		} else if fresh {
			skin.controls.push(skin::Control { id: control.clone(), window: control.clone(), props: [("type".into(), "MAIN".into())].into() });
			p.popups.lock().insert(control.clone());
			let c = skin.find_mut(&control).expect("just made");
			c.props.insert("is-visible".into(), "true".into());
			for (key, value) in options.iter().filter(|(k, _)| !matches!(k.as_str(), "window" | "file" | "display")) {
				let value = match value.as_str() {
					"0" if key != "size" => "false",
					"1" if key != "size" => "true",
					v => v,
				};
				c.props.insert(key.replace('_', "-"), value.to_owned());
			}
		}
		skin.browse_options(&window, &options);
		drop(skin);
		let popup = p.popups.lock().contains(&control).then(|| PopupInfo {
			title: get("title").map(str::to_owned),
			size: skin::pair(get("size"), 'x').unwrap_or([400.0, 400.0]),
		});
		p.docs.lock().insert(control, Doc { file, inline, revision: self.revision, popup });
		if default {
			p.shown("BROWSER", true);
		}
		p.changed();
	}

	fn flush(&mut self) {
		nc_tracy::zone!("World::flush");
		let delta = self.state.take_delta();
		{
			let mut pointers = self.pages.pointers.lock();
			for (id, _) in &delta.appearances {
				match self.state.extra.get(id).map(|e| e.pointers).filter(|p| p.iter().any(|p| p.0 != 0)) {
					Some(p) => pointers.insert(*id, p),
					None => pointers.remove(id),
				};
			}
		}
		self.skin_images();
		let mut info = false;
		let stats_dirty = self.state.take_stats_dirty()
			|| ((!delta.appearances.is_empty() || !delta.things.is_empty())
				&& self.state.stats.lines.values().any(|(_, v)| Self::has_atoms(v)));
		if stats_dirty {
			let mut named = self.state.stats.clone();
			for (_, value) in named.lines.values_mut() {
				self.name_atoms(value);
			}
			let mut stats = self.pages.stats.lock();
			if *stats != named {
				*stats = named;
				info = true;
			}
		}
		if self.state.take_verbs_dirty() {
			let tabs = self.verb_tabs();
			let mut verb_tabs = self.pages.verb_tabs.lock();
			if *verb_tabs != tabs {
				*verb_tabs = tabs;
				info = true;
			}
		}
		if info {
			self.pages.changed();
			self.pages.shown("INFO", self.pages.has_info());
		}
		self.pages.shown("MAP", self.state.player.is_some());
		*self.pages.interest.lock() = self.state.interest;
		*self.pages.ticks.lock() = self.state.tick_ms;
		*self.pages.client_pointer.lock() = self.state.client_app.and_then(|a| self.state.extra.get(&a)).map_or((0, 0), |e| e.pointers[0]);
		let _ = self.map.send(Feed::Delta { delta, tile: f32::from(self.state.icon_size[0]), tick_ms: f64::from(self.state.tick_ms[0]) });
	}
}

// ftp(): stock asks where to put it with a Save As dialog
fn save_as(pages: Arc<Pages>, name: String, bytes: impl AsRef<[u8]> + Send + 'static) {
	std::thread::spawn(move || {
		let file = std::path::Path::new(&name).file_name().map_or_else(|| "file".into(), |f| f.to_string_lossy().into_owned());
		let mut dialog = rfd::FileDialog::new().set_file_name(&file);
		if let Some(dirs) = directories_next::UserDirs::new() {
			dialog = dialog.set_directory(dirs.download_dir().unwrap_or(dirs.home_dir()));
		}
		let Some(path) = dialog.save_file() else { return };
		if let Err(error) = std::fs::write(&path, bytes) {
			pages.output("", format!("Could not save {}: {error}", path.display()));
		}
	});
}
