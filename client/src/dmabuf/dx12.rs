use std::time::Duration;
use eframe::{egui_wgpu, wgpu};
use wgpu::hal::{self, api::Dx12};
use windows::Win32::{Foundation::HANDLE, Graphics::{Direct3D12::{ID3D12Resource, D3D12_RESOURCE_DIMENSION_TEXTURE2D}, Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM}}};

pub fn setup() -> Result<egui_wgpu::WgpuSetupExisting, String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::Backends::DX12, ..wgpu::InstanceDescriptor::new_without_display_handle() });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).map_err(|e| e.to_string())?;
    let (device, queue) = pollster::block_on(adapter.request_device(&nc_renderer::gpu::device_descriptor(&adapter))).map_err(|e| e.to_string())?;
    Ok(egui_wgpu::WgpuSetupExisting { instance, adapter, device, queue })
}

// chromium's --use-adapter-luid wants "<high>,<low>" in decimal
pub fn luid(adapter: &wgpu::Adapter) -> Option<String> {
    let raw = unsafe { adapter.as_hal::<Dx12>() }?;
    let desc = unsafe { raw.raw_adapter().GetDesc1() }.ok()?;
    Some(format!("{},{}", desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart))
}

// CEF takes the texture back once the paint callback returns, so the copy has to finish before we do
pub fn copy(device: &wgpu::Device, work: &crate::submission::Queue, request_paint: &dyn Fn(), frame: &nc_webview::Dmabuf<'_>) -> Result<Option<wgpu::Texture>, String> {
    nc_tracy::zone!("WebView DX12 import and copy");
    use std::os::windows::io::AsRawHandle;
    let plane = frame.planes.first().ok_or("missing shared texture")?;
    let [w, h] = frame.coded;
    let (format, dxgi) = if frame.bgra { (wgpu::TextureFormat::Bgra8Unorm, DXGI_FORMAT_B8G8R8A8_UNORM) } else { (wgpu::TextureFormat::Rgba8Unorm, DXGI_FORMAT_R8G8B8A8_UNORM) };
    let resource = {
        let raw = unsafe { device.as_hal::<Dx12>() }.ok_or("the game renderer isn't DirectX 12")?;
        let mut resource: Option<ID3D12Resource> = None;
        unsafe { raw.raw_device().OpenSharedHandle(HANDLE(plane.handle.as_raw_handle()), &mut resource) }.map_err(|e| format!("opening CEF's shared texture: {e}"))?;
        resource.ok_or("opening CEF's shared texture returned nothing")?
    };
    // texture_from_raw trusts whatever we tell it, so make sure CEF gave us what we expect
    let desc = unsafe { resource.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.Width != u64::from(w) || desc.Height != h || desc.DepthOrArraySize != 1
        || desc.MipLevels != 1 || desc.SampleDesc.Count != 1 || desc.Format != dxgi {
        return Err(format!("unexpected shared texture: {:?} {}x{} layers {} mips {} samples {} format {:?}",
            desc.Dimension, desc.Width, desc.Height, desc.DepthOrArraySize, desc.MipLevels, desc.SampleDesc.Count, desc.Format));
    }
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    let hal = unsafe { hal::dx12::Device::texture_from_raw(resource, format, wgpu::TextureDimension::D2, size, 1, 1) };
    let source = unsafe { device.create_texture_from_hal::<Dx12>(hal, &wgpu::TextureDescriptor { label: Some("webview-shared"), size, mip_level_count: 1, sample_count: 1,
        dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::COPY_SRC, view_formats: &[] }, wgpu::TextureUses::PRESENT) };
    let [x, y, vw, vh] = frame.visible;
    let extent = wgpu::Extent3d { width: vw, height: vh, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor { label: Some("webview"), size: extent, mip_level_count: 1, sample_count: 1,
        dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[] });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("webview-gpu-copy") });
    encoder.copy_texture_to_texture(
        wgpu::TexelCopyTextureInfo { texture: &source, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All }, extent);
    // hand it back in D3D12 COMMON, which is what CEF's D3D11 side expects
    encoder.transition_resources(std::iter::empty(), std::iter::once(wgpu::TextureTransition { texture: &source, selector: None, state: wgpu::TextureUses::PRESENT }));
    let commands = encoder.finish();
    // error scopes are per thread, so check before the UI thread takes the buffer
    if let Some(error) = pollster::block_on(scope.pop()) { return Err(format!("copying CEF's shared texture: {error}")); }
    // only the UI thread submits, since a submit during a surface reconfigure makes wgpu fail it. a stalled UI drops the frame instead of failing for good
    let Some(index) = work.hand_off(commands, request_paint).wait(Duration::from_secs(1)) else { return Ok(None) };
    device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: None }).map_err(|e| format!("waiting for the webview copy: {e}"))?;
    Ok(Some(texture))
}
