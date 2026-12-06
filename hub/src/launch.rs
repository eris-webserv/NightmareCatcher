use crate::directory;
use nc_launch::{Credentials, Secret};
use std::{io, net::ToSocketAddrs, path::{Path, PathBuf}, process::{Command, Stdio}};

fn client() -> io::Result<PathBuf> { client_for(&std::env::current_exe()?) }

fn client_for(exe: &Path) -> io::Result<PathBuf> {
    if let Some(root) = exe.ancestors().take(6).find(|directory| directory.join(byold::RECEIPT).is_file()) {
        let installed = byold::Installed::load(root)?;
        let client = installed.client_path(root);
        return client.canonicalize().map_err(|_| io::Error::other("The active installation receipt points to a missing NightmareCatcher executable."));
    }
    let directory = exe.parent().ok_or_else(|| io::Error::other("Cannot locate the hub directory."))?;
    let name = format!("nightmarecatcher{}", std::env::consts::EXE_SUFFIX);
    let adjacent = directory.join(&name);
    if adjacent.is_file() { return adjacent.canonicalize(); }
    let installed = directory.join("../client").join(&name);
    if installed.is_file() { return installed.canonicalize(); }
    // BYOLD.app/Contents/MacOS/BYOLD -> BYOLD.app/Contents/Helpers/NightmareCatcher.app
    let bundled = directory.join("../Helpers/NightmareCatcher.app/Contents/MacOS/NightmareCatcher");
    if cfg!(target_os = "macos") && bundled.is_file() { return bundled.canonicalize(); }
    Err(io::Error::other("NightmareCatcher was not found beside this BYOLD installation. Reinstall the complete bundle."))
}

pub struct Account {
    pub name: String,
    pub identity: [u8;16],
    pub key: Secret<Vec<u8>>,
    pub account_id: u32,
    pub account_key: Secret<u32>,
    pub passport: Secret<Vec<u8>>,
}

pub fn start(url: &str, account: Account) -> io::Result<String> {
    let client = client()?;
    let endpoint = directory::resolve(url)?;
    let address = endpoint.to_socket_addrs()?.find(|address| !address.ip().is_unspecified() && !address.ip().is_multicast())
        .ok_or_else(|| io::Error::other("The server has no usable network address."))?;
    let Account { name, identity, key, account_id, account_key, passport } = account;
    let credentials = Credentials { address, name, identity, key, account_id, account_key, passport };
    spawn(client, credentials)?;
    Ok(endpoint)
}

fn spawn(client: PathBuf, credentials: Credentials) -> io::Result<()> {
    let mut child = Command::new(&client).arg("play-account").current_dir(client.parent().unwrap())
        .stdin(Stdio::piped()).spawn()?;
    let result = credentials.write_to(child.stdin.take().unwrap());
    if let Err(error) = result { let _ = child.kill(); let _ = child.wait(); return Err(error); }
    std::thread::spawn(move || { let _ = child.wait(); });
    Ok(())
}

