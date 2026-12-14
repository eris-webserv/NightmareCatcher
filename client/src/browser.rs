use std::sync::Arc;

use eframe::egui::{self, Color32, Event, Key, PointerButton, Rect, TextureHandle, TextureOptions};
use nc_webview::{CursorType, EventFlags, Host, KeyEvent, KeyEventType, MouseButtonType, MouseEvent, WebView};

pub struct Browser {
	pub view: WebView,
	texture: Option<TextureHandle>,
	requested_size: [usize; 2],
	painted_size: [usize; 2],
	popup: Option<TextureHandle>,
	gpu: Option<crate::dmabuf::Gpu>,
	cursor: Option<(TextureHandle, u64, [f32; 2], f32)>,
	held: HeldKeys,
	revision: Option<u64>,
	buttons: u8,
	last_move: Option<([i32; 2], u32, bool)>,
	wheel_remainder: egui::Vec2,
	last: (f64, egui::Pos2, u8, i32),
	focused: bool,
	shown: bool,
	visible: bool,
	popup_open: bool,
	find: Option<String>,
}

#[derive(Debug, PartialEq)]
enum Shortcut {
	Zoom(i32),
	Refresh { bypass_cache: bool },
	DevTools,
}

fn shortcut(options: u32, key: Key, modifiers: egui::Modifiers) -> Option<Shortcut> {
	use nc_webview::{OPT_DEVTOOLS, OPT_REFRESH, OPT_ZOOM};
	let command = modifiers.command && !modifiers.alt;
	match key {
		Key::Plus | Key::Equals if command && options & OPT_ZOOM != 0 => Some(Shortcut::Zoom(1)),
		Key::Minus if command && options & OPT_ZOOM != 0 => Some(Shortcut::Zoom(-1)),
		Key::Num0 if command && options & OPT_ZOOM != 0 => Some(Shortcut::Zoom(0)),
		Key::R if command && options & OPT_REFRESH != 0 => Some(Shortcut::Refresh { bypass_cache: modifiers.shift }),
		Key::F5 if !modifiers.alt && options & OPT_REFRESH != 0 => Some(Shortcut::Refresh { bypass_cache: modifiers.shift || command }),
		Key::F12 if options & OPT_DEVTOOLS != 0 => Some(Shortcut::DevTools),
		_ => None,
	}
}

// the release lands wherever focus went (alt-tab), so give the page its keyups first
type HeldKeys = std::collections::BTreeMap<(i32, i32), KeyEvent>;

fn refocus(view: &WebView, held: &mut HeldKeys, focused: bool) {
	for (_, mut event) in std::mem::take(held) {
		event.type_ = KeyEventType::KEYUP;
		event.modifiers &= EventFlags::EVENTFLAG_IS_KEY_PAD.0 as u32 | EventFlags::EVENTFLAG_NUM_LOCK_ON.0 as u32;
		view.key(&event);
	}
	view.focus(focused);
}

const MENU_PASTE: i32 = 114;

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
	key_flags(input.modifiers) | button_flags(input)
}

fn button_flags(input: &egui::InputState) -> u32 {
	let p = &input.pointer;
	event_flags([
		(p.button_down(PointerButton::Primary), EventFlags::EVENTFLAG_LEFT_MOUSE_BUTTON),
		(p.button_down(PointerButton::Secondary), EventFlags::EVENTFLAG_RIGHT_MOUSE_BUTTON),
		(p.button_down(PointerButton::Middle), EventFlags::EVENTFLAG_MIDDLE_MOUSE_BUTTON),
	])
}

fn key_flags(m: egui::Modifiers) -> u32 {
	event_flags([
		(m.shift, EventFlags::EVENTFLAG_SHIFT_DOWN),
		(m.ctrl, EventFlags::EVENTFLAG_CONTROL_DOWN),
		(m.alt, EventFlags::EVENTFLAG_ALT_DOWN),
		(m.mac_cmd, EventFlags::EVENTFLAG_COMMAND_DOWN),
	])
}

