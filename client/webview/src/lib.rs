mod bridge;
pub mod clipboard;
#[cfg(target_os = "macos")]
pub mod mac;

use std::{
	path::PathBuf,
	sync::{
		Arc, Weak,
		atomic::{AtomicBool, AtomicU32, Ordering},
	},
	time::{Duration, Instant},
};

pub use cef::{CursorType, KeyEvent, KeyEventType, MouseButtonType, MouseEvent, sys::cef_event_flags_t as EventFlags};
use cef::*;
use parking_lot::Mutex;

// the mac bindings hand the NSCursor over as a bare pointer instead of a CursorHandle
#[cfg(target_os = "macos")]
type CursorHandle = *mut u8;

pub const ORIGIN: &str = "http://127.0.0.1:48999/";
const STORAGE_SCOPES: [&str; 3] = ["hub", "server", "domain"];
pub const OPT_DEVTOOLS: u32 = 1;
pub const OPT_FIND: u32 = 2;
pub const OPT_STORAGE: u32 = 4;
pub const OPT_ZOOM: u32 = 8;
pub const OPT_REFRESH: u32 = 0x10;

pub enum Asset {
	Ready(Arc<[u8]>),
	Pending,
	Missing,
}

pub trait Host: Send + Sync + 'static {
	fn topic(&self, view: &str, query: &str);
	fn winset(&self, view: &str, query: &str);
	fn winget(&self, view: &str, query: &str) -> String;
	fn asset(&self, path: &str) -> Asset;
	fn storage(&self, scope: &str) -> String;
	fn store(&self, scope: &str, json: &str);
	fn wake(&self);
}

pub fn subprocess() -> Option<i32> {
	let args = args::Args::new();
	// the mac framework is loaded at runtime, before any other CEF call
	#[cfg(target_os = "macos")]
	mac::load(&args);
	let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
	let mut app = bridge::Bridge::new(0, false, None);
	let code = execute_process(Some(args.as_main_args()), Some(&mut app), std::ptr::null_mut());
	(code >= 0).then_some(code)
}

static VIEWS: Mutex<Vec<Weak<View>>> = Mutex::new(Vec::new());

pub struct Runtime { _profile_lock: std::fs::File }

#[derive(Debug)]
pub enum StartupError {
	ProfileInUse,
	Other(String),
}

impl Runtime {
	pub fn start(profile: PathBuf, debug_port: u16, software: bool, adapter_luid: Option<String>) -> Result<Self, StartupError> {
		let args = args::Args::new();
		// the mac framework is loaded at runtime, before any other CEF call
		#[cfg(target_os = "macos")]
		mac::load(&args);
		let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
		std::fs::create_dir_all(&profile).map_err(|e| StartupError::Other(e.to_string()))?;
		let lock = std::fs::File::options().read(true).write(true).create(true).truncate(false).open(profile.join("nc-profile.lock"))
			.map_err(|e| StartupError::Other(e.to_string()))?;
		match lock.try_lock() {
			Ok(()) => {}
			Err(std::fs::TryLockError::WouldBlock) => return Err(StartupError::ProfileInUse),
			Err(error) => return Err(StartupError::Other(error.to_string())),
		}
		let path = |p: PathBuf| CefString::from(p.to_string_lossy().as_ref());
		let mut settings = Settings {
			windowless_rendering_enabled: 1,
			// mac only has the main thread loop, which mac.rs pumps from the main dispatch queue
			multi_threaded_message_loop: i32::from(cfg!(not(target_os = "macos"))),
			external_message_pump: i32::from(cfg!(target_os = "macos")),
			remote_debugging_port: i32::from(debug_port),
			root_cache_path: path(profile.clone()),
			cache_path: path(profile.clone()),
			log_file: path(profile.join("cef.log")),
			..Default::default()
		};
		#[cfg(target_os = "macos")]
		mac::bundle_paths(&mut settings);
		// mac finds "<app> Helper.app" bundles by name instead, see mac::bundle_paths
		#[cfg(not(target_os = "macos"))]
		{
			let exe = std::env::current_exe().map_err(|e| StartupError::Other(e.to_string()))?;
			settings.browser_subprocess_path = path(exe.with_file_name(format!("nightmarecatcher-helper{}", std::env::consts::EXE_SUFFIX)));
		}
		let mut app = bridge::Bridge::new(debug_port, software, adapter_luid);
		if initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()) != 1 {
			let code = get_exit_code();
			let busy = code == sys::cef_resultcode_t::CEF_RESULT_CODE_PROFILE_IN_USE as i32
				|| code == sys::cef_resultcode_t::CEF_RESULT_CODE_NORMAL_EXIT_PROCESS_NOTIFIED as i32;
			return Err(if busy { StartupError::ProfileInUse } else { StartupError::Other(format!("CEF failed to start (code {code}).")) });
		}
		Ok(Self { _profile_lock: lock })
	}

}

impl Drop for Runtime {
	fn drop(&mut self) {
		// on mac nothing pumps CEF once the window is gone, so the close_browser calls from dropped webviews never finish without this
		#[cfg(target_os = "macos")]
		mac::drain(|| VIEWS.lock().iter().filter_map(Weak::upgrade).all(|v| v.closed.load(Ordering::Acquire)));
		// elsewhere CEF's own thread finishes the closes, but shutting down before it has crashes on that thread
		#[cfg(not(target_os = "macos"))]
		{
			let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
			while !VIEWS.lock().iter().filter_map(Weak::upgrade).all(|v| v.closed.load(Ordering::Acquire)) && std::time::Instant::now() < deadline {
				std::thread::sleep(std::time::Duration::from_millis(10));
			}
		}
		shutdown();
	}
}

#[derive(Default)]
pub struct Paint {
	pub size: [usize; 2],
	pub rgba: Vec<u8>,
	pub dirty: Option<[usize; 4]>,
}

#[derive(Default)]
pub struct Popup {
	pub rect: [i32; 4],
	pub size: [usize; 2],
	pub rgba: Vec<u8>,
	pub fresh: bool,
}

#[cfg(target_os = "linux")]
pub struct DmabufPlane<'a> { pub fd: std::os::fd::BorrowedFd<'a>, pub stride: u32, pub offset: u64 }
#[cfg(windows)]
pub struct DmabufPlane<'a> { pub handle: std::os::windows::io::BorrowedHandle<'a> }
#[cfg(target_os = "macos")]
pub struct DmabufPlane<'a> { pub io_surface: &'a objc2_io_surface::IOSurfaceRef }

pub struct Dmabuf<'a> {
    pub planes: Vec<DmabufPlane<'a>>,
    pub coded: [u32; 2],
    pub visible: [u32; 4],
    pub modifier: u64,
    pub bgra: bool,
    pub popup: bool,
}

pub type Sink = Arc<dyn for<'a> Fn(Dmabuf<'a>) + Send + Sync>;

pub struct CustomCursor {
	pub size: [usize; 2],
	pub rgba: Vec<u8>,
	pub hotspot: [f32; 2],
	pub scale: f32,
	pub serial: u64,
}

const INSPECT: i32 = 220;

pub struct MenuItem {
	pub id: i32,
	pub label: String,
	pub enabled: bool,
}

pub struct Menu {
	pub at: [i32; 2],
	pub items: Vec<Option<MenuItem>>,
	callback: RunContextMenuCallback,
}

// what stock's OnContextMenuRequested keeps: undo/redo/cut/copy/paste, select all, spellcheck
fn kept(id: i32) -> bool {
	matches!(id, 110..=114 | 117 | 200..=206)
}

