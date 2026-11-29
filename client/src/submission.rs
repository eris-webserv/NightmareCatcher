use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
use eframe::{egui, egui_wgpu, wgpu};
use parking_lot::Mutex;

#[derive(Clone)]
pub struct Queue {
    gpu: wgpu::Queue,
    pending: Arc<Mutex<Vec<Packet>>>,
}

struct Packet {
    commands: Vec<wgpu::CommandBuffer>,
    #[cfg(feature = "tracy")]
    ready: std::time::Instant,
}

pub struct Stream {
    queue: Queue,
    active: Arc<AtomicUsize>,
    limit: usize,
}

pub struct Permit(Arc<AtomicUsize>);
impl Drop for Permit {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::Release); }
}

impl Queue {
    pub fn install(state: &egui_wgpu::RenderState) -> Self {
        let mut renderer = state.renderer.write();
        if let Some(queue) = renderer.callback_resources.get::<Self>() { return queue.clone(); }
        let queue = Self { gpu: state.queue.clone(), pending: Arc::default() };
        renderer.callback_resources.insert(queue.clone());
        queue
    }

    pub fn stream(&self, limit: usize) -> Stream {
        Stream { queue: self.clone(), active: Arc::default(), limit }
    }

    pub fn push(&self, commands: Vec<wgpu::CommandBuffer>, ctx: &egui::Context) {
        self.pending.lock().push(Packet { commands, #[cfg(feature = "tracy")] ready: std::time::Instant::now() });
        ctx.request_repaint();
    }

    pub fn flush(&self) {
        let packets = std::mem::take(&mut *self.pending.lock());
        if !packets.is_empty() {
            nc_tracy::zone!("prepared GPU packets submit");
            nc_tracy::plot!("prepared GPU packets", packets.len() as f64);
            #[cfg(feature = "tracy")]
            if let Some(age) = packets.iter().map(|p| p.ready.elapsed()).max() {
                nc_tracy::plot!("prepared GPU oldest packet ms", age.as_secs_f64() * 1000.0);
            }
            self.gpu.submit(packets.into_iter().flat_map(|p| p.commands));
        }
    }
}

impl Stream {
    pub fn reserve(&self) -> Option<Permit> {
        self.active.fetch_update(Ordering::Acquire, Ordering::Relaxed, |n| (n < self.limit).then_some(n + 1))
            .ok().map(|_| Permit(self.active.clone()))
    }

    pub fn publish(&self, permit: Permit, commands: Vec<wgpu::CommandBuffer>, ctx: &egui::Context) {
        if let Some(last) = commands.last() { last.on_submitted_work_done(move || drop(permit)); }
        self.queue.push(commands, ctx);
    }
}