fn event_flags<const N: usize>(flags: [(bool, EventFlags); N]) -> u32 {
	flags
	.into_iter()
	.filter(|(on, _)| *on)
	// cef's flag enums are i32 on windows and u32 on linux
	.fold(0, |all, (_, f)| all | f.0 as u32)
}

impl Browser {
	pub fn new(name: &str, doc: &crate::game::Doc, options: u32, host: Arc<dyn Host>, fps: u32, background: u32, factory: Option<&crate::dmabuf::Factory>, request_paint: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
		let gpu = factory.filter(|_| cfg!(any(target_os = "linux", windows, target_os = "macos"))).map(|factory| crate::dmabuf::Gpu::new(factory, request_paint.clone()));
		let view = WebView::new(name, &doc.file, options, host, fps, background, gpu.as_ref().map(crate::dmabuf::Gpu::sink), request_paint)?;
		Ok(Self { view, texture: None, requested_size: [0; 2], painted_size: [0; 2], popup: None, gpu, cursor: None, held: Default::default(), revision: Some(doc.revision), buttons: 0, last_move: None, wheel_remainder: egui::Vec2::ZERO, last: Default::default(), focused: false, shown: false, visible: false, popup_open: false, find: None })
	}

	// a page hidden or closed while focused never sees the blur, and tgui only lets go of the
	// keys it relayed to the game on blur
	pub fn settle(&mut self) {
		self.visible = std::mem::take(&mut self.shown);
		if self.visible { return; }
		self.close_find();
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
		if self.revision != Some(revision) {
			self.last_move = None;
			self.close_find();
			self.view.open(file);
			self.revision = Some(revision);
		}
	}

	// browse(null) unloads the document but keeps the browsing context.
	// Simply hiding the control must leave the page running.
	pub fn blank(&mut self) {
		if self.revision.take().is_some() {
			self.close_find();
			self.view.blank();
		} else {
			self.view.tick();
		}
	}

	pub fn place(&mut self, ctx: &egui::Context, rect: Rect) {
		nc_tracy::zone!("Browser::place and tick");
		let screen = ctx.input(|i| i.viewport().monitor_size.unwrap_or(i.viewport_rect().size()));
		let size = [rect.width().ceil().max(1.0) as i32, rect.height().ceil().max(1.0) as i32];
		let scale = ctx.pixels_per_point();
		self.requested_size = size.map(|n| (n as f32 * scale.max(1.0)).ceil() as usize);
		self.view.resize(
			size,
			scale,
			[rect.min.x.round() as i32, rect.min.y.round() as i32],
			[screen.x.round() as i32, screen.y.round() as i32],
		);
		self.view.tick();
	}

	pub fn prepare_paint(&mut self, ctx: &egui::Context) -> bool {
		self.visible && self.update_paint(ctx, false)
	}

