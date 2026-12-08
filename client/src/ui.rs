use eframe::egui::{self, Color32, CornerRadius, Stroke, Vec2};
use nc_connection::session::Status;

use crate::{
	app::App,
	game::Pages,
	settings::{Settings, Theme},
	skin::{Skin, menu_label},
};

pub fn fonts(ctx: &egui::Context) {
	let mut fonts = egui::FontDefinitions::default();
	let mut fallback = vec![("noto-emoji".to_owned(), egui::FontData::from_static(include_bytes!("../ui/NotoEmoji.ttf")))];
	let mut files: Vec<_> = crate::fonts::dir().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.path()).collect();
	files.sort();
	let mut budget = 64usize << 20;
	for path in files.iter().filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ttf") || e.eq_ignore_ascii_case("otf"))) {
		let Ok(bytes) = std::fs::read(path) else { continue };
		let Some(left) = budget.checked_sub(bytes.len()) else { continue };
		budget = left;
		fallback.push((path.to_string_lossy().into_owned(), egui::FontData::from_owned(bytes)));
	}
	for (name, data) in fallback {
		fonts.font_data.insert(name.clone(), std::sync::Arc::new(data));
		for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
			fonts.families.entry(family).or_default().push(name.clone());
		}
	}
	ctx.set_fonts(fonts);
}

pub fn style(ctx: &egui::Context, settings: &Settings) {
	ctx.set_zoom_factor(settings.ui_scale);
	let mut style = (*ctx.global_style()).clone();
	style.visuals = match settings.theme {
		Theme::Dark => dark(),
		Theme::Light => egui::Visuals::light(),
	};
	style.visuals.window_corner_radius = CornerRadius::ZERO;
	style.visuals.menu_corner_radius = CornerRadius::ZERO;
	for widget in [
		&mut style.visuals.widgets.noninteractive,
		&mut style.visuals.widgets.inactive,
		&mut style.visuals.widgets.hovered,
		&mut style.visuals.widgets.active,
		&mut style.visuals.widgets.open,
	] {
		widget.corner_radius = CornerRadius::ZERO;
	}
	style.spacing.item_spacing = Vec2::new(5.0, 3.0);
	style.spacing.button_padding = Vec2::new(7.0, 3.0);
	style.spacing.interact_size.y = 22.0;
	style.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
	style.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
	ctx.set_global_style(style);
}

fn dark() -> egui::Visuals {
	let mut v = egui::Visuals::dark();
	let text = Color32::from_rgb(177, 195, 215);
	let border = Stroke::new(1.0, Color32::from_rgb(62, 62, 62));
	v.override_text_color = Some(text);
	v.panel_fill = Color32::from_rgb(20, 20, 20);
	v.window_fill = Color32::from_rgb(26, 26, 26);
	v.extreme_bg_color = Color32::from_rgb(16, 16, 16);
	v.selection.bg_fill = Color32::from_rgb(49, 54, 59);
	v.selection.stroke = Stroke::new(1.0, text);
	v.widgets.noninteractive.bg_stroke = border;
	v.widgets.inactive.bg_fill = Color32::from_rgb(39, 39, 39);
	v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
	v.widgets.inactive.bg_stroke = border;
	v.widgets.hovered.bg_fill = Color32::from_rgb(54, 54, 54);
	v.widgets.hovered.weak_bg_fill = Color32::from_rgb(36, 36, 36);
	v.widgets.hovered.bg_stroke = border;
	v.widgets.active.bg_fill = Color32::from_rgb(59, 59, 59);
	v.widgets.active.bg_stroke = border;
	v
}

pub fn version() -> String {
	crate::build_info::current().to_string()
}