fn swizzle(dst: &mut [u8], src: &[u8]) {
	for (out, px) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
		out.copy_from_slice(&[px[2], px[1], px[0], px[3]]);
	}
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Geometry {
	size: [i32; 2],
	scale: f32,
	origin: [i32; 2],
	screen: [i32; 2],
}

pub struct View {
	name: String,
	host: Arc<dyn Host>,
	browser: Mutex<Option<Browser>>,
	geometry: Mutex<Geometry>,
	requested: Mutex<Option<Geometry>>,
	paint: Mutex<Paint>,
	request_paint: Arc<dyn Fn() + Send + Sync>,
	sink: Option<Sink>,
	popup: Mutex<Option<Popup>>,
	cursor: Mutex<CursorType>,
	custom_cursor: Mutex<Option<CustomCursor>>,
	title: Mutex<String>,
	tooltip: Mutex<String>,
	menu: Mutex<Option<Menu>>,
	matches: Mutex<(i32, i32)>,
	document: Mutex<String>,
	pending: Mutex<Option<String>>,
	settled: AtomicBool,
	attached: AtomicBool,
	options: AtomicU32,
	zoom: Mutex<f64>,
	loaded: AtomicBool,
	closed: AtomicBool,
	console: Mutex<std::collections::VecDeque<String>>,
	observer: Mutex<Option<Registration>>,
	evaluations: AtomicU32,
}

const CONSOLE_LINES: usize = 256;

fn call_script(function: &str, argument: &str) -> String {
	format!("{function}({})", js_string(argument))
}

fn call_many(function: &str, arguments: &[String]) -> String {
	format!("{function}({})", arguments.iter().map(|a| js_string(a)).collect::<Vec<_>>().join(","))
}

fn js_string(text: &str) -> String {
	let mut quoted = String::with_capacity(text.len() + 2);
	quoted.push('"');
	for c in text.chars() {
		match c {
			'"' => quoted.push_str("\\\""),
			'\\' => quoted.push_str("\\\\"),
			'\n' => quoted.push_str("\\n"),
			'\r' => quoted.push_str("\\r"),
			'\u{2028}' => quoted.push_str("\\u2028"),
			'\u{2029}' => quoted.push_str("\\u2029"),
			'<' => quoted.push_str("\\x3c"),
			c => quoted.push(c),
		}
	}
	quoted.push('"');
	quoted
}

fn identifier_path(f: &str) -> bool {
	!f.is_empty()
		&& f.len() <= 256
		&& f.split('.').all(|part| {
			let (name, index) = match part.split_once('[') {
				Some((name, rest)) => (name, rest.strip_suffix(']').filter(|i| !i.is_empty() && i.bytes().all(|c| c.is_ascii_digit()))),
				None => (part, Some("0")),
			};
			let mut b = name.bytes();
			index.is_some()
				&& b.next().is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, b'_' | b'$'))
				&& b.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$'))
		})
}

#[cfg(test)]
mod tests {
	use super::identifier_path;

	#[test]
	fn callbacks() {
		assert!(identifier_path("Byond.__callbacks__[12]"));
		assert!(identifier_path("_bwgcb"));
		assert!(!identifier_path("alert(1)"));
		assert!(!identifier_path("a[b]"));
	}
}

fn param<'a>(query: &'a str, key: &str) -> Option<String> {
	query.split(['&', ';']).find_map(|pair| {
		let (k, v) = pair.split_once('=')?;
		(k == key).then(|| decode(v))
	})
}

fn decode(s: &str) -> String {
	let bytes = s.as_bytes();
	let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
	let mut out = Vec::with_capacity(bytes.len());
	let mut i = 0;
	while i < bytes.len() {
		match (bytes[i], bytes.get(i + 1).copied().and_then(hex), bytes.get(i + 2).copied().and_then(hex)) {
			(b'%', Some(hi), Some(lo)) => {
				out.push(hi << 4 | lo);
				i += 3;
				continue;
			}
			(b'+', ..) => out.push(b' '),
			(b, ..) => out.push(b),
		}
		i += 1;
	}
	String::from_utf8_lossy(&out).into_owned()
}

// CefString::from(&userfree) copies the whole buffer. Keep the slice tied to
// the returned CEF owner instead, including when frame.url() is a temporary.
fn cef_utf16(value: &CefStringUserfree) -> &[u16] {
	let raw: Option<&sys::cef_string_utf16_t> = value.into();
	let Some(raw) = raw.filter(|s| !s.str_.is_null()) else { return &[] };
	// SAFETY: CEF owns length UTF-16 units until the userfree wrapper drops.
	unsafe { std::slice::from_raw_parts(raw.str_.cast(), raw.length) }
}

fn stock_page(frame: &Frame) -> bool {
	// ORIGIN is ASCII, so its byte and UTF-16 lengths agree.
	cef_utf16(&frame.url()).iter().copied().take(ORIGIN.len()).eq(ORIGIN.encode_utf16())
}

impl View {
	fn log(&self, line: String) {
		let mut console = self.console.lock();
		if console.len() >= CONSOLE_LINES {
			console.pop_front();
		}
		console.push_back(line.chars().take(8192).collect());
		drop(console);
		self.host.wake();
	}

	fn navigate(&self) {
		let Some(browser) = self.browser.lock().clone() else { return };
		let Some(frame) = browser.main_frame() else { return };
		let ready = self.settled.load(Ordering::Acquire) && self.attached.load(Ordering::Acquire) && browser.is_loading() == 0;
		// A closed control no longer ticks. Blank it even if the old page is still loading.
		let url = self.pending.lock().take_if(|url| ready || url == "about:blank");
		let Some(url) = url else { return };
		if url != "about:blank" && cef_utf16(&frame.url()).iter().copied().eq(url.encode_utf16()) {
			browser.reload();
		} else {
			frame.load_url(Some(&url.as_str().into()));
		}
	}

	// WebView2 gives host scripts transient user activation, including the BYOND
	// bootstrap and output() callbacks. CEF's ExecuteJavaScript doesn't.
	fn run(&self, script: &str) {
		let browser = self.browser.lock().clone();
		let Some(frame) = browser.and_then(|b| b.main_frame()) else { return };
		self.run_in(&frame, script);
	}

	fn run_in(&self, frame: &Frame, script: &str) {
		if frame.is_main() == 0 || !stock_page(frame) { return; }
		let Some(host) = frame.browser().and_then(|b| b.host()) else { return };
		let Some(mut params) = dictionary_value_create() else { return };
		// Discard the completion value so DevTools doesn't retain page objects.
		let expression = format!("{script}\n;void 0");
		params.set_string(Some(&"expression".into()), Some(&expression.as_str().into()));
		params.set_bool(Some(&"userGesture".into()), 1);
		// Even IDs are internal calls, odd IDs belong to the interactive debugger.
		let id = self.evaluations.fetch_add(2, Ordering::Relaxed) as i32 + 2;
		host.execute_dev_tools_method(id, Some(&"Runtime.evaluate".into()), Some(&mut params));
	}

	fn storage_script(&self) -> String {
		let mut script = String::new();
		for scope in STORAGE_SCOPES {
			let data = self.host.storage(scope);
			script.push_str(&format!("window.{scope}Storage=new ByondStorage('{scope}'"));
			if !data.is_empty() {
				script.push(',');
				script.push_str(&js_string(&data));
			}
			script.push_str(");\n");
		}
		format!("{}{script}", include_str!("../js/storage.js"))
	}