	fn update_paint(&mut self, ctx: &egui::Context, layout: bool) -> bool {
		let size = self.requested_size;
		// Cached meshes can only use a replacement texture of the same dimensions.
		let publish = layout || self.painted_size == size;
		let cpu_ready = self.view.paint_ready(size);
		if let Some(gpu) = &mut self.gpu {
			if !cpu_ready {
				let ready = gpu.prepare_view(size, publish);
				if ready {
					if publish { self.painted_size = size; } else { ctx.request_repaint(); }
				}
				return (self.popup_open && gpu.prepare_popup()) || (ready && publish);
			}
			if !layout {
				ctx.request_repaint();
				return false;
			}
			// chromium lost gpu compositing and cef is sending bitmaps now
			eprintln!("[webview] CEF fell back to CPU frames");
			self.gpu = None;
		}
		let mut changed = false;
		if cpu_ready && !publish {
			ctx.request_repaint();
		} else if cpu_ready {
			self.view.take_paint(size, |paint, [x0, y0, x1, y1]| {
				nc_tracy::zone!("Browser::CPU paint upload");
				let pixels: &[Color32] = bytemuck::cast_slice(&paint.rgba);
				self.painted_size = size;
				let Some(texture) = &mut self.texture else {
					self.texture = Some(ctx.load_texture("webview", egui::ColorImage::new(size, pixels.to_vec()), TextureOptions::LINEAR));
					changed = true;
					return;
				};
				if texture.size() != paint.size {
					texture.set(egui::ColorImage::new(paint.size, pixels.to_vec()), TextureOptions::LINEAR);
					changed = true;
					return;
				}
				let (x1, y1) = (x1.min(paint.size[0]), y1.min(paint.size[1]));
				if x0 >= x1 || y0 >= y1 {
					return;
				}
				let width = paint.size[0];
				let mut region = Vec::with_capacity((x1 - x0) * (y1 - y0));
				for y in y0..y1 {
					region.extend_from_slice(&pixels[y * width + x0..y * width + x1]);
				}
				let image = egui::ColorImage::new([x1 - x0, y1 - y0], region);
				texture.set_partial([x0, y0], image, TextureOptions::LINEAR);
				changed = true;
			});
		}
		if let Some(texture) = &mut self.popup {
			self.view.popup(|popup| {
				if let Some(popup) = popup && std::mem::take(&mut popup.fresh) {
					texture.set(egui::ColorImage::new(popup.size, bytemuck::cast_slice(&popup.rgba).to_vec()), TextureOptions::LINEAR);
					changed = true;
				}
			});
		}
		changed
	}

