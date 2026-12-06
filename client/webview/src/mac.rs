// everything CEF needs from macOS: loading the framework, the NSApplication methods chromium calls, and running CEF's message loop on the main thread

use std::{
	sync::{
		OnceLock,
		atomic::{AtomicBool, AtomicU64, Ordering},
	},
	time::Duration,
};

use cef::{args::Args, library_loader::LibraryLoader, sandbox::Sandbox};
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::{
	MainThreadMarker,
	ffi::{class_addMethod, class_addProtocol},
	runtime::{AnyClass, AnyObject, AnyProtocol, Bool, Imp, Sel},
	sel,
};
use objc2_app_kit::NSApplication;

// sandbox (helpers only) and framework stay loaded until exit, dropping them unloads the framework
pub(crate) fn load(args: &Args) {
	let exe = std::env::current_exe().expect("no current exe");
	let helper = std::env::args().any(|a| a.starts_with("--type="));
	if helper {
		let mut sandbox = Sandbox::new();
		sandbox.initialize(&args.as_main_args());
		std::mem::forget(sandbox);
	}
	let loader = LibraryLoader::new(&exe, helper);
	assert!(loader.load(), "could not load the Chromium Embedded Framework");
	std::mem::forget(loader);
}

// CEF looks for its framework and helpers in the outermost .app, which is BYOLD.app since the client sits inside it, so point it at our own bundle
pub(crate) fn bundle_paths(settings: &mut cef::Settings) {
	let exe = std::env::current_exe().expect("no current exe");
	let bundle = exe.ancestors().nth(3).expect("client is not inside a .app bundle");
	let path = |p: &std::path::Path| cef::CefString::from(p.to_string_lossy().as_ref());
	settings.main_bundle_path = path(bundle);
	settings.framework_dir_path = path(&bundle.join("Contents/Frameworks/Chromium Embedded Framework.framework"));
}

static HANDLING_SEND_EVENT: AtomicBool = AtomicBool::new(false);
static ORIGINAL_SEND_EVENT: OnceLock<SendEvent> = OnceLock::new();

type SendEvent = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);

unsafe extern "C-unwind" fn is_handling_send_event(_app: *mut AnyObject, _sel: Sel) -> Bool {
	Bool::new(HANDLING_SEND_EVENT.load(Ordering::Relaxed))
}

unsafe extern "C-unwind" fn set_handling_send_event(_app: *mut AnyObject, _sel: Sel, handling: Bool) {
	HANDLING_SEND_EVENT.store(handling.as_bool(), Ordering::Relaxed);
}

// cefclient's CefScopedSendingEvent: the flag is on for the duration of every sendEvent:
unsafe extern "C-unwind" fn send_event(app: *mut AnyObject, sel: Sel, event: *mut AnyObject) {
	let was = HANDLING_SEND_EVENT.swap(true, Ordering::Relaxed);
	if let Some(original) = ORIGINAL_SEND_EVENT.get() {
		unsafe { original(app, sel, event) };
	}
	HANDLING_SEND_EVENT.store(was, Ordering::Relaxed);
}

// chromium sends isHandlingSendEvent/setHandlingSendEvent: to NSApp and crashes on "unrecognized selector" without them.
// winit uses a plain NSApplication, so they go on that class. must run on the main thread before CEF starts
pub fn install_app_protocol() {
	let mtm = MainThreadMarker::new().expect("install_app_protocol off the main thread");
	let app = NSApplication::sharedApplication(mtm);
	let class: &AnyClass = app.class();
	let class_ptr = std::ptr::from_ref(class).cast_mut();
	unsafe {
		let getter = std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> Bool, Imp>(is_handling_send_event);
		let setter = std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, Sel, Bool), Imp>(set_handling_send_event);
		class_addMethod(class_ptr, sel!(isHandlingSendEvent), getter, c"B@:".as_ptr());
		class_addMethod(class_ptr, sel!(setHandlingSendEvent:), setter, c"v@:B".as_ptr());
		// cefsimple's NSApp declares these too. CefAppProtocol isn't registered by the framework, so it can't be added
		for name in [c"CrAppProtocol", c"CrAppControlProtocol"] {
			if let Some(protocol) = AnyProtocol::get(name) {
				class_addProtocol(class_ptr, protocol);
			}
		}
		let method = class.instance_method(sel!(sendEvent:)).expect("NSApplication has no sendEvent:");
		let original = method.set_implementation(std::mem::transmute::<SendEvent, Imp>(send_event));
		let _ = ORIGINAL_SEND_EVENT.set(std::mem::transmute::<Imp, SendEvent>(original));
	}
}

// CEF's external_message_pump: it asks for do_message_loop_work calls through schedule(), from any thread.
// each request bumps GENERATION, and a queued pump whose generation is stale does nothing, which is the "cancel the pending call" the header asks for
static GENERATION: AtomicU64 = AtomicU64::new(0);
static PUMPING: AtomicBool = AtomicBool::new(false);
static STOPPED: AtomicBool = AtomicBool::new(false);
// CEF doesn't always ask in time on its own (cefclient pumps at least this often too)
const FALLBACK: Duration = Duration::from_millis(33);

pub(crate) fn schedule(delay_ms: i64) {
	schedule_in(Duration::from_millis(delay_ms.max(0) as u64).min(FALLBACK));
}

fn schedule_in(delay: Duration) {
	let generation = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
	let work = move || pump(generation);
	if delay.is_zero() {
		DispatchQueue::main().exec_async(work);
	} else if let Ok(when) = DispatchTime::try_from(delay) {
		let _ = DispatchQueue::main().after(when, work);
	}
}

fn pump(generation: u64) {
	if STOPPED.load(Ordering::Acquire) || GENERATION.load(Ordering::Acquire) != generation {
		return;
	}
	// a nested run loop inside do_message_loop_work (context menus, drags) can drain the main queue and land back here
	if !PUMPING.swap(true, Ordering::AcqRel) {
		cef::do_message_loop_work();
		PUMPING.store(false, Ordering::Release);
	}
	// if CEF asked for another pump while working, that one is already queued and adds the fallback when it runs
	if GENERATION.load(Ordering::Acquire) == generation {
		schedule_in(FALLBACK);
	}
}

// pump synchronously until done() says CEF has finished closing, then stop the queued pumps for good
pub(crate) fn drain(done: impl Fn() -> bool) {
	let deadline = std::time::Instant::now() + Duration::from_secs(2);
	while !done() && std::time::Instant::now() < deadline {
		cef::do_message_loop_work();
		std::thread::sleep(Duration::from_millis(10));
	}
	STOPPED.store(true, Ordering::Release);
}
