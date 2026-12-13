use std::{
	cell::RefCell,
	net::SocketAddr,
	num::NonZeroU32,
	rc::Rc,
	sync::{Arc, atomic::{AtomicBool, Ordering}},
	time::Instant,
};

use eframe::{egui::{self, ViewportId, ViewportIdMap}, egui_wgpu::{self, SurfaceConfig, winit::Painter}};
use egui_winit::ActionRequested;
use winit::{
	application::ApplicationHandler,
	dpi::PhysicalSize,
	event::WindowEvent,
	event_loop::{ActiveEventLoop, ControlFlow, DeviceEvents, EventLoop},
	window::{Window, WindowId},
};

use crate::{app::App, keyboard::{Keypad, Keypads}, settings::Settings};

scoped_tls::scoped_thread_local!(static LOOP: ActiveEventLoop);

enum Wake {
	Ui(ViewportId, Instant, u64),
	Browser,
}

struct Viewport {
	window: Arc<Window>,
	surface_size: PhysicalSize<u32>,
	input: egui_winit::State,
	info: egui::ViewportInfo,
	builder: egui::ViewportBuilder,
	actions: Vec<ActionRequested>,
	keypads: Keypads,
}

impl Viewport {
	fn visible(&self) -> bool {
		self.window.is_visible() != Some(false) && self.window.is_minimized() != Some(true)
			&& self.info.occluded != Some(true) && self.window.inner_size().width > 0 && self.window.inner_size().height > 0
	}
}

struct Frame {
	primitives: Vec<egui::ClippedPrimitive>,
	ppp: f32,
	size: PhysicalSize<u32>,
}

struct Windows {
	painter: Painter,
	viewports: ViewportIdMap<Viewport>,
	textures: egui::TexturesDelta,
}

const ROOT: ViewportId = ViewportId::ROOT;
const CLEAR: [f32; 4] = [0.033, 0.033, 0.033, 0.706];

impl Windows {
	fn open(&mut self, ctx: &egui::Context, id: ViewportId, builder: egui::ViewportBuilder, event_loop: &ActiveEventLoop) -> Result<(), Box<dyn std::error::Error>> {
		let window = Arc::new(egui_winit::create_window(ctx, event_loop, &builder)?);
		pollster::block_on(self.painter.set_window(id, Some(window.clone())))?;
		let surface_size = window.inner_size();
		let input = egui_winit::State::new(ctx.clone(), id, &event_loop.owned_display_handle(), Some(window.scale_factor() as f32), window.theme(), self.painter.max_texture_side());
		let mut info = egui::ViewportInfo::default();
		egui_winit::update_viewport_info(&mut info, ctx, &window, true);
		self.viewports.insert(id, Viewport { window, surface_size, input, info, builder, actions: Vec::new(), keypads: Keypads::default() });
		Ok(())
	}

	fn input(&mut self, ctx: &egui::Context, id: ViewportId) -> egui::RawInput {
		let vp = self.viewports.get_mut(&id).expect("open viewport");
		egui_winit::update_viewport_info(&mut vp.info, ctx, &vp.window, false);
		let mut raw = vp.input.take_egui_input(&vp.window);
		if id == ROOT { vp.keypads.publish(ctx); }
		raw.viewports = self.viewports.iter().map(|(id, vp)| (*id, vp.info.clone())).collect();
		raw
	}

	fn output(&mut self, ctx: &egui::Context, id: ViewportId, out: egui::FullOutput, event_loop: &ActiveEventLoop) -> Frame {
		let vp = self.viewports.get_mut(&id).expect("open viewport");
		let size = vp.window.inner_size();
		vp.info.events.clear();
		for (id, out) in out.viewport_output {
			let Some(vp) = self.viewports.get_mut(&id) else { continue };
			let (mut commands, _) = vp.builder.patch(out.builder);
			commands.extend(out.commands);
			egui_winit::process_viewport_commands(ctx, &mut vp.info, commands, &vp.window, &mut vp.actions);
		}
		let vp = self.viewports.get_mut(&id).expect("open viewport");
		vp.input.handle_platform_output_with_event_loop(&vp.window, event_loop, out.platform_output);
		self.textures.append(out.textures_delta);
		let primitives = ctx.tessellate(out.shapes, out.pixels_per_point);
		Frame { primitives, ppp: out.pixels_per_point, size }
	}

