use byold::{Installed, Manifest};
use std::{collections::BTreeSet, fs, io::{self, Cursor, Read, Write}, path::{Path, PathBuf}};

pub static BUNDLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/offline.zip"));

pub fn manifest(bytes: &[u8]) -> io::Result<Manifest> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    let file = archive.by_name("manifest.json")?;
    if file.size() > 65536 { return Err(io::Error::other("bundle manifest exceeds limit")); }
    let manifest: Manifest = serde_json::from_reader(file)?; manifest.validate()?; Ok(manifest)
}

fn owned_directory(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink() || !m.is_dir()) {
        return Err(io::Error::other(format!("not an ordinary installation directory: {}", path.display())));
    }
    fs::create_dir_all(path)
}

pub fn install(bytes: &[u8], root: &Path, shortcut: bool, start_menu: bool, fonts: Option<&Path>, mut progress: impl FnMut(f32, &str)) -> io::Result<Installed> {
    let manifest = manifest(bytes)?;
    if !root.is_absolute() { return Err(io::Error::other("choose an absolute installation folder")); }
    owned_directory(root)?;
    let marker = root.join(".adderall-root");
    let managed = fs::symlink_metadata(&marker).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink() && m.len() < 128)
        && fs::read(&marker).is_ok_and(|bytes| bytes == b"Adderall install root v1\n");
    if fs::read_dir(root)?.next().is_some() && !managed && Installed::load(root).is_err() {
        return Err(io::Error::other("choose an empty folder or an existing BYOLD installation"));
    }
    progress(0.0,"Closing running BYOLD applications");
    crate::processes::close_running()?;
    if !managed {
        fs::OpenOptions::new().create_new(true).write(true).open(&marker)?.write_all(b"Adderall install root v1\n")?;
    }
    let versions = root.join("versions"); owned_directory(&versions)?;
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(io::Error::other)?.as_nanos();
    let stage = versions.join(format!(".install-{}-{nonce}", std::process::id())); fs::create_dir(&stage)?;
    let result = (|| {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
        if archive.len() > 20000 { return Err(io::Error::other("bundle file count exceeds limit")); }
        let mut names = BTreeSet::new(); let mut total = 0u64;
        for i in 0..archive.len() {
            let file = archive.by_index(i)?; let name = file.name().trim_end_matches('/'); byold::relative(name)?;
            if !names.insert(name.to_ascii_lowercase()) { return Err(io::Error::other("duplicate bundle path")); }
            let mode = file.unix_mode().unwrap_or(0) & 0o170000;
            if !matches!(mode, 0 | 0o100000 | 0o040000) && !(cfg!(target_os = "macos") && mode == 0o120000) {
                return Err(io::Error::other("unsupported bundle file type"));
            }
            if file.size() > 2*1024*1024*1024 { return Err(io::Error::other("bundle file exceeds 2GiB")); }
            total = total.checked_add(file.size()).filter(|v| *v <= 4*1024*1024*1024).ok_or_else(|| io::Error::other("bundle exceeds 4GiB"))?;
        }
        let mut copied = 0u64; let mut buffer = vec![0; 1024*1024];
        #[cfg(target_os = "macos")]
        let mut links = Vec::new();
        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?; let path = stage.join(byold::relative(file.name().trim_end_matches('/'))?);
            #[cfg(target_os = "macos")]
            if file.unix_mode().unwrap_or(0) & 0o170000 == 0o120000 {
                if file.size() > 4096 { return Err(io::Error::other("bundle link target exceeds limit")); }
                let mut target = String::new();
                file.take(4097).read_to_string(&mut target)?;
                byold::relative(&target)?;
                links.push((path, target));
                continue;
            }
            if file.is_dir() { fs::create_dir_all(&path)?; continue; }
            fs::create_dir_all(path.parent().unwrap())?;
            let mut output = fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
            loop {
                let count = file.read(&mut buffer)?; if count == 0 { break; }
                output.write_all(&buffer[..count])?; copied += count as u64;
                if copied > total { return Err(io::Error::other("bundle expanded beyond its declared size")); }
                progress(0.95*(copied as f64/total.max(1) as f64) as f32, file.name());
            }
            output.sync_all()?;
            #[cfg(unix)] {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(if file.unix_mode().unwrap_or(0) & 0o111 != 0 { 0o755 } else { 0o644 }))?;
            }
        }
        #[cfg(target_os = "macos")]
        for (path, target) in links {
            fs::create_dir_all(path.parent().unwrap())?;
            std::os::unix::fs::symlink(target, path)?;
        }
        for entry in [&manifest.hub,&manifest.client] {
            if !stage.join(entry).is_file() { return Err(io::Error::other(format!("bundle entry point missing: {entry}"))); }
        }
        let shared_fonts = root.join("fonts");
        if let Some(fonts) = fonts.filter(|_| !crate::fonts::available(&shared_fonts)) {
            progress(0.96,"Installing shared fonts");
            let temporary = stage.join(format!(".fonts-{nonce}"));
            crate::fonts::copy(fonts,&temporary)?;
            if shared_fonts.exists() {
                owned_directory(&shared_fonts)?;
                fs::remove_dir(&shared_fonts)?;
            }
            fs::rename(temporary,&shared_fonts)?;
        }
        let directory = format!("versions/{}-{nonce}", manifest.build);
        fs::rename(&stage, root.join(&directory))?;
        let installed = Installed { directory, manifest }; progress(0.97,"Registering installation");
        let temporary = root.join(format!(".receipt-{nonce}"));
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
        file.write_all(&serde_json::to_vec_pretty(&installed)?)?; file.sync_all()?; drop(file);
        replace(&temporary,&root.join(byold::RECEIPT))?;
        let launcher = set_launcher(root,&installed,nonce)?;
        if shortcut { progress(0.99,"Creating desktop shortcut"); crate::shortcut::create(&launcher)
            .map_err(|error| io::Error::other(format!("BYOLD was installed, but its desktop shortcut failed: {error}")))?; }
        #[cfg(windows)]
        if start_menu { progress(0.99,"Creating Start Menu shortcut"); crate::shortcut::create_start_menu(&launcher)
            .map_err(|error| io::Error::other(format!("BYOLD was installed, but its Start Menu shortcut failed: {error}")))?; }
        #[cfg(not(windows))]
        let _ = start_menu;
        progress(1.0,"Installed"); Ok(installed)
    })();
    if stage.exists() { let _ = fs::remove_dir_all(stage); }
    result
}

