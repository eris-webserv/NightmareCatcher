use std::sync::Arc;

use crate::{compose::ParticleTexture, sheets::Sheet, types::{FastMap, FastSet}};

struct Texture {
	_sheet: Arc<Sheet>,
	bind: wgpu::BindGroup,
}

#[derive(Default)]
pub struct Textures(FastMap<(usize, usize, usize), Texture>);

impl Textures {
	pub fn prepare(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, uploads: &mut super::upload::Uploads, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, cells: &[ParticleTexture]) {
		nc_tracy::zone!("gpu::particle textures prepare");
		let used: FastSet<_> = cells.iter().map(ParticleTexture::key).collect();
		self.0.retain(|key, _| used.contains(key));
		for cell in cells {
			self.0.entry(cell.key()).or_insert_with(|| {
				let image = &cell.sheet.cells(cell.state)[cell.cell];
				let size = wgpu::Extent3d { width: image.width(), height: image.height(), depth_or_array_layers: 1 };
				let texture = device.create_texture(&wgpu::TextureDescriptor {
					label: Some("particle icon"), size, mip_level_count: 1, sample_count: 1,
					dimension: wgpu::TextureDimension::D2, format: super::FORMAT,
					usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
					view_formats: &[],
				});
				uploads.texture(encoder,
					wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
					image.as_raw(),
					size,
				);
				let view = texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
				Texture { _sheet: cell.sheet.clone(), bind: super::Gpu::bind1(device, layout, &view, sampler) }
			});
		}
	}

	pub fn bind(&self, cell: &ParticleTexture) -> &wgpu::BindGroup {
		&self.0[&cell.key()].bind
	}
}