	fn byond(&self, url: &str) {
		let name = &self.name;
		if let Some(query) = url.strip_prefix("byond://winset?") {
			self.host.winset(name, query);
		} else if let Some(query) = url.strip_prefix("byond://winget?") {
			let reply = self.host.winget(name, query);
			if let Some(callback) = param(query, "callback").filter(|c| identifier_path(c)) {
				self.run(&format!("{callback}({reply})"));
			}
		} else if let Some(query) = url.strip_prefix("byond://?").or_else(|| url.strip_prefix("byond://")) {
			self.host.topic(name, query);
		}
	}

	fn message(&self, text: &str) {
		let Some(rest) = text.strip_prefix("byondStorage.") else {
			if text.starts_with("byond://") {
				self.byond(text);
			}
			return;
		};
		if self.options.load(Ordering::Relaxed) & OPT_STORAGE == 0 {
			return;
		}
		let mut parts = rest.splitn(3, '\n');
		let (Some(scope), Some(op)) = (parts.next(), parts.next()) else { return };
		if !STORAGE_SCOPES.contains(&scope) {
			return;
		}
		match op {
			"update" => {
				self.host.store(scope, parts.next().unwrap_or_default());
				for view in VIEWS.lock().iter().filter_map(Weak::upgrade) {
					if view.name != self.name && view.options.load(Ordering::Relaxed) & OPT_STORAGE != 0 {
						view.run(&format!("{scope}Storage.sync()"));
					}
				}
			}
			"sync" => self.run(&call_script(&format!("window.{scope}Storage.fill"), &self.host.storage(scope))),
			_ => {}
		}
	}
}

wrap_render_handler! {
	struct Render { view: Arc<View> }
	impl RenderHandler {
		fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut cef::Rect>) {
			if let Some(rect) = rect {
				let g = self.view.geometry.lock();
				(rect.width, rect.height) = (g.size[0].max(1), g.size[1].max(1));
			}
		}
		fn root_screen_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut cef::Rect>) -> i32 {
			let Some(rect) = rect else { return 0 };
			let g = self.view.geometry.lock();
			*rect = cef::Rect { x: g.origin[0], y: g.origin[1], width: g.size[0], height: g.size[1] };
			1
		}
		fn screen_point(&self, _browser: Option<&mut Browser>, x: i32, y: i32, sx: Option<&mut i32>, sy: Option<&mut i32>) -> i32 {
			let (Some(sx), Some(sy)) = (sx, sy) else { return 0 };
			let g = self.view.geometry.lock();
			// aura passes these straight through to DOM screenX/Y.
			let scale = if cfg!(target_os = "windows") { g.scale } else { 1.0 };
			*sx = ((g.origin[0] + x) as f32 * scale).round() as i32;
			*sy = ((g.origin[1] + y) as f32 * scale).round() as i32;
			1
		}
		fn screen_info(&self, _browser: Option<&mut Browser>, info: Option<&mut ScreenInfo>) -> i32 {
			let Some(info) = info else { return 0 };
			let g = self.view.geometry.lock();
			info.device_scale_factor = g.scale.max(1.0);
			info.depth = 32;
			info.depth_per_component = 8;
			info.rect = cef::Rect { width: g.screen[0].max(g.size[0]), height: g.screen[1].max(g.size[1]), ..Default::default() };
			info.available_rect = info.rect.clone();
			1
		}
		fn on_popup_show(&self, _browser: Option<&mut Browser>, show: i32) {
			if show == 0 {
				self.view.popup.lock().take();
				self.view.host.wake();
			}
		}
		fn on_popup_size(&self, _browser: Option<&mut Browser>, rect: Option<&cef::Rect>) {
			if let Some(r) = rect {
				let rect = [r.x, r.y, r.width, r.height];
				let changed = {
					let mut popup = self.view.popup.lock();
					let changed = popup.as_ref().is_none_or(|popup| popup.rect != rect);
					popup.get_or_insert_default().rect = rect;
					changed
				};
				if changed { self.view.host.wake(); }
			}
		}
		#[cfg(target_os = "linux")]
		fn on_accelerated_paint(&self, _browser: Option<&mut Browser>, kind: PaintElementType, _dirty: Option<&[cef::Rect]>, info: Option<&AcceleratedPaintInfo>) {
			use std::os::fd::BorrowedFd;
			let (Some(sink), Some(info)) = (&self.view.sink, info) else { return };
			if info.plane_count < 1 || info.plane_count as usize > info.planes.len()
				|| !matches!(info.format, ColorType::RGBA_8888 | ColorType::BGRA_8888) { return; }
			let (size, visible) = (&info.extra.coded_size, &info.extra.visible_rect);
			if size.width <= 0 || size.height <= 0 || visible.x < 0 || visible.y < 0 || visible.width <= 0 || visible.height <= 0
				|| visible.x.saturating_add(visible.width) > size.width || visible.y.saturating_add(visible.height) > size.height { return; }
			let mut planes = Vec::with_capacity(info.plane_count as usize);
			for plane in &info.planes[..info.plane_count as usize] {
				if plane.fd < 0 { return; }
				planes.push(DmabufPlane { fd: unsafe { BorrowedFd::borrow_raw(plane.fd) }, stride: plane.stride, offset: plane.offset });
			}
			sink(Dmabuf { planes, coded: [size.width as u32, size.height as u32],
				visible: [visible.x as u32, visible.y as u32, visible.width as u32, visible.height as u32],
				modifier: info.modifier, bgra: info.format == ColorType::BGRA_8888, popup: kind == PaintElementType::POPUP });
		}
		#[cfg(windows)]
		fn on_accelerated_paint(&self, _browser: Option<&mut Browser>, kind: PaintElementType, _dirty: Option<&[cef::Rect]>, info: Option<&AcceleratedPaintInfo>) {
			use std::os::windows::io::BorrowedHandle;
			let (Some(sink), Some(info)) = (&self.view.sink, info) else { return };
			if info.shared_texture_handle.is_null() || !matches!(info.format, ColorType::RGBA_8888 | ColorType::BGRA_8888) { return; }
			let (size, visible) = (&info.extra.coded_size, &info.extra.visible_rect);
			if size.width <= 0 || size.height <= 0 || visible.x < 0 || visible.y < 0 || visible.width <= 0 || visible.height <= 0
				|| visible.x.saturating_add(visible.width) > size.width || visible.y.saturating_add(visible.height) > size.height { return; }
			let planes = vec![DmabufPlane { handle: unsafe { BorrowedHandle::borrow_raw(info.shared_texture_handle) } }];
			sink(Dmabuf { planes, coded: [size.width as u32, size.height as u32],
				visible: [visible.x as u32, visible.y as u32, visible.width as u32, visible.height as u32],
				modifier: 0, bgra: info.format == ColorType::BGRA_8888, popup: kind == PaintElementType::POPUP });
		}
		#[cfg(target_os = "macos")]
		fn on_accelerated_paint(&self, _browser: Option<&mut Browser>, kind: PaintElementType, _dirty: Option<&[cef::Rect]>, info: Option<&AcceleratedPaintInfo>) {
			let (Some(sink), Some(info)) = (&self.view.sink, info) else { return };
			if info.shared_texture_io_surface.is_null() || !matches!(info.format, ColorType::RGBA_8888 | ColorType::BGRA_8888) { return; }
			let (size, visible) = (&info.extra.coded_size, &info.extra.visible_rect);
			if size.width <= 0 || size.height <= 0 || visible.x < 0 || visible.y < 0 || visible.width <= 0 || visible.height <= 0
				|| visible.x.saturating_add(visible.width) > size.width || visible.y.saturating_add(visible.height) > size.height { return; }
			// only borrowed for this call: CEF hands the surface back to its pool once we return
			let planes = vec![DmabufPlane { io_surface: unsafe { &*info.shared_texture_io_surface.cast::<objc2_io_surface::IOSurfaceRef>() } }];
			sink(Dmabuf { planes, coded: [size.width as u32, size.height as u32],
				visible: [visible.x as u32, visible.y as u32, visible.width as u32, visible.height as u32],
				modifier: 0, bgra: info.format == ColorType::BGRA_8888, popup: kind == PaintElementType::POPUP });
		}
		fn on_paint(&self, _browser: Option<&mut Browser>, kind: PaintElementType, dirty: Option<&[cef::Rect]>, buffer: *const u8, width: i32, height: i32) {
			if buffer.is_null() || width <= 0 || height <= 0 || width > 8192 || height > 8192 {
				return;
			}
			let (w, h) = (width as usize, height as usize);
			let src = unsafe { std::slice::from_raw_parts(buffer, w * h * 4) };
			if kind == PaintElementType::POPUP {
				if let Some(popup) = self.view.popup.lock().as_mut() {
					popup.size = [w, h];
					popup.rgba.resize(w * h * 4, 0);
					swizzle(&mut popup.rgba, src);
					popup.fresh = true;
				}
				(self.view.request_paint)();
				return;
			}
			let mut paint = self.view.paint.lock();
			let full = cef::Rect { x: 0, y: 0, width, height };
			let regions = if paint.size != [w, h] {
				paint.size = [w, h];
				paint.rgba = vec![0; w * h * 4];
				paint.dirty = None;
				std::slice::from_ref(&full)
			} else {
				dirty.unwrap_or(std::slice::from_ref(&full))
			};
			for r in regions {
				let (x0, y0) = (r.x.clamp(0, width) as usize, r.y.clamp(0, height) as usize);
				let (x1, y1) = ((r.x + r.width).clamp(0, width) as usize, (r.y + r.height).clamp(0, height) as usize);
				for y in y0..y1 {
					let row = (y * w + x0) * 4..(y * w + x1) * 4;
					swizzle(&mut paint.rgba[row.clone()], &src[row]);
				}
				paint.dirty = Some(match paint.dirty {
					Some([a, b, c, d]) => [a.min(x0), b.min(y0), c.max(x1), d.max(y1)],
					None => [x0, y0, x1, y1],
				});
			}
			drop(paint);
			(self.view.request_paint)();
		}
	}
}

