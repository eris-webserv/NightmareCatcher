#![cfg_attr(windows, windows_subsystem = "windows")]

// CEF launches this for its child processes (gpu, renderer, ...), so they don't have to load the whole client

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

fn main() {
	preload_gbm();
	// None means it wasn't started as a CEF child, which only happens if someone runs it by hand
	std::process::exit(nc_webview::subprocess().unwrap_or(1));
}
