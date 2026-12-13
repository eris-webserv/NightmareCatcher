use std::{sync::{Arc, atomic::{AtomicUsize, Ordering}, mpsc}, time::Duration};
use eframe::{egui, egui_wgpu, wgpu};
use parking_lot::Mutex;

#[derive(Clone)]
pub struct Queue {
    gpu: wgpu::Queue,
    pending: Arc<Mutex<Vec<Packet>>>,
    claims: Arc<Mutex<Vec<Claim>>>,
}

struct Packet {
    commands: Vec<wgpu::CommandBuffer>,
    #[cfg(feature = "tracy")]
    ready: std::time::Instant,
}

// a buffer a waiting thread can still take back, so a stalled flush never submits it late
struct Claim {
    commands: Arc<Mutex<Option<wgpu::CommandBuffer>>>,
    submitted: mpsc::SyncSender<wgpu::SubmissionIndex>,
}

pub struct Handoff {
    commands: Arc<Mutex<Option<wgpu::CommandBuffer>>>,
    submitted: mpsc::Receiver<wgpu::SubmissionIndex>,
}

impl Handoff {
    // None means the buffer was never submitted (timeout) or the queue is gone
    pub fn wait(self, timeout: Duration) -> Option<wgpu::SubmissionIndex> {
        match self.submitted.recv_timeout(timeout) {
            Ok(index) => Some(index),
            Err(mpsc::RecvTimeoutError::Disconnected) => None,
            Err(mpsc::RecvTimeoutError::Timeout) => match self.commands.lock().take() {
                Some(_) => None,
                // flush got there first, so the index is on its way
                None => self.submitted.recv().ok(),
            },
        }
    }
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
        let queue = Self { gpu: state.queue.clone(), pending: Arc::default(), claims: Arc::default() };
        renderer.callback_resources.insert(queue.clone());
        queue
    }

    pub fn stream(&self, limit: usize) -> Stream {
        Stream { queue: self.clone(), active: Arc::default(), limit }
    }

    pub fn push(&self, commands: Vec<wgpu::CommandBuffer>, ctx: &egui::Context) {
        self.enqueue(commands);
        ctx.request_repaint();
    }

    fn enqueue(&self, commands: Vec<wgpu::CommandBuffer>) {
        self.pending.lock().push(Packet { commands, #[cfg(feature = "tracy")] ready: std::time::Instant::now() });
    }

    pub fn hand_off(&self, commands: wgpu::CommandBuffer, request_paint: &dyn Fn()) -> Handoff {
        let commands = Arc::new(Mutex::new(Some(commands)));
        let (submitted, receiver) = mpsc::sync_channel(1);
        self.claims.lock().push(Claim { commands: commands.clone(), submitted });
        request_paint();
        Handoff { commands, submitted: receiver }
    }

    pub fn flush(&self) {
        let packets = std::mem::take(&mut *self.pending.lock());
        let claims = std::mem::take(&mut *self.claims.lock());
        let (claimed, senders): (Vec<_>, Vec<_>) = claims.into_iter()
            .filter_map(|claim| claim.commands.lock().take().map(|commands| (commands, claim.submitted))).unzip();
        if packets.is_empty() && claimed.is_empty() { return; }
        nc_tracy::zone!("prepared GPU packets submit");
        nc_tracy::plot!("prepared GPU packets", packets.len() as f64);
        #[cfg(feature = "tracy")]
        if let Some(age) = packets.iter().map(|p| p.ready.elapsed()).max() {
            nc_tracy::plot!("prepared GPU oldest packet ms", age.as_secs_f64() * 1000.0);
        }
        let index = self.gpu.submit(packets.into_iter().flat_map(|p| p.commands).chain(claimed));
        for sender in senders { let _ = sender.send(index.clone()); }
    }
}

impl Stream {
    pub fn reserve(&self) -> Option<Permit> {
        self.active.fetch_update(Ordering::Acquire, Ordering::Relaxed, |n| (n < self.limit).then_some(n + 1))
            .ok().map(|_| Permit(self.active.clone()))
    }

    pub fn enqueue(&self, permit: Permit, commands: Vec<wgpu::CommandBuffer>) {
        if let Some(last) = commands.last() { last.on_submitted_work_done(move || drop(permit)); }
        self.queue.enqueue(commands);
    }
}