wrap_task! {
	struct Navigate { view: Arc<View> }
	impl Task {
		fn execute(&self) { self.view.navigate(); }
	}
}

// CEF only exposes the current zoom level on its UI thread.
wrap_task! {
	struct ReadZoom { view: Arc<View> }
	impl Task {
		fn execute(&self) {
			let Some(host) = self.view.browser.lock().as_ref().and_then(|b| b.host()) else { return };
			let level = host.zoom_level();
			let mut zoom = self.view.zoom.lock();
			if *zoom != level {
				*zoom = level;
				drop(zoom);
				self.view.host.wake();
			}
		}
	}
}

wrap_task! {
	struct Place { view: Arc<View>, next: Geometry }
	impl Task {
		fn execute(&self) {
			let mut g = self.view.geometry.lock();
			let resized = g.size != self.next.size || (g.scale - self.next.scale).abs() > 0.001;
			let moved = g.origin != self.next.origin || g.screen != self.next.screen;
			*g = self.next;
			drop(g);
			let Some(host) = self.view.browser.lock().as_ref().and_then(|b| b.host()) else { return };
			if resized || moved {
				host.notify_screen_info_changed();
			}
			if resized {
				host.was_resized();
			}
			if moved {
				host.notify_move_or_resize_started();
			}
		}
	}
}

wrap_display_handler! {
	struct Console { view: Arc<View> }
	impl DisplayHandler {
		fn on_console_message(&self, _browser: Option<&mut Browser>, level: LogSeverity, message: Option<&CefString>, source: Option<&CefString>, line: i32) -> i32 {
			let source = source.map(ToString::to_string).unwrap_or_default();
			let message = message.map(ToString::to_string).unwrap_or_default();
			self.view.log(format!("{level:?} {source}:{line} {message}"));
			0
		}
		fn on_tooltip(&self, _browser: Option<&mut Browser>, text: Option<&mut CefString>) -> i32 {
			let text = text.map(|t| t.to_string()).unwrap_or_default();
			let changed = {
				let mut tooltip = self.view.tooltip.lock();
				if *tooltip == text { false } else { *tooltip = text; true }
			};
			if changed { self.view.host.wake(); }
			1
		}
		fn on_cursor_change(&self, _browser: Option<&mut Browser>, _cursor: CursorHandle, kind: CursorType, custom: Option<&CursorInfo>) -> i32 {
			let mut changed = {
				let mut cursor = self.view.cursor.lock();
				let changed = *cursor != kind;
				*cursor = kind;
				changed
			};
			if let Some(info) = custom.filter(|i| kind == CursorType::CUSTOM && !i.buffer.is_null() && i.size.width > 0 && i.size.height > 0 && i.size.width <= 256 && i.size.height <= 256) {
				let size = [info.size.width as usize, info.size.height as usize];
				let src = unsafe { std::slice::from_raw_parts(info.buffer.cast::<u8>(), size[0] * size[1] * 4) };
				let mut rgba = vec![0; src.len()];
				swizzle(&mut rgba, src);
				let mut slot = self.view.custom_cursor.lock();
				let hotspot = [info.hotspot.x as f32, info.hotspot.y as f32];
				let scale = info.image_scale_factor.max(0.01);
				if slot.as_ref().is_none_or(|c| c.size != size || c.hotspot != hotspot || c.scale != scale || c.rgba != rgba) {
					let serial = slot.as_ref().map_or(0, |c| c.serial + 1);
					*slot = Some(CustomCursor { size, rgba, hotspot, scale, serial });
					changed = true;
				}
			}
			if changed { self.view.host.wake(); }
			1
		}
		fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
			let title = title.map(ToString::to_string).unwrap_or_default();
			let document = self.view.document.lock().clone();
			let bare = document.split_once("://").map_or(document.as_str(), |(_, rest)| rest);
			// stock blanks a title that is just the url, which is what chromium reports without a <title>
			*self.view.title.lock() = if title == document || title == bare { String::new() } else { title };
			self.view.host.wake();
		}
	}
}

