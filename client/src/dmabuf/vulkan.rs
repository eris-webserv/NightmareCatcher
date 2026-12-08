use ash::{ext, vk};
use eframe::{egui_wgpu, wgpu};
use wgpu::hal::{self, api::Vulkan, Device as _};

pub fn setup() -> Result<egui_wgpu::WgpuSetupExisting, String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::Backends::VULKAN, ..wgpu::InstanceDescriptor::new_without_display_handle() });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).map_err(|e| e.to_string())?;
    let mut desc = nc_renderer::gpu::device_descriptor(&adapter);
    desc.required_features |= wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;
    if !adapter.features().contains(desc.required_features) { return Err("Vulkan DMA-BUF imports aren't supported by this adapter".into()); }
    let raw = unsafe { adapter.as_hal::<Vulkan>() }.ok_or("missing Vulkan adapter")?;
    let extensions = unsafe { raw.shared_instance().raw_instance().enumerate_device_extension_properties(raw.raw_physical_device()) }.map_err(|e| e.to_string())?;
    if !extensions.iter().any(|e| e.extension_name_as_c_str().is_ok_and(|n| n == ext::queue_family_foreign::NAME)) {
        return Err("VK_EXT_queue_family_foreign isn't supported".into());
    }
    let opened = unsafe { raw.open_with_callback(desc.required_features, &desc.required_limits, &desc.memory_hints,
        Some(Box::new(|args| args.extensions.push(ext::queue_family_foreign::NAME)))) }.map_err(|e| format!("creating the interop Vulkan device: {e:?}"))?;
    drop(raw);
    let (device, queue) = unsafe { adapter.create_device_from_hal::<Vulkan>(opened, &desc) }.map_err(|e| e.to_string())?;
    Ok(egui_wgpu::WgpuSetupExisting { instance, adapter, device, queue })
}

struct Imported { device: wgpu::Device, texture: Option<hal::vulkan::Texture> }
impl Drop for Imported {
    fn drop(&mut self) {
        if let (Some(texture), Some(device)) = (self.texture.take(), unsafe { self.device.as_hal::<Vulkan>() }) {
            unsafe { device.destroy_texture(texture); }
        }
    }
}

pub fn encode(device: &wgpu::Device, frame: &mut super::egl::Export) -> Result<(wgpu::Texture, wgpu::CommandBuffer), String> {
	nc_tracy::zone!("WebView Vulkan import and encode");
    let raw = unsafe { device.as_hal::<Vulkan>() }.ok_or("the game renderer isn't Vulkan")?;
    if !raw.enabled_device_extensions().contains(&ext::queue_family_foreign::NAME) { return Err("Vulkan foreign-queue acquisition wasn't enabled".into()); }
    let [w, h] = frame.size;
    let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    let desc = hal::TextureDescriptor { label: Some("webview-transfer"), size, mip_level_count: 1, sample_count: 1,
        dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUses::COPY_SRC,
        memory_flags: hal::MemoryFlags::empty(), view_formats: vec![] };
    let source = unsafe { raw.texture_from_dmabuf_fd(frame.fd.take().ok_or("transfer buffer wasn't exported")?, &desc, frame.modifier, frame.stride.into(), 0) }
        .map_err(|e| format!("importing the explicit transfer DMA-BUF: {e:?}"))?;
    let result = (|| {
        let dest_desc = hal::TextureDescriptor { usage: wgpu::TextureUses::COPY_DST | wgpu::TextureUses::COPY_SRC | wgpu::TextureUses::RESOURCE, ..desc };
        let dest = unsafe { raw.create_texture(&dest_desc) }.map_err(|e| format!("allocating the webview texture: {e:?}"))?;
        let copied = (|| {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("webview-gpu-copy") });
            unsafe {
                encoder.as_hal_mut::<Vulkan, _, _>(|encoder| -> Result<(), String> {
                    let encoder = encoder.ok_or("missing Vulkan command encoder")?;
                    let command = encoder.raw_handle();
                    let range = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1);
                    let acquire = vk::ImageMemoryBarrier::default().image(source.raw_handle()).subresource_range(range)
                        .old_layout(vk::ImageLayout::GENERAL).new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                        .src_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT).dst_queue_family_index(raw.queue_family_index())
                        .dst_access_mask(vk::AccessFlags::TRANSFER_READ);
                    let prepare = vk::ImageMemoryBarrier::default().image(dest.raw_handle()).subresource_range(range)
                        .old_layout(vk::ImageLayout::UNDEFINED).new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE);
                    raw.raw_device().cmd_pipeline_barrier(command, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER,
                        vk::DependencyFlags::empty(), &[], &[], &[acquire, prepare]);
                    let layers = vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1);
                    let region = vk::ImageCopy::default().src_subresource(layers).dst_subresource(layers).extent(vk::Extent3D { width: w, height: h, depth: 1 });
                    raw.raw_device().cmd_copy_image(command, source.raw_handle(), vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                        dest.raw_handle(), vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[region]);
                    let release = vk::ImageMemoryBarrier::default().image(source.raw_handle()).subresource_range(range)
                        .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL).new_layout(vk::ImageLayout::GENERAL)
                        .src_queue_family_index(raw.queue_family_index()).dst_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
                        .src_access_mask(vk::AccessFlags::TRANSFER_READ);
                    let ready = vk::ImageMemoryBarrier::default().image(dest.raw_handle()).subresource_range(range)
                        .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL).new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .src_access_mask(vk::AccessFlags::TRANSFER_WRITE).dst_access_mask(vk::AccessFlags::SHADER_READ);
                    raw.raw_device().cmd_pipeline_barrier(command, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::ALL_COMMANDS,
                        vk::DependencyFlags::empty(), &[], &[], &[release, ready]);
                    Ok(())
                })?;
            }
            Ok::<_, String>(encoder.finish())
        })();
        match copied { Ok(commands) => Ok((dest, commands)), Err(error) => { unsafe { raw.destroy_texture(dest) }; Err(error) } }
    })();
    let (dest, commands) = match result {
        Ok(result) => result,
        Err(error) => { unsafe { raw.destroy_texture(source); } return Err(error); }
    };
    drop(raw);
    let desc = wgpu::TextureDescriptor { label: Some("webview"), size, mip_level_count: 1, sample_count: 1,
        dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC, view_formats: &[] };
    let texture = unsafe { device.create_texture_from_hal::<Vulkan>(dest, &desc, wgpu::TextureUses::RESOURCE) };
    let source = Imported { device: device.clone(), texture: Some(source) };
    let keep = texture.clone();
    commands.on_submitted_work_done(move || { drop(keep); drop(source); });
    Ok((texture, commands))
}
