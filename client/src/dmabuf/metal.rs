use eframe::wgpu;
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{MTLBlitCommandEncoder, MTLCommandBuffer, MTLCommandBufferStatus, MTLCommandEncoder, MTLCommandQueue, MTLDevice, MTLOrigin, MTLPixelFormat, MTLSize, MTLStorageMode, MTLTextureDescriptor, MTLTextureType, MTLTextureUsage};
use wgpu::hal::{self, api::Metal};

// IOSurface pixel formats are four-char codes
const BGRA: u32 = u32::from_be_bytes(*b"BGRA");
const RGBA: u32 = u32::from_be_bytes(*b"RGBA");

pub type Queue = Retained<ProtocolObject<dyn MTLCommandQueue>>;

// a queue of our own, so waiting on the copy doesn't also wait behind whatever map work wgpu's queue has lined up
pub fn queue(device: &wgpu::Device) -> Result<Queue, String> {
    let device = unsafe { device.as_hal::<Metal>() }.ok_or("the game renderer isn't Metal")?;
    device.raw_device().newCommandQueue().ok_or_else(|| "Metal couldn't make a command queue for webview copies".into())
}

// CEF hands the IOSurface back to its pool once the paint callback returns, so the copy has to finish before we do
pub fn copy(device: &wgpu::Device, queue: &Queue, frame: &nc_webview::Dmabuf<'_>) -> Result<wgpu::Texture, String> {
    nc_tracy::zone!("WebView Metal import and copy");
    let surface = frame.planes.first().ok_or("missing IOSurface")?.io_surface;
    let [w, h] = frame.coded;
    let [x, y, vw, vh] = frame.visible;
    let (format, metal, fourcc) = if frame.bgra { (wgpu::TextureFormat::Bgra8Unorm, MTLPixelFormat::BGRA8Unorm, BGRA) } else { (wgpu::TextureFormat::Rgba8Unorm, MTLPixelFormat::RGBA8Unorm, RGBA) };
    // texture_from_raw trusts whatever we tell it, so make sure CEF gave us what we expect
    if surface.width() != w as usize || surface.height() != h as usize || surface.pixel_format() != fourcc {
        return Err(format!("unexpected IOSurface: {}x{} format {:#010x}", surface.width(), surface.height(), surface.pixel_format()));
    }
    let raw_device = unsafe { device.as_hal::<Metal>() }.ok_or("the game renderer isn't Metal")?.raw_device().clone();
    let source = {
        let desc = unsafe { MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(metal, w as usize, h as usize, false) };
        desc.setUsage(MTLTextureUsage::ShaderRead);
        desc.setStorageMode(MTLStorageMode::Managed);
        raw_device.newTextureWithDescriptor_iosurface_plane(&desc, surface, 0).ok_or("Metal couldn't wrap CEF's IOSurface")?
    };
    let target = {
        let desc = unsafe { MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(metal, vw as usize, vh as usize, false) };
        desc.setUsage(MTLTextureUsage::ShaderRead);
        desc.setStorageMode(MTLStorageMode::Private);
        raw_device.newTextureWithDescriptor(&desc).ok_or("Metal couldn't make the webview texture")?
    };
    let commands = queue.commandBuffer().ok_or("Metal couldn't make a command buffer")?;
    let blit = commands.blitCommandEncoder().ok_or("Metal couldn't make a blit encoder")?;
    unsafe {
        blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
            &source, 0, 0, MTLOrigin { x: x as usize, y: y as usize, z: 0 }, MTLSize { width: vw as usize, height: vh as usize, depth: 1 },
            &target, 0, 0, MTLOrigin { x: 0, y: 0, z: 0 });
    }
    blit.endEncoding();
    commands.commit();
    commands.waitUntilCompleted();
    if commands.status() == MTLCommandBufferStatus::Error {
        return Err(format!("copying CEF's IOSurface: {:?}", commands.error()));
    }
    // the copy is done by now, and wgpu treats a texture from hal as already written, so it won't clear it on first use
    let hal = unsafe { hal::metal::Device::texture_from_raw(target, format, MTLTextureType::Type2D, 1, 1, hal::CopyExtent { width: vw, height: vh, depth: 1 }, None) };
    Ok(unsafe { device.create_texture_from_hal::<Metal>(hal, &wgpu::TextureDescriptor { label: Some("webview"), size: wgpu::Extent3d { width: vw, height: vh, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] }, wgpu::TextureUses::RESOURCE) })
}
