use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Delivery {
	cap: u32,
	due: Option<Instant>,
}

impl Delivery {
	pub fn wait(&mut self, cap: u32, now: Instant) -> Duration {
		if self.cap != cap {
			*self = Self { cap, due: None };
		}
		self.due.map_or(Duration::ZERO, |due| due.saturating_duration_since(now))
	}

	pub fn shown(&mut self, now: Instant) {
		if self.cap == 0 { return; }
		let period = Duration::from_secs(1) / self.cap;
		let late = self.due.map_or(Duration::ZERO, |due| now.saturating_duration_since(due));
		// Keep the original beat, skipping deadlines that have already passed.
		let offset = Duration::from_nanos((late.as_nanos() % period.as_nanos()) as u64);
		self.due = Some(now + (period - offset));
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn early_completion_waits_for_the_deadline_without_consuming_it() {
		let mut delivery = Delivery::default();
		let start = Instant::now();
		let period = Duration::from_millis(10);
		assert!(delivery.wait(100, start).is_zero());
		delivery.shown(start);
		assert_eq!(delivery.wait(100, start + Duration::from_millis(2)), Duration::from_millis(8));
		assert_eq!(delivery.wait(100, start + Duration::from_millis(7)), Duration::from_millis(3));
		assert!(delivery.wait(100, start + period).is_zero());
		delivery.shown(start + period);
		assert_eq!(delivery.wait(100, start + period), period);
	}

	#[test]
	fn late_completion_shows_now_and_skips_missed_ticks() {
		let mut delivery = Delivery::default();
		let start = Instant::now();
		delivery.wait(100, start);
		delivery.shown(start);
		let late = start + Duration::from_millis(37);
		assert!(delivery.wait(100, late).is_zero());
		delivery.shown(late);
		assert_eq!(delivery.wait(100, late), Duration::from_millis(3));
	}

	#[test]
	fn changing_the_cap_discards_the_previous_deadline() {
		let mut delivery = Delivery::default();
		let start = Instant::now();
		delivery.wait(100, start);
		delivery.shown(start);
		assert!(delivery.wait(0, start).is_zero());
		delivery.shown(start);
		assert!(delivery.wait(0, start).is_zero());
		assert!(delivery.wait(50, start).is_zero());
		delivery.shown(start);
		assert_eq!(delivery.wait(50, start), Duration::from_millis(20));
	}
}
