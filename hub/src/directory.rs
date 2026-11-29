use std::io;
pub use wire::hub::directory::{Game, Server, fetch_games, fetch_servers};

fn world(id: &str) -> io::Result<u32> { id.parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid world identifier.")) }

pub fn bookmark_url(url: &str) -> io::Result<String> {
    let url = url.trim().trim_end_matches('/');
    match url.strip_prefix("byond://BYOND.world.") {
        Some(id) => Ok(format!("byond://BYOND.world.{}", world(id)?)),
        None => byold::address(url).map(|address| format!("byond://{address}")),
    }
}

pub fn resolve(url: &str) -> io::Result<String> {
    match url.strip_prefix("byond://BYOND.world.") {
        Some(id) => byold::address(&wire::hub::directory::resolve_world(world(id)?)?),
        None => byold::address(url),
    }
}