	fn present(&mut self, id: ViewportId, frame: &Frame) {
		let vp = self.viewports.get_mut(&id).expect("open viewport");
		let size = vp.window.inner_size();
		// A Wayland size request can take effect without a Resized event.
		if frame.size != size {
			vp.window.request_redraw();
			return;
		}
		let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
		if vp.surface_size != size {
			self.painter.on_window_resized(id, w, h);
			vp.surface_size = size;
		}
		let mut shots = Vec::new();
		let mut input = Vec::new();
		for action in vp.actions.drain(..) {
			match action {
				ActionRequested::Screenshot(callback) => shots.push(callback),
				ActionRequested::Copy => input.push(egui::Event::Copy),
				ActionRequested::Cut => input.push(egui::Event::Cut),
				ActionRequested::Paste => {
					if let Some(text) = vp.input.clipboard_text() {
						input.push(egui::Event::Paste(text.replace("\r\n", "\n")));
					} else if let Some(image) = vp.input.clipboard_image() {
						input.push(egui::Event::PasteImage(Arc::new(image)));
					}
				}
				ActionRequested::PaintWhileHidden => {}
			}
		}
		if !input.is_empty() {
			vp.input.egui_input_mut().events.extend(input);
			vp.window.request_redraw();
		}
		self.painter.paint_and_update_textures(id, frame.ppp, CLEAR, &frame.primitives, &mut self.textures, shots, &vp.window);
	}
}

struct Compositor {
	app: Option<App>,
	init: Option<(eframe::NativeOptions, Settings, Option<SocketAddr>, Option<nc_launch::Credentials>)>,
	error: Option<Box<dyn std::error::Error>>,
	ctx: egui::Context,
	windows: Option<Rc<RefCell<Windows>>>,
	proxy: winit::event_loop::EventLoopProxy<Wake>,
	browser: Arc<AtomicBool>,
	frames: crate::pacing::Delivery,
	ui_at: Option<Instant>,
}

pub fn run(options: eframe::NativeOptions, settings: Settings, address: Option<SocketAddr>, credentials: Option<nc_launch::Credentials>) -> Result<(), Box<dyn std::error::Error>> {
	let event_loop = EventLoop::with_user_event().build()?;
	let mut compositor = Compositor {
		app: None, init: Some((options, settings, address, credentials)), error: None, ctx: egui::Context::default(),
		windows: None, proxy: event_loop.create_proxy(), browser: Arc::default(), frames: Default::default(), ui_at: None,
	};
	event_loop.run_app(&mut compositor)?;
	compositor.error.map_or(Ok(()), Err)
}

fn sooner(slot: &mut Option<Instant>, when: Instant) {
	*slot = Some(slot.map_or(when, |old| old.min(when)));
}

impl Compositor {
	fn start(&mut self, event_loop: &ActiveEventLoop) -> Result<(), Box<dyn std::error::Error>> {
		let Some((mut options, settings, address, credentials)) = self.init.take() else { return Ok(()) };
		event_loop.listen_device_events(DeviceEvents::Never);
		self.ctx.set_embed_viewports(false);
		options.viewport.app_id.get_or_insert_with(|| "NightmareCatcher".to_owned());
		options.wgpu_options.surface.desired_maximum_frame_latency = SurfaceConfig::LOW_LATENCY.desired_maximum_frame_latency;
		if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
			setup.display_handle = Some(Box::new(event_loop.owned_display_handle()));
		}
		let painter = pollster::block_on(Painter::new(self.ctx.clone(), options.wgpu_options, false, egui_wgpu::RendererOptions { dithering: options.dithering, ..Default::default() }));
		let mut windows = Windows { painter, viewports: Default::default(), textures: Default::default() };
		windows.open(&self.ctx, ROOT, options.viewport, event_loop)?;
		let state = windows.painter.render_state();
		let windows = Rc::new(RefCell::new(windows));
		let weak = Rc::downgrade(&windows);
		egui::Context::set_immediate_viewport_renderer(move |ctx, mut vp| {
			let Some(windows) = weak.upgrade() else { return };
			if !LOOP.is_set() { return; }
			LOOP.with(|event_loop| {
				let id = vp.ids.this;
				let raw = {
					let mut windows = windows.borrow_mut();
					if !windows.viewports.contains_key(&id)
						&& let Err(error) = windows.open(ctx, id, vp.builder, event_loop)
					{
						eprintln!("[window] {error}");
						return;
					}
					windows.input(ctx, id)
				};
				let out = ctx.run_ui(raw, |ui| (vp.viewport_ui_cb)(ui));
				let mut windows = windows.borrow_mut();
				let frame = windows.output(ctx, id, out, event_loop);
				windows.present(id, &frame);
			});
		});
		let proxy = self.proxy.clone();
		self.ctx.set_request_repaint_callback(move |info| {
			if let Some(when) = Instant::now().checked_add(info.delay) {
				let _ = proxy.send_event(Wake::Ui(info.viewport_id, when, info.current_cumulative_pass_nr));
			}
		});
		let proxy = self.proxy.clone();
		let pending = self.browser.clone();
		let browser = Arc::new(move || {
			if !pending.swap(true, Ordering::AcqRel) { let _ = proxy.send_event(Wake::Browser); }
		});
		self.app = Some(App::new(self.ctx.clone(), state, browser, settings, address, credentials));
		self.windows = Some(windows);
		self.ui_at = Some(Instant::now());
		Ok(())
	}

	fn redraw(&mut self, event_loop: &ActiveEventLoop) {
		let Some(windows) = self.windows.as_ref() else { return };
		let Some(app) = self.app.as_mut() else { return };
		let now = Instant::now();
		let (window, visible, child_visible) = {
			let windows = windows.borrow();
			let vp = &windows.viewports[&ROOT];
			(vp.window.clone(), vp.visible(), windows.viewports.iter().any(|(id, vp)| *id != ROOT && vp.visible()))
		};
		if visible && app.joined {
			if !self.frames.wait(app.settings.fps_cap, now).is_zero() { return; }
			self.frames.shown(now);
		}
		let _browser = self.browser.swap(false, Ordering::AcqRel);
		if !visible && !child_visible {
			app.prepare_paint(false);
			return;
		}
		self.ui_at = None;
		if visible && let Some(screen) = &mut app.screen { screen.map.advance(now); }
		app.prepare_paint(visible);
		let raw = windows.borrow_mut().input(&self.ctx, ROOT);
		let close = raw.viewport().close_requested();
		let out = LOOP.set(event_loop, || self.ctx.run_ui(raw, |ui| app.ui(ui, &window)));
		let active: egui::ViewportIdSet = out.viewport_output.keys().copied().collect();
		let mut windows = windows.borrow_mut();
		let frame = windows.output(&self.ctx, ROOT, out, event_loop);
		windows.viewports.retain(|id, _| active.contains(id));
		windows.painter.gc_viewports(&active);
		if close || windows.viewports[&ROOT].info.close_requested() {
			event_loop.exit();
			return;
		}
		if visible {
			nc_tracy::plot!("composite browser", u32::from(_browser));
			windows.present(ROOT, &frame);
		}
	}
}