// offscreen cef has no file chooser of its own, so <input type=file> and showSaveFilePicker cancel without this
wrap_dialog_handler! {
	struct Dialogs {}
	impl DialogHandler {
		fn on_file_dialog(&self, _browser: Option<&mut Browser>, mode: FileDialogMode, title: Option<&CefString>, default_file_path: Option<&CefString>,
			_accept_filters: Option<&mut CefStringList>, accept_extensions: Option<&mut CefStringList>, _accept_descriptions: Option<&mut CefStringList>,
			callback: Option<&mut FileDialogCallback>) -> i32 {
			let Some(callback) = callback.cloned() else { return 0 };
			let title = title.map(ToString::to_string).filter(|t| !t.is_empty());
			let path = PathBuf::from(default_file_path.map(ToString::to_string).unwrap_or_default());
			let extensions: Vec<String> = accept_extensions.map(std::mem::take).into_iter().flatten()
				.flat_map(|e| e.split(';').map(|e| e.trim().trim_start_matches('.').to_owned()).collect::<Vec<_>>())
				.filter(|e| !e.is_empty()).collect();
			std::thread::spawn(move || {
				let mut dialog = rfd::FileDialog::new();
				if let Some(title) = &title {
					dialog = dialog.set_title(title);
				}
				if !extensions.is_empty() {
					dialog = dialog.add_filter("Accepted files", &extensions);
				}
				if let Some(dir) = path.parent().filter(|d| d.is_dir()) {
					dialog = dialog.set_directory(dir);
				}
				if let Some(name) = path.file_name() {
					dialog = dialog.set_file_name(name.to_string_lossy());
				}
				let picked = match mode {
					FileDialogMode::SAVE => dialog.save_file().map(|p| vec![p]),
					FileDialogMode::OPEN_MULTIPLE => dialog.pick_files(),
					FileDialogMode::OPEN_FOLDER => dialog.pick_folder().map(|p| vec![p]),
					_ => dialog.pick_file().map(|p| vec![p]),
				};
				match picked {
					Some(paths) => {
						let mut list = CefStringList::new();
						for path in paths {
							list.append(&path.to_string_lossy());
						}
						callback.cont(Some(&mut list));
					}
					None => callback.cancel(),
				}
			});
			1
		}
	}
}

wrap_find_handler! {
	struct Find { view: Arc<View> }
	impl FindHandler {
		fn on_find_result(&self, _browser: Option<&mut Browser>, _identifier: i32, count: i32, _rect: Option<&Rect>, active: i32, _final_update: i32) {
			// CEF sends the active match and total separately, with -1 for unchanged fields.
			let mut matches = self.view.matches.lock();
			if active >= 0 { matches.0 = active; }
			if count >= 0 { matches.1 = count; }
			drop(matches);
			self.view.host.wake();
		}
	}
}

wrap_context_menu_handler! {
	struct Menus { view: Arc<View> }
	impl ContextMenuHandler {
		fn run_context_menu(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, params: Option<&mut ContextMenuParams>,
			model: Option<&mut MenuModel>, callback: Option<&mut RunContextMenuCallback>) -> i32 {
			let (Some(params), Some(model), Some(callback)) = (params, model, callback) else { return 0 };
			let mut items: Vec<Option<MenuItem>> = Vec::new();
			for i in 0..model.count() {
				let id = model.command_id_at(i);
				if model.type_at(i) == MenuItemType::SEPARATOR {
					if items.last().is_some_and(Option::is_some) {
						items.push(None);
					}
				} else if kept(id) && model.is_visible_at(i) != 0 {
					let label = CefString::from(&model.label_at(i)).to_string().replace('&', "");
					items.push(Some(MenuItem { id, label, enabled: model.is_enabled_at(i) != 0 }));
				}
			}
			if items.last().is_some_and(Option::is_none) {
				items.pop();
			}
			if self.view.options.load(Ordering::Relaxed) & OPT_DEVTOOLS != 0 {
				if !items.is_empty() {
					items.push(None);
				}
				items.push(Some(MenuItem { id: INSPECT, label: "Inspect".into(), enabled: true }));
			}
			if items.is_empty() {
				callback.cancel();
			} else {
				*self.view.menu.lock() = Some(Menu { at: [params.xcoord(), params.ycoord()], items, callback: callback.clone() });
				self.view.host.wake();
			}
			1
		}
	}
}

wrap_dev_tools_message_observer! {
	struct Results { view: Arc<View> }
	impl DevToolsMessageObserver {
		fn on_dev_tools_method_result(&self, _browser: Option<&mut Browser>, id: i32, success: i32, result: Option<&[u8]>) {
			if id % 2 == 0 { return; }
			let result = String::from_utf8_lossy(result.unwrap_or_default());
			self.view.log(format!("> #{id} {} {result}", if success != 0 { "ok" } else { "failed" }));
		}
	}
}

wrap_life_span_handler! {
	struct Life { view: Arc<View> }
	impl LifeSpanHandler {
		fn on_after_created(&self, browser: Option<&mut Browser>) {
			*self.view.browser.lock() = browser.cloned();
			self.view.host.wake();
		}
		fn on_before_close(&self, _browser: Option<&mut Browser>) {
			self.view.browser.lock().take();
			self.view.closed.store(true, Ordering::Release);
		}
		fn on_before_popup(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _popup_id: i32, target_url: Option<&CefString>,
			_target_frame_name: Option<&CefString>, _target_disposition: WindowOpenDisposition, _user_gesture: i32, _popup_features: Option<&PopupFeatures>,
			_window_info: Option<&mut WindowInfo>, _client: Option<&mut Option<Client>>, _settings: Option<&mut BrowserSettings>,
			_extra_info: Option<&mut Option<DictionaryValue>>, _no_javascript_access: Option<&mut i32>) -> i32 {
			if let Some(url) = target_url {
				external(&url.to_string());
			}
			1
		}
	}
}

pub fn external(url: &str) {
	let lower = url.to_ascii_lowercase();
	if !lower.starts_with("http://") && !lower.starts_with("https://") {
		return;
	}
	let mut command = if cfg!(windows) {
		let mut c = std::process::Command::new("rundll32");
		c.args(["url.dll,FileProtocolHandler", url]);
		c
	} else {
		let mut c = std::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" });
		c.arg(url);
		c
	};
	if let Ok(mut child) = command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
		std::thread::spawn(move || child.wait());
	}
}

wrap_frame_handler! {
	struct Frames { view: Arc<View> }
	impl FrameHandler {
		fn on_frame_attached(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _reattached: i32) {
			if frame.is_some_and(|f| f.is_main() == 1) {
				self.view.attached.store(true, Ordering::Release);
				self.view.host.wake();
			}
		}
		fn on_main_frame_changed(&self, _browser: Option<&mut Browser>, _old: Option<&mut Frame>, new: Option<&mut Frame>) {
			self.view.attached.store(new.is_some(), Ordering::Release);
		}
	}
}

wrap_load_handler! {
	struct Load { view: Arc<View> }
	impl LoadHandler {
		fn on_load_start(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _transition: TransitionType) {
			let Some(frame) = frame.filter(|f| f.is_main() == 1) else { return };
			self.view.loaded.store(false, Ordering::Release);
			if !stock_page(frame) {
				return;
			}
			self.view.run_in(frame, include_str!("../js/byond.js"));
			if self.view.options.load(Ordering::Relaxed) & OPT_STORAGE != 0 {
				self.view.run_in(frame, &self.view.storage_script());
			}
		}
		fn on_load_end(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _status: i32) {
			let Some(frame) = frame.filter(|f| f.is_main() == 1) else { return };
			let url = frame.url();
			if cef_utf16(&url).iter().copied().eq(self.view.document.lock().encode_utf16()) {
				self.view.loaded.store(true, Ordering::Release);
			}
			self.view.settled.store(true, Ordering::Release);
			self.view.host.wake();
		}
	}
}

