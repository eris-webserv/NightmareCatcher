use std::{collections::BTreeMap, sync::Arc};

use eframe::egui::{self, Color32, Rect, Stroke};

use crate::{
	animation::{Animation, Opening, Popups},
	browser::Browser,
	game::Pages,
	keyboard::Keyboard,
	map::Map,
	mouse, skin,
};

pub struct Screen {
	gpu: Option<crate::dmabuf::Factory>,
	pub pages: Arc<Pages>,
	pub map: Map,
	pub animation: Animation,
	animations: Popups,
	keyboard: Keyboard,
	typing: Option<crate::keyboard::Typing>,
	claimed: Option<Vec<egui::Event>>,
	mouse: mouse::Mouse,
	status: crate::status::Tracker,
	hover: Option<crate::status::Hover>,
	open_windows: std::collections::BTreeSet<String>,
	open_popups: std::collections::BTreeSet<String>,
	focus_next: Option<egui::Id>,
	focused: Option<String>,
	menu: Option<crate::game::Menu>,
	menu_gen: u64,
	cursor_textures: BTreeMap<u32, (egui::TextureHandle, [f32; 2])>,
	cursor_asked: std::collections::BTreeSet<u32>,
	browsers: BTreeMap<String, Browser>,
	request_paint: Arc<dyn Fn() + Send + Sync>,
	inputs: BTreeMap<String, String>,
	fps: u32,
	dragging: Option<String>,
	debugging: std::collections::BTreeSet<String>,
	scripts: BTreeMap<String, String>,
	sizes: BTreeMap<String, egui::Vec2>,
	applied: BTreeMap<(String, &'static str), String>,
	debug_icon: Option<egui::TextureHandle>,
	images: BTreeMap<String, egui::TextureHandle>,
	tabs: BTreeMap<String, String>,
	last_tab: BTreeMap<String, String>,
	pub debug_window: bool,
	pub show_fps: bool,
	pub webview_bar: bool,
	debug_target: String,
	pub debug_port: u16,
	pub fit: bool,
}

const BAR: f32 = 20.0;
const DEBUG_WIDTH: f32 = 330.0;
const DEFAULT_SCRIPT: &str = "({url:location.href,ready:document.readyState,images:[...document.images].filter(i=>!i.complete||!i.naturalWidth).map(i=>i.src)})";

fn debug_ui(ui: &mut egui::Ui, browser: &Browser, pages: &Pages, script: &mut String, port: u16) {
	let view = &browser.view;
	ui.strong(format!("Browser {}", view.name()));
	ui.label(egui::RichText::new(view.url()).weak());
	let (size, paint, scale) = view.sizes();
	ui.label(format!(
		"loaded={} closed={} view={}x{} paint={}x{} dpi={scale}",
		view.loaded(),
		view.closed(),
		size[0],
		size[1],
		paint[0],
		paint[1]
	));
	let mut zoom = view.options() & 8 != 0;
	ui.horizontal(|ui| {
		if ui.checkbox(&mut zoom, "Zoom shortcuts").changed() {
			let mut options = pages.options.lock();
			let bits = options.entry(view.name().to_owned()).or_default();
			*bits = if zoom { *bits | 8 } else { *bits & !8 };
		}
		ui.label(format!("{:.0}%", view.zoom_percent()));
	});
	ui.separator();
	ui.add(egui::TextEdit::multiline(script).code_editor().desired_rows(5).desired_width(f32::INFINITY));
	ui.horizontal(|ui| {
		if ui.button("Run").clicked() {
			view.evaluate(script);
		}
		if ui.button("Clear log").clicked() {
			view.clear_console();
		}
	});
	if port != 0 {
		ui.hyperlink_to("Remote debugger targets", format!("http://127.0.0.1:{port}/json/list"));
	} else {
		ui.weak("Turn on WebView remote debugging in the Debug menu, then restart.");
	}
	ui.separator();
	egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
		for line in view.console() {
			ui.monospace(line);
		}
	});
}

const BORDER: f32 = 1.0;

fn chrome(border: bool) -> egui::Frame {
	let frame = egui::Frame::NONE.fill(Color32::from_rgb(20, 20, 20));
	if border { frame.stroke(Stroke::new(BORDER, Color32::from_gray(60))) } else { frame }
}

// where a window's content sits inside its frame, which is what pos points at
fn inset(titlebar: bool) -> egui::Vec2 {
	if titlebar { egui::vec2(BORDER, BORDER + BAR) } else { egui::Vec2::ZERO }
}

fn cursor_to_end(ctx: &egui::Context, id: egui::Id, text: &str) {
	let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
	state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(text.chars().count()))));
	egui::TextEdit::store_state(ctx, id, state);
}

// skin font-size is points, which windows renders at pt * dpi / 72, i.e. pt * 4/3 egui points
fn font_size(control: &skin::Control) -> f32 {
	control.get("font-size").and_then(|s| s.parse::<f32>().ok()).filter(|s| *s > 0.0).map_or(11.0, |pt| pt * 4.0 / 3.0)
}

// windows move only by this bar, like a native caption; egui's own window drag takes the whole body
struct Bar {
	close: bool,
	debug: bool,
	drag: egui::Vec2,
}

fn title_bar(ui: &mut egui::Ui, title: &str, close: bool, debug: Option<egui::TextureId>) -> Bar {
	let mut clicked = Bar { close: false, debug: false, drag: egui::Vec2::ZERO };
	let size = egui::vec2(ui.available_width(), BAR);
	ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), |ui| {
		ui.painter().rect_filled(ui.max_rect(), 0.0, Color32::from_rgb(28, 28, 28));
		let grab = ui.interact(ui.max_rect(), ui.scope_id().with("bar-drag"), egui::Sense::drag());
		if grab.dragged_by(egui::PointerButton::Primary) {
			clicked.drag = grab.drag_delta();
		}
		ui.spacing_mut().item_spacing.x = 0.0;
		let button = |ui: &mut egui::Ui, hover: Color32| {
			let (rect, response) = ui.allocate_exact_size(egui::vec2(24.0, BAR), egui::Sense::click());
			if response.hovered() {
				ui.painter().rect_filled(rect, 0.0, hover);
			}
			(rect, response.clicked())
		};
		if close {
			let (rect, hit) = button(ui, Color32::from_rgb(90, 35, 35));
			ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "×", egui::FontId::proportional(16.0), Color32::WHITE);
			clicked.close = hit;
		}
		if let Some(icon) = debug {
			let (rect, hit) = button(ui, Color32::from_gray(50));
			let uv = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
			ui.painter().image(icon, Rect::from_center_size(rect.center(), egui::vec2(16.0, 16.0)), uv, Color32::WHITE);
			clicked.debug = hit;
		}
		ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
			ui.add_space(5.0);
			let text = egui::RichText::new(title).size(13.0).color(Color32::from_gray(210));
			ui.add(egui::Label::new(text).selectable(false).truncate());
		});
	});
	clicked
}

