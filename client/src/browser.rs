use std::sync::Arc;

use eframe::egui::{self, Color32, Event, Key, PointerButton, Rect, TextureHandle, TextureOptions};
use nc_webview::{CursorType, EventFlags, Host, KeyEvent, KeyEventType, MouseButtonType, MouseEvent, WebView};

pub struct Browser {
	pub view: WebView,
	texture: Option<TextureHandle>,
	popup: Option<TextureHandle>,
	gpu: Option<crate::dmabuf::Gpu>,
	cursor: Option<(TextureHandle, u64, [f32; 2], f32)>,
	held: std::collections::BTreeMap<i32, i32>,
	pub revision: u64,
	opened: bool,
	buttons: u8,
	last_move: Option<([i32; 2], u32, bool)>,
	wheel_remainder: egui::Vec2,
	last: (f64, egui::Pos2, u8, i32),
	focused: bool,
	shown: bool,
}

// the release lands wherever focus went (alt-tab), so give the page its keyups first
fn refocus(view: &WebView, held: &mut std::collections::BTreeMap<i32, i32>, focused: bool) {
	for (windows_key_code, native_key_code) in std::mem::take(held) {
		let character = crate::keyboard::native_char(native_key_code);
		view.key(&KeyEvent { type_: KeyEventType::KEYUP, windows_key_code, native_key_code, character, unmodified_character: character, ..Default::default() });
	}
	view.focus(focused);
}

fn wayland() -> bool {
	cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
}

fn paste(view: &WebView, text: &str) {
	if wayland() {
		view.insert_text(text);
	} else {
		view.paste();
	}
}

const MENU_CUT: i32 = 112;
const MENU_COPY: i32 = 113;
const MENU_PASTE: i32 = 114;

fn copy(ctx: &egui::Context, view: &WebView, cut: bool) {
	match (wayland(), cut) {
		(false, true) => view.cut(),
		(false, false) => view.copy(),
		(true, _) => {
			let text = view.selection();
			if text.is_empty() {
				return;
			}
			ctx.copy_text(text);
			if cut {
				view.cut();
			}
		}
	}
}

fn icon(cursor: CursorType) -> egui::CursorIcon {
	use egui::CursorIcon as I;
	match cursor {
		CursorType::HAND => I::PointingHand,
		CursorType::IBEAM => I::Text,
		CursorType::VERTICALTEXT => I::VerticalText,
		CursorType::CROSS => I::Crosshair,
		CursorType::WAIT => I::Wait,
		CursorType::PROGRESS => I::Progress,
		CursorType::HELP => I::Help,
		CursorType::MOVE => I::Move,
		CursorType::CELL => I::Cell,
		CursorType::CONTEXTMENU => I::ContextMenu,
		CursorType::ALIAS => I::Alias,
		CursorType::COPY => I::Copy,
		CursorType::NODROP => I::NoDrop,
		CursorType::NOTALLOWED => I::NotAllowed,
		CursorType::NONE => I::None,
		CursorType::ZOOMIN => I::ZoomIn,
		CursorType::ZOOMOUT => I::ZoomOut,
		CursorType::GRAB => I::Grab,
		CursorType::GRABBING => I::Grabbing,
		CursorType::EASTRESIZE => I::ResizeEast,
		CursorType::WESTRESIZE => I::ResizeWest,
		CursorType::NORTHRESIZE => I::ResizeNorth,
		CursorType::SOUTHRESIZE => I::ResizeSouth,
		CursorType::NORTHEASTRESIZE => I::ResizeNorthEast,
		CursorType::NORTHWESTRESIZE => I::ResizeNorthWest,
		CursorType::SOUTHEASTRESIZE => I::ResizeSouthEast,
		CursorType::SOUTHWESTRESIZE => I::ResizeSouthWest,
		CursorType::NORTHSOUTHRESIZE => I::ResizeVertical,
		CursorType::EASTWESTRESIZE => I::ResizeHorizontal,
		CursorType::NORTHEASTSOUTHWESTRESIZE => I::ResizeNeSw,
		CursorType::NORTHWESTSOUTHEASTRESIZE => I::ResizeNwSe,
		CursorType::COLUMNRESIZE => I::ResizeColumn,
		CursorType::ROWRESIZE => I::ResizeRow,
		CursorType::MIDDLEPANNING | CursorType::MIDDLE_PANNING_VERTICAL | CursorType::MIDDLE_PANNING_HORIZONTAL => I::AllScroll,
		_ => I::Default,
	}
}

