#[cfg(feature = "enabled")]
pub use tracy_client;

#[cfg(feature = "enabled")]
#[macro_export]
macro_rules! zone {
	($name:literal) => {
		let _zone = $crate::tracy_client::span!($name);
	};
}

#[cfg(not(feature = "enabled"))]
#[macro_export]
macro_rules! zone {
	($name:literal) => {};
}

#[cfg(feature = "enabled")]
#[macro_export]
macro_rules! frame {
	() => {
		$crate::tracy_client::frame_mark()
	};
	($name:literal) => {
		$crate::tracy_client::secondary_frame_mark!($name)
	};
}

#[cfg(not(feature = "enabled"))]
#[macro_export]
macro_rules! frame {
	($($name:literal)?) => {};
}

#[cfg(feature = "enabled")]
#[macro_export]
macro_rules! thread {
	($name:literal) => {
		$crate::tracy_client::set_thread_name!($name)
	};
}

#[cfg(not(feature = "enabled"))]
#[macro_export]
macro_rules! thread {
	($name:literal) => {};
}

#[cfg(feature = "enabled")]
#[macro_export]
macro_rules! plot {
	($name:literal, $value:expr) => {
		$crate::tracy_client::plot!($name, f64::from($value))
	};
}

#[cfg(not(feature = "enabled"))]
#[macro_export]
macro_rules! plot {
	($name:literal, $value:expr) => {};
}

pub const ENABLED: bool = cfg!(feature = "enabled");

pub fn start() {
	#[cfg(feature = "enabled")]
	tracy_client::Client::start();
}