wrap_resource_handler! {
	struct Served { view: Arc<View>, path: String, bytes: Arc<Mutex<Option<Arc<[u8]>>>>, at: Arc<Mutex<usize>> }
	impl ResourceHandler {
		fn open(&self, _request: Option<&mut Request>, handle: Option<&mut i32>, callback: Option<&mut Callback>) -> i32 {
			match self.view.host.asset(&self.path) {
				Asset::Ready(bytes) => *self.bytes.lock() = Some(bytes),
				Asset::Missing => {}
				Asset::Pending => {
					let Some(callback) = callback.cloned() else { return 0 };
					if let Some(handle) = handle {
						*handle = 0;
					}
					let (view, path, slot) = (self.view.clone(), self.path.clone(), self.bytes.clone());
					std::thread::spawn(move || {
						let deadline = Instant::now() + Duration::from_secs(15);
						while Instant::now() < deadline {
							match view.host.asset(&path) {
								Asset::Ready(bytes) => {
									*slot.lock() = Some(bytes);
									break;
								}
								Asset::Missing => break,
								Asset::Pending => std::thread::sleep(Duration::from_millis(10)),
							}
						}
						callback.cont();
					});
					return 1;
				}
			}
			if let Some(handle) = handle {
				*handle = 1;
			}
			1
		}
		fn response_headers(&self, response: Option<&mut Response>, length: Option<&mut i64>, _redirect: Option<&mut CefString>) {
			let bytes = self.bytes.lock();
			if let Some(response) = response {
				response.set_status(if bytes.is_some() { 200 } else { 404 });
				let file = self.path.split('?').next().unwrap_or_default();
				response.set_mime_type(Some(&mime(file, bytes.as_deref().unwrap_or_default()).into()));
				response.set_header_by_name(Some(&"Cache-Control".into()), Some(&"no-store".into()), 1);
			}
			if let Some(length) = length {
				*length = bytes.as_ref().map_or(0, |b| b.len() as i64);
			}
		}
		fn read(&self, out: *mut u8, wanted: i32, read: Option<&mut i32>, _callback: Option<&mut ResourceReadCallback>) -> i32 {
			let Some(read) = read else { return 0 };
			*read = 0;
			let bytes = self.bytes.lock();
			let (Some(bytes), false) = (bytes.as_ref(), out.is_null() || wanted <= 0) else { return 0 };
			let mut at = self.at.lock();
			let n = (wanted as usize).min(bytes.len() - *at);
			if n == 0 {
				return 0;
			}
			unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr().add(*at), out, n) };
			*at += n;
			*read = n as i32;
			1
		}
	}
}

wrap_resource_handler! {
	struct ByondResource { view: Arc<View>, url: String, preflight: bool }
	impl ResourceHandler {
		fn open(&self, _request: Option<&mut Request>, handle: Option<&mut i32>, _callback: Option<&mut Callback>) -> i32 {
			if let Some(handle) = handle { *handle = 1; }
			if !self.preflight { self.view.byond(&self.url); }
			1
		}
		fn response_headers(&self, response: Option<&mut Response>, length: Option<&mut i64>, _redirect: Option<&mut CefString>) {
			if let Some(response) = response {
				response.set_status(204);
				response.set_header_by_name(Some(&"Access-Control-Allow-Origin".into()), Some(&ORIGIN.trim_end_matches('/').into()), 1);
				response.set_header_by_name(Some(&"Access-Control-Allow-Methods".into()), Some(&"GET, POST, OPTIONS".into()), 1);
				response.set_header_by_name(Some(&"Access-Control-Allow-Headers".into()), Some(&"Content-Type, X-Requested-With".into()), 1);
				response.set_header_by_name(Some(&"Access-Control-Allow-Credentials".into()), Some(&"true".into()), 1);
				response.set_header_by_name(Some(&"Cache-Control".into()), Some(&"no-store".into()), 1);
			}
			if let Some(length) = length { *length = 0; }
		}
	}
}

wrap_resource_request_handler! {
	struct Resources { view: Arc<View> }
	impl ResourceRequestHandler {
		// the crate's default is 0, which is RV_CANCEL
		fn on_before_resource_load(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _request: Option<&mut Request>, _callback: Option<&mut Callback>) -> ReturnValue {
			ReturnValue::CONTINUE
		}
		fn resource_handler(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, request: Option<&mut Request>) -> Option<ResourceHandler> {
			let request = request?;
			let url = CefString::from(&request.url()).to_string();
			if url.starts_with("byond://") {
				let method = CefString::from(&request.method()).to_string();
				return matches!(method.as_str(), "GET" | "POST" | "OPTIONS")
					.then(|| ByondResource::new(self.view.clone(), url, method == "OPTIONS"));
			}
			let local = url.strip_prefix(ORIGIN)?.split('#').next()?;
			let path = match local.split_once('?') {
				Some((path, query)) => format!("{}?{query}", decode(path)),
				None => decode(local),
			};
			Some(Served::new(self.view.clone(), path, Default::default(), Default::default()))
		}
	}
}

wrap_request_handler! {
	struct Requests { view: Arc<View> }
	impl RequestHandler {
		fn resource_request_handler(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, request: Option<&mut Request>,
			_navigation: i32, _download: i32, initiator: Option<&CefString>, disable: Option<&mut i32>) -> Option<ResourceRequestHandler> {
			let url = CefString::from(&request?.url()).to_string();
			let origin = ORIGIN.trim_end_matches('/');
			let trusted = match initiator {
				Some(initiator) => initiator.to_string() == origin,
				None => frame.is_some_and(|frame| stock_page(frame)),
			};
			if !url.starts_with(ORIGIN) && !(url.starts_with("byond://") && trusted) { return None; }
			if let Some(disable) = disable {
				*disable = 1;
			}
			Some(Resources::new(self.view.clone()))
		}
		fn on_before_browse(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, request: Option<&mut Request>, gesture: i32, _redirect: i32) -> i32 {
			let Some(url) = request.map(|r| CefString::from(&r.url()).to_string()) else { return 0 };
			let web = ["http://", "https://"].iter().any(|s| url.get(..s.len()).is_some_and(|p| p.eq_ignore_ascii_case(s)));
			if web && gesture != 0 && !url.starts_with(ORIGIN) && frame.is_some_and(|f| f.is_main() != 0) {
				external(&url);
				return 1;
			}
			let document = self.view.document.lock().clone();
			let topic = url.strip_prefix(&document).and_then(|rest| rest.strip_prefix('?'));
			if !url.starts_with("byond://") && topic.is_none() {
				return 0;
			}
			match topic {
				Some(query) => self.view.host.topic(&self.view.name, query),
				None => self.view.byond(&url),
			}
			1
		}
	}
}

const LOCAL_NETWORK_PERMISSIONS: u32 =
	sys::cef_permission_request_types_t::CEF_PERMISSION_TYPE_LOCAL_NETWORK_ACCESS_DEPRECATED as u32
		| sys::cef_permission_request_types_t::CEF_PERMISSION_TYPE_LOCAL_NETWORK as u32
		| sys::cef_permission_request_types_t::CEF_PERMISSION_TYPE_LOOPBACK_NETWORK as u32;

// pages served through ResourceHandler have no real socket peer, so chromium treats them
// as public and prompts for local/loopback access on localhost websockets; offscreen cef
// has no prompt UI and defaults to IGNORE without this
wrap_permission_handler! {
	struct Permissions {}
	impl PermissionHandler {
		fn on_show_permission_prompt(&self, _browser: Option<&mut Browser>, _prompt_id: u64, requesting_origin: Option<&CefString>,
			requested_permissions: u32, callback: Option<&mut PermissionPromptCallback>) -> i32 {
			let local = requesting_origin.is_some_and(|o| o.to_string().trim_end_matches('/') == ORIGIN.trim_end_matches('/'));
			if local && requested_permissions != 0 && requested_permissions & !LOCAL_NETWORK_PERMISSIONS == 0
				&& let Some(callback) = callback
			{
				callback.cont(PermissionRequestResult::ACCEPT);
				return 1;
			}
			0
		}
	}
}

// The native inspector needs its own client so its lifetime is separate from the game page.
wrap_client! {
	struct Inspector {}
	impl Client {}
}

wrap_client! {
	struct Client_ { view: Arc<View> }
	impl Client {
		fn find_handler(&self) -> Option<FindHandler> { Some(Find::new(self.view.clone())) }
		fn render_handler(&self) -> Option<RenderHandler> { Some(Render::new(self.view.clone())) }
		fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(Life::new(self.view.clone())) }
		fn load_handler(&self) -> Option<LoadHandler> { Some(Load::new(self.view.clone())) }
		fn frame_handler(&self) -> Option<FrameHandler> { Some(Frames::new(self.view.clone())) }
		fn display_handler(&self) -> Option<DisplayHandler> { Some(Console::new(self.view.clone())) }
		fn context_menu_handler(&self) -> Option<ContextMenuHandler> { Some(Menus::new(self.view.clone())) }
		fn dialog_handler(&self) -> Option<DialogHandler> { Some(Dialogs::new()) }
		fn permission_handler(&self) -> Option<PermissionHandler> { Some(Permissions::new()) }
		fn request_handler(&self) -> Option<RequestHandler> { Some(Requests::new(self.view.clone())) }
		fn on_process_message_received(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, source: ProcessId, message: Option<&mut ProcessMessage>) -> i32 {
			let (Some(frame), Some(message)) = (frame, message) else { return 0 };
			if source != ProcessId::RENDERER || CefString::from(&message.name()).to_string() != bridge::POST || !stock_page(frame) {
				return 0;
			}
			if let Some(args) = message.argument_list() {
				self.view.message(&CefString::from(&args.string(0)).to_string());
			}
			1
		}
	}
}

fn mime(path: &str, bytes: &[u8]) -> &'static str {
	if bytes.starts_with(b"\x89PNG") {
		return "image/png";
	}
	if bytes.starts_with(b"GIF8") {
		return "image/gif";
	}
	match path.rsplit('.').next().unwrap_or("") {
		"js" => "application/javascript",
		"css" => "text/css",
		"json" => "application/json",
		"html" | "htm" => "text/html",
		"svg" => "image/svg+xml",
		"ttf" => "font/ttf",
		"otf" => "font/otf",
		"woff" => "font/woff",
		"woff2" => "font/woff2",
		"png" => "image/png",
		"jpg" | "jpeg" => "image/jpeg",
		_ => "application/octet-stream",
	}
}

fn encode_path(path: &str) -> String {
	path.bytes()
		.map(|b| match b {
			b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => (b as char).to_string(),
			b => format!("%{b:02X}"),
		})
		.collect()
}

pub struct WebView {
	view: Arc<View>,
}

impl WebView {
	pub fn new(name: &str, file: &str, options: u32, host: Arc<dyn Host>, fps: u32, background: u32, sink: Option<Sink>, request_paint: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
		// Loading the first page directly avoids a spurious about:blank history entry.
		let url = format!("{ORIGIN}{}", encode_path(file));
		let shared = i32::from(sink.is_some());
		let view = Arc::new(View {
			name: name.to_owned(),
			host,
			browser: Mutex::new(None),
			geometry: Mutex::new(Geometry { size: [300, 300], scale: 1.0, ..Default::default() }),
			requested: Mutex::new(None),
			paint: Mutex::new(Paint::default()),
			sink,
			request_paint,
			popup: Mutex::new(None),
			cursor: Mutex::new(CursorType::POINTER),
			custom_cursor: Mutex::new(None),
			title: Mutex::default(),
			tooltip: Mutex::default(),
			menu: Mutex::new(None),
			matches: Mutex::default(),
			document: Mutex::new(url.clone()),
			pending: Mutex::new(None),
			settled: AtomicBool::new(false),
			attached: AtomicBool::new(false),
			options: AtomicU32::new(options),
			zoom: Mutex::new(0.0),
			loaded: AtomicBool::new(false),
			closed: AtomicBool::new(false),
			console: Mutex::default(),
			observer: Mutex::new(None),
			evaluations: AtomicU32::new(0),
		});
		let mut client = Client_::new(view.clone());
		let info = WindowInfo { shared_texture_enabled: shared, ..WindowInfo::default().set_as_windowless(Default::default()) };
		let settings = BrowserSettings { windowless_frame_rate: fps.clamp(1, 240) as i32, background_color: background, ..Default::default() };
		if browser_host_create_browser(Some(&info), Some(&mut client), Some(&url.as_str().into()), Some(&settings), None, None) != 1 {
			return Err("CEF could not create a browser".into());
		}
		VIEWS.lock().retain(|v| v.strong_count() > 0);
		VIEWS.lock().push(Arc::downgrade(&view));
		Ok(Self { view })
	}

	fn host(&self) -> Option<BrowserHost> {
		self.view.browser.lock().as_ref().and_then(|b| b.host())
	}

	pub fn ready(&self) -> bool {
		self.view.browser.lock().is_some()
	}

	pub fn loaded(&self) -> bool {
		self.view.loaded.load(Ordering::Acquire)
	}

	pub fn open(&self, file: &str) {
		let url = format!("{ORIGIN}{}", encode_path(file));
		self.view.loaded.store(false, Ordering::Release);
		*self.view.document.lock() = url.clone();
		*self.view.pending.lock() = Some(url);
	}

	pub fn tick(&self) {
		if self.view.pending.lock().is_some() {
			post_task(ThreadId::UI, Some(&mut Navigate::new(self.view.clone())));
		}
	}

	pub fn blank(&self) {
		self.view.loaded.store(false, Ordering::Release);
		self.view.document.lock().clear();
		*self.view.pending.lock() = Some("about:blank".into());
		self.tick();
	}

	pub fn call(&self, function: &str, params: &str) {
		if identifier_path(function) {
			let params = params.trim_matches(|c: char| c.is_ascii_whitespace());
			let mut arguments: Vec<String> = params.split(['&', ';']).map(decode).collect();
			if params.is_empty() || params.ends_with(['&', ';']) {
				arguments.pop();
			}
			self.view.run(&call_many(function, &arguments));
		}
	}

	pub fn set_options(&self, bits: u32) {
		let was = self.view.options.swap(bits, Ordering::Relaxed);
		if bits & !was & OPT_STORAGE != 0 && self.view.document.lock().starts_with(ORIGIN) {
			self.view.run(&self.view.storage_script());
		}
	}

	pub fn options(&self) -> u32 {
		self.view.options.load(Ordering::Relaxed)
	}

	// queued behind the mouse events already sent, so cef turns each into screen coordinates
	// with the origin it was measured against; a page dragging itself fed back on that otherwise
	pub fn resize(&self, size: [i32; 2], scale: f32, origin: [i32; 2], screen: [i32; 2]) {
		let next = Geometry { size, scale, origin, screen };
		if self.view.requested.lock().replace(next) != Some(next) {
			post_task(ThreadId::UI, Some(&mut Place::new(self.view.clone(), next)));
		}
	}

