use std::{fs, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::animation::Animation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
	#[default]
	Dark,
	Light,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Backend {
	#[default]
	Auto,
	Vulkan,
	Gl,
	#[cfg(windows)]
	Dx12,
}

impl Backend {
	pub const ALL: &[Self] = &[Self::Auto, Self::Vulkan, Self::Gl, #[cfg(windows)] Self::Dx12];

	pub fn name(self) -> &'static str {
		match self {
			Self::Auto => "Automatic",
			Self::Vulkan => "Vulkan",
			Self::Gl => "OpenGL",
			#[cfg(windows)]
			Self::Dx12 => "DirectX 12",
		}
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Compositing {
	Dmabuf,
	#[default]
	Cpu,
}

impl Compositing {
	pub const ALL: [(Self, &str); 2] = [(Self::Dmabuf, if cfg!(target_os = "linux") { "GPU (DMA-BUF)" } else { "GPU" }),(Self::Cpu, "CPU")];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
	pub theme: Theme,
	pub ui_scale: f32,
	pub backend: Backend,
	pub fps_cap: u32,
	pub vsync: bool,
	pub webview_fps: u32,
	pub compositing: Compositing,
	pub webview_devtools: bool,
	pub animation: Animation,
	pub cache_assets: bool,
	pub full_preload: bool,
	pub fit_viewport: bool,
	pub show_fps: bool,
	pub webview_bar: bool,
}

impl Default for Settings {
	fn default() -> Self {
		Self {
			theme: Theme::Dark,
			ui_scale: 1.0,
			backend: Backend::Auto,
			fps_cap: 0,
			vsync: true,
			webview_fps: 60,
			compositing: Compositing::default(),
			webview_devtools: false,
			animation: Animation::default(),
			cache_assets: true,
			full_preload: false,
			fit_viewport: false,
			show_fps: false,
			webview_bar: true,
		}
	}
}

fn path() -> Option<PathBuf> {
	directories_next::ProjectDirs::from("", "", "NightmareCatcher").map(|dirs| dirs.config_dir().join("settings.json"))
}

impl Settings {
	pub fn load() -> Self {
		let mut s: Self = path().and_then(|p| fs::read(p).ok()).and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
		s.ui_scale = if s.ui_scale.is_finite() { s.ui_scale.clamp(0.75, 2.0) } else { 1.0 };
		s.fps_cap = s.fps_cap.min(360);
		s.webview_fps = s.webview_fps.clamp(10, 240);
		s.animation.duration_ms = s.animation.duration_ms.clamp(50, 500);
		s
	}

	pub fn devtools_port(&self) -> u16 {
		if cfg!(feature = "debug") && self.webview_devtools { 9222 } else { 0 }
	}

	pub fn save(&self) {
		let Some(path) = path() else { return };
		if let Some(dir) = path.parent() {
			let _ = fs::create_dir_all(dir);
		}
		if let Ok(json) = serde_json::to_vec_pretty(self) {
			let _ = fs::write(path, json);
		}
	}
}
