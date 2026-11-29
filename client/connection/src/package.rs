use std::io::{self, Read};

use crate::resources::Entry;

const LIMIT: u64 = 2 << 30;

pub fn fetch(url: &str, progress: impl Fn(u64, Option<u64>)) -> io::Result<Vec<Entry>> {
	let mut response = ureq::get(url).call().map_err(io::Error::other)?;
	let total = response.body().content_length();
	let mut reader = response.body_mut().with_config().limit(LIMIT).reader();
	let (mut bytes, mut chunk) = (Vec::new(), vec![0; 1 << 16]);
	loop {
		let n = reader.read(&mut chunk)?;
		if n == 0 {
			break;
		}
		bytes.extend_from_slice(&chunk[..n]);
		progress(bytes.len() as u64, total);
	}
	wire::client::resources::unpack(bytes)
}