#[cfg(not(windows))]
fn replace(from: &Path, to: &Path) -> io::Result<()> { fs::rename(from,to) }
#[cfg(windows)]
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{core::PCWSTR, Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH}};
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>(); let (a,b) = (wide(from),wide(to));
    unsafe { MoveFileExW(PCWSTR(a.as_ptr()),PCWSTR(b.as_ptr()),MOVEFILE_REPLACE_EXISTING|MOVEFILE_WRITE_THROUGH) }.map_err(io::Error::other)
}

fn set_launcher(root: &Path, installed: &Installed, nonce: u128) -> io::Result<PathBuf> {
    let name = if cfg!(windows) { "byold.exe" } else if cfg!(target_os = "macos") { "BYOLD.app" } else { "byold" };
    let launcher = root.join(name);
    let temporary = root.join(format!(".launcher-{nonce}"));
    let source = installed.hub_path(root);
    if !source.is_file() { return Err(io::Error::other("version has no BYOLD launcher")); }
    #[cfg(target_os = "macos")]
    {
        let bundle = source.ancestors().nth(3).filter(|path| path.file_name().is_some_and(|name| name == "BYOLD.app"))
            .ok_or_else(|| io::Error::other("version has no BYOLD.app"))?;
        if fs::symlink_metadata(&launcher).is_ok_and(|meta| !meta.is_symlink()) {
            return Err(io::Error::other("refusing to replace an unrelated BYOLD.app"));
        }
        std::os::unix::fs::symlink(bundle.strip_prefix(root).map_err(io::Error::other)?,&temporary)?;
    }
    #[cfg(not(target_os = "macos"))]
    fs::copy(source,&temporary)?;
    if let Err(error) = replace(&temporary,&launcher) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(launcher)
}

pub fn update(bytes: &[u8], root: &Path, shortcut: bool, start_menu: bool, fonts: Option<&Path>, uninstall_old: bool,
    progress: impl FnMut(f32, &str)) -> io::Result<(Installed,Option<String>)> {
    let previous = Installed::load(root).ok();
    let installed = install(bytes,root,shortcut,start_menu,fonts,progress)?;
    let notice = previous.filter(|old| uninstall_old && old.directory != installed.directory)
        .and_then(|old| delete_version(root,&old.directory).err())
        .map(|error| format!("BYOLD was installed, but the old build could not be removed: {error}"));
    Ok((installed,notice))
}

