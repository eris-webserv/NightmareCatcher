use std::{
	sync::atomic::Ordering,
	time::{Duration, Instant},
};

use eframe::egui;

use crate::{
	animation::{Closing, Opening},
	app::App,
	settings::{Backend, Theme},
	ui,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum GameTab {
	#[default]
	Rendering,
	WebViews,
	Networking,
}

#[derive(Default)]
pub struct Windows {
	pub client_settings: bool,
	pub game_settings: bool,
	pub connection: bool,
	pub about: bool,
	#[cfg(feature = "debug")]
	pub debug_style: bool,
	#[cfg(feature = "debug")]
	pub debug_memory: bool,
	pub boot: (Backend, bool),
	game_tab: GameTab,
	rates: Rates,
}

#[derive(Default)]
struct Rates {
	at: Option<(Instant, u64, u64)>,
	up: f64,
	down: f64,
}

fn bytes(n: f64) -> String {
	match n {
		n if n >= 1048576.0 => format!("{:.1} MiB", n / 1048576.0),
		n if n >= 1024.0 => format!("{:.1} KiB", n / 1024.0),
		n => format!("{n:.0} B"),
	}
}

fn pick<T: Copy + PartialEq>(ui: &mut egui::Ui, id: &str, value: &mut T, all: &[(T, &str)]) {
	let current = all.iter().find(|(v, _)| v == value).map_or("", |(_, name)| *name);
	egui::ComboBox::from_id_salt(id).selected_text(current).show_ui(ui, |ui| {
		for &(v, name) in all {
			ui.selectable_value(value, v, name);
		}
	});
}

pub fn show(app: &mut App, ctx: &egui::Context) {
	nc_tracy::zone!("UI::windows");
	client_settings(app, ctx);
	game_settings(app, ctx);
	connection(app, ctx, Instant::now());
	about(app, ctx);
	#[cfg(feature = "debug")]
	{
		egui::Window::new("egui style").open(&mut app.windows.debug_style).show(ctx, |ui| ctx.style_ui(ui, egui::Theme::Dark));
		egui::Window::new("egui memory").open(&mut app.windows.debug_memory).show(ctx, |ui| ctx.memory_ui(ui));
	}
}

fn client_settings(app: &mut App, ctx: &egui::Context) {
	let before = app.settings.clone();
	let s = &mut app.settings;
	egui::Window::new("Client Settings").open(&mut app.windows.client_settings).resizable(false).show(ctx, |ui| {
		egui::Grid::new("client-settings").num_columns(2).show(ui, |ui| {
			ui.label("Theme");
			ui.horizontal(|ui| {
				ui.selectable_value(&mut s.theme, Theme::Dark, "Dark");
				ui.selectable_value(&mut s.theme, Theme::Light, "Light");
			});
			ui.end_row();
			ui.label("UI size");
			ui.add(egui::Slider::new(&mut s.ui_scale, 0.75..=2.0).step_by(0.05).fixed_decimals(2));
			ui.end_row();
		});
	});
	if *s != before {
		ui::style(ctx, s);
		s.save();
	}
}

fn game_settings(app: &mut App, ctx: &egui::Context) {
	let before = app.settings.clone();
	let (s, tab, boot) = (&mut app.settings, &mut app.windows.game_tab, app.windows.boot);
	egui::Window::new("Game Settings").open(&mut app.windows.game_settings).resizable(false).show(ctx, |ui| {
		ui.horizontal(|ui| {
			ui.selectable_value(tab, GameTab::Rendering, "Rendering");
			ui.selectable_value(tab, GameTab::WebViews, "WebViews");
			ui.selectable_value(tab, GameTab::Networking, "Networking");
		});
		ui.separator();
		egui::Grid::new("game-settings").num_columns(2).show(ui, |ui| match tab {
			GameTab::Rendering => {
				// mac only has Metal, which Auto already picks
				if !cfg!(target_os = "macos") {
					ui.label("Graphics API");
					pick(ui, "backend", &mut s.backend, &Backend::ALL.iter().map(|&b| (b, b.name())).collect::<Vec<_>>());
					ui.end_row();
				}
				ui.label("Frame rate cap");
				ui.add(egui::Slider::new(&mut s.fps_cap, 0..=360).custom_formatter(|v, _| if v == 0.0 { "None".into() } else { format!("{v}") }));
				ui.end_row();
				ui.label("Show FPS");
				ui.checkbox(&mut s.show_fps, "");
				ui.end_row();
				ui.label("VSync");
				ui.checkbox(&mut s.vsync, "");
				ui.end_row();
				if (s.backend, s.vsync) != boot {
					ui.label("");
					ui.colored_label(ui.visuals().warn_fg_color, "Restart to apply.");
					ui.end_row();
				}
				ui.label("Auto-fit game viewport");
				ui.checkbox(&mut s.fit_viewport, "");
				ui.end_row();
			}
			GameTab::WebViews => {
				if cfg!(any(target_os = "linux", windows, target_os = "macos")) {
					ui.label("Compositing Method").on_hover_text("Applies on the next join.");
					pick(ui, "compositing", &mut s.compositing, &crate::settings::Compositing::ALL);
					ui.end_row();
				}
				ui.label("Frame rate");
				ui.add(egui::Slider::new(&mut s.webview_fps, 10..=240));
				ui.end_row();
				if cfg!(feature = "debug") {
					ui.label("Show titlebar on barless WebViews");
					ui.checkbox(&mut s.webview_bar, "");
				}
				ui.end_row();
				ui.label("Open animation");
				pick(ui, "open-animation", &mut s.animation.opening, &Opening::ALL);
				ui.end_row();
				ui.label("Close animation");
				pick(ui, "close-animation", &mut s.animation.closing, &Closing::ALL);
				ui.end_row();
				ui.label("Animation length");
				let animated = s.animation.opening != Opening::None || s.animation.closing != Closing::None;
				ui.add_enabled(animated, egui::Slider::new(&mut s.animation.duration_ms, 50..=500).suffix(" ms"));
				ui.end_row();
			}
			GameTab::Networking => {
				ui.label("Cache server assets");
				ui.checkbox(&mut s.cache_assets, "").on_hover_text("Keeps downloaded resources between sessions. Applies on the next join.");
				ui.end_row();
				ui.label("Full preload");
				ui.checkbox(&mut s.full_preload, "").on_hover_text("Downloads every resource on join instead of as needed. Applies on the next join.");
				ui.end_row();
			}
		});
	});
	if *s != before {
		s.save();
	}
}

fn connection(app: &mut App, ctx: &egui::Context, now: Instant) {
	let Some(session) = &app.session else {
		app.windows.rates = Rates::default();
		if app.windows.connection {
			egui::Window::new("Connection Information").open(&mut app.windows.connection).show(ctx, |ui| ui.label("Not connected."));
		}
		return;
	};
	let (up, down) = (session.traffic.up.load(Ordering::Relaxed), session.traffic.down.load(Ordering::Relaxed));
	let rates = &mut app.windows.rates;
	match rates.at {
		Some((at, u, d)) if now - at >= Duration::from_secs(1) => {
			let secs = (now - at).as_secs_f64();
			(rates.up, rates.down) = (up.saturating_sub(u) as f64 / secs, down.saturating_sub(d) as f64 / secs);
			rates.at = Some((now, up, down));
		}
		None => rates.at = Some((now, up, down)),
		_ => {}
	}
	let (rate_up, rate_down) = (rates.up, rates.down);
	egui::Window::new("Connection Information").open(&mut app.windows.connection).resizable(false).show(ctx, |ui| {
		egui::Grid::new("connection").num_columns(2).show(ui, |ui| {
			let info = &session.info;
			for (label, value) in [
				("Server", info.address.to_string()),
				("Signed in as", info.name.clone()),
				("Computer ID", info.computer_id.to_string()),
				("Up", format!("{}/s ({} total)", bytes(rate_up), bytes(up as f64))),
				("Down", format!("{}/s ({} total)", bytes(rate_down), bytes(down as f64))),
			] {
				ui.label(label);
				ui.label(value);
				ui.end_row();
			}
		});
	});
}

fn about(app: &mut App, ctx: &egui::Context) {
	egui::Window::new("About NightmareCatcher").open(&mut app.windows.about).resizable(false).show(ctx, |ui| {
		ui.heading("NightmareCatcher");
		ui.monospace(ui::version());
		ui.add_space(6.0);
		ui.colored_label(egui::Color32::YELLOW, "Warning: You are playing with a Reference Client (variant 2) build. Expect many bugs.");
		if cfg!(feature = "debug") {
			ui.colored_label(egui::Color32::YELLOW, "Warning: You are playing with a Debug build.");
		}
	});
}
