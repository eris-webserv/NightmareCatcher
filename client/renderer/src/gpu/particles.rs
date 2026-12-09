use std::sync::Arc;

use crate::{compose::ParticleTexture, sheets::Sheet, types::FastMap};

const TTL: u64 = 180;

struct Texture {
	_sheet: Arc<Sheet>,
	bind: wgpu::BindGroup,
	last_used: u64,
}

#[derive(Default)]
pub struct Textures {
	textures: FastMap<(usize, usize, usize), Texture>,
	frame: u64,
}

impl Textures {
	pub fn prepare(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, uploads: &mut super::upload::Uploads, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, cells: &[ParticleTexture]) {
		if cells.is_empty() && self.textures.is_empty() {
			return;
		}
		nc_tracy::zone!("gpu::particle textures prepare");
		self.frame += 1;
		let now = self.frame;
		for cell in cells {
			match self.textures.entry(cell.key()) {
				std::collections::hash_map::Entry::Occupied(mut entry) => {
					entry.get_mut().last_used = now;
				}
				std::collections::hash_map::Entry::Vacant(entry) => {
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
					entry.insert(Texture { _sheet: cell.sheet.clone(), bind: super::Gpu::bind1(device, layout, &view, sampler), last_used: now });
				}
			}
		}
		self.textures.retain(|_, tex| now - tex.last_used <= TTL);
	}

	pub fn bind(&self, cell: &ParticleTexture) -> &wgpu::BindGroup {
		&self.textures[&cell.key()].bind
	}
}