	pub fn show(&mut self, ui: &mut egui::Ui, rect: Rect, id: egui::Id, focus: bool) {
		nc_tracy::zone!("Browser::show");
		let ctx = ui.ctx().clone();
		self.place(&ctx, rect);
		self.update_paint(&ctx, true);
		let blank = |name| ctx.load_texture(name, egui::ColorImage::filled([1, 1], Color32::TRANSPARENT), TextureOptions::LINEAR);
		let response = ui.interact(rect, id, egui::Sense::click_and_drag());
		if focus { response.request_focus(); }
		let uv = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
		let page = self.gpu.as_mut().map(crate::dmabuf::Gpu::view).or_else(|| self.texture.as_ref().map(TextureHandle::id));
		if let Some(page) = page {
			let painted_rect = if self.painted_size == self.requested_size { rect } else {
				let [w, h] = self.painted_size.map(|n| n as f32 / ctx.pixels_per_point().max(1.0));
				Rect::from_min_size(rect.min, egui::vec2(w, h))
			};
			ui.painter().with_clip_rect(rect).image(page, painted_rect, uv, Color32::WHITE);
		}
		let at = self.view.popup(|popup| {
			let popup = popup?;
			let [x, y, w, h] = popup.rect.map(|v| v as f32);
			Some(Rect::from_min_size(rect.min + egui::vec2(x, y), egui::vec2(w, h)))
		});
		self.popup_open = at.is_some();
		if !self.popup_open {
			self.popup = None;
		}
		let layer = match &mut self.gpu {
			Some(gpu) => gpu.popup(at.is_some()),
			None => self.popup_open.then(|| self.popup.get_or_insert_with(|| blank("webview-popup")).id()),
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
		if ui.is_enabled() && !ui.is_sizing_pass() {
			self.shortcuts(&ctx, &response);
			self.find_bar(&ctx, rect, &response);
			self.input(ui, rect, &response, over);
		}
	}

	fn shortcuts(&mut self, ctx: &egui::Context, page: &egui::Response) {
		if !page.has_focus() && !ctx.memory(|m| m.has_focus(page.id.with("find"))) { return; }
		let options = self.view.options();
		let mut actions = Vec::new();
		ctx.input_mut(|i| i.events.retain(|event| {
			let Event::Key { key, modifiers, pressed, repeat, .. } = event else { return true };
			let Some(action) = shortcut(options, *key, *modifiers) else { return true };
			if *pressed && (!repeat || matches!(action, Shortcut::Zoom(_))) {
				actions.push(action);
			}
			false
		}));
		for action in actions {
			match action {
				Shortcut::Zoom(step) => self.view.zoom(step),
				Shortcut::Refresh { bypass_cache } => {
					self.close_find();
					page.request_focus();
					self.view.refresh(bypass_cache);
				}
				Shortcut::DevTools => self.view.devtools(None),
			}
		}
	}

	fn close_find(&mut self) {
		if self.find.take().is_some() {
			self.view.find("", true);
		}
	}

	fn find_bar(&mut self, ctx: &egui::Context, rect: Rect, page: &egui::Response) {
		let field = page.id.with("find");
		let editing = ctx.memory(|m| m.has_focus(field));
		if self.view.options() & nc_webview::OPT_FIND == 0 {
			self.close_find();
			if editing { page.request_focus(); }
			return;
		}
		let focused = editing || page.has_focus();
		let open = focused && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::F));
		if open {
			let text = self.find.get_or_insert_default();
			let mut state = egui::TextEdit::load_state(ctx, field).unwrap_or_default();
			state.cursor.set_char_range(Some(egui::text::CCursorRange::select_all_str(text)));
			egui::TextEdit::store_state(ctx, field, state);
		}
		let Some(text) = &mut self.find else { return };
		let mut close = focused && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
		let mut step = ctx.input_mut(|i| {
			let enter = editing && i.consume_key(egui::Modifiers::NONE, Key::Enter);
			(enter || focused && i.consume_key(egui::Modifiers::NONE, Key::F3)).then_some(!i.modifiers.shift)
		});
		egui::Area::new(page.id.with("find-bar")).order(egui::Order::Foreground)
			.pivot(egui::Align2::RIGHT_TOP).fixed_pos(rect.right_top()).movable(false).show(ctx, |ui| {
				egui::Frame::popup(ui.style()).show(ui, |ui| {
					ui.horizontal(|ui| {
						let width = (rect.width() - 155.0).clamp(70.0, 190.0);
						let input = ui.add(egui::TextEdit::singleline(text).id(field).hint_text("Find in page").desired_width(width));
						if input.has_focus() {
							ctx.memory_mut(|m| m.set_focus_lock_filter(field, egui::EventFilter { escape: true, horizontal_arrows: true, ..Default::default() }));
						}
						if input.changed() { self.view.find(text, true); }
						let (active, count) = self.view.matches();
						if !text.is_empty() { ui.label(format!("{active}/{count}")); }
						if ui.button("↑").on_hover_text("Previous (Shift+Enter)").clicked() { step = Some(false); }
						if ui.button("↓").on_hover_text("Next (Enter)").clicked() { step = Some(true); }
						close |= ui.button("×").on_hover_text("Close (Esc)").clicked();
					});
				});
			});
		if close {
			self.close_find();
			page.request_focus();
		} else if open || step.is_some() {
			if let Some(forward) = step { self.view.find(text, forward); }
			ctx.memory_mut(|m| m.request_focus(field));
		}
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
							Some(item) if ui.add_enabled(item.enabled, egui::Button::new(&item.label).frame_when_inactive(false)).clicked() => pick = Some(item.id),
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
		// a hosted clipboard is only filled at paste time, so egui fetches it and hands it over
		if choice == Some(MENU_PASTE) && nc_webview::clipboard::hosted() {
			self.view.pick(None);
			ctx.memory_mut(|m| m.request_focus(id));
			ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
			ctx.request_repaint();
		} else {
			self.view.pick(choice);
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
						let Event::MouseWheel { unit, delta, modifiers, .. } = entry else { continue };
						let wheel = MouseEvent { modifiers: key_flags(*modifiers) | button_flags(input), ..event };
						let scroll = match unit {
							egui::MouseWheelUnit::Line => *delta * if cfg!(target_os = "windows") { 120.0 } else { 100.0 },
							egui::MouseWheelUnit::Point => *delta,
							egui::MouseWheelUnit::Page => *delta * rect.size(),
						} + self.wheel_remainder;
						let (x, y) = (scroll.x as i32, scroll.y as i32);
						self.wheel_remainder = scroll - egui::vec2(x as f32, y as f32);
						if x != 0 || y != 0 {
							view.wheel(&wheel, x, y);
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
		let focused = response.has_focus();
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
		let mut pads = crate::keyboard::Keypads::get(ui.ctx());
		for event in events {
			match event {
				Event::Text(text) if !command => self.chars(&text, mods),
				Event::Paste(text) => view.paste(&text),
				Event::Key { key, physical_key, pressed, mut modifiers, .. } => {
					let pad = pads.take(key, physical_key, pressed);
					if modifiers.command && matches!(key, Key::C | Key::X | Key::V) {
						continue;
					}
					if let Some(code) = pad.map_or_else(|| crate::keyboard::key_code(key, physical_key), |pad| pad.code(key)) {
						let native = pad.map_or_else(|| crate::keyboard::native_code(physical_key.unwrap_or(key)), |pad| pad.native());
						let character = crate::keyboard::event_char(key, native);
						match key {
							Key::ControlLeft | Key::ControlRight => modifiers.ctrl = pressed,
							Key::ShiftLeft | Key::ShiftRight => modifiers.shift = pressed,
							Key::AltLeft | Key::AltRight => modifiers.alt = pressed,
							Key::SuperLeft | Key::SuperRight => modifiers.mac_cmd = pressed,
							_ => {}
						}
						let flags = key_flags(modifiers) | event_flags([
							(pad.is_some(), EventFlags::EVENTFLAG_IS_KEY_PAD),
							(pad.is_some_and(|pad| pad.digit(key)), EventFlags::EVENTFLAG_NUM_LOCK_ON),
						]);
						let mut event = KeyEvent {
							type_: KeyEventType::RAWKEYDOWN, windows_key_code: code, native_key_code: native,
							character, unmodified_character: character, modifiers: flags, ..Default::default()
						};
						let id = (native, if native == 0 && !cfg!(target_os = "macos") { code } else { 0 });
						if pressed {
							self.held.insert(id, event.clone());
						} else {
							self.held.remove(&id);
							event.type_ = KeyEventType::KEYUP;
						}
						view.key(&event);
						if pressed && key == Key::Enter {
							self.chars("\r", mods);
						}
					}
				}
				Event::Copy => view.copy(),
				Event::Cut => view.cut(),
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

#[test]
fn browser_shortcuts_follow_options() {
	use egui::Modifiers;
	use nc_webview::{OPT_REFRESH, OPT_ZOOM};
	for (key, step) in [(Key::Plus, 1), (Key::Equals, 1), (Key::Minus, -1), (Key::Num0, 0)] {
		assert_eq!(shortcut(OPT_ZOOM, key, Modifiers::COMMAND), Some(Shortcut::Zoom(step)));
		assert_eq!(shortcut(OPT_REFRESH, key, Modifiers::COMMAND), None);
		assert_eq!(shortcut(OPT_ZOOM, key, Modifiers::NONE), None);
	}
	assert_eq!(shortcut(OPT_REFRESH, Key::F5, Modifiers::NONE), Some(Shortcut::Refresh { bypass_cache: false }));
	assert_eq!(shortcut(OPT_REFRESH, Key::R, Modifiers::COMMAND), Some(Shortcut::Refresh { bypass_cache: false }));
	assert_eq!(shortcut(OPT_REFRESH, Key::R, Modifiers::NONE), None);
	assert_eq!(shortcut(OPT_ZOOM, Key::R, Modifiers::COMMAND), None);
	assert_eq!(shortcut(0, Key::F5, Modifiers::NONE), None);
}
