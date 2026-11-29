use std::sync::Arc;

use nc_connection::mouse::{Ref, NULL};

pub struct Hover {
	pub from: String,
	pub atom: Ref,
	pub link: Option<(u32, u32)>,
	pub text: Arc<str>,
}

impl Hover {
	fn same_target(&self, other: &Self) -> bool {
		self.from == other.from && self.atom == other.atom && self.link == other.link
	}

	fn empty(&self) -> bool { self.atom == NULL && self.link.is_none() }
}

#[derive(Default)]
pub struct Tracker {
	active: Option<Hover>,
}

impl Tracker {
	pub fn update(&mut self, next: Option<Hover>) -> Vec<(String, Arc<str>)> {
		if self.active.as_ref().zip(next.as_ref()).is_some_and(|(a, b)| a.same_target(b)) {
			return Vec::new();
		}
		let mut events = Vec::new();
		if let Some(old) = &self.active
			&& next.as_ref().is_none_or(|n| n.from != old.from)
			&& !old.empty()
		{
			events.push((old.from.clone(), Arc::from("")));
		}
		if let Some(new) = &next
			&& (!new.empty() || self.active.as_ref().is_some_and(|old| old.from == new.from && !old.empty()))
		{
			events.push((new.from.clone(), new.text.clone()));
		}
		self.active = next;
		events
	}
}