pub fn first_install_notice(root: &Path) -> io::Result<bool> {
    match fs::OpenOptions::new().write(true).create_new(true).open(root.join(".adderall-welcomed")) {
        Ok(file) => { file.sync_all()?; Ok(true) },
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

pub fn open_hub(root: &Path) -> io::Result<()> {
    use std::process::{Command,Stdio};
    let hub = Installed::load(root)?.hub_path(root);
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        command.arg(hub.ancestors().nth(3).ok_or_else(|| io::Error::other("missing BYOLD.app"))?);
        command
    };
    #[cfg(not(target_os = "macos"))]
    let mut command = Command::new(hub);
    command.current_dir(root).stdin(Stdio::null());
    if let Some(appdir) = std::env::var_os("APPDIR") {
        let paths = std::env::split_paths(&std::env::var_os("LD_LIBRARY_PATH").unwrap_or_default())
            .filter(|path| !path.starts_with(&appdir)).collect::<Vec<_>>();
        command.env("LD_LIBRARY_PATH",std::env::join_paths(paths).map_err(io::Error::other)?);
        command.env_remove("APPDIR").env_remove("APPIMAGE");
    }
    let mut child = command.spawn()?;
    std::thread::spawn(move || { let _ = child.wait(); });
    Ok(())
}

pub fn bundled_manifest() -> Result<Manifest,String> {
    if BUNDLE.is_empty() { return Err("No offline payload embedded. Set ADDERALL_BUNDLE when compiling Adderall.".into()); }
    manifest(BUNDLE).map_err(|e| e.to_string())
}

fn selected_version(root: &Path,directory: &str) -> io::Result<Installed> {
    installed_versions(root)?.into_iter().find(|version| version.directory == directory)
        .ok_or_else(|| io::Error::other("installed version is no longer available"))
}

pub fn activate_version(root: &Path,directory: &str) -> io::Result<()> {
    let version = selected_version(root,directory)?;
    if version.manifest.platform != std::env::consts::OS || version.manifest.architecture != std::env::consts::ARCH {
        return Err(io::Error::other("this version is for a different platform or architecture"));
    }
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(io::Error::other)?.as_nanos();
    let receipt = root.join(format!(".receipt-{nonce}"));
    let result = (|| {
        let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&receipt)?;
        file.write_all(&serde_json::to_vec_pretty(&version)?)?; file.sync_all()?; drop(file);
        set_launcher(root,&version,nonce)?;
        replace(&receipt,&root.join(byold::RECEIPT))
    })();
    let _ = fs::remove_file(receipt);
    result
}

pub fn delete_version(root: &Path,directory: &str) -> io::Result<()> {
    let version = selected_version(root,directory)?;
    if Installed::load(root)?.directory == version.directory { return Err(io::Error::other("make another version current before deleting this one")); }
    let path = root.join(&version.directory).canonicalize()?;
    #[cfg(target_os = "linux")]
    for entry in fs::read_dir("/proc")? {
        let entry = entry?;
        if entry.file_name().to_str().is_none_or(|name| name.parse::<u32>().is_err()) { continue; }
        if fs::read_link(entry.path().join("exe")).is_ok_and(|executable| executable.starts_with(&path)) {
            return Err(io::Error::other("this version is running; close it before deleting"));
        }
    }
    fs::remove_dir_all(path)
}

pub fn installed_versions(root: &Path) -> io::Result<Vec<Installed>> {
    let versions = root.join("versions");
    let metadata = match fs::symlink_metadata(&versions) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() { return Err(io::Error::other("versions is not an ordinary directory")); }
    let mut installed = Vec::new();
    for entry in fs::read_dir(versions)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || entry.file_name().to_string_lossy().starts_with('.') { continue; }
        let path = entry.path().join("manifest.json");
        let Ok(metadata) = fs::symlink_metadata(&path) else { continue; };
        if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > 65536 { continue; }
        let Ok(manifest) = serde_json::from_reader::<_,Manifest>(fs::File::open(&path)?) else { continue; };
        if manifest.validate().is_err() { continue; }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue; };
        let version = Installed { directory: format!("versions/{name}"),manifest };
        if version.client_path(root).is_file() { installed.push(version); }
    }
    installed.sort_by(|a,b| b.directory.cmp(&a.directory));
    Ok(installed)
}

pub fn default_folder() -> PathBuf { byold::default_install_dir().unwrap_or_default() }