impl ApplicationHandler<Wake> for Compositor {
	fn resumed(&mut self, event_loop: &ActiveEventLoop) {
		if let Err(error) = self.start(event_loop) {
			self.error = Some(error);
			event_loop.exit();
		}
	}

	fn user_event(&mut self, _: &ActiveEventLoop, wake: Wake) {
		match wake {
			Wake::Ui(id, at, pass) if self.ctx.cumulative_pass_nr_for(id) <= pass.saturating_add(1) => sooner(&mut self.ui_at, at),
			_ => {}
		}
	}

	fn window_event(&mut self, event_loop: &ActiveEventLoop, window: WindowId, event: WindowEvent) {
		let Some(windows) = self.windows.as_ref() else { return };
		let Some(id) = windows.borrow().viewports.iter().find_map(|(id, vp)| (vp.window.id() == window).then_some(*id)) else { return };
		if matches!(event, WindowEvent::RedrawRequested) {
			self.redraw(event_loop);
			return;
		}
		if id == ROOT && matches!(event, WindowEvent::CloseRequested | WindowEvent::Destroyed) {
			event_loop.exit();
			return;
		}
		let mut windows = windows.borrow_mut();
		let vp = windows.viewports.get_mut(&id).expect("open viewport");
		match event {
			WindowEvent::Occluded(occluded) => vp.info.occluded = Some(occluded),
			WindowEvent::CloseRequested => vp.info.events.push(egui::ViewportEvent::Close),
			_ => {}
		}
		let first = vp.input.egui_input().events.len();
		let repaint = vp.input.on_window_event(&vp.window, &event).repaint;
		if id == ROOT && let WindowEvent::KeyboardInput { event, .. } = &event
			&& let Some(pad) = Keypad::of(event.physical_key)
		{
			for event in &mut vp.input.egui_input_mut().events[first..] {
				vp.keypads.mark(event, pad);
			}
		}
		if repaint || matches!(event, WindowEvent::CloseRequested | WindowEvent::Occluded(false) | WindowEvent::Resized(_)) {
			sooner(&mut self.ui_at, Instant::now());
		}
	}

	fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
		let Some(windows) = self.windows.as_ref() else { return };
		let windows = windows.borrow();
		let root = &windows.viewports[&ROOT];
		if !root.visible() {
			self.frames = Default::default();
			let child = windows.viewports.iter().find(|(id, vp)| **id != ROOT && vp.visible());
			if self.browser.swap(false, Ordering::AcqRel) && let Some(app) = &mut self.app { app.prepare_paint(false); }
			let deadline = child.and(self.ui_at);
			if deadline.is_some_and(|at| at <= Instant::now()) && let Some((_, vp)) = child {
				vp.window.request_redraw();
				event_loop.set_control_flow(ControlFlow::Wait);
			} else {
				event_loop.set_control_flow(deadline.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
			}
			return;
		}
		let now = Instant::now();
		let next = if let Some(app) = self.app.as_ref().filter(|app| app.joined) {
			Some(now + self.frames.wait(app.settings.fps_cap, now))
		} else {
			self.frames = Default::default();
			self.ui_at
		};
		if next.is_some_and(|at| at <= now) {
			root.window.request_redraw();
			event_loop.set_control_flow(ControlFlow::Wait);
		} else {
			event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
		}
	}

	fn exiting(&mut self, _: &ActiveEventLoop) {
		self.app = None;
		self.windows = None;
	}
}
