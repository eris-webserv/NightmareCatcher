use std::{
	net::{SocketAddr, ToSocketAddrs},
	sync::{Arc, mpsc},
	time::{Duration, Instant},
};

use eframe::egui;
use nc_connection::{
	resources::Resources,
	session::{Event, Session, Status},
};
use nc_launch::Credentials;

use crate::{game, screen::Screen, settings::Settings, ui, window_icon::{self, WindowIcon}, windows::Windows};

pub enum Note {
	Status(Status),
	Closed(Option<String>),
	Reboot,
}

const REBOOT_WAIT: Duration = Duration::from_secs(120);

pub struct App {
	pub settings: Settings,
	pub credentials: Option<Arc<Credentials>>,
	pub address: String,
	pub session: Option<Session>,
	pub screen: Option<Screen>,
	pub status: Status,
	pub error: Option<String>,
	pub windows: Windows,
	pub joined: bool,
	rebooting: Option<Instant>,
	retry: Option<Instant>,
	guest: bool,
	notes: mpsc::Receiver<Note>,
	ctx: egui::Context,
	_cef: nc_webview::Runtime,
	srgb: bool,
	device: Option<crate::map::Device>,
	state: Option<eframe::egui_wgpu::RenderState>,
	pacer: crate::pacing::Pacer,
	title: String,
	icon: WindowIcon,
	#[cfg(feature = "tracy")]
	pub frame_capture: crate::frame_capture::Capture,
}

impl App {
	pub fn new(
		cc: &eframe::CreationContext,
		settings: Settings,
		address: Option<SocketAddr>,
		credentials: Option<Credentials>,
		cef: nc_webview::Runtime,
	) -> Self {
		ui::fonts(&cc.egui_ctx);
		// egui eats ctrl+q (quit) and ctrl+plus/minus (zoom) by default; those belong to macros and pages
		cc.egui_ctx.options_mut(|o| {
			o.quit_shortcuts.clear();
			o.zoom_with_keyboard = false;
		});
		ui::style(&cc.egui_ctx, &settings);
		let srgb = cc.wgpu_render_state.as_ref().is_some_and(|state| state.target_format.is_srgb());
		let device = cc.wgpu_render_state.as_ref().map(crate::map::install);
		let (_, notes) = mpsc::channel();
		let mut windows = Windows::default();
		windows.boot = (settings.backend, settings.vsync);
		let mut app = Self {
			address: address.map(|a| a.to_string()).unwrap_or_default(),
			credentials: credentials.map(Arc::new),
			settings,
			session: None,
			screen: None,
			status: Status::Disconnected,
			error: None,
			windows,
			joined: false,
			rebooting: None,
			retry: None,
			guest: false,
			notes,
			ctx: cc.egui_ctx.clone(),
			_cef: cef,
			srgb,
			device,
			state: cc.wgpu_render_state.clone(),
			pacer: Default::default(),
			title: "NightmareCatcher".to_owned(),
			icon: WindowIcon::default(),
			#[cfg(feature = "tracy")]
			frame_capture: Default::default(),
		};
		if address.is_some() {
			app.connect(app.credentials.is_none());
		}
		app
	}

	pub fn connect(&mut self, guest: bool) {
		let address = match self.address.trim().trim_start_matches("byond://").trim_end_matches('/').to_socket_addrs().map(|mut a| a.next()) {
			Ok(Some(address)) => address,
			Ok(None) => return self.error = Some("Bad server address".to_owned()),
			Err(error) => return self.error = Some(format!("Bad server address: {error}")),
		};
		self.disconnect();
		self.error = None;
		self.guest = guest;
		let credentials = self.credentials.as_ref().filter(|_| !guest).map(|c| if c.address == address { c.clone() } else { Arc::new(c.rebound(address)) });
		let (notify, notes) = mpsc::channel();
		self.notes = notes;
		let ctx = self.ctx.clone();
		let (messages, inbox) = mpsc::channel();
		let to_world = messages.clone();
		let session = Session::start(address, credentials, move |event| {
			let note = match event {
				Event::Status(status) => Note::Status(status),
				Event::Closed(error) => Note::Closed(error),
				Event::Reboot => Note::Reboot,
				Event::Hello => {
					let _ = messages.send(game::Input::Hello);
					return;
				}
				Event::Message(message) => {
					let _ = messages.send(game::Input::Message(message));
					return;
				}
				Event::Flush => {
					let _ = messages.send(game::Input::Flush);
					return;
				}
			};
			let _ = notify.send(note);
			ctx.request_repaint();
		});
		let dirs = directories_next::ProjectDirs::from("", "", "NightmareCatcher");
		let storage = dirs.as_ref().map(|d| d.data_dir().join("storage"));
		let cache = dirs.as_ref().filter(|_| self.settings.cache_assets).map(|d| d.cache_dir().join("resources"));
		let map = crate::map::start(to_world.clone(), self.ctx.clone(), self.srgb, self.device.clone());
		let pages = game::pages(session.sender(), to_world, address.to_string(), self.ctx.clone(), storage);
		game::start(pages.clone(), inbox, Resources::new(cache, self.settings.full_preload), map.feed.clone());
		self.screen = Some(Screen::new(pages, self.settings.webview_fps, map, self.state.clone().filter(|_| self.settings.compositing == crate::settings::Compositing::Dmabuf), self.ctx.clone()));
		self.session = Some(session);
	}

