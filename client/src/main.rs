#![cfg_attr(windows, windows_subsystem = "windows")]

mod animation;
mod app;
mod audio;
mod browser;
mod build_info;
mod completion;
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

// cef is evil on X11 so we must do this
// damn you chromium
// (its gpu process only makes the gbm device once sandboxed, where mesa can't open its backend;
// loaded here first, mesa's dlopen of the same path gets this copy instead of the file)
#[cfg(target_os = "linux")]
fn preload_gbm() {
	// the gpu process is usually forked from the unsandboxed zygote, and keeps whatever it had loaded
	let args: Vec<String> = std::env::args().collect();
	let has = |flag: &str| args.iter().any(|arg| arg == flag);
	if !(has("--type=gpu-process") || has("--type=zygote") && has("--no-zygote-sandbox")) {
		return;
	}
	let custom = std::env::var("GBM_BACKENDS_PATH").unwrap_or_default();
	let dirs = custom.split(':').filter(|d| !d.is_empty()).chain(["/usr/lib/x86_64-linux-gnu/gbm", "/usr/lib64/gbm", "/usr/lib/gbm"]);
	// mesa tries the backend named after the drm driver (nvidia-drm_gbm.so) before dri_gbm.so
	for entry in dirs.filter_map(|dir| std::fs::read_dir(dir).ok()).flatten().flatten() {
		let path = entry.path();
		if path.to_str().is_some_and(|p| p.ends_with("_gbm.so"))
			&& let Ok(c) = std::ffi::CString::new(path.clone().into_os_string().into_encoded_bytes())
		{
			let loaded = !unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) }.is_null();
			let why = if loaded { "loaded".into() } else { unsafe { std::ffi::CStr::from_ptr(libc::dlerror()) }.to_string_lossy().into_owned() };
			eprintln!("[gbm] pid {} preload {}: {why}", std::process::id(), path.display());
		}
	}
}

#[cfg(not(target_os = "linux"))]
fn preload_gbm() {}

fn main() -> Result<(), Box<dyn std::error::Error>> {
	if std::env::args().nth(1).as_deref() == Some("--build-info") {
		build_info::current().print();
		return Ok(());
	}
	preload_gbm();
	if let Some(code) = nc_webview::subprocess() {
		std::process::exit(code);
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
	let icon = image::load_from_memory(include_bytes!("../ui/icon.png"))?.into_rgba8();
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
	let cef = match nc_webview::Runtime::start(profile, settings.devtools_port(), false, adapter_luid) {
		Ok(cef) => cef,
		Err(error) => {
			options.viewport = options.viewport.with_title("nuh uh").with_inner_size([460.0, 104.0]).with_min_inner_size([460.0, 104.0]).with_resizable(false);
			eframe::run_native("nuh uh", options, Box::new(move |_| Ok(Box::new(startup::Error(error)))))?;
			return Ok(());
		}
	};
	eframe::run_native(
		"NightmareCatcher",
		options,
		Box::new(move |cc| Ok(Box::new(app::App::new(cc, settings, address, credentials, cef)))),
	)?;
	Ok(())
}