fn flags(input: &egui::InputState) -> u32 {
	let m = input.modifiers;
	let p = &input.pointer;
	[
		(m.shift, EventFlags::EVENTFLAG_SHIFT_DOWN),
		(m.ctrl, EventFlags::EVENTFLAG_CONTROL_DOWN),
		(m.alt, EventFlags::EVENTFLAG_ALT_DOWN),
		(m.mac_cmd, EventFlags::EVENTFLAG_COMMAND_DOWN),
		(p.button_down(PointerButton::Primary), EventFlags::EVENTFLAG_LEFT_MOUSE_BUTTON),
		(p.button_down(PointerButton::Secondary), EventFlags::EVENTFLAG_RIGHT_MOUSE_BUTTON),
		(p.button_down(PointerButton::Middle), EventFlags::EVENTFLAG_MIDDLE_MOUSE_BUTTON),
	]
	.into_iter()
	.filter(|(on, _)| *on)
	// cef's flag enums are i32 on windows and u32 on linux
	.fold(0, |all, (_, f)| all | f.0 as u32)
}

impl Browser {
	pub fn new(name: &str, host: Arc<dyn Host>, fps: u32, background: u32, factory: Option<&crate::dmabuf::Factory>) -> Result<Self, String> {
		let gpu = factory.filter(|_| cfg!(any(target_os = "linux", windows, target_os = "macos"))).map(crate::dmabuf::Gpu::new);
		let view = WebView::new(name, host, fps, background, gpu.as_ref().map(crate::dmabuf::Gpu::sink))?;
		Ok(Self { view, texture: None, popup: None, gpu, cursor: None, held: Default::default(), revision: 0, opened: false, buttons: 0, last_move: None, wheel_remainder: egui::Vec2::ZERO, last: Default::default(), focused: false, shown: false })
	}

	// a page hidden or closed while focused never sees the blur, and tgui only lets go of the
	// keys it relayed to the game on blur
	pub fn settle(&mut self) {
		if std::mem::take(&mut self.shown) { return; }
		if self.focused {
			refocus(&self.view, &mut self.held, false);
			self.focused = false;
		}
	}

	pub fn gpu_failed(&self) -> Option<String> { self.gpu.as_ref().and_then(|gpu| gpu.failed(self.view.loaded())) }

	pub fn texture(&self) -> Option<TextureHandle> {
		self.texture.clone()
	}

	pub fn open(&mut self, file: &str, revision: u64) {
		if self.revision != revision || !self.opened {
			self.last_move = None;
			self.view.open(file);
			self.opened = true;
			self.revision = revision;
		}
	}

	pub fn place(&self, ctx: &egui::Context, rect: Rect) {
		nc_tracy::zone!("Browser::place and tick");
		let screen = ctx.input(|i| i.viewport().monitor_size.unwrap_or(i.viewport_rect().size()));
		self.view.resize(
			[rect.width().ceil().max(1.0) as i32, rect.height().ceil().max(1.0) as i32],
			ctx.pixels_per_point(),
			[rect.min.x.round() as i32, rect.min.y.round() as i32],
			[screen.x.round() as i32, screen.y.round() as i32],
		);
		self.view.tick();
	}

