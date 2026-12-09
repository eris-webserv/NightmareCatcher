use std::{
	sync::{Arc, Condvar, Mutex},
	thread::ThreadId,
};

use dmi::icon::Icon;

use crate::{
	ddmi, ddmi_ops,
	sheets::{IconSlot, Sheet},
	types::FastMap,
};

pub type Decoded = Result<Arc<Icon>, String>;

enum Entry {
	InFlight(ThreadId, Arc<(Mutex<Option<Decoded>>, Condvar)>),
	Done(Decoded),
}

#[derive(Default)]
pub struct IconCache(Mutex<FastMap<u32, Entry>>);

impl IconCache {
	pub fn forget(&self, id: u32) {
		if let Ok(mut cache) = self.0.lock() {
			cache.remove(&id);
		}
	}
}

pub fn decode(id: u32, bytes_of: &dyn Fn(u32) -> Option<Arc<[u8]>>, cache: &IconCache) -> Decoded {
	nc_tracy::zone!("icons::decode");
	let me = std::thread::current().id();
	let slot = {
		let mut c = cache.0.lock().unwrap_or_else(|e| e.into_inner());
		match c.get(&id) {
			Some(Entry::Done(done)) => return done.clone(),
			Some(Entry::InFlight(tid, slot)) => {
				if *tid == me {
					return Err("cyclic icon reference".to_owned());
				}
				Err(Arc::clone(slot))
			}
			None => {
				let slot = Arc::new((Mutex::new(None), Condvar::new()));
				c.insert(id, Entry::InFlight(me, Arc::clone(&slot)));
				Ok(slot)
			}
		}
	};
	let slot = match slot {
		Ok(slot) => slot,
		Err(wait) => {
			let mut guard = wait.0.lock().unwrap_or_else(|e| e.into_inner());
			while guard.is_none() {
				guard = wait.1.wait(guard).unwrap_or_else(|e| e.into_inner());
			}
			return guard.clone().unwrap_or_else(|| Err("decode cancelled".to_owned()));
		}
	};
	let made = decode_uncached(id, bytes_of, cache);
	{
		let mut c = cache.0.lock().unwrap_or_else(|e| e.into_inner());
		if made.is_ok() {
			c.insert(id, Entry::Done(made.clone()));
		} else {
			c.remove(&id);
		}
	}
	{
		let mut guard = slot.0.lock().unwrap_or_else(|e| e.into_inner());
		*guard = Some(made.clone());
		slot.1.notify_all();
	}
	made
}

fn decode_uncached(id: u32, bytes_of: &dyn Fn(u32) -> Option<Arc<[u8]>>, cache: &IconCache) -> Decoded {
	let bytes = bytes_of(id).ok_or("not downloaded")?;
	if !ddmi_ops::is_ddmi(&bytes) {
		return ddmi::load(&bytes).map(Arc::new);
	}
	let ops = ddmi_ops::parse(&bytes)?;
	let mut missing = None;
	ddmi::run(&ops, &mut |used| {
		decode(used, bytes_of, cache).map_err(|e| missing = Some(format!("icon {used}: {e}"))).ok()
	})
	.ok_or_else(|| missing.unwrap_or_else(|| "its op list left no icon".to_owned()))
}

pub fn slot(decoded: Decoded) -> IconSlot {
	match decoded {
		Ok(icon) => IconSlot::Ready(Arc::new(Sheet::new(icon))),
		Err(error) => IconSlot::Failed(error),
	}
}

pub fn needs(bytes: &[u8]) -> Vec<u32> {
	ddmi_ops::parse(bytes).map(|ops| ddmi_ops::refs(&ops).collect()).unwrap_or_default()
}
