#![cfg_attr(windows, windows_subsystem = "windows")]

mod animation;
mod app;
mod audio;
mod browser;
mod build_info;
mod completion;
mod compositor;
mod dmabuf;
mod fonts;
#[cfg(feature = "tracy")]
mod frame_capture;
mod game;
mod keyboard;
mod map;
mod mouse;
mod pacing;
mod prompt;
mod screen;
mod session_log;
mod settings;
mod skin;
mod startup;
mod submission;
mod status;
mod ui;
mod window_icon;
mod windows;

use std::net::SocketAddr;

use eframe::{egui, egui_wgpu, wgpu};
use settings::{Backend, Settings};

fn backends(backend: Backend) -> wgpu::Backends {
	match backend {
		Backend::Auto => wgpu::Backends::PRIMARY | wgpu::Backends::GL,
		Backend::Vulkan => wgpu::Backends::VULKAN,
		Backend::Gl => wgpu::Backends::GL,
		#[cfg(windows)]
		Backend::Dx12 => wgpu::Backends::DX12,
	}
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
	if std::env::args().nth(1).as_deref() == Some("--build-info") {
		build_info::current().print();
		return Ok(());
	}
	if build_info::EXPIRES.is_some_and(|at| byold_build_info::remaining(at) == 0) {
		eprintln!("{}", byold_build_info::EXPIRED);
		let title = byold_build_info::EXPIRED_TITLE;
		let options = eframe::NativeOptions {
			renderer: eframe::Renderer::Wgpu,
			viewport: egui::ViewportBuilder::default().with_inner_size(byold_ui::EXPIRY_WINDOW_SIZE).with_resizable(false),
			..Default::default()
		};
		eframe::run_native(title, options, Box::new(move |_| {
			Ok(Box::new(startup::Error(title, byold_build_info::EXPIRED.into())))
		}))?;
		return Ok(());
	}
	if let Err(error) = fonts::configure() {
		eprintln!("[fonts] {error}");
	}
	nc_tracy::start();
	let mut args = std::env::args().skip(1);
	let first = args.next();
	session_log::start(if first.as_deref() == Some("play-account") { "account launch" } else { "direct launch" });
	let (address, credentials) = match first.as_deref() {
		Some("play-account") => {
			let credentials = nc_launch::Credentials::read_from(std::io::stdin().lock())?;
			(Some(credentials.address), Some(credentials))
		}
		Some(address) => (Some(address.trim_start_matches("byond://").parse::<SocketAddr>()?), None),
		None => (None, None),
	};
	let settings = Settings::load();
	let profile = directories_next::ProjectDirs::from("", "", "NightmareCatcher").ok_or("no home directory")?.data_dir().join("cef");
	let icon = image::load_from_memory(window_icon::DEFAULT)?.into_rgba8();
	let mut wgpu_options = egui_wgpu::WgpuConfiguration::default();
	if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut wgpu_options.wgpu_setup {
		setup.instance_descriptor.backends = backends(settings.backend);
		setup.device_descriptor = std::sync::Arc::new(nc_renderer::gpu::device_descriptor);
	}
	#[cfg(target_os = "linux")]
	if settings.compositing == settings::Compositing::Dmabuf && matches!(settings.backend, settings::Backend::Auto | settings::Backend::Vulkan) {
		match dmabuf::setup() {
			Ok(existing) => wgpu_options.wgpu_setup = egui_wgpu::WgpuSetup::Existing(existing),
			Err(error) => eprintln!("[webview] interop device setup: {error}"),
		}
	}
	#[allow(unused_mut)]
	let mut adapter_luid = None;
	#[cfg(windows)]
	if settings.compositing == settings::Compositing::Dmabuf && matches!(settings.backend, settings::Backend::Auto | settings::Backend::Dx12) {
		match dmabuf::setup() {
			Ok(existing) => {
				adapter_luid = dmabuf::luid(&existing.adapter);
				wgpu_options.wgpu_setup = egui_wgpu::WgpuSetup::Existing(existing);
			}
			Err(error) => eprintln!("[webview] interop device setup: {error}"),
		}
	}
	wgpu_options.surface.present_mode = if settings.vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync };
	let mut options = eframe::NativeOptions {
		renderer: eframe::Renderer::Wgpu,
		wgpu_options,
		viewport: egui::ViewportBuilder::default()
			.with_title("NightmareCatcher")
			.with_icon(egui::IconData { width: icon.width(), height: icon.height(), rgba: icon.into_raw() })
			.with_inner_size([1120.0, 760.0])
			.with_min_inner_size([720.0, 480.0]),
		..Default::default()
	};
	#[cfg(target_os = "macos")]
	nc_webview::mac::install_app_protocol();
	let cef = match nc_webview::Runtime::start(profile, settings.devtools_port(), false, adapter_luid) {
		Ok(cef) => cef,
		Err(error) => {
			options.viewport = options.viewport.with_title("nuh uh").with_inner_size([460.0, 104.0]).with_min_inner_size([460.0, 104.0]).with_resizable(false);
			eframe::run_native("nuh uh", options, Box::new(move |_| Ok(Box::new(startup::Error::from(error)))))?;
			return Ok(());
		}
	};
	compositor::run(options, settings, address, credentials)?;
	drop(cef);
	Ok(())
}