	pub fn show(&mut self, ui: &mut egui::Ui, rect: Rect, id: egui::Id) {
		nc_tracy::zone!("Browser::show");
		let ctx = ui.ctx().clone();
		self.place(&ctx, rect);
		self.view.take_paint(|paint, [x0, y0, x1, y1]| {
			nc_tracy::zone!("Browser::CPU paint upload");
			let (x1, y1) = (x1.min(paint.size[0]), y1.min(paint.size[1]));
			if x0 >= x1 || y0 >= y1 {
				return;
			}
			if self.texture.as_ref().is_none_or(|t| t.size() != paint.size) {
				let blank = egui::ColorImage::filled(paint.size, Color32::TRANSPARENT);
				self.texture = Some(ctx.load_texture("webview", blank, TextureOptions::LINEAR));
			}
			let width = paint.size[0];
			let pixels: &[Color32] = bytemuck::cast_slice(&paint.rgba);
			let mut region = Vec::with_capacity((x1 - x0) * (y1 - y0));
			for y in y0..y1 {
				region.extend_from_slice(&pixels[y * width + x0..y * width + x1]);
			}
			let image = egui::ColorImage::new([x1 - x0, y1 - y0], region);
			if let Some(texture) = &mut self.texture {
				texture.set_partial([x0, y0], image, TextureOptions::LINEAR);
			}
		});
		let response = ui.interact(rect, id, egui::Sense::click_and_drag());
		let uv = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
		let page = match &mut self.gpu {
			Some(gpu) => gpu.view(),
			None => self.texture.as_ref().map(|t| (t.id(), t.size().map(|v| v as u32))),
		};
		if let Some((texture, _)) = page {
			ui.painter().with_clip_rect(rect).image(texture, rect, uv, Color32::WHITE);
		}
		let gpu = self.gpu.is_some();
		let at = self.view.popup(|popup| {
			let popup = popup?;
			if !gpu && std::mem::take(&mut popup.fresh) {
				let image = egui::ColorImage::new(popup.size, bytemuck::cast_slice(&popup.rgba).to_vec());
				match &mut self.popup {
					Some(texture) => texture.set(image, TextureOptions::LINEAR),
					None => self.popup = Some(ctx.load_texture("webview-popup", image, TextureOptions::LINEAR)),
				}
			}
			let [x, y, w, h] = popup.rect.map(|v| v as f32);
			Some(Rect::from_min_size(rect.min + egui::vec2(x, y), egui::vec2(w, h)))
		});
		if at.is_none() {
			self.popup = None;
		}
		let layer = match &mut self.gpu {
			Some(gpu) => gpu.popup(at.is_some()),
			None => self.popup.as_ref().map(TextureHandle::id),
		};
		let over = at.zip(layer).map(|(at, texture)| {
			let area = egui::Area::new(id.with("popup")).order(egui::Order::Foreground).fixed_pos(at.min).constrain(false).sense(egui::Sense::CLICK | egui::Sense::DRAG);
			area.show(&ctx, |ui| {
				ui.painter().image(texture, at, uv, Color32::WHITE);
				ui.allocate_space(at.size());
			})
			.response
		});
		let hovered = response.hovered() || over.as_ref().is_some_and(|o| o.hovered());
		if hovered {
			match self.view.cursor() {
				CursorType::CUSTOM => self.custom_cursor(&ctx),
				cursor => ctx.set_cursor_icon(icon(cursor)),
			}
			let tip = self.view.tooltip();
			if !tip.is_empty() {
				egui::Tooltip::always_open(ctx.clone(), response.layer_id, response.id, egui::PopupAnchor::Pointer).show(|ui| ui.label(tip));
			}
		}
		self.menu(&ctx, rect, id);
		self.input(ui, rect, &response, over);
	}