fn resting(window: &skin::Control, scale: f32) -> Option<Rect> {
	let at = egui::Pos2::from(skin::pair(window.get("pos"), ',').unwrap_or_default()) / scale;
	let size = egui::Vec2::from(skin::pair(window.get("size"), 'x')?) / scale;
	Some(Rect::from_min_size(at + inset(window.flag("titlebar", true)), size))
}

fn html_job(text: &str, base: Color32, html: bool) -> egui::text::LayoutJob {
	use nc_renderer::maptext::{Item, Style, StyleSheet, markup};
	static SHEET: std::sync::LazyLock<StyleSheet> = std::sync::LazyLock::new(|| StyleSheet::parse(""));
	let font = egui::FontId::proportional(13.0);
	let mut job = egui::text::LayoutJob::default();
	if !html || !text.contains(['<', '&']) {
		job.append(text, 0.0, egui::TextFormat::simple(font, base));
		return job;
	}
	let unset = Style::default().color;
	for item in markup(text, &SHEET) {
		match item {
			Item::Text(t, s) => {
				let c = if s.color == unset { base } else { Color32::from_rgba_unmultiplied(s.color[0], s.color[1], s.color[2], s.color[3]) };
				let mut format = egui::TextFormat::simple(font.clone(), c);
				format.italics = s.italic;
				if s.underline {
					format.underline = Stroke::new(1.0, c);
				}
				if s.strike {
					format.strikethrough = Stroke::new(1.0, c);
				}
				job.append(&t, 0.0, format);
			}
			Item::Break(_) => job.append("\n", 0.0, egui::TextFormat::simple(font.clone(), base)),
			Item::Image { .. } => {}
		}
	}
	job
}

fn color(value: Option<&str>) -> Option<Color32> {
	let hex = value?.strip_prefix('#')?;
	let n = u32::from_str_radix(hex, 16).ok()?;
	match hex.len() {
		6 => Some(Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)),
		3 => Some(Color32::from_rgb(((n >> 8) & 0xF) as u8 * 17, ((n >> 4) & 0xF) as u8 * 17, (n & 0xF) as u8 * 17)),
		_ => None,
	}
}

// the world thread holds pages, which hold its own inbox: it won't notice on its own
impl Drop for Screen {
	fn drop(&mut self) {
		self.pages.quit();
	}
}

impl Screen {
	pub fn new(pages: Arc<Pages>, fps: u32, map: Map, state: Option<eframe::egui_wgpu::RenderState>, ctx: egui::Context, request_paint: Arc<dyn Fn() + Send + Sync>) -> Self {
		Self {
			gpu: state.map(|state| crate::dmabuf::Factory::new(state, ctx)),
			pages,
			map,
			animation: Animation::default(),
			animations: Popups::default(),
			keyboard: Keyboard::default(),
			typing: None,
			claimed: None,
			mouse: mouse::Mouse::default(),
			status: crate::status::Tracker::default(),
			hover: None,
			open_windows: Default::default(),
			open_popups: Default::default(),
			focus_next: None,
			focused: None,
			menu: None,
			menu_gen: 0,
			cursor_textures: BTreeMap::new(),
			cursor_asked: Default::default(),
			browsers: BTreeMap::new(),
			request_paint,
			inputs: BTreeMap::new(),
			fps,
			dragging: None,
			debugging: Default::default(),
			scripts: BTreeMap::new(),
			sizes: BTreeMap::new(),
			applied: BTreeMap::new(),
			debug_icon: None,
			images: BTreeMap::new(),
			tabs: BTreeMap::new(),
			last_tab: BTreeMap::new(),
			debug_window: false,
			show_fps: false,
			webview_bar: true,
			debug_target: String::new(),
			debug_port: 0,
			fit: false,
		}
	}

	pub fn set_fps(&mut self, fps: u32) {
		if fps != self.fps {
			self.fps = fps;
			for browser in self.browsers.values() {
				browser.view.set_fps(fps);
			}
		}
	}

