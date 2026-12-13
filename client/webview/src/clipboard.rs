// the two functions libs/cef-nc-clipboard.patch adds to libcef.so. on wayland an offscreen chromium
// can't touch the system clipboard, so it keeps one in memory and nc, which has focus, mirrors it
use std::{ffi::c_void, sync::OnceLock};

type Changed = unsafe extern "C" fn(*const u8, usize, *mut c_void);

struct Hooks {
	observe: unsafe extern "C" fn(Changed, *mut c_void),
	set_text: unsafe extern "C" fn(*const u8, usize),
}

fn hooks() -> Option<&'static Hooks> {
	#[cfg(target_os = "linux")]
	{
		static HOOKS: OnceLock<Option<Hooks>> = OnceLock::new();
		HOOKS.get_or_init(|| {
			std::env::var_os("WAYLAND_DISPLAY")?;
			let find = |name: &std::ffi::CStr| unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
			let observe = find(c"cef_nc_clipboard_observe");
			let set_text = find(c"cef_nc_clipboard_set_text");
			(!observe.is_null() && !set_text.is_null()).then(|| unsafe {
				Hooks { observe: std::mem::transmute(observe), set_text: std::mem::transmute(set_text) }
			})
		}).as_ref()
	}
	#[cfg(not(target_os = "linux"))]
	None
}

pub fn hosted() -> bool {
	hooks().is_some()
}

static SINK: OnceLock<Box<dyn Fn(String) + Send + Sync>> = OnceLock::new();

unsafe extern "C" fn changed(text: *const u8, length: usize, _: *mut c_void) {
	if let Some(sink) = SINK.get() {
		sink(String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(text, length) }).into_owned());
	}
}

// everything a page copies lands in `sink`
pub fn mirror(sink: impl Fn(String) + Send + Sync + 'static) {
	if let Some(hooks) = hooks() && SINK.set(Box::new(sink)).is_ok() {
		unsafe { (hooks.observe)(changed, std::ptr::null_mut()) }
	}
}

pub(crate) fn set_text(text: &str) {
	if let Some(hooks) = hooks() {
		unsafe { (hooks.set_text)(text.as_ptr(), text.len()) }
	}
}
