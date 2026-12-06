use std::io::{BufRead, Write};
use std::path::PathBuf;

// next to the binary would be inside the signed .app, which breaks its signature, so mac uses the usual logs folder
#[cfg(target_os = "macos")]
fn directory() -> std::io::Result<PathBuf> {
	let home = std::env::var_os("HOME").ok_or_else(|| std::io::Error::other("no home directory"))?;
	Ok(PathBuf::from(home).join("Library/Logs/NightmareCatcher"))
}

#[cfg(not(target_os = "macos"))]
fn directory() -> std::io::Result<PathBuf> {
	let exe = std::env::current_exe()?;
	let root = exe
		.ancestors()
		.find(|path| path.file_name().is_some_and(|name| name == "versions"))
		.and_then(|path| path.parent())
		.or_else(|| exe.parent())
		.ok_or_else(|| std::io::Error::other("cannot locate install directory"))?;
	Ok(root.join("nc-log"))
}

// tees our stderr (and every cef child that inherits it) into a per-session file
#[cfg(unix)]
fn tee() -> std::io::Result<PathBuf> {
	use std::os::fd::FromRawFd;
	let directory = directory()?;
	std::fs::create_dir_all(&directory)?;
	let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(std::io::Error::other)?.as_secs();
	let path = directory.join(format!("nc-{stamp}-{}.log", std::process::id()));
	let mut file = std::fs::File::create(&path)?;
	let mut pipe = [0; 2];
	if unsafe { libc::pipe(pipe.as_mut_ptr()) } != 0 {
		return Err(std::io::Error::last_os_error());
	}
	let original = unsafe { libc::dup(2) };
	if original < 0 || unsafe { libc::dup2(pipe[1], 2) } < 0 {
		return Err(std::io::Error::last_os_error());
	}
	unsafe { libc::close(pipe[1]) };
	let reader = std::io::BufReader::new(unsafe { std::fs::File::from_raw_fd(pipe[0]) });
	let mut terminal = unsafe { std::fs::File::from_raw_fd(original) };
	let started = std::time::Instant::now();
	std::thread::Builder::new().name("session-log".into()).spawn(move || {
		for line in reader.split(b'\n').map_while(Result::ok) {
			let _ = terminal.write_all(&line).and_then(|_| terminal.write_all(b"\n"));
			let _ = write!(file, "[{:10.3}] ", started.elapsed().as_secs_f64())
				.and_then(|_| file.write_all(&line))
				.and_then(|_| file.write_all(b"\n"))
				.and_then(|_| file.flush());
		}
	})?;
	Ok(path)
}

// same idea as unix, but we only catch our own stderr here. cef children log to cef.log in the profile instead
#[cfg(windows)]
fn tee() -> std::io::Result<PathBuf> {
	use std::mem::ManuallyDrop;
	use std::os::windows::io::{FromRawHandle, IntoRawHandle, OwnedHandle};
	use windows::Win32::{
		Foundation::HANDLE,
		System::Console::{GetStdHandle, STD_ERROR_HANDLE, SetStdHandle},
	};
	let directory = directory()?;
	std::fs::create_dir_all(&directory)?;
	let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(std::io::Error::other)?.as_secs();
	let path = directory.join(format!("nc-{stamp}-{}.log", std::process::id()));
	let mut file = std::fs::File::create(&path)?;
	let (reader, writer) = std::io::pipe()?;
	// a gui-subsystem process has no console, so this is usually null or invalid and we just skip the terminal
	let mut terminal = unsafe { GetStdHandle(STD_ERROR_HANDLE) }
		.ok()
		.filter(|handle| !handle.is_invalid())
		.map(|handle| ManuallyDrop::new(unsafe { std::fs::File::from_raw_handle(handle.0) }));
	unsafe { SetStdHandle(STD_ERROR_HANDLE, HANDLE(OwnedHandle::from(writer).into_raw_handle())) }.map_err(std::io::Error::other)?;
	let reader = std::io::BufReader::new(reader);
	let started = std::time::Instant::now();
	std::thread::Builder::new().name("session-log".into()).spawn(move || {
		for line in reader.split(b'\n').map_while(Result::ok) {
			if let Some(terminal) = terminal.as_mut() {
				let _ = terminal.write_all(&line).and_then(|_| terminal.write_all(b"\n"));
			}
			let _ = write!(file, "[{:10.3}] ", started.elapsed().as_secs_f64())
				.and_then(|_| file.write_all(&line))
				.and_then(|_| file.write_all(b"\n"))
				.and_then(|_| file.flush());
		}
	})?;
	Ok(path)
}

#[cfg(not(any(unix, windows)))]
fn tee() -> std::io::Result<PathBuf> {
	Err(std::io::Error::other("not on this platform yet"))
}

pub fn start(mode: &str) {
	let path = tee().map_err(|error| eprintln!("[log] session log unavailable: {error}")).ok();
	eprintln!("[log] NightmareCatcher {} {mode}", crate::build_info::current());
	eprintln!("[log] {} {} pid {}", std::env::consts::OS, std::env::consts::ARCH, std::process::id());
	for key in ["XDG_SESSION_TYPE", "WAYLAND_DISPLAY", "DISPLAY", "XDG_CURRENT_DESKTOP", "LIBGL_ALWAYS_SOFTWARE", "APPIMAGE"] {
		if let Some(value) = std::env::var_os(key) {
			eprintln!("[log] {key}={}", value.to_string_lossy());
		}
	}
	if let Some(path) = path {
		eprintln!("[log] writing {}", path.display());
	}
}