	fn info(&mut self, ui: &mut egui::Ui, control: &skin::Control, rect: Rect, bg: Option<Color32>) {
		use nc_connection::state::StatValue;
		let stats = self.pages.stats.lock().clone();
		let verbs = self.pages.verb_tabs.lock().clone();
		let mut tabs: Vec<(String, Option<u16>)> = stats.panels.iter().enumerate().map(|(i, n)| (n.clone(), Some(i as u16))).collect();
		tabs.extend(verbs.iter().map(|(c, _)| (c.clone(), None)));
		ui.painter().rect_filled(rect, 0.0, bg.unwrap_or(Color32::from_rgb(20, 20, 20)));
		let picked = self.tabs.get(&control.id).filter(|t| tabs.iter().any(|(n, _)| n == *t)).cloned();
		let current = picked.or_else(|| stats.panels.get(stats.current as usize).cloned()).or_else(|| tabs.first().map(|t| t.0.clone()));
		let Some(current) = current else { return };
		if self.last_tab.get(&control.id) != Some(&current) {
			self.last_tab.insert(control.id.clone(), current.clone());
			self.pages.tab_event(&control.name(), &current);
		}
		let fg = color(control.get("text-color")).unwrap_or(Color32::from_gray(220));
		let prefix = color(control.get("prefix-color")).unwrap_or(fg);
		let suffix = color(control.get("suffix-color")).unwrap_or(fg);
		let label = |n: &str| if n.is_empty() { "Stats".to_owned() } else { n.to_owned() };
		let allow_html = control.flag("allow-html", true);
		ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(2.0)), |ui| {
			ui.horizontal_wrapped(|ui| {
				for (name, index) in &tabs {
					if ui.selectable_label(*name == current, label(name)).clicked() && *name != current {
						self.tabs.insert(control.id.clone(), name.clone());
						if let Some(index) = index {
							self.pages.stat_tab(*index, name);
						}
					}
				}
			});
			ui.separator();
			egui::ScrollArea::vertical().id_salt(("info", &control.id)).auto_shrink(false).show(ui, |ui| {
				if let Some((_, list)) = verbs.iter().find(|(c, _)| *c == current).filter(|_| !stats.panels.contains(&current)) {
					ui.horizontal_wrapped(|ui| {
						for verb in list {
							if ui.button(egui::RichText::new(verb).color(fg)).clicked() {
								self.pages.command(&verb.replace(' ', "-"));
							}
						}
					});
					return;
				}
				fn show(v: &StatValue) -> String {
					match v {
						StatValue::Null | StatValue::Atom(..) => String::new(),
						StatValue::Text(t) => t.clone(),
						StatValue::Num(n) if n.fract() == 0.0 && n.abs() < 1e7 => format!("{}", *n as i64),
						StatValue::Num(n) => format!("{n}"),
						StatValue::List(items) => items.iter().map(show).collect::<Vec<_>>().join(", "),
					}
				}
				egui::Grid::new(("info-grid", &control.id)).num_columns(2).striped(false).show(ui, |ui| {
					for (name, value) in stats.lines.values() {
						ui.label(html_job(name, prefix, allow_html));
						ui.label(html_job(&show(value), suffix, allow_html));
						ui.end_row();
					}
				});
			});
		});
	}

	fn skin_image(&mut self, ctx: &egui::Context, name: &str, gray: bool) -> Option<egui::TextureHandle> {
		let key = if gray { format!("{name}#gray") } else { name.to_owned() };
		if let Some(texture) = self.images.get(&key) {
			return Some(texture.clone());
		}
		let bytes = self.pages.assets.lock().get(name).cloned()?;
		let mut image = image::load_from_memory(&bytes).ok()?.into_rgba8();
		if gray {
			for p in image.pixels_mut() {
				let l = ((u32::from(p[0]) * 30 + u32::from(p[1]) * 59 + u32::from(p[2]) * 11) / 100) as u8;
				let l = 96 + l / 2;
				p.0 = [l, l, l, p[3]];
			}
		}
		let image = egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw());
		let texture = ctx.load_texture(format!("skin-{key}"), image, egui::TextureOptions::NEAREST);
		self.images.insert(key, texture.clone());
		Some(texture)
	}

	fn status_strip(&self, painter: &egui::Painter, strip: Rect, window: &str) {
		painter.rect_filled(strip, 0.0, Color32::from_rgb(28, 28, 28));
		let text = self.pages.status_text.lock().get(window).cloned().unwrap_or_default();
		painter.with_clip_rect(strip).text(strip.left_center() + egui::vec2(4.0, 0.0), egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(11.0), Color32::from_gray(210));
	}

	fn icon(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
		if self.debug_icon.is_none() {
			let image = image::load_from_memory(include_bytes!("../ui/debug.png")).ok()?.into_rgba8();
			let image = egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw());
			self.debug_icon = Some(ctx.load_texture("debug-icon", image, egui::TextureOptions::LINEAR));
		}
		self.debug_icon.as_ref().map(|t| t.id())
	}

	pub fn debugger(&mut self, ctx: &egui::Context) {
		nc_tracy::zone!("UI::WebView debugger");
		if !cfg!(feature = "debug") {
			return;
		}
		let names: Vec<String> = self.browsers.keys().cloned().collect();
		let (mut open, port) = (self.debug_window, self.debug_port);
		let target = &mut self.debug_target;
		egui::Window::new("WebView debugger").open(&mut open).default_size([420.0, 480.0]).show(ctx, |ui| {
			egui::ComboBox::from_id_salt("debug-target").selected_text(target.as_str()).show_ui(ui, |ui| {
				for name in &names {
					ui.selectable_value(target, name.clone(), name);
				}
			});
			if let Some(browser) = self.browsers.get(target.as_str()) {
				let script = self.scripts.entry(target.clone()).or_insert_with(|| DEFAULT_SCRIPT.into());
				debug_ui(ui, browser, &self.pages, script, port);
			}
		});
		self.debug_window = open;
	}

	fn browser(&mut self, id: &str) -> Option<&mut Browser> {
		if !self.browsers.contains_key(id) {
			let host: Arc<dyn nc_webview::Host> = self.pages.clone();
			let inner = self.pages.skin.lock().find(id).and_then(|c| c.get("inner-background-color")).map(str::to_owned);
			let background = match inner.as_deref() {
				Some("transparent" | "none") => 0,
				other => color(other).map_or(0xffff_ffff, |c| 0xff00_0000 | u32::from(c.r()) << 16 | u32::from(c.g()) << 8 | u32::from(c.b())),
			};
			match Browser::new(id, host, self.fps, background, self.gpu.as_ref(), self.request_paint.clone()) {
				Ok(b) => {
					self.browsers.insert(id.to_owned(), b);
				}
				Err(error) => {
					eprintln!("browser {id}: {error}");
					return None;
				}
			}
		}
		self.browsers.get_mut(id)
	}

	pub fn gpu_failed(&self) -> Option<String> { self.browsers.values().find_map(Browser::gpu_failed) }

	pub fn prepare_paint(&mut self, ctx: &egui::Context) -> bool {
		let mut changed = false;
		for browser in self.browsers.values_mut() { changed |= browser.prepare_paint(ctx); }
		changed
	}

	pub fn show(&mut self, ui: &mut egui::Ui) {
		nc_tracy::zone!("Screen::show");
		self.hover = None;
		self.claim(ui.ctx());
		let mut area = ui.available_rect_before_wrap();
		let mut placed = Vec::new();
		// read before the skin lock, so this pass's layout includes every winset up to here
		let wanted = self.pages.layout_wanted.load(std::sync::atomic::Ordering::Acquire);
		let mut skin = self.pages.skin.lock();
		skin.fit = self.map.aspect().filter(|_| self.fit);
		skin.scale = ui.ctx().pixels_per_point();
		let Some((main, statusbar)) = skin.default_window().map(|c| (c.id.clone(), c.flag("statusbar", true))) else {
			drop(skin);
			ui.centered_and_justified(|ui| ui.weak("Waiting for the skin..."));
			return;
		};
		if statusbar {
			let strip = Rect::from_min_max(egui::pos2(area.min.x, area.max.y - BAR), area.max);
			area.max.y = strip.min.y;
			self.status_strip(ui.painter(), strip, &main);
		}
		skin.layout(&main, area, &mut placed);
		let controls: Vec<(skin::Control, Rect)> =
			placed.iter().filter_map(|(id, rect)| Some((skin.find(id)?.clone(), *rect))).collect();
		drop(skin);
		{
			let popups = self.pages.popups.lock();
			let mut map = self.pages.placed.lock();
			map.retain(|id, _| popups.contains(id));
			map.extend(placed.iter().cloned());
			map.insert(main.clone(), area);
		}
		let docs = self.pages.docs.lock().clone();
		*self.pages.pointer.lock() = ui.ctx().pointer_latest_pos();
		*self.pages.screen.lock() = ui.ctx().input(|i| i.viewport().monitor_size).map(|s| s * ui.ctx().pixels_per_point());
		let mut maps = Vec::new();
		self.controls(ui, &controls, &docs, &mut maps);
		let mut shown = controls;
		shown.extend(self.windows(ui.ctx(), &main, &docs, &mut maps));
		self.hidden(ui.ctx(), (&main, area), &docs, &shown);
		self.popups(ui.ctx(), &docs, &mut maps);
		self.pages.layout_done.store(wanted, std::sync::atomic::Ordering::Release);
		*self.pages.focus.lock() = self.focused.take().unwrap_or_default();
		self.prompts(ui.ctx());
		self.calls();
		self.keys(ui.ctx(), &maps);
		for (from, text) in self.status.update(self.hover.take()) {
			self.pages.status(&from, &text);
		}
	}

	fn windows(&mut self, ctx: &egui::Context, main: &str, docs: &BTreeMap<String, crate::game::Doc>, maps: &mut Vec<egui::Id>) -> Vec<(skin::Control, Rect)> {
		let scale = ctx.pixels_per_point();
		let windows: Vec<skin::Control> = {
			let skin = self.pages.skin.lock();
			let popups = self.pages.popups.lock();
			skin.controls
				.iter()
				.filter(|c| c.kind() == "MAIN" && c.id == c.window && c.id != main && !c.flag("is-pane", false) && !popups.contains(&c.id))
				.filter(|c| c.flag("is-visible", false))
				.cloned()
				.collect()
		};
		self.open_windows.retain(|id| windows.iter().any(|w| &w.id == id));
		let mut out = Vec::new();
		for window in windows {
			let id = window.id.clone();
			let size = egui::Vec2::from(skin::pair(window.get("size"), 'x').unwrap_or([200.0, 100.0])) / scale;
			let area = ctx.content_rect();
			let bar = if window.flag("titlebar", true) { BAR } else { 0.0 };
			let can_close = window.flag("can-close", true);
			let title = window.get("title").filter(|t| !t.is_empty()).unwrap_or(&id).to_owned();
			let status = if window.flag("statusbar", true) { BAR } else { 0.0 };
			let outer = size + egui::vec2(0.0, bar + status);
			let decoration = chrome(bar > 0.0);
			let mut frame = egui::Window::new(&title)
				.id(egui::Id::unique(("skin-window", &id)))
				.title_bar(false)
				.movable(false)
				.frame(decoration)
				.fixed_size(outer + decoration.total_margin().sum())
				.constrain_to(area);
			let pos = window.get("pos").unwrap_or("0,0").to_owned();
			if self.applied.get(&(id.clone(), "pos")) != Some(&pos) {
				let at = egui::Pos2::from(skin::pair(Some(&pos), ',').unwrap_or_default()) / scale;
				frame = frame.current_pos(at);
				self.applied.insert((id.clone(), "pos"), pos);
			}
			let (mut close, mut drag) = (false, egui::Vec2::ZERO);
			let mut placed = Vec::new();
			let mut controls = Vec::new();
			let shown = frame.show(ctx, |ui| {
				ui.spacing_mut().item_spacing.y = 0.0;
				if bar > 0.0 {
					let bar = title_bar(ui, &title, can_close, None);
					(close, drag) = (bar.close, bar.drag);
				}
				let rect = Rect::from_min_size(ui.cursor().min, size);
				{
					let skin = self.pages.skin.lock();
					skin.layout(&id, rect, &mut placed);
					controls = placed.iter().filter_map(|(c, r)| Some((skin.find(c)?.clone(), *r))).collect();
				}
				placed.push((id.clone(), rect));
				ui.allocate_rect(rect, egui::Sense::hover());
				self.controls(ui, &controls, docs, maps);
				if status > 0.0 {
					let strip = Rect::from_min_size(egui::pos2(rect.min.x, rect.max.y), egui::vec2(outer.x, status));
					ui.allocate_rect(strip, egui::Sense::hover());
					self.status_strip(ui.painter(), strip, &id);
				}
				rect
			});
			if let Some(shown) = shown {
				self.moved(&id, shown.response.rect, drag, scale);
			}
			self.pages.placed.lock().extend(placed);
			if self.open_windows.insert(id.clone())
				&& let Some((browser, _)) = controls.iter().find(|(c, _)| c.kind() == "BROWSER")
			{
				self.focus_next = Some(egui::Id::unique(("browser", &browser.id)));
			}
			if close {
				let on_close = window.get("on-close").filter(|c| !c.is_empty()).map(str::to_owned);
				self.pages.winset(&id, vec![("is-visible".into(), "false".into())]);
				if let Some(command) = on_close {
					self.pages.command(&command);
				}
			}
			out.extend(controls);
		}
		out
	}

	fn controls(&mut self, ui: &mut egui::Ui, controls: &[(skin::Control, Rect)], docs: &BTreeMap<String, crate::game::Doc>, maps: &mut Vec<egui::Id>) {
		nc_tracy::zone!("UI::skin controls");
		for (control, rect) in controls {
			if control.flag("focus", false) {
				self.focus_next = Some(match control.kind() {
					"MAP" => egui::Id::unique(("map", &control.id)),
					"INPUT" => ui.make_persistent_id(("input", &control.id)),
					_ => egui::Id::unique(("browser", &control.id)),
				});
				if let Some(c) = self.pages.skin.lock().find_mut(&control.name()) {
					c.props.remove("focus");
				}
			}
			let bg = color(control.get("background-color"));
			match control.kind() {
				"BROWSER" => {
					let doc = docs.get(&control.id).filter(|d| d.popup.is_none());
					if let Some(doc) = doc {
						let id = egui::Id::unique(("browser", &control.id));
						let focus = self.focus_next == Some(id) && ui.is_enabled() && !ui.is_sizing_pass();
						if let Some(browser) = self.browser(&control.id) {
							browser.open(&doc.file, doc.revision);
							browser.show(ui, *rect, id, focus);
							if ui.memory(|m| m.has_focus(id)) {
								self.focused = Some(control.name());
							}
						}
						if focus { self.focus_next = None; }
					} else if let Some(bg) = bg {
						ui.painter().rect_filled(*rect, 0.0, bg);
					}
				}
				"MAP" => {
					let main = self.pages.skin.lock().default_of("MAP").is_none_or(|m| m.id == control.id && m.window == control.window);
					self.map.show(ui, control, *rect, main);
					if let Some(drawn) = self.map.drawn(&crate::map::key(control)) {
						self.pages.views.lock().insert(control.id.clone(), drawn);
					}
					if self.show_fps && main {
						self.map.fps(&crate::map::key(control), ui);
					}
					let response = ui.interact(*rect, egui::Id::unique(("map", &control.id)), egui::Sense::click_and_drag());
					if mouse::owns_pointer(&response) || self.focus_next == Some(response.id) {
						response.request_focus();
						self.focus_next = None;
					}
					if response.has_focus() {
						let filter = egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
						ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));
						self.focused = Some(control.name());
					}
					maps.push(response.id);
					self.map_mouse(ui, control, &response);
				}
				"INFO" => self.info(ui, control, *rect, bg),
				"LABEL" => {
					if let Some(bg) = bg {
						ui.painter().rect_filled(*rect, 0.0, bg);
					}
					let text = control.get("text").unwrap_or_default();
					let fg = color(control.get("text-color")).unwrap_or(Color32::WHITE);
					ui.painter().with_clip_rect(*rect).text(rect.left_center(), egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(font_size(control)), fg);
				}
				"BUTTON" => self.button(ui, control, *rect, bg),
				"INPUT" => {
					let text = self.inputs.entry(control.id.clone()).or_default();
					let id = ui.make_persistent_id(("input", &control.id));
					// a winset changed it
					let skin_text = control.get("text").unwrap_or_default();
					if text != skin_text {
						*text = skin_text.to_owned();
						cursor_to_end(ui.ctx(), id, text);
					}
					if self.focus_next == Some(id) {
						ui.memory_mut(|m| m.request_focus(id));
						self.focus_next = None;
					}
					if ui.memory(|m| m.has_focus(id)) {
						self.focused = Some(control.name());
						self.typing = Some(crate::keyboard::Typing { text: !text.is_empty(), passive: control.flag("no-command", false) || control.flag("multi-line", false) });
					}
					let completes = !control.flag("no-command", false) && control.get("command").is_none_or(str::is_empty) && !text.trim().is_empty() && !text.trim_start().contains(char::is_whitespace);
					if ui.memory(|m| m.has_focus(id)) && completes {
						let state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
						let at_end = state.cursor.char_range().is_some_and(|range| range.sorted_cursors()[1].index.0 == text.chars().count());
						if at_end && !text.trim().is_empty() {
							if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)) {
								let tabs = self.pages.verb_tabs.lock();
								if let Some(completed) = crate::completion::verb(text, tabs.iter().flat_map(|(_, verbs)| verbs.iter().cloned())) {
									*text = completed;
									cursor_to_end(ui.ctx(), id, text);
								}
							}
						}
					}
					let edit = ui.put(*rect, egui::TextEdit::singleline(text).id(id).lock_focus(completes).desired_width(rect.width()));
					let command = control.get("command").unwrap_or_default();
					let prompt = skin::input_prompt(command);
					let submitted = (edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))).then(|| std::mem::replace(text, prompt.to_owned()));
					if submitted.is_some() {
						cursor_to_end(ui.ctx(), id, text);
					}
					// before the command, which may winset this input itself
					if text != skin_text
						&& let Some(c) = self.pages.skin.lock().find_mut(&control.name())
					{
						c.props.insert("text".into(), text.clone());
					}
					if let Some(submitted) = submitted {
						let prefix = if command.starts_with('!') { "" } else { command };
						self.pages.command(&format!("{prefix}{submitted}"));
						edit.request_focus();
					}
				}
				"OUTPUT" => {
					let lines = self.pages.text.lock().get(&control.id).cloned().unwrap_or_default();
					ui.scope_builder(egui::UiBuilder::new().max_rect(*rect), |ui| {
						egui::ScrollArea::vertical().id_salt(&control.id).stick_to_bottom(true).show(ui, |ui| {
							for line in lines {
								ui.label(line);
							}
						});
					});
				}
				"CHILD" => self.splitter(ui, control, *rect),
				_ => {}
			}
		}
	}

	fn map_mouse(&mut self, ui: &egui::Ui, control: &skin::Control, response: &egui::Response) {
		let key = crate::map::key(control);
		let popups = !control.flag("right-click", false) && self.pages.interest.lock().popup_menus();
		if popups
			&& response.secondary_clicked()
			&& ui.input(|i| i.pointer.button_released(egui::PointerButton::Secondary))
			&& let Some(p) = ui.input(|i| i.pointer.latest_pos())
		{
			self.pages.open_menu(p, self.map.under(&key, p).into_iter().map(|t| (t.at, t.pick.app)).collect());
		}
		if self.menu.is_some() {
			self.verb_menu(ui.ctx(), response.layer_id);
			return;
		}
		let name = control.name();
		let ours = response.hovered() || response.dragged() || self.mouse.captured(&name);
		let hit = ui.input(|i| i.pointer.latest_pos()).filter(|_| ours).and_then(|p| self.map.hit(&key, p));
		if response.hovered() {
			let target = hit.as_ref().and_then(|h| h.target.as_ref());
			self.hover = Some(crate::status::Hover {
				from: name.clone(),
				atom: target.map_or(nc_connection::mouse::NULL, |t| t.at),
				link: target.and_then(|t| t.pick.link_id),
				text: hit.as_ref().and_then(|h| h.href.clone()).or_else(|| target.map(|t| t.name.clone())).unwrap_or_else(|| Arc::from("")),
			});
		}
		if mouse::owns_pointer(response) && ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary))
			&& let Some(href) = hit.as_ref().and_then(|h| h.href.as_ref())
		{
			self.pages.link(&control.name(), href);
		}
		let pages = self.pages.clone();
		let pointers = move |app: u32| pages.pointers.lock().get(&app).copied().unwrap_or_default();
		let interest = *self.pages.interest.lock();
		let client_pointer = *self.pages.client_pointer.lock();
		let pressed_here = mouse::owns_pointer(response);
		let (messages, pointer) = ui.input(|input| {
			self.mouse.update(mouse::Frame {
				hit,
				input,
				pressed_here,
				control: &name,
				interest,
				right_click: control.flag("right-click", false),
				pointers: &pointers,
				client_pointer,
			})
		});
		for message in messages {
			self.pages.mouse(message);
		}
		self.verb_menu(ui.ctx(), response.layer_id);
		if !response.hovered() {
			return;
		}
		match pointer {
			None => {}
			Some(mouse::Pointer::Builtin(n)) => ui.ctx().set_cursor_icon(mouse::cursor(n)),
			Some(mouse::Pointer::Icon(app)) => self.icon_cursor(ui.ctx(), app),
		}
	}

	fn prompts(&mut self, ctx: &egui::Context) {
		nc_tracy::zone!("UI::prompts");
		let replies: Vec<_> = self.pages.prompts.lock().iter_mut().filter_map(|p| p.ui(ctx)).collect();
		for reply in replies {
			self.pages.answer(reply);
		}
	}

	fn verb_menu(&mut self, ctx: &egui::Context, layer: egui::LayerId) {
		let fresh = self.pages.menu.lock().take();
		let open = fresh.is_some();
		if let Some(menu) = fresh {
			egui::Popup::close_id(ctx, egui::Id::unique(("verb-menu", self.menu_gen)));
			self.menu_gen += 1;
			self.menu = Some(menu);
		}
		let Some(menu) = self.menu.take() else { return };
		let id = egui::Id::unique(("verb-menu", self.menu_gen));
		let icons: Vec<Option<egui::TextureId>> = menu.targets.iter().map(|s| self.appearance_texture(ctx, s.app).map(|(t, _)| t.id())).collect();
		let chosen = std::cell::RefCell::new(None);
		egui::Popup::new(id, ctx.clone(), egui::PopupAnchor::Position(menu.at), layer)
			.kind(egui::PopupKind::Menu)
			.layout(egui::Layout::top_down_justified(egui::Align::Min))
			.style(|style: &mut egui::Style| {
				egui::containers::menu::menu_style(style);
				let visuals = &mut style.visuals;
				visuals.widgets.hovered.weak_bg_fill = visuals.selection.bg_fill;
				visuals.widgets.active.weak_bg_fill = visuals.selection.bg_fill.gamma_multiply(0.75);
				visuals.widgets.open.weak_bg_fill = visuals.selection.bg_fill;
			})
			.gap(0.0)
			.open_memory(open.then_some(egui::SetOpenCommand::Bool(true)))
			.show(|ui| {
				ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
				let verbs = |ui: &mut egui::Ui, entries: &[nc_connection::menu::Entry]| {
					for e in entries.iter().take(128) {
						if ui.button(&e.name).clicked() {
							*chosen.borrow_mut() = Some(e.call.clone());
							ui.close();
						}
					}
				};
				let entry = |ui: &mut egui::Ui, icon: Option<egui::TextureId>, label: String, contents: &dyn Fn(&mut egui::Ui)| {
					match icon {
						Some(t) => ui.menu_image_text_button(egui::Image::new((t, egui::vec2(24.0, 24.0))).fit_to_exact_size(egui::vec2(24.0, 24.0)), label, |ui| contents(ui)),
						None => ui.menu_button(label, |ui| contents(ui)),
					};
				};
				for (stack, icon) in menu.targets.iter().zip(&icons) {
					if let [entries] = stack.members.as_slice() {
						entry(ui, *icon, stack.name.clone(), &|ui| verbs(ui, entries));
						continue;
					}
					entry(ui, *icon, format!("{} ({})", stack.name, stack.members.len()), &|ui| {
						for (index, entries) in stack.members.iter().enumerate().take(64) {
							entry(ui, *icon, format!("{} #{}", stack.name, index + 1), &|ui| verbs(ui, entries));
						}
					});
				}
			});
		let chosen = chosen.into_inner();
		if let Some(call) = chosen {
			let _ = self.pages.sender.call(&call);
		}
		if egui::Popup::is_id_open(ctx, id) {
			self.menu = Some(menu);
		}
	}

	fn appearance_texture(&mut self, ctx: &egui::Context, app: u32) -> Option<&(egui::TextureHandle, [f32; 2])> {
		if !self.cursor_textures.contains_key(&app) {
			match self.map.cursors.lock().get(&app) {
				Some(c) => {
					let texture = ctx.load_texture(format!("cursor-{app}"), c.image.clone(), egui::TextureOptions::NEAREST);
					self.cursor_textures.insert(app, (texture, c.hotspot));
				}
				None => {
					if self.cursor_asked.insert(app) {
						let _ = self.map.feed.send(crate::map::Feed::Cursor(app));
					}
					return None;
				}
			}
		}
		self.cursor_textures.get(&app)
	}

	fn icon_cursor(&mut self, ctx: &egui::Context, app: u32) {
		let pos = ctx.pointer_latest_pos();
		let (Some((texture, hotspot)), Some(pos)) = (self.appearance_texture(ctx, app), pos) else { return };
		let ppp = ctx.pixels_per_point();
		let size = texture.size_vec2() / ppp;
		let corner = pos - egui::Vec2::from(*hotspot) / ppp;
		ctx.set_cursor_icon(egui::CursorIcon::None);
		let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("map-cursor"));
		let uv = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
		ctx.layer_painter(layer).image(texture.id(), Rect::from_min_size(corner, size), uv, Color32::WHITE);
	}

	// macros take their keys from a focused input before it can act on them, the way stock swallows the message
	fn claim(&mut self, ctx: &egui::Context) {
		use crate::keyboard::{Keypads, passes};
		self.claimed = None;
		let Some(typing) = self.typing.take() else { return };
		let bound = |name: &str, mods: egui::Modifiers| {
			let plain = egui::Modifiers { ctrl: false, alt: false, ..mods };
			["", "+REP", "+UP"].iter().any(|suffix| {
				let found = self.pages.macro_command(name, mods, suffix);
				!found.is_empty() && (name.chars().count() > 1 || found != self.pages.macro_command(name, plain, suffix))
			})
		};
		let mut taken = Vec::new();
		let mut pads = Keypads::get(ctx);
		ctx.input_mut(|i| {
			i.events.retain(|event| {
				let egui::Event::Key { key, physical_key, pressed, modifiers, .. } = event else { return true };
				let name = self.keyboard.name(*key, *physical_key, pads.take(*key, *physical_key, *pressed));
				let take = if *pressed { passes(&name, *modifiers, &typing) && bound(&name, *modifiers) } else { self.keyboard.holds(&name) };
				if take { taken.push(event.clone()); }
				!take
			});
			if taken.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::Space, pressed: true, .. })) {
				i.events.retain(|e| !matches!(e, egui::Event::Text(t) if t == " "));
			}
		});
		self.claimed = Some(taken);
	}

	fn keys(&mut self, ctx: &egui::Context, maps: &[egui::Id]) {
		nc_tracy::zone!("UI::keyboard and macros");
		let menu = self.menu.is_some();
		if menu && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
			egui::Popup::close_id(ctx, egui::Id::unique(("verb-menu", self.menu_gen)));
			self.menu = None;
		}
		let focus = ctx.memory(|m| m.focused());
		let free = focus.is_none_or(|id| maps.contains(&id));
		let claimed = self.claimed.take().filter(|_| !free);
		let pads = crate::keyboard::Keypads::get(ctx);
		let ours = ctx.input(|i| i.focused) && (free || claimed.is_some());
		let commands = if menu {
			ctx.input(|i| self.keyboard.sweep(i, pads))
		} else if ours {
			let pages = self.pages.clone();
			let lookup = move |key: &str, mods: egui::Modifiers, suffix: &str| pages.macro_command(key, mods, suffix);
			let ticks = *self.pages.ticks.lock();
			let mut out = if claimed.is_some() { self.keyboard.release_typed() } else { Vec::new() };
			out.extend(ctx.input(|i| self.keyboard.update(claimed.as_deref().unwrap_or(&i.events), i, &lookup, ticks, pads)));
			out
		} else {
			self.keyboard.release_all()
		};
		if let Some(next) = self.keyboard.repeating() {
			ctx.request_repaint_after(next.saturating_duration_since(std::time::Instant::now()));
		}
		for command in commands {
			self.pages.command(&command);
		}
	}

	fn hidden(&mut self, ctx: &egui::Context, main: (&str, Rect), docs: &BTreeMap<String, crate::game::Doc>, shown: &[(skin::Control, Rect)]) {
		nc_tracy::zone!("UI::hidden browsers");
		let ppp = ctx.pixels_per_point();
		for (id, doc) in docs.iter().filter(|(id, d)| d.popup.is_none() && !shown.iter().any(|(c, _)| &c.id == *id)) {
			let rect = {
				let skin = self.pages.skin.lock();
				skin.find(id).and_then(|c| {
					let window = if c.window == main.0 {
						Some(main.1)
					} else {
						let parent = skin.find(&c.window);
						parent.filter(|w| !w.flag("is-visible", false)).and_then(|w| resting(w, ppp))
							.or_else(|| self.pages.placed.lock().get(&c.window).copied())
							.or_else(|| parent.and_then(|w| resting(w, ppp)))
					};
					window.map(|w| skin.place(c, w)).or_else(|| skin::pair(c.get("size"), 'x').map(|[w, h]| Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h) / ppp)))
				})
			}
			.unwrap_or(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 480.0) / ppp));
			if let Some(browser) = self.browser(id) {
				browser.open(&doc.file, doc.revision);
				browser.place(ctx, rect);
			}
		}
	}

	fn button(&mut self, ui: &mut egui::Ui, control: &skin::Control, rect: Rect, bg: Option<Color32>) {
		let disabled = control.flag("is-disabled", false);
		let sense = if disabled { egui::Sense::hover() } else { egui::Sense::click() };
		let response = ui.interact(rect, egui::Id::unique(("button", &control.id)), sense);
		let visuals = ui.style().interact_selectable(&response, control.flag("is-checked", false));
		let fill = bg.unwrap_or(ui.visuals().widgets.inactive.bg_fill);
		let painter = ui.painter().with_clip_rect(rect);
		painter.rect_filled(rect, 0.0, if response.hovered() && !disabled { fill.gamma_multiply(1.3) } else { fill });
		painter.rect_stroke(rect, 0.0, visuals.bg_stroke, egui::StrokeKind::Inside);
		if let Some(texture) = control.get("image").filter(|i| !i.is_empty()).and_then(|i| self.skin_image(ui.ctx(), i, disabled)) {
			let size = texture.size_vec2() / ui.ctx().pixels_per_point();
			painter.image(texture.id(), Rect::from_center_size(rect.center(), size), Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
		}
		let fg = if disabled { ui.visuals().widgets.noninteractive.fg_stroke.color.gamma_multiply(0.5) } else { color(control.get("text-color")).unwrap_or(visuals.text_color()) };
		let mut job = egui::text::LayoutJob::single_section(control.get("text").unwrap_or_default().to_owned(), egui::TextFormat::simple(egui::FontId::proportional(font_size(control)), fg));
		job.wrap.max_width = rect.width() - 4.0;
		job.halign = egui::Align::Center;
		let galley = ui.fonts_mut(|f| f.layout_job(job));
		painter.galley(rect.center() - egui::vec2(0.0, galley.size().y / 2.0), galley, fg);
		if !response.clicked() {
			return;
		}
		// before the command, which often reads is-checked back
		self.pages.skin.lock().press(&control.name());
		if let Some(command) = control.get("command").filter(|c| !c.is_empty()) {
			self.pages.command(&self.pages.expand(command, Some(&control.name()), &|_| None));
		}
	}

	fn splitter(&mut self, ui: &mut egui::Ui, control: &skin::Control, rect: Rect) {
		let (bar, fitted) = {
			let skin = self.pages.skin.lock();
			let Some(bar) = skin.splitter_rect(&control.id, rect) else { return };
			(bar, skin.fitted(&control.id))
		};
		let vertical = control.flag("is-vert", false);
		let sense = if fitted { egui::Sense::hover() } else { egui::Sense::drag() };
		let response = ui.interact(bar, egui::Id::unique(("splitter", &control.id)), sense);
		let active = !fitted && (response.hovered() || response.dragged());
		let bg = color(control.get("background-color")).unwrap_or(ui.visuals().panel_fill);
		ui.painter().rect_filled(bar, 0.0, bg);
		let line = if active { Color32::from_gray(110) } else { Color32::from_gray(38) };
		let (a, b) = if vertical { (bar.center_top(), bar.center_bottom()) } else { (bar.left_center(), bar.right_center()) };
		ui.painter().line_segment([a, b], Stroke::new(1.0, line));
		if active {
			ui.ctx().set_cursor_icon(if vertical { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::ResizeVertical });
		}
		if response.dragged() {
			self.dragging = Some(control.id.clone());
			if let Some(at) = response.interact_pointer_pos() {
				self.pages.skin.lock().set_splitter(&control.id, rect, at);
			}
		} else if self.dragging.as_deref() == Some(&control.id) {
			self.dragging = None;
		}
	}

	fn popups(&mut self, ctx: &egui::Context, docs: &BTreeMap<String, crate::game::Doc>, maps: &mut Vec<egui::Id>) {
		nc_tracy::zone!("UI::browser popups");
		self.pages.scale.store(ctx.pixels_per_point().to_bits(), std::sync::atomic::Ordering::Relaxed);
		let icon = if cfg!(feature = "debug") { self.icon(ctx) } else { None };
		let animation = self.animation;
		self.animations.begin();
		self.open_popups.retain(|id| docs.get(id).is_some_and(|d| d.popup.is_some()));
		for (id, doc) in docs {
			let Some(popup) = &doc.popup else { continue };
			let window = self.pages.skin.lock().find(id).cloned();
			let get = |key: &str| window.as_ref().and_then(|w| w.get(key).map(str::to_owned));
			let titlebar = window.as_ref().is_none_or(|w| w.flag("titlebar", true));
			let can_close = window.as_ref().is_none_or(|w| w.flag("can-close", true));
			let can_resize = window.as_ref().is_none_or(|w| w.flag("can-resize", true));
			let scale = ctx.pixels_per_point();
			if let Some(size) = get("size").filter(|s| self.applied.get(&(id.clone(), "size")) != Some(s)) {
				if let Some([w, h]) = skin::pair(Some(&size), 'x') {
					self.sizes.insert(id.clone(), egui::vec2(w.round(), h.round()) / scale);
				}
				self.applied.insert((id.clone(), "size"), size);
			}
			if get("is-visible").is_some_and(|v| matches!(v.as_str(), "false" | "0")) {
				let content = *self.sizes.entry(id.clone()).or_insert(egui::Vec2::from(popup.size));
				let frame = content + egui::vec2(0.0, if titlebar { BAR } else { 0.0 });
				let at = skin::pair(get("pos").as_deref(), ',').map_or(ctx.content_rect().center() - frame / 2.0, |[x, y]| egui::pos2(x, y) / scale);
				let rect = Rect::from_min_size(at + inset(titlebar), content);
				if let Some(browser) = self.browser(id) {
					browser.open(&doc.file, doc.revision);
					browser.place(ctx, rect);
				}
				self.pages.placed.lock().insert(id.clone(), rect);
				self.pages.frames.lock().insert(id.clone(), Rect::from_min_size(at, frame));
				self.open_popups.remove(id);
				continue;
			}
			let mut moved = None;
			if let Some(pos) = get("pos").filter(|s| self.applied.get(&(id.clone(), "pos")) != Some(s)) {
				moved = skin::pair(Some(&pos), ',').map(|[x, y]| egui::pos2(x.round(), y.round()) / scale);
				self.applied.insert((id.clone(), "pos"), pos);
			}
			let (mut close, mut drag) = (false, egui::Vec2::ZERO);
			// debug builds bar titlebar=0 windows too, above where the window reports itself
			let ghost = if !titlebar && icon.is_some() && self.webview_bar { egui::vec2(0.0, BAR) } else { egui::Vec2::ZERO };
			let barred = titlebar || ghost != egui::Vec2::ZERO;
			let debugging = barred && self.debugging.contains(id);
			let port = self.debug_port;
			let bar_height = if barred { BAR } else { 0.0 };
			let content = *self.sizes.entry(id.clone()).or_insert(egui::Vec2::from(popup.size));
			let size = content + egui::vec2(if debugging { DEBUG_WIDTH } else { 0.0 }, bar_height);
			let page = self.browsers.get(id).map(|b| b.view.title()).filter(|t| !t.is_empty()).unwrap_or_else(|| id.clone());
			let title = popup.title.clone().unwrap_or(page);
			let mut window = egui::Window::new(&title)
				.id(egui::Id::unique(("popup", id)))
				.title_bar(false)
				.movable(false)
				.frame(chrome(titlebar))
				.fixed_size(size + chrome(titlebar).total_margin().sum())
				.constrain_to(ctx.content_rect())
				.default_pos(ctx.content_rect().center() - size / 2.0);
			if let Some(at) = moved {
				window = window.current_pos(at - ghost);
			}
			let amount = self.animations.opening(id, animation);
			let shown = window.show(ctx, |ui| {
					if animation.opening == Opening::Fade {
						ui.multiply_opacity(amount);
					}
					ui.spacing_mut().item_spacing.y = 0.0;
					if barred {
						let bar = title_bar(ui, &title, can_close && titlebar, icon);
						(close, drag) = (bar.close, bar.drag);
						if bar.debug && !self.debugging.remove(id) {
							self.debugging.insert(id.clone());
						}
					}
					if debugging && let Some(browser) = self.browsers.get(id) {
						let script = self.scripts.entry(id.clone()).or_insert_with(|| DEFAULT_SCRIPT.into());
						egui::Panel::right(egui::Id::unique(("popup-debug-panel", id)))
							.exact_size(DEBUG_WIDTH)
							.show(ui, |ui| debug_ui(ui, browser, &self.pages, script, port));
					}
					let rect = Rect::from_min_size(ui.cursor().min, content);
					let browser_id = egui::Id::unique(("browser", id));
					let asked = get("focus").is_some_and(|v| matches!(v.as_str(), "true" | "1"));
					let interactive = ui.is_enabled() && !ui.is_sizing_pass();
					let focus = interactive && (self.open_popups.insert(id.clone()) || asked);
					if let Some(browser) = self.browser(id) {
						browser.open(&doc.file, doc.revision);
						browser.show(ui, rect, browser_id, focus);
					}
					if interactive && asked && let Some(c) = self.pages.skin.lock().find_mut(id) {
						c.props.remove("focus");
					}
					if ui.memory(|m| m.has_focus(browser_id)) {
						self.focused = Some(self.pages.skin.lock().find(id).map_or_else(|| id.clone(), skin::Control::name));
					}
					let children: Vec<(skin::Control, Rect)> = self
						.pages
						.skin
						.lock()
						.controls
						.iter()
						.filter(|c| c.window == *id && c.id != *id && !matches!(c.kind(), "MACRO" | "MENU" | "MAIN" | "BROWSER") && c.visible())
						.map(|c| {
							let at = egui::Vec2::from(skin::pair(c.get("pos"), ',').unwrap_or_default()) / scale;
							let size = egui::Vec2::from(skin::pair(c.get("size"), 'x').unwrap_or_default()) / scale;
							(c.clone(), Rect::from_min_size(rect.min + at, size))
						})
						.collect();
					if !children.is_empty() {
						ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| self.controls(ui, &children, docs, maps));
					}
					ui.allocate_rect(rect, egui::Sense::hover());
					if can_resize {
						let grip = Rect::from_min_size(rect.max - egui::vec2(12.0, 12.0), egui::vec2(12.0, 12.0));
						let drag = ui.interact(grip, egui::Id::unique(("popup-grip", id)), egui::Sense::drag());
						if drag.hovered() || drag.dragged() {
							ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
						}
						if drag.dragged() {
							let resized = (content + drag.drag_delta()).max(egui::vec2(120.0, 80.0));
							self.sizes.insert(id.clone(), resized);
						}
					}
					rect
				});
			if let Some(shown) = &shown {
				let textures = self.browsers.get(id).and_then(Browser::texture).into_iter().collect();
				self.animations.drawn(ctx, id, &shown.response, textures, amount, animation);
			}
			if let Some(shown) = shown
				&& let Some(rect) = shown.inner
			{
				self.pages.placed.lock().insert(id.clone(), rect);
				self.moved(id, shown.response.rect.translate(ghost), drag, scale);
			}
			if close {
				if let Some(w) = self.pages.skin.lock().find_mut(id) {
					w.props.insert("is-visible".into(), "false".into());
				}
				if let Some(command) = get("on-close").filter(|c| !c.is_empty()) {
					self.pages.command(&command);
				}
			}
		}
		self.animations.finish(ctx, animation);
		let docs = self.pages.docs.lock();
		let skin = self.pages.skin.lock();
		self.browsers.retain(|id, _| docs.contains_key(id) || skin.find(id).is_some());
	}

	// a bar drag lands as a pos change, applied next frame like a server winset
	fn moved(&mut self, id: &str, frame: Rect, drag: egui::Vec2, scale: f32) {
		self.pages.frames.lock().insert(id.to_owned(), frame);
		if drag == egui::Vec2::ZERO {
			return;
		}
		let at = (frame.min + drag).to_vec2() * scale;
		if let Some(c) = self.pages.skin.lock().find_mut(id) {
			c.props.insert("pos".into(), format!("{},{}", at.x.round(), at.y.round()));
		}
	}

	fn calls(&mut self) {
		for (id, browser) in &mut self.browsers {
			browser.settle();
			let options = self.pages.options.lock();
			let bits = options.get("").copied().unwrap_or(0) | options.get(id).copied().unwrap_or(0);
			drop(options);
			if browser.view.options() != bits {
				browser.view.set_options(bits);
			}
		}
		// a page still loading keeps its calls: its scripts can be up and talking to the server long before
		// load end (tgui waits on a github.io iframe), so the replies arrive before it counts as loaded
		self.pages.calls.lock().retain(|(control, function, text)| {
			let Some(b) = self.browsers.get(control) else { return false };
			if !b.view.loaded() {
				return true;
			}
			b.view.call(function, text);
			false
		});
	}
}
