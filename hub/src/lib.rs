use serde::{Deserialize, Serialize};
use std::{io, path::{Component, Path, PathBuf}};

pub const RECEIPT: &str = "byold-install.json";
#[cfg(feature = "nottester")]
pub const EXPIRES: Option<u64> = Some(byold_build_info::expiry(env!("BYOLD_EXPIRES", "Use installer/build.py --nottester or set BYOLD_EXPIRES")));
#[cfg(not(feature = "nottester"))]
pub const EXPIRES: Option<u64> = None;

pub fn build_info() -> byold_build_info::BuildInfo {
    let mut info = byold_build_info::BuildInfo::new(env!("CARGO_PKG_VERSION"), byold_build_info::flags!("rc", "rc2", "debug", "nottester"));
    info.expires = EXPIRES;
    info
}

pub fn version() -> String { build_info().to_string() }
pub use byold_build_info::expiry_date;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Variation { Reference, Standard }

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: u32,
    pub build: String,
    pub platform: String,
    pub architecture: String,
    pub hub_version: String,
    pub client_version: String,
    pub variation: Variation,
    #[serde(default)]
    pub debug: bool,
    #[serde(default)]
    pub tracy: bool,
    #[serde(default)]
    pub client_build: Option<byold_build_info::BuildInfo>,
    #[serde(default)]
    pub hub_build: Option<byold_build_info::BuildInfo>,
    pub hub: String,
    pub client: String,
}

pub fn relative(path: &str) -> io::Result<&Path> {
    let path_ref = Path::new(path);
    if path.is_empty() || path.contains(['\\', ':', '\0', '\n', '\r', '<', '>', '|', '?', '*'])
        || path_ref.components().any(|c| !matches!(c, Component::Normal(_)))
        || path.split('/').any(|part| {
            let base = part.split('.').next().unwrap_or_default().to_ascii_uppercase();
            let device = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || base.len() == 4 && (base.starts_with("COM") || base.starts_with("LPT")) && matches!(base.as_bytes()[3], b'1'..=b'9');
            part.is_empty() || part == "." || part == ".." || part.ends_with([' ', '.']) || device
        }) {
        return Err(io::Error::other("unsafe bundle path"));
    }
    Ok(path_ref)
}

impl Manifest {
    pub fn validate(&self) -> io::Result<()> {
        if self.format != 1 || self.build.is_empty() || self.build.len() > 128
            || !self.build.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)) {
            return Err(io::Error::other("unsupported bundle manifest/build identifier"));
        }
        relative(&self.hub)?; relative(&self.client)?;
        if self.hub == self.client { return Err(io::Error::other("hub and client paths must differ")); }
        if self.platform != std::env::consts::OS || self.architecture != std::env::consts::ARCH {
            return Err(io::Error::other(format!("bundle is for {} {}, this machine is {} {}", self.platform, self.architecture, std::env::consts::OS, std::env::consts::ARCH)));
        }
        Ok(())
    }
}

pub fn data_dir() -> io::Result<PathBuf> {
    let dirs = directories_next::UserDirs::new().ok_or_else(|| io::Error::other("cannot find Documents"))?;
    Ok(dirs.document_dir().map(Path::to_path_buf).unwrap_or_else(|| dirs.home_dir().join("Documents")).join("BYOLD"))
}

pub fn default_install_dir() -> io::Result<PathBuf> {
    let dirs = directories_next::BaseDirs::new().ok_or_else(|| io::Error::other("cannot find the user data folder"))?;
    #[cfg(target_os = "windows")]
    return Ok(dirs.data_local_dir().join("Programs").join("BYOLD"));
    #[cfg(not(target_os = "windows"))]
    Ok(dirs.data_local_dir().join("byold"))
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Installed {
    pub directory: String,
    pub manifest: Manifest,
}

impl Installed {
    pub fn load(root: &Path) -> io::Result<Self> {
        let path = root.join(RECEIPT);
        if std::fs::metadata(&path)?.len() > 65536 { return Err(io::Error::other("installation receipt exceeds limit")); }
        let installed: Self = serde_json::from_reader(std::fs::File::open(path)?)?;
        relative(&installed.directory)?; installed.manifest.validate()?;
        if !installed.directory.starts_with("versions/") { return Err(io::Error::other("invalid installation directory")); }
        Ok(installed)
    }
    pub fn hub_path(&self, root: &Path) -> PathBuf { root.join(&self.directory).join(&self.manifest.hub) }
    pub fn client_path(&self, root: &Path) -> PathBuf { root.join(&self.directory).join(&self.manifest.client) }
}

pub fn installation_root() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    exe.ancestors().take(5).find(|dir| dir.join(RECEIPT).is_file()).map(Path::to_path_buf).map_or_else(default_install_dir, Ok)
}

pub fn address(text: &str) -> io::Result<String> {
    let text = text.trim().strip_prefix("byond://").unwrap_or(text.trim()).trim_end_matches('/');
    if text.is_empty() || text.len() > 512 || text.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '?' | '#' | '@' | '\\')) {
        return Err(io::Error::other("enter a host:port or byond://host:port address"));
    }
    let (host, port) = text.rsplit_once(':').ok_or_else(|| io::Error::other("server port is required"))?;
    if host.is_empty() || port.parse::<u16>().ok().is_none_or(|port| port == 0) { return Err(io::Error::other("invalid host or port")); }
    Ok(text.into())
}