	pub fn paint_ready(&self, size: [usize; 2]) -> bool {
		let paint = self.view.paint.lock();
		paint.size == size && paint.dirty.is_some()
	}

	pub fn take_paint(&self, size: [usize; 2], f: impl FnOnce(&Paint, [usize; 4])) {
		let mut paint = self.view.paint.lock();
		if paint.size == size && let Some(dirty) = paint.dirty.take() {
			f(&paint, dirty);
		}
	}

	pub fn popup<T>(&self, f: impl FnOnce(Option<&mut Popup>) -> T) -> T {
		f(self.view.popup.lock().as_mut())
	}

	pub fn cursor(&self) -> CursorType {
		*self.view.cursor.lock()
	}

	pub fn tooltip(&self) -> String {
		self.view.tooltip.lock().clone()
	}

	pub fn menu<T>(&self, f: impl FnOnce(&Menu) -> T) -> Option<T> {
		self.view.menu.lock().as_ref().map(f)
	}

	pub fn pick(&self, id: Option<i32>) {
		let Some(menu) = self.view.menu.lock().take() else { return };
		match id {
			Some(INSPECT) => {
				menu.callback.cancel();
				self.devtools(Some(menu.at));
			}
			Some(id) => menu.callback.cont(id, Default::default()),
			None => menu.callback.cancel(),
		}
	}

	pub fn title(&self) -> String {
		self.view.title.lock().clone()
	}

	pub fn custom_cursor<T>(&self, f: impl FnOnce(&CustomCursor) -> T) -> Option<T> {
		self.view.custom_cursor.lock().as_ref().map(f)
	}

	pub fn find(&self, text: &str, forward: bool) {
		if text.is_empty() { *self.view.matches.lock() = (0, 0); }
		if let Some(host) = self.host() {
			if text.is_empty() {
				host.stop_finding(1);
			} else if self.options() & OPT_FIND != 0 {
				// CEF restarts when the text changes. Passing 0 for find_next only counts matches.
				host.find(Some(&text.into()), forward.into(), 0, 1);
			}
		}
	}

	pub fn matches(&self) -> (i32, i32) {
		*self.view.matches.lock()
	}

	// stock opens devtools only with the devtools browser-option (F12 and the menu's Inspect)
	pub fn devtools(&self, at: Option<[i32; 2]>) {
		if self.options() & OPT_DEVTOOLS == 0 {
			return;
		}
		if let Some(host) = self.host() {
			let point = at.map(|[x, y]| cef::Point { x, y });
			let window = WindowInfo::default();
			#[cfg(windows)]
			let window = window.set_as_popup(Default::default(), "DevTools");
			host.show_dev_tools(Some(&window), Some(&mut Inspector::new()), Some(&BrowserSettings::default()), point.as_ref());
		}
	}

	pub fn focus(&self, focused: bool) {
		if let Some(host) = self.host() {
			host.set_focus(i32::from(focused));
		}
	}

	pub fn mouse_move(&self, event: &MouseEvent, leave: bool) {
		if let Some(host) = self.host() {
			host.send_mouse_move_event(Some(event), i32::from(leave));
		}
	}

	pub fn mouse_click(&self, event: &MouseEvent, button: MouseButtonType, up: bool, clicks: i32) {
		if let Some(host) = self.host() {
			host.send_mouse_click_event(Some(event), button, i32::from(up), clicks);
		}
	}

	pub fn wheel(&self, event: &MouseEvent, dx: i32, dy: i32) {
		if let Some(host) = self.host() {
			// Chromium handles Ctrl+wheel itself, even in windowless mode.
			let mut wheel = event.clone();
			if self.options() & OPT_ZOOM == 0 {
				wheel.modifiers &= !(EventFlags::EVENTFLAG_CONTROL_DOWN.0 as u32);
			}
			host.send_mouse_wheel_event(Some(&wheel), dx, dy);
		}
	}

	pub fn key(&self, event: &KeyEvent) {
		if let Some(host) = self.host() {
			host.send_key_event(Some(event));
		}
	}

	pub fn name(&self) -> &str {
		&self.view.name
	}

	pub fn url(&self) -> String {
		self.view.browser.lock().as_ref().and_then(|b| b.main_frame()).map(|f| String::from_utf16_lossy(cef_utf16(&f.url()))).unwrap_or_default()
	}

	pub fn sizes(&self) -> ([i32; 2], [usize; 2], f32) {
		let g = self.view.geometry.lock();
		(g.size, self.view.paint.lock().size, g.scale)
	}

	pub fn closed(&self) -> bool {
		self.view.closed.load(Ordering::Acquire)
	}

	pub fn zoom_percent(&self) -> f64 {
		// The debugger also needs to see changes from Ctrl+wheel.
		post_task(ThreadId::UI, Some(&mut ReadZoom::new(self.view.clone())));
		100.0 * 1.2f64.powf(*self.view.zoom.lock())
	}

	pub fn zoom(&self, step: i32) {
		if self.options() & OPT_ZOOM == 0 { return; }
		let command = match step.signum() {
			-1 => ZoomCommand::OUT,
			0 => ZoomCommand::RESET,
			_ => ZoomCommand::IN,
		};
		if let Some(host) = self.host() { host.zoom(command); }
	}

	pub fn refresh(&self, bypass_cache: bool) {
		if self.options() & OPT_REFRESH == 0 { return; }
		let browser = self.view.browser.lock().clone();
		if let Some(browser) = browser {
			if bypass_cache { browser.reload_ignore_cache(); } else { browser.reload(); }
		}
	}

	pub fn console(&self) -> Vec<String> {
		self.view.console.lock().iter().cloned().collect()
	}

	pub fn clear_console(&self) {
		self.view.console.lock().clear();
	}

	pub fn evaluate(&self, script: &str) {
		let Some(host) = self.host() else { return };
		let mut observer = self.view.observer.lock();
		if observer.is_none() {
			let mut results = Results::new(self.view.clone());
			*observer = host.add_dev_tools_message_observer(Some(&mut results));
		}
		let id = self.view.evaluations.fetch_add(2, Ordering::Relaxed) as i32 + 1;
		let script = js_string(script);
		let message = format!(r#"{{"id":{id},"method":"Runtime.evaluate","params":{{"expression":{script},"returnByValue":true,"awaitPromise":true}}}}"#);
		host.send_dev_tools_message(Some(message.as_bytes()));
		drop(observer);
		self.view.log(format!("< #{id}"));
	}

	fn focused_frame(&self) -> Option<Frame> {
		self.view.browser.lock().as_ref().and_then(|b| b.focused_frame())
	}

	pub fn copy(&self) {
		if let Some(frame) = self.focused_frame() {
			frame.copy();
		}
	}

	pub fn cut(&self) {
		if let Some(frame) = self.focused_frame() {
			frame.cut();
		}
	}

	// `text` is nc's clipboard; chromium's own is only the real one where it isn't hosted
	pub fn paste(&self, text: &str) {
		clipboard::set_text(text);
		if let Some(frame) = self.focused_frame() {
			frame.paste();
		}
	}

	pub fn release(&self) {
		if let Some(host) = self.host() {
			host.send_capture_lost_event();
		}
	}

	pub fn set_fps(&self, fps: u32) {
		if let Some(host) = self.host() {
			host.set_windowless_frame_rate(fps.clamp(1, 240) as i32);
		}
	}
}

impl Drop for WebView {
	fn drop(&mut self) {
		if let Some(host) = self.host() {
			host.close_dev_tools();
			host.close_browser(1);
		}
	}
}