	pub fn disconnect(&mut self) {
		if let Some(session) = self.session.take() {
			session.close();
		}
		self.screen = None;
		self.status = Status::Disconnected;
		self.joined = false;
		self.rebooting = None;
		self.retry = None;
	}

	pub fn reconnect(&mut self) {
		self.connect(self.guest);
	}

	// the OS window wears the skin's title and icon like stock does, and ours when there's no skin
	fn dress_window(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
		let (title, icon) = self.screen.as_ref().and_then(|s| {
			let skin = s.pages.skin.lock();
			let main = skin.default_window()?;
			let get = |key| main.get(key).filter(|v| !v.is_empty()).map(str::to_owned);
			let world = Some(s.pages.world_name.lock().clone()).filter(|n| !n.is_empty());
			Some((get("title").or(world), get("icon")))
		}).unwrap_or_default();
		let title = title.unwrap_or_else(|| "NightmareCatcher".to_owned());
		if title != self.title {
			ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
			self.title = title;
		}
		let png = icon.as_ref().zip(self.screen.as_ref()).and_then(|(name, s)| s.pages.assets.lock().get(name).cloned());
		match (icon, png) {
			(Some(name), Some(png)) => self.icon.show(ctx, frame, &name, &png),
			_ => self.icon.show(ctx, frame, "", window_icon::DEFAULT),
		}
	}

	fn gpu_failed(&mut self, ctx: &egui::Context) {
		let id = egui::ViewportId::from_hash_of("webview-error");
		if self.screen.as_ref().and_then(Screen::gpu_failed).is_none() || ctx.data(|d| d.get_temp::<()>(id.0).is_some()) { return; }
		let viewport = egui::ViewportBuilder::default().with_title("it's always CEF").with_inner_size([460.0, 150.0]).with_resizable(false);
		let answer = ctx.show_viewport_immediate(id, viewport, |ctx, _| {
			let frame = egui::Frame::central_panel(&ctx.style()).inner_margin(egui::Margin { left: 8, right: 8, top: 8, bottom: 0 });
			egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
				ui.horizontal(|ui| {
					let (rect, _) = ui.allocate_exact_size(egui::vec2(26.0, 24.0), egui::Sense::hover());
					ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "⚠", egui::FontId::proportional(30.0), egui::Color32::from_rgb(235, 175, 40));
					ui.heading(egui::RichText::new("WebView error detected").color(egui::Color32::WHITE));
				});
				ui.add_space(12.0);
				ui.label("Setting up GPU rendering for WebViews appears to have failed. Any game WebViews will not render. Would you like to swap to CPU compositing and relaunch?");
				ui.weak("(Please send a bug report with your log if you would like this resolved if possible.)");
				ui.add_space(12.0);
				let answer = ui.horizontal(|ui| {
					let yes = ui.button("Yes").clicked().then_some(true);
					let no = ui.button("No").clicked() || ui.input(|i| i.viewport().close_requested());
					yes.or(no.then_some(false))
				});
				let height = answer.response.rect.max.y + 8.0;
				if ui.input(|i| i.viewport().inner_rect).is_some_and(|r| (r.height() - height).abs() > 1.0) {
					ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(460.0, height)));
				}
				answer.inner
			}).inner
		});
		match answer {
			Some(true) => {
				self.settings.compositing = crate::settings::Compositing::Cpu;
				self.settings.save();
				self.reconnect();
				ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Close);
			}
			Some(false) => { ctx.data_mut(|d| d.insert_temp(id.0, ())); }
			None => {}
		}
	}

	fn print(&self, text: &str) {
		if let Some(screen) = &self.screen {
			screen.pages.output("", text.to_owned());
		}
	}

	fn drain(&mut self) {
		nc_tracy::zone!("App::drain events");
		while let Ok(note) = self.notes.try_recv() {
			match note {
				Note::Status(status) => {
					if status == Status::Connected {
						self.joined = true;
						self.rebooting = None;
					}
					self.status = status;
				}
				Note::Reboot => {
					self.print("Reconnecting...");
					self.rebooting = Some(Instant::now() + REBOOT_WAIT);
				}
				Note::Closed(error) => {
					self.session = None;
					match self.rebooting {
						Some(until) if Instant::now() < until => self.retry = Some(Instant::now() + if error.is_some() { Duration::from_secs(1) } else { Duration::ZERO }),
						_ if self.joined => {
							if let Some(error) = &error {
								self.print(error);
							}
						}
						_ => {
							self.screen = None;
							self.error = error;
						}
					}
				}
			}
		}
		if self.retry.is_some_and(|at| Instant::now() >= at) {
			self.retry = None;
			let until = self.rebooting;
			self.connect(self.guest);
			self.rebooting = until;
		}
	}

	fn pre_join(&mut self, ui: &mut egui::Ui) {
		ui.vertical_centered(|ui| {
			ui.add_space(ui.available_height() * 0.25);
			ui.heading("NightmareCatcher");
			if let Some(error) = &self.error {
				ui.colored_label(egui::Color32::LIGHT_RED, error);
			}
			ui.add_space(16.0);
			let width = ui.available_width().min(480.0);
			ui.allocate_ui_with_layout(egui::vec2(width, 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
				ui.label("Server");
				ui.add(egui::TextEdit::singleline(&mut self.address).desired_width(ui.available_width()));
			});
			ui.add_space(8.0);
			let account = self.credentials.as_ref().map(|c| c.name.clone());
			let busy = self.session.is_some();
			ui.horizontal(|ui| {
				let labels = [format!("Join as {}", account.as_deref().unwrap_or("(none)")), "Join as Guest".to_owned()];
				let width: f32 = labels
					.iter()
					.map(|l| {
						egui::WidgetText::from(l.as_str()).into_galley(ui, None, f32::INFINITY, egui::TextStyle::Button).size().x
							+ ui.spacing().button_padding.x * 2.0
					})
					.sum();
				ui.add_space(((ui.available_width() - width - ui.spacing().item_spacing.x) / 2.0).max(0.0));
				let named = ui
					.add_enabled(account.is_some() && !busy, egui::Button::new(&labels[0]))
					.on_disabled_hover_text("No account given. Join from BYOLD.");
				if named.clicked() {
					self.connect(false);
				}
				if ui.add_enabled(!busy, egui::Button::new(&labels[1])).clicked() {
					self.connect(true);
				}
			});
			if busy {
				ui.spinner();
			}
		});
	}
}

