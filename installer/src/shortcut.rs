use std::{io, path::Path};

#[cfg(target_os = "macos")]
pub fn create(executable: &Path) -> io::Result<()> {
    let desktop = directories_next::UserDirs::new().and_then(|dirs| dirs.desktop_dir().map(Path::to_path_buf))
        .ok_or_else(|| io::Error::other("no desktop folder configured"))?;
    let path = desktop.join("BYOLD.app");
    match std::fs::read_link(&path) {
        Ok(target) if target == executable => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => std::os::unix::fs::symlink(executable,path),
        _ => Err(io::Error::other("refusing to replace an unrelated BYOLD.app")),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn create(executable: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let desktop = directories_next::UserDirs::new().and_then(|dirs| dirs.desktop_dir().map(Path::to_path_buf))
        .ok_or_else(|| io::Error::other("no desktop folder configured"))?;
    let path = desktop.join("BYOLD.desktop");
    if path.exists() && !std::fs::read_to_string(&path)?.contains("X-BYOLD-Managed=true") {
        return Err(io::Error::other("refusing to replace an unrelated BYOLD.desktop"));
    }
    let executable = std::fs::canonicalize(executable)?;
    if !executable.is_file() { return Err(io::Error::other("desktop shortcut target is not a file")); }
    let executable = executable.to_str().ok_or_else(|| io::Error::other("desktop shortcut needs a UTF-8 path"))?;
    if executable.contains(['\n','\r','\0']) { return Err(io::Error::other("invalid desktop shortcut path")); }
    let escaped = executable.replace('\\',"\\\\").replace('"',"\\\"").replace('`',"\\`").replace('$',"\\$").replace('%',"%%").replace('\\',"\\\\");
    let entry = format!("[Desktop Entry]\nType=Application\nName=BYOLD\nComment=BYOLD hub\nExec=\"{escaped}\"\nIcon=application-x-executable\nTerminal=false\nCategories=Game;\nX-BYOLD-Managed=true\n");
    let temporary = desktop.join(format!(".byold-{}.desktop",std::process::id()));
    std::fs::write(&temporary,entry)?; std::fs::set_permissions(&temporary,std::fs::Permissions::from_mode(0o755))?;
    std::fs::rename(temporary,path)
}

#[cfg(windows)]
pub fn create(executable: &Path) -> io::Result<()> {
    let desktop = directories_next::UserDirs::new().and_then(|dirs| dirs.desktop_dir().map(Path::to_path_buf))
        .ok_or_else(|| io::Error::other("no desktop folder configured"))?;
    link(executable,&desktop.join("BYOLD.lnk"))
}

#[cfg(windows)]
pub fn create_start_menu(executable: &Path) -> io::Result<()> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::{FOLDERID_Programs, KF_FLAG_DEFAULT, SHGetKnownFolderPath}};
    let programs = unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Programs,KF_FLAG_DEFAULT,None).map_err(io::Error::other)?;
        let owned = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0 as _)); owned
    };
    link(executable,&programs.join("BYOLD.lnk"))
}

#[cfg(windows)]
fn link(executable: &Path, path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{core::{Interface, PCWSTR, w}, Win32::{System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ}, UI::Shell::{IShellLinkW, ShellLink}}};
    let run = || -> windows::core::Result<()> { unsafe {
        CoInitializeEx(None,COINIT_APARTMENTTHREADED).ok()?;
        struct Apartment; impl Drop for Apartment { fn drop(&mut self) { unsafe { CoUninitialize(); } } }
        let _apartment = Apartment;
        let wide = |path: &Path| path.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let destination = wide(path);
        let link: IShellLinkW = CoCreateInstance(&ShellLink,None,CLSCTX_INPROC_SERVER)?;
        let persistence: IPersistFile = link.cast()?;
        if path.exists() {
            persistence.Load(PCWSTR(destination.as_ptr()),STGM_READ)?;
            let mut description = [0u16;256]; link.GetDescription(&mut description)?;
            let length = description.iter().position(|c| *c == 0).unwrap_or(description.len());
            if String::from_utf16_lossy(&description[..length]) != "BYOLD (managed by Adderall)" {
                return Err(windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32),"refusing to replace an unrelated BYOLD.lnk"));
            }
        }
        let executable_path = wide(executable); let folder = wide(executable.parent().unwrap());
        link.SetPath(PCWSTR(executable_path.as_ptr()))?; link.SetWorkingDirectory(PCWSTR(folder.as_ptr()))?;
        link.SetDescription(w!("BYOLD (managed by Adderall)"))?; persistence.Save(PCWSTR(destination.as_ptr()),true)?;
        Ok(())
    }};
    run().map_err(io::Error::other)
}