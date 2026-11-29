use std::{collections::BTreeSet, fs, io, path::PathBuf, sync::Arc};

use nc_renderer::types::FastMap;
use wire::client::resources::{self as rsc, Startup};
pub use wire::client::resources::{Chunk, EAGER, Entry, File, Preload, Pull, Transfers, kind, uid};

#[derive(Default)]
pub struct Resources {
	pub list: Vec<(u32, u8)>,
	by_uid: FastMap<u32, Vec<u32>>,
	pub files: FastMap<u32, Arc<[u8]>>,
	pub names: FastMap<u32, String>,
	cached_names: FastMap<u32, String>,
	asked: BTreeSet<u32>,
	wanted: BTreeSet<u32>,
	pub transfers: Transfers,
	pub cache: Option<PathBuf>,
	pub policy: Preload,
	pub fetching: bool,
	full: bool,
	startup: BTreeSet<u32>,
	startup_total: usize,
}

impl Resources {
	pub fn new(cache: Option<PathBuf>, full: bool) -> Self {
		let text = cache.as_ref().and_then(|dir| fs::read_to_string(dir.join("names.txt")).ok()).unwrap_or_default();
		let cached_names = text.lines().filter_map(|l| l.split_once('\t')).filter_map(|(uid, name)| Some((u32::from_str_radix(uid, 16).ok()?, name.to_owned()))).collect();
		Self { cache, full, cached_names, ..Self::default() }
	}

	fn startup_kind(&self, id: u32, kind: u8) -> bool {
		match rsc::startup(kind) {
			Startup::Always => true,
			Startup::Preload => self.full || self.policy.on && (self.policy.all || id < self.policy.count),
			Startup::Never => false,
		}
	}

	pub fn listed(&mut self, list: Vec<(u32, u8)>) {
		for (uid, kind) in list {
			let id = self.list.len() as u32;
			self.by_uid.entry(uid).or_default().push(id);
			self.list.push((uid, kind));
			if let Some(bytes) = self.cached(uid, kind) {
				for need in nc_renderer::icons::needs(&bytes) {
					self.want(need);
				}
				self.files.insert(id, bytes);
				if let Some(name) = self.cached_names.get(&uid).filter(|n| !n.is_empty()) {
					self.names.insert(id, name.clone());
				}
			}
			if !self.files.contains_key(&id) && self.startup_kind(id, kind) {
				self.want(id);
				self.startup.insert(id);
				self.startup_total += 1;
			}
		}
	}

	fn cached(&self, uid: u32, kind: u8) -> Option<Arc<[u8]>> {
		if rsc::needs_name(kind) {
			self.cached_names.get(&uid)?;
		}
		let bytes = fs::read(self.cache.as_ref()?.join(format!("{uid:08x}"))).ok()?;
		(rsc::uid(&bytes) == uid).then(|| bytes.into())
	}

	pub fn frame(&mut self, chunk: &Chunk) -> io::Result<(Option<Pull>, Option<File>)> {
		self.transfers.frame(chunk)
	}

	pub fn want(&mut self, id: u32) {
		if !self.files.contains_key(&id) && !self.asked.contains(&id) && (id as usize) < self.list.len() {
			self.wanted.insert(id);
		}
	}

	pub fn startup(&self) -> (usize, usize) {
		(self.startup_total - self.startup.len(), self.startup_total)
	}

	pub fn request(&mut self) -> Option<Vec<u32>> {
		self.wanted.retain(|id| !self.files.contains_key(id));
		if self.fetching || self.wanted.is_empty() {
			return None;
		}
		let ids: Vec<u32> = std::mem::take(&mut self.wanted).into_iter().collect();
		self.asked.extend(&ids);
		Some(ids)
	}

	pub fn arrived(&mut self, file: File) -> Vec<u32> {
		for id in self.by_uid.get(&file.uid).into_iter().flatten() {
			self.startup.remove(id);
		}
		self.import(rsc::entries(file))
	}

	pub fn import(&mut self, entries: Vec<Entry>) -> Vec<u32> {
		let mut filled = Vec::new();
		for entry in entries {
			if rsc::uid(&entry.data) != entry.uid {
				continue;
			}
			if let Some(dir) = &self.cache {
				let _ = fs::create_dir_all(dir).and_then(|_| fs::write(dir.join(format!("{:08x}", entry.uid)), &entry.data));
				if !entry.name.contains(['\n', '\t']) && self.cached_names.get(&entry.uid) != Some(&entry.name) {
					use std::io::Write;
					let line = format!("{:08x}\t{}\n", entry.uid, entry.name);
					let _ = fs::OpenOptions::new().create(true).append(true).open(dir.join("names.txt")).and_then(|mut f| f.write_all(line.as_bytes()));
					self.cached_names.insert(entry.uid, entry.name.clone());
				}
			}
			let needs = nc_renderer::icons::needs(&entry.data);
			let bytes: Arc<[u8]> = entry.data.into();
			for &id in self.by_uid.get(&entry.uid).into_iter().flatten() {
				self.files.insert(id, bytes.clone());
				self.names.insert(id, entry.name.clone());
				self.asked.remove(&id);
				self.startup.remove(&id);
				filled.push(id);
			}
			for id in needs {
				self.want(id);
			}
		}
		filled
	}
}