impl eframe::App for App {
	fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
		if input.viewport_id != egui::ViewportId::ROOT { return; }
		nc_tracy::zone!("App::raw input");
		let started = Instant::now();
		let fresh = self.screen.as_ref().filter(|_| !self.windows.boot.1).map(|s| &*s.map.fresh);
		self.pacer.wait(self.settings.fps_cap, fresh);
		if let Some(screen) = &mut self.screen { screen.map.order(); }
		if let Some(time) = &mut input.time { *time += started.elapsed().as_secs_f64(); }
	}

	// eframe still calls this while minimized, and the webview copy waits on a flush
	fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
		if let Some(device) = &self.device { device.flush(); }
	}

	fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
		#[cfg(feature = "tracy")]
		self.frame_capture.begin(ui.ctx());
		nc_tracy::zone!("App::ui");
		self.drain();
		self.dress_window(ui.ctx(), frame);
		if let Some(to) = self.screen.as_ref().and_then(|s| s.pages.redirect.lock().take()) {
			self.address = to;
			self.connect(self.guest);
		}
		ui::top_bar(self, ui);
		ui::status_bar(self, ui);
		egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| match &mut self.screen {
			Some(screen) if self.joined => screen.show(ui),
			_ => self.pre_join(ui),
		});
		crate::windows::show(self, ui.ctx());
		self.gpu_failed(ui.ctx());
		if let Some(screen) = &mut self.screen {
			screen.debug_port = self.settings.devtools_port();
			screen.fit = self.settings.fit_viewport;
			screen.show_fps = self.settings.show_fps;
			screen.webview_bar = self.settings.webview_bar;
			screen.animation = self.settings.animation;
			screen.map.cap = self.settings.fps_cap;
			screen.set_fps(self.settings.webview_fps);
			screen.debugger(ui.ctx());
		}
		if self.session.is_some() || self.retry.is_some() {
			ui.ctx().request_repaint_after(Duration::from_secs(1));
		}
		#[cfg(feature = "tracy")]
		self.frame_capture.request(ui.ctx());
		if let Some(device) = &self.device { device.flush(); }
	}
}
