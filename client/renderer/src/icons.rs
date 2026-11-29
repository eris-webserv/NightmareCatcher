use std::sync::{Arc, Mutex};

use dmi::icon::Icon;

use crate::{
	ddmi, ddmi_ops,
	sheets::{IconSlot, Sheet},
	types::FastMap,
};

pub type Decoded = Result<Arc<Icon>, String>;

#[derive(Default)]
pub struct IconCache(Mutex<FastMap<u32, Decoded>>);

impl IconCache {
	pub fn forget(&self, id: u32) {
		if let Ok(mut cache) = self.0.lock() {
			cache.remove(&id);
		}
	}
}

pub fn decode(id: u32, bytes_of: &dyn Fn(u32) -> Option<Arc<[u8]>>, cache: &IconCache) -> Decoded {
	nc_tracy::zone!("icons::decode");
	if let Some(done) = cache.0.lock().ok().and_then(|c| c.get(&id).cloned()) {
		return done;
	}
	let made = decode_uncached(id, bytes_of, cache);
	if made.is_ok()
		&& let Ok(mut c) = cache.0.lock()
	{
		c.insert(id, made.clone());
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
		decode(used, bytes_of, cache).map_err(|e| missing = Some(format!("icon {used}: {e}"))).ok().map(|i| (*i).clone())
	})
	.map(Arc::new)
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
