use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

pub const SPIN: Duration = Duration::from_micros(500);

// the render thread's beat: one frame per period, on a fixed timeline so late frames don't drag the rest
#[derive(Default)]
pub struct Clock {
	due: Option<Instant>,
}

impl Clock {
	pub fn left(&self) -> Duration {
		self.due.map_or(Duration::ZERO, |due| due.saturating_duration_since(Instant::now()))
	}

	// call once `left` is within SPIN; sleeping any closer than that overshoots
	pub fn tick(&mut self, cap: u32) {
		let Some(due) = self.due.take() else { return self.due = (cap > 0).then(|| Instant::now() + Duration::from_secs(1) / cap) };
		while Instant::now() < due { std::hint::spin_loop(); }
		if cap == 0 { return; }
		let (now, period) = (Instant::now(), Duration::from_secs(1) / cap);
		self.due = Some(if now > due + period / 2 { now + period } else { due + period });
	}

	pub fn delay(&mut self, by: Duration) {
		let at = Instant::now() + by;
		self.due = Some(self.due.map_or(at, |due| due.max(at)));
	}
}

#[derive(Default)]
pub struct Signal(Mutex<bool>, Condvar);

impl Signal {
	pub fn raise(&self) {
		*self.0.lock() = true;
		self.1.notify_one();
	}

	fn take(&self, until: Instant) {
		let mut up = self.0.lock();
		while !*up && !self.1.wait_until(&mut up, until).timed_out() {}
		*up = false;
	}
}

const IDLE: Duration = Duration::from_millis(16);

// without vsync nothing holds the UI back, so it waits for the map frame it is about to show
#[derive(Default)]
pub struct Pacer {
	last: Option<Instant>,
}

impl Pacer {
	pub fn wait(&mut self, cap: u32, fresh: Option<&Signal>) {
		let Some(fresh) = fresh else { return self.last = None };
		if let Some(last) = self.last {
			nc_tracy::zone!("frame pacing wait");
			// half a period of slack, or render jitter would sneak a stale frame in before every fresh one
			fresh.take(last + if cap > 0 { Duration::from_secs(1) / cap * 3 / 2 } else { IDLE });
		}
		self.last = Some(Instant::now());
	}
}