pub fn top_bar(app: &mut App, ui: &mut egui::Ui) {
	nc_tracy::zone!("UI::top bar");
	let ctx = ui.ctx().clone();
	egui::Panel::top("menu").show(ui, |ui| {
		egui::MenuBar::new().ui(ui, |ui| {
			ui.menu_button("Client", |ui| {
				if ui.button("Settings").clicked() {
					app.windows.client_settings = true;
				}
				if ui.button("Connection Information").clicked() {
					app.windows.connection = true;
				}
				ui.separator();
				if ui.add_enabled(app.joined, egui::Button::new("Reconnect")).clicked() {
					app.reconnect();
				}
				if ui.add_enabled(app.session.is_some() || app.screen.is_some(), egui::Button::new("Disconnect")).clicked() {
					app.disconnect();
				}
				if ui.button("Close Game").clicked() {
					ctx.send_viewport_cmd(egui::ViewportCommand::Close);
				}
			});
			ui.menu_button("Game", |ui| {
				if ui.button("Settings").clicked() {
					app.windows.game_settings = true;
				}
			});
			#[cfg(feature = "debug")]
			ui.menu_button("Debug", |ui| {
				if ui.button("egui style").clicked() { app.windows.debug_style = true; ui.close(); }
				if ui.button("egui memory").clicked() { app.windows.debug_memory = true; ui.close(); }
				if let Some(screen) = &mut app.screen {
					if ui.button("WebView debugger").clicked() { screen.debug_window = true; ui.close(); }
					if ui.button("Save render snapshot to /tmp").clicked() {
						let _ = screen.map.feed.send(crate::map::Feed::Snapshot);
						ui.close();
					}
				}
				ui.separator();
				#[cfg(feature = "tracy")]
				if ui.checkbox(&mut app.frame_capture.enabled, "Tracy frame images")
					.on_hover_text("Capture the composed window, including chat, into a connected local Tracy session. Up to 10 thumbnails/sec; asynchronous capture adds GPU/readback overhead. Off by default; not saved.")
					.changed() { ctx.request_repaint(); }
				if ui.checkbox(&mut app.settings.webview_devtools, "WebView remote debugging (loopback)").changed() {
					app.settings.save();
				}
			});
			ui.menu_button("Help", |ui| {
				if ui.button("About NightmareCatcher").clicked() {
					app.windows.about = true;
				}
			});
			if app.joined && let Some(pages) = app.screen.as_ref().map(|s| s.pages.clone()) {
				ui.separator();
				game_menu(ui, &pages);
			}
		});
	});
}

// the menu the game's skin gives its main window (File, Help, ...)
fn game_menu(ui: &mut egui::Ui, pages: &Pages) {
	let mut skin = pages.skin.lock();
	let Some(menu) = skin.default_window().and_then(|w| w.get("menu")).filter(|m| !m.is_empty()).map(str::to_owned) else { return };
	let mut clicked = None;
	menu_items(ui, &skin, &menu, None, 0, &mut clicked);
	let Some(i) = clicked else { return };
	skin.press_at(i);
	let item = &skin.controls[i];
	let (command, own) = (item.get("command").unwrap_or_default().to_owned(), item.id.clone());
	// the lock has to go first: expanding [[...]] and running .winset both lock the skin again
	drop(skin);
	if !command.is_empty() {
		pages.command(&pages.expand(&command, Some(own.as_str()).filter(|id| !id.is_empty()), &|_| None));
	}
}

fn menu_items(ui: &mut egui::Ui, skin: &Skin, menu: &str, parent: Option<usize>, depth: u8, clicked: &mut Option<usize>) {
	for i in skin.menu_children(menu, parent.map(|p| &skin.controls[p])) {
		let item = &skin.controls[i];
		let name = item.get("name").unwrap_or_default();
		if name.is_empty() {
			if parent.is_some() {
				ui.separator();
			}
			continue;
		}
		let (label, shortcut) = menu_label(name);
		// a category that points back at itself would recurse forever
		if depth < 8 && !skin.menu_children(menu, Some(item)).is_empty() {
			ui.menu_button(label, |ui| menu_items(ui, skin, menu, Some(i), depth + 1, clicked));
			continue;
		}
		let mut button = egui::Button::new(label).selected(item.flag("is-checked", false));
		if !shortcut.is_empty() {
			button = button.shortcut_text(shortcut);
		}
		if ui.add_enabled(!item.flag("is-disabled", false), button).clicked() {
			*clicked = Some(i);
			ui.close();
		}
	}
}

pub fn status_bar(app: &mut App, ui: &mut egui::Ui) {
	nc_tracy::zone!("UI::status bar");
	egui::Panel::bottom("status").show(ui, |ui| {
		ui.horizontal(|ui| match &app.status {
			Status::Disconnected => {
				ui.label("Disconnected");
			}
			Status::Connecting(step) => {
				ui.spinner();
				ui.label(format!("{step}..."));
				if let Some((fraction, text)) = app.screen.as_ref().and_then(|s| s.pages.downloads.lock().clone()) {
					ui.add(egui::ProgressBar::new(fraction).desired_width(200.0).text(text));
				}
			}
			Status::Connected => {
				ui.label("Connected");
			}
		});
	});
}