	// css url() cursors: no os cursor can take an image through egui, so draw it like map icon cursors
	fn custom_cursor(&mut self, ctx: &egui::Context) {
		let known = self.cursor.as_ref().map(|c| c.1);
		let fresh = self.view.custom_cursor(|c| {
			(Some(c.serial) != known).then(|| (egui::ColorImage::new(c.size, bytemuck::cast_slice(&c.rgba).to_vec()), c.serial, c.hotspot, c.scale))
		});
		if let Some(Some((image, serial, hotspot, scale))) = fresh {
			self.cursor = Some((ctx.load_texture("webview-cursor", image, TextureOptions::NEAREST), serial, hotspot, scale));
		}
		let (Some((texture, _, hotspot, scale)), Some(pos)) = (&self.cursor, ctx.pointer_latest_pos()) else { return };
		ctx.set_cursor_icon(egui::CursorIcon::None);
		let corner = pos - egui::Vec2::from(*hotspot) / *scale;
		let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("webview-cursor"));
		let uv = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
		ctx.layer_painter(layer).image(texture.id(), Rect::from_min_size(corner, texture.size_vec2() / *scale), uv, Color32::WHITE);
	}

	fn menu(&self, ctx: &egui::Context, rect: Rect, id: egui::Id) {
		let picked = self.view.menu(|menu| {
			let at = rect.min + egui::vec2(menu.at[0] as f32, menu.at[1] as f32);
			let shown = egui::Area::new(id.with("menu")).order(egui::Order::Foreground).fixed_pos(at).show(ctx, |ui| {
				egui::Frame::menu(ui.style()).show(ui, |ui| {
					ui.set_min_width(140.0);
					let mut pick = None;
					for item in &menu.items {
						match item {
							Some(item) if ui.add_enabled(item.enabled, egui::Button::new(&item.label).frame(false)).clicked() => pick = Some(item.id),
							Some(_) => {}
							None => {
								ui.separator();
							}
						}
					}
					pick
				})
				.inner
			});
			let away = ctx.input(|i| i.key_pressed(Key::Escape) || i.pointer.any_pressed() && !shown.response.contains_pointer());
			shown.inner.map(Some).or(away.then_some(None))
		});
		let Some(choice) = picked.flatten() else { return };
		if !wayland() {
			self.view.pick(choice);
			return;
		}
		match choice {
			Some(MENU_CUT) => {
				self.view.pick(None);
				copy(ctx, &self.view, true);
			}
			Some(MENU_COPY) => {
				self.view.pick(None);
				copy(ctx, &self.view, false);
			}
			Some(MENU_PASTE) => {
				self.view.pick(None);
				ctx.memory_mut(|m| m.request_focus(id));
				ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
				ctx.request_repaint();
			}
			_ => self.view.pick(choice),
		}
	}

	fn input(&mut self, ui: &mut egui::Ui, rect: Rect, response: &egui::Response, over: Option<egui::Response>) {
		let view = &self.view;
		let hovered = response.hovered() || over.as_ref().is_some_and(|o| o.hovered());
		if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
			let event = MouseEvent { x: (pos.x - rect.min.x) as i32, y: (pos.y - rect.min.y) as i32, modifiers: ui.input(flags) };
			let movement = ([event.x, event.y], event.modifiers, !hovered && self.buttons == 0);
			if self.last_move != Some(movement) {
				view.mouse_move(&event, movement.2);
				self.last_move = Some(movement);
			}
			let buttons = [(PointerButton::Primary, MouseButtonType::LEFT), (PointerButton::Secondary, MouseButtonType::RIGHT), (PointerButton::Middle, MouseButtonType::MIDDLE)];
			for (bit, (button, cef)) in buttons.into_iter().enumerate() {
				let flag = 1 << bit;
				let on = response.is_pointer_button_down_on() || response.clicked_by(button) || over.as_ref().is_some_and(|o| o.is_pointer_button_down_on());
				if on && ui.input(|i| i.pointer.button_pressed(button)) {
					let now = ui.input(|i| i.time);
					let (then, at, was, count) = self.last;
					let clicks = if was == flag && now - then < 0.5 && at.distance(pos) <= 4.0 { count + 1 } else { 1 };
					self.last = (now, pos, flag, clicks);
					self.buttons |= flag;
					response.request_focus();
					view.mouse_click(&event, cef, false, clicks);
				}
				if self.buttons & flag != 0 && !ui.input(|i| i.pointer.button_down(button)) {
					self.buttons &= !flag;
					view.mouse_click(&event, cef, true, self.last.3);
				}
			}
			if hovered {
				ui.input(|input| {
					for entry in &input.events {
						let Event::MouseWheel { unit, delta, .. } = entry else { continue };
						let scroll = match unit {
							egui::MouseWheelUnit::Line => *delta * if cfg!(target_os = "windows") { 120.0 } else { 100.0 },
							egui::MouseWheelUnit::Point => *delta,
							egui::MouseWheelUnit::Page => *delta * rect.size(),
						} + self.wheel_remainder;
						let (x, y) = (scroll.x as i32, scroll.y as i32);
						self.wheel_remainder = scroll - egui::vec2(x as f32, y as f32);
						if x != 0 || y != 0 {
							view.wheel(&event, x, y);
						}
					}
				});
			} else {
				self.wheel_remainder = egui::Vec2::ZERO;
			}
		} else {
			if let Some(([x, y], modifiers, false)) = self.last_move.take() {
				view.mouse_move(&MouseEvent { x, y, modifiers }, true);
			}
			if self.buttons != 0 {
				self.buttons = 0;
				view.release();
			}
		}
		self.shown = true;
		let focused = response.has_focus() && ui.input(|i| i.focused);
		// a brand new popup can take focus before cef has made its browser, so hold off until there's one to tell
		if focused != self.focused && view.ready() {
			refocus(view, &mut self.held, focused);
			self.focused = focused;
		}
		if !focused {
			return;
		}
		let filter = egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
		ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));
		let (events, mods) = ui.input(|i| (i.events.clone(), flags(i)));
		let command = ui.input(|i| i.modifiers.command);
		for event in events {
			match event {
				Event::Text(text) if !command => self.chars(&text, mods),
				Event::Paste(text) => paste(view, &text),
				Event::Key { key, physical_key, pressed, modifiers, .. } => {
					if modifiers.command && matches!(key, Key::C | Key::X | Key::V) {
						continue;
					}
					if modifiers.command && matches!(key, Key::Plus | Key::Equals | Key::Minus | Key::Num0) {
						if pressed && view.options() & 8 != 0 {
							view.zoom(match key {
								Key::Num0 => 0,
								Key::Minus => -1,
								_ => 1,
							});
						}
						continue;
					}
					if key == Key::F12 && view.options() & 1 != 0 {
						if pressed {
							view.devtools(None);
						}
						continue;
					}
					if let Some(code) = crate::keyboard::key_code(key, physical_key) {
						let kind = if pressed { KeyEventType::RAWKEYDOWN } else { KeyEventType::KEYUP };
						let native_key_code = crate::keyboard::native_code(physical_key.unwrap_or(key));
						let character = crate::keyboard::native_char(native_key_code);
						view.key(&KeyEvent { type_: kind, windows_key_code: code, native_key_code, character, unmodified_character: character, modifiers: mods, ..Default::default() });
						if pressed {
							self.held.insert(code, native_key_code);
						} else {
							self.held.remove(&code);
						}
						if pressed && key == Key::Enter {
							self.chars("\r", mods);
						}
					}
				}
				Event::Copy => copy(ui.ctx(), view, false),
				Event::Cut => copy(ui.ctx(), view, true),
				_ => {}
			}
		}
	}

	fn chars(&self, text: &str, mods: u32) {
		for c in text.encode_utf16() {
			self.view.key(&KeyEvent {
				type_: KeyEventType::CHAR,
				character: c,
				unmodified_character: c,
				windows_key_code: i32::from(c),
				modifiers: mods,
				..Default::default()
			});
		}
	}
}
