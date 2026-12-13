# Local library patches

`egui-wgpu/` is the crates.io source of egui-wgpu 0.37.0, selected by the workspace Cargo override. Its upstream license declaration and source headers are preserved.

The sole library change is recorded in `egui-wgpu-vsync-callbacks.patch`: call `pre_present_notify()` only for AutoVsync, Fifo, and FifoRelaxed. Unconditionally requesting Wayland frame callbacks throttles VSync-off redraws to compositor callback delivery rather than NC's deadline clock. VSync-on behavior is unchanged.

NC owns the window compositor in `client/src/compositor.rs`; it uses stock eframe for the startup error window. Map deadline pacing lives in `client/src/pacing.rs`.
