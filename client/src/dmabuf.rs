use std::{sync::{Arc, atomic::{AtomicBool, Ordering}}, time::Instant};
use eframe::{egui, egui_wgpu, wgpu};
use parking_lot::Mutex;

#[cfg(target_os = "linux")]
mod device;
#[cfg(target_os = "linux")]
mod egl;
#[cfg(target_os = "linux")]
mod vulkan;
#[cfg(target_os = "linux")]
pub use vulkan::setup;
#[cfg(windows)]
mod dx12;
#[cfg(windows)]
pub use dx12::{luid, setup};
#[cfg(target_os = "macos")]
mod metal;

pub const MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

struct Common {
    state: egui_wgpu::RenderState,
    #[cfg(any(target_os = "linux", windows))]
    work: crate::submission::Queue,
    ctx: egui::Context,
    #[cfg(target_os = "linux")]
    bridge: Mutex<Option<egl::Bridge>>,
    #[cfg(target_os = "macos")]
    queue: Mutex<Option<metal::Queue>>,
}

#[derive(Clone)]
pub struct Factory(Arc<Common>);
impl Factory {
    pub fn new(state: egui_wgpu::RenderState, ctx: egui::Context) -> Self {
        Self(Arc::new(Common { #[cfg(any(target_os = "linux", windows))] work: crate::submission::Queue::install(&state), state, ctx, #[cfg(target_os = "linux")] bridge: Mutex::new(None), #[cfg(target_os = "macos")] queue: Mutex::new(None) }))
    }
}

#[derive(Default)]
struct Slot { texture: Option<wgpu::Texture>, serial: u64 }

struct Shared {
    common: Factory,
    request_paint: Arc<dyn Fn() + Send + Sync>,
    view: Mutex<Slot>,
    popup: Mutex<Slot>,
    failed: Mutex<Option<String>>,
    arrived: AtomicBool,
    #[cfg(target_os = "linux")]
    view_stream: crate::submission::Stream,
    #[cfg(target_os = "linux")]
    popup_stream: crate::submission::Stream,
}
impl Shared {
    fn receive(&self, frame: nc_webview::Dmabuf<'_>) {
        nc_tracy::zone!("WebView GPU frame receive");
        self.arrived.store(true, Ordering::Relaxed);
        if self.failed.lock().is_some() { return; }
        let result = (|| -> Result<bool, String> {
            #[cfg(target_os = "linux")]
            {
                let stream = if frame.popup { &self.popup_stream } else { &self.view_stream };
                let Some(permit) = stream.reserve() else { return Ok(false) };
                let common = &self.common.0;
                let mut bridge = common.bridge.lock();
                if bridge.is_none() { *bridge = Some(egl::Bridge::new()?); }
                let mut exported = bridge.as_ref().expect("bridge created").copy(&frame)?;
                let (texture, commands) = vulkan::encode(&common.state.device, &mut exported)?;
                let mut slot = if frame.popup { self.popup.lock() } else { self.view.lock() };
                stream.enqueue(permit, vec![commands]);
                slot.texture = Some(texture);
                slot.serial += 1;
                Ok(true)
            }
            #[cfg(windows)]
            {
                let common = &self.common.0;
                let Some(texture) = dx12::copy(&common.state.device, &common.work, &*self.request_paint, &frame)? else { return Ok(false) };
                {
                    let mut slot = if frame.popup { self.popup.lock() } else { self.view.lock() };
                    slot.texture = Some(texture);
                    slot.serial += 1;
                }
                Ok(true)
            }
            #[cfg(target_os = "macos")]
            {
                let common = &self.common.0;
                let queue = {
                    let mut queue = common.queue.lock();
                    if queue.is_none() { *queue = Some(metal::queue(&common.state.device)?); }
                    queue.clone().expect("queue created")
                };
                let texture = metal::copy(&common.state.device, &queue, &frame)?;
                {
                    let mut slot = if frame.popup { self.popup.lock() } else { self.view.lock() };
                    slot.texture = Some(texture);
                    slot.serial += 1;
                }
                Ok(true)
            }
            #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
            { Err("accelerated webview transport isn't supported on this platform".into()) }
        })();
        match result {
            Ok(true) => (self.request_paint)(),
            Ok(false) => {}
            Err(error) => {
                let mut failed = self.failed.lock();
                if failed.is_none() { eprintln!("[webview] GPU transport: {error}"); *failed = Some(error); }
                self.common.0.ctx.request_repaint();
            }
        }
    }
}

pub struct Gpu { shared: Arc<Shared>, view: Shown, popup: Shown, since: Instant }
impl Gpu {
    pub fn new(factory: &Factory, request_paint: Arc<dyn Fn() + Send + Sync>) -> Self {
        let shared = Arc::new(Shared { common: factory.clone(), request_paint, view: Mutex::default(), popup: Mutex::default(), failed: Mutex::default(), arrived: AtomicBool::new(false),
            #[cfg(target_os = "linux")] view_stream: factory.0.work.stream(3), #[cfg(target_os = "linux")] popup_stream: factory.0.work.stream(3) });
        Self { shared, view: Shown::new(factory.0.state.clone()), popup: Shown::new(factory.0.state.clone()), since: Instant::now() }
    }
    pub fn sink(&self) -> nc_webview::Sink {
        let shared = self.shared.clone();
        Arc::new(move |frame| shared.receive(frame))
    }
    pub fn failed(&self, loaded: bool) -> Option<String> {
        self.shared.failed.lock().clone().or_else(|| (loaded && !self.shared.arrived.load(Ordering::Relaxed) && self.since.elapsed().as_secs() >= 5)
            .then(|| "the page loaded, but no accelerated frames arrived".into()))
    }
    pub fn prepare_view(&mut self, size: [usize; 2], publish: bool) -> bool {
        self.view.update(&self.shared.view, Some(size), publish)
    }
    pub fn prepare_popup(&mut self) -> bool {
        self.popup.update(&self.shared.popup, None, true)
    }
    pub fn view(&mut self) -> egui::TextureId { self.view.id() }
    pub fn popup(&mut self, open: bool) -> Option<egui::TextureId> {
        if open { return Some(self.popup.id()); }
        self.shared.popup.lock().texture = None;
        self.popup.clear();
        None
    }
}

struct Shown { state: egui_wgpu::RenderState, id: Option<egui::TextureId>, serial: u64 }
impl Shown {
    fn new(state: egui_wgpu::RenderState) -> Self { Self { state, id: None, serial: 0 } }
    fn id(&mut self) -> egui::TextureId {
        if let Some(id) = self.id { return id; }
        let texture = self.state.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("empty webview"), size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[],
        });
        self.bind(&texture);
        self.id.expect("registered webview texture")
    }
    fn bind(&mut self, texture: &wgpu::Texture) {
        let view = texture.create_view(&Default::default());
        let mut renderer = self.state.renderer.write();
        match self.id {
            Some(id) => renderer.update_egui_texture_from_wgpu_texture(&self.state.device, &view, wgpu::FilterMode::Linear, id),
            None => self.id = Some(renderer.register_native_texture(&self.state.device, &view, wgpu::FilterMode::Linear)),
        }
    }
    fn update(&mut self, slot: &Mutex<Slot>, size: Option<[usize; 2]>, publish: bool) -> bool {
        nc_tracy::zone!("WebView texture publish");
        let slot = slot.lock();
        if let Some(texture) = &slot.texture
            && size.is_none_or(|size| size == [texture.width() as usize, texture.height() as usize])
            && (self.id.is_none() || self.serial != slot.serial)
        {
            if publish {
                self.bind(texture);
                self.serial = slot.serial;
            }
            return true;
        }
        false
    }
    fn clear(&mut self) {
        if let Some(id) = self.id.take() { self.state.renderer.write().free_texture(&id); }
    }
}
impl Drop for Shown {
    fn drop(&mut self) { self.clear(); }
}
