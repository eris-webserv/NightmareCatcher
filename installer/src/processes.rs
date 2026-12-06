#[cfg(target_os = "linux")]
mod linux {
    use std::{fs, io, os::{fd::{AsRawFd, FromRawFd, OwnedFd}, unix::{fs::MetadataExt, ffi::OsStrExt}}, path::{Path, PathBuf}, time::{Duration, Instant}};

    fn managed(executable: &Path) -> bool {
        let Some(name) = executable.file_name().and_then(|name| name.to_str()) else { return false; };
        let root: Option<PathBuf> = match name {
            "byold" if executable.parent().and_then(Path::file_name).is_none_or(|name| name != "bin") => executable.parent().map(Path::to_path_buf),
            "byold" | "nightmarecatcher" | "nightmarecatcher-helper" => {
                let expected = if name == "byold" { "bin" } else { "client" };
                let Some(parent) = executable.parent().filter(|parent| parent.file_name().is_some_and(|name| name == expected)) else { return false; };
                parent.parent().and_then(Path::parent).filter(|versions| versions.file_name().is_some_and(|name| name == "versions"))
                    .and_then(Path::parent).map(Path::to_path_buf)
            }
            _ => None,
        };
        root.is_some_and(|root| {
            let marker = root.join(".adderall-root");
            fs::symlink_metadata(&marker).is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink() && meta.len() == 25)
                && fs::read(marker).is_ok_and(|bytes| bytes == b"Adderall install root v1\n")
        })
    }

    fn target(pid: i32) -> io::Result<Option<OwnedFd>> {
        if pid == std::process::id() as i32 { return Ok(None); }
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) } as i32;
        if fd < 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(libc::ESRCH) { Ok(None) } else { Err(error) };
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let directory = PathBuf::from(format!("/proc/{pid}"));
        if !fs::metadata(&directory).is_ok_and(|meta| meta.uid() == unsafe { libc::geteuid() }) { return Ok(None); }
        let Ok(executable) = fs::read_link(directory.join("exe")) else { return Ok(None); };
        let executable = executable.as_os_str().as_encoded_bytes();
        let executable = executable.strip_suffix(b" (deleted)").unwrap_or(executable);
        let executable = Path::new(std::ffi::OsStr::from_bytes(executable));
        Ok(managed(executable).then_some(fd))
    }

    fn signal(fd: &OwnedFd, signal: i32) -> io::Result<()> {
        if unsafe { libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), signal, std::ptr::null::<libc::siginfo_t>(), 0u32) } == 0 { return Ok(()); }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) { Ok(()) } else { Err(error) }
    }

    fn wait(targets: &[OwnedFd], timeout: Duration) -> io::Result<Vec<usize>> {
        let deadline = Instant::now()+timeout;
        let mut polls: Vec<_> = targets.iter().map(|fd| libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 }).collect();
        loop {
            let remaining: Vec<_> = polls.iter().enumerate().filter_map(|(index, fd)| (fd.fd >= 0 && fd.revents & libc::POLLIN == 0).then_some(index)).collect();
            if remaining.is_empty() || Instant::now() >= deadline { return Ok(remaining); }
            for fd in &mut polls { if fd.revents & libc::POLLIN != 0 { fd.fd = -1; } }
            if unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as _, deadline.saturating_duration_since(Instant::now()).as_millis().max(1) as i32) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted { return Err(error); }
            }
        }
    }

    fn close(targets: Vec<OwnedFd>) -> io::Result<usize> {
        for fd in &targets { signal(fd, libc::SIGTERM)?; }
        for index in wait(&targets, Duration::from_secs(2))? { signal(&targets[index], libc::SIGKILL)?; }
        if !wait(&targets, Duration::from_secs(1))?.is_empty() { return Err(io::Error::other("BYOLD or NightmareCatcher did not exit")); }
        Ok(targets.len())
    }

    pub fn close_running() -> io::Result<usize> {
        let mut targets = Vec::new();
        for entry in fs::read_dir("/proc")? {
            let entry = entry?;
            let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<i32>().ok()) else { continue; };
            if let Some(fd) = target(pid)? { targets.push(fd); }
        }
        close(targets)
    }
}

#[cfg(target_os = "linux")]
pub use linux::close_running;

#[cfg(not(target_os = "linux"))]
pub fn close_running() -> std::io::Result<usize> { Ok(0) }
