use std::{sync::{Arc, mpsc, atomic::{AtomicU64, Ordering}}, time::{Duration, Instant}};
use eframe::egui;

struct Shot { frame: u64, epoch: u64, image: Arc<egui::ColorImage> }
struct Thumbnail { frame: u64, epoch: u64, size: [u16; 2], rgba: Vec<u8> }
struct Pending { at: Instant, issued: u64, painted: Arc<AtomicU64> }

pub struct Capture {
    pub enabled: bool,
    frame: u64,
    ui_frame: Option<u64>,
    epoch: u64,
    active: bool,
    pending: Option<Pending>,
    next: Instant,
    worker: Option<(mpsc::SyncSender<Shot>, mpsc::Receiver<Thumbnail>)>,
}

impl Default for Capture {
    fn default() -> Self {
        Self { enabled: false, frame: 0, ui_frame: None, epoch: 0, active: false, pending: None, next: Instant::now(), worker: None }
    }
}

impl Capture {
    pub fn begin(&mut self, ctx: &egui::Context) {
        let frame = ctx.cumulative_frame_nr();
        if self.ui_frame == Some(frame) { return; }
        self.ui_frame = Some(frame);
        let active = self.enabled && nc_tracy::tracy_client::Client::is_connected();
        if active != self.active { self.epoch += 1; self.active = active; }
        if let Some((_, ready)) = &self.worker {
            while let Ok(image) = ready.try_recv() {
                self.pending = None;
                if !active || image.epoch != self.epoch || image.frame == 0 { continue; }
                let Ok(offset) = u8::try_from(self.frame.saturating_sub(image.frame)) else { continue; };
                nc_tracy::zone!("Tracy frame image emit");
                nc_tracy::plot!("Tracy image age frames", offset);
                nc_tracy::tracy_client::frame_image(&image.rgba, image.size[0], image.size[1], offset, false);
            }
        }
        if self.enabled && self.pending.as_ref().is_some_and(|p| p.at.elapsed() > Duration::from_secs(5)) {
            self.enabled = false;
            self.active = false;
            self.epoch += 1;
            eprintln!("[tracy] frame images disabled: screenshot did not complete within five seconds");
        }
        nc_tracy::frame!();
        self.frame += 1;
        if let Some(pending) = &self.pending {
            if pending.issued != self.frame {
                let _ = pending.painted.compare_exchange(0, self.frame, Ordering::Release, Ordering::Relaxed);
            }
        }
    }

    pub fn request(&mut self, ctx: &egui::Context) {
        if !self.active || !self.enabled { return; }
        ctx.request_repaint_after(Duration::from_millis(100));
        if self.pending.is_some() || Instant::now() < self.next { return; }
        if self.worker.is_none() {
            let (send, shots) = mpsc::sync_channel::<Shot>(1);
            let (done, ready) = mpsc::sync_channel(1);
            let result = std::thread::Builder::new().name("nc-tracy-images".into()).spawn(move || {
                nc_tracy::thread!("nc-tracy-images");
                while let Ok(shot) = shots.recv() {
                    nc_tracy::zone!("Tracy thumbnail downsample");
                    let [w, h] = shot.image.size;
                    if w == 0 || h == 0 { continue; }
                    let scale = (320.0 / w as f64).min(192.0 / h as f64).min(1.0);
                    let size = [(w as f64 * scale) as usize & !3, (h as f64 * scale) as usize & !3].map(|v| v.max(4));
                    let mut rgba = Vec::with_capacity(size[0] * size[1] * 4);
                    for y in 0..size[1] {
                        for x in 0..size[0] {
                            rgba.extend_from_slice(&shot.image.pixels[(y * h / size[1]) * w + x * w / size[0]].to_array());
                        }
                    }
                    let image = Thumbnail { frame: shot.frame, epoch: shot.epoch, size: size.map(|v| v as u16), rgba };
                    if done.send(image).is_err() { break; }
                }
            });
            if let Err(error) = result {
                self.enabled = false;
                eprintln!("[tracy] cannot start frame image worker: {error}");
                return;
            }
            self.worker = Some((send, ready));
        }
        nc_tracy::zone!("Tracy screenshot request");
        let send = self.worker.as_ref().expect("worker started").0.clone();
        let epoch = self.epoch;
        let painted = Arc::new(AtomicU64::new(0));
        self.pending = Some(Pending { at: Instant::now(), issued: self.frame, painted: painted.clone() });
        self.next = Instant::now() + Duration::from_millis(100);
        ctx.request_repaint();
        ctx.request_screenshot(move |image| {
            nc_tracy::zone!("Tracy screenshot delivered");
            let _ = send.try_send(Shot { frame: painted.load(Ordering::Acquire), epoch, image });
        });
    }
}
