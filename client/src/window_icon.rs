use std::sync::Arc;

use eframe::egui;

pub const DEFAULT: &[u8] = include_bytes!("../ui/icon.png");

#[derive(Default)]
pub struct WindowIcon {
	// skin icon name on screen, "" for ours; None until the first frame puts one up
	shown: Option<String>,
	#[cfg(target_os = "linux")]
	wayland: wayland::Slot,
}

impl WindowIcon {
	#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
	pub fn show(&mut self, ctx: &egui::Context, frame: &eframe::Frame, name: &str, png: &[u8]) {
		if self.shown.as_deref() == Some(name) {
			return;
		}
		self.shown = Some(name.to_owned());
		let image = match image::load_from_memory(png) {
			Ok(image) => image.into_rgba8(),
			Err(error) => return eprintln!("[icon] decoding {name:?}: {error}"),
		};
		// winit 0.30 drops icons on the floor under wayland, so we speak the protocol ourselves
		#[cfg(target_os = "linux")]
		if let Some(window) = frame.winit_window() {
			self.wayland.set(window, &image);
			ctx.request_repaint();
		}
		let data = egui::IconData { width: image.width(), height: image.height(), rgba: image.into_raw() };
		ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(Arc::new(data))));
	}
}

#[cfg(target_os = "linux")]
mod wayland {
	use std::{
		ffi::c_void,
		fs::File,
		io::Write,
		os::fd::{AsFd, FromRawFd},
		ptr::NonNull,
	};

	use image::RgbaImage;
	use wayland_client::{
		Connection, Dispatch, EventQueue, Proxy, QueueHandle,
		backend::{Backend, ObjectId},
		delegate_noop,
		globals::{GlobalListContents, registry_queue_init},
		protocol::{
			wl_buffer::WlBuffer,
			wl_registry::{self, WlRegistry},
			wl_shm::{self, WlShm},
			wl_shm_pool::WlShmPool,
		},
	};
	use wayland_protocols::xdg::{
		shell::client::xdg_toplevel::XdgToplevel,
		toplevel_icon::v1::client::{xdg_toplevel_icon_manager_v1::XdgToplevelIconManagerV1, xdg_toplevel_icon_v1::XdgToplevelIconV1},
	};
	use winit::{
		platform::wayland::WindowExtWayland,
		raw_window_handle::{HasDisplayHandle, RawDisplayHandle},
		window::Window,
	};

	struct Ignore;

	impl Dispatch<WlRegistry, GlobalListContents> for Ignore {
		fn event(_: &mut Self, _: &WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
	}
	delegate_noop!(Ignore: ignore WlShm);
	delegate_noop!(Ignore: ignore WlBuffer);
	delegate_noop!(Ignore: ignore XdgToplevelIconManagerV1);
	delegate_noop!(Ignore: WlShmPool);
	delegate_noop!(Ignore: XdgToplevelIconV1);

	// a guest on winit's wl_display; kept around because dropping it tears down our queue under live proxies
	pub struct Icons {
		conn: Connection,
		queue: EventQueue<Ignore>,
		shm: WlShm,
		manager: XdgToplevelIconManagerV1,
	}

	#[derive(Default)]
	pub enum Slot {
		#[default]
		Untried,
		Ready(Icons),
		Unsupported,
	}

	impl Slot {
		pub fn set(&mut self, window: &Window, image: &RgbaImage) {
			let Some(toplevel) = window.xdg_toplevel() else { return };
			if let Slot::Untried = self {
				*self = match Icons::new(window) {
					Ok(icons) => Slot::Ready(icons),
					Err(error) => {
						eprintln!("[icon] {error}");
						Slot::Unsupported
					}
				};
			}
			let Slot::Ready(icons) = self else { return };
			match icons.set(toplevel, image) {
				Ok(size) => eprintln!("[icon] set {size}x{size} via xdg-toplevel-icon"),
				Err(error) => eprintln!("[icon] {error}"),
			}
		}
	}

	impl Icons {
		fn new(window: &Window) -> Result<Self, String> {
			let RawDisplayHandle::Wayland(handle) = window.display_handle().map_err(|e| e.to_string())?.as_raw() else {
				return Err("no wayland display handle".into());
			};
			// SAFETY: winit's event loop owns the display and outlives the app, which owns this
			let conn = Connection::from_backend(unsafe { Backend::from_foreign_display(handle.display.as_ptr().cast()) });
			let (globals, queue) = registry_queue_init::<Ignore>(&conn).map_err(|e| e.to_string())?;
			let qh = queue.handle();
			let manager = globals.bind(&qh, 1..=1, ()).map_err(|_| "compositor has no xdg-toplevel-icon")?;
			let shm = globals.bind(&qh, 1..=1, ()).map_err(|e| format!("wl_shm: {e}"))?;
			Ok(Self { conn, queue, shm, manager })
		}

		fn set(&mut self, toplevel: NonNull<c_void>, image: &RgbaImage) -> Result<u32, String> {
			// the protocol only takes square buffers, so letterbox into one
			let size = image.width().max(image.height());
			let (left, top) = ((size - image.width()) / 2, (size - image.height()) / 2);
			let mut pixels = vec![0u8; (size * size * 4) as usize];
			for (x, y, p) in image.enumerate_pixels() {
				let [r, g, b, a] = p.0;
				let premultiply = |c: u8| (u16::from(c) * u16::from(a) / 255) as u8;
				let at = (((y + top) * size + x + left) * 4) as usize;
				pixels[at..at + 4].copy_from_slice(&[premultiply(b), premultiply(g), premultiply(r), a]);
			}
			// SAFETY: plain syscall, and the fd it hands back is ours alone
			let fd = unsafe { libc::memfd_create(c"nc-icon".as_ptr(), libc::MFD_CLOEXEC) };
			if fd < 0 {
				return Err(format!("memfd_create: {}", std::io::Error::last_os_error()));
			}
			let mut file = unsafe { File::from_raw_fd(fd) };
			file.write_all(&pixels).map_err(|e| e.to_string())?;
			// SAFETY: winit's toplevel lives as long as the window we were handed
			let id = unsafe { ObjectId::from_ptr(XdgToplevel::interface(), toplevel.as_ptr().cast()) }.map_err(|e| e.to_string())?;
			let toplevel = XdgToplevel::from_id(&self.conn, id).map_err(|e| e.to_string())?;
			let qh = self.queue.handle();
			let edge = size as i32;
			let pool = self.shm.create_pool(file.as_fd(), pixels.len() as i32, &qh, ());
			let buffer = pool.create_buffer(0, edge, edge, edge * 4, wl_shm::Format::Argb8888, &qh, ());
			let icon = self.manager.create_icon(&qh, ());
			icon.add_buffer(&buffer, 1);
			self.manager.set_icon(&toplevel, Some(&icon));
			// the toplevel keeps its icon after these go; the buffer only has to outlive the icon object
			icon.destroy();
			buffer.destroy();
			pool.destroy();
			self.conn.flush().map_err(|e| e.to_string())?;
			self.queue.dispatch_pending(&mut Ignore).map_err(|e| e.to_string())?;
			Ok(size)
		}
	}
}
