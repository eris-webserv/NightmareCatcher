use super::FORMAT;

#[derive(Default)]
pub struct Pool {
	size: (u32, u32),
	surfaces: Vec<(wgpu::Texture, wgpu::TextureView, wgpu::TextureView)>,
}

impl Pool {
	pub fn fit(&mut self, device: &wgpu::Device, w: u32, h: u32, count: usize) -> bool {
		nc_tracy::zone!("gpu::surface pool fit");
		let mut changed = false;
		if self.size != (w, h) {
			self.surfaces.clear();
			self.size = (w, h);
			changed = true;
		}
		while self.surfaces.len() < count {
			let texture = device.create_texture(&wgpu::TextureDescriptor {
				label: Some("surface"),
				size: wgpu::Extent3d {
					width: w.max(1),
					height: h.max(1),
					depth_or_array_layers: 1,
				},
				mip_level_count: 1,
				sample_count: 1,
				dimension: wgpu::TextureDimension::D2,
				format: FORMAT,
				usage: wgpu::TextureUsages::RENDER_ATTACHMENT
					| wgpu::TextureUsages::TEXTURE_BINDING
					| wgpu::TextureUsages::COPY_SRC,
				view_formats: &[],
			});
			let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
			let sampled = texture.create_view(&wgpu::TextureViewDescriptor {
				dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default()
			});
			self.surfaces.push((texture, view, sampled));
			changed = true;
		}
		changed
	}

	pub fn view(&self, index: usize) -> &wgpu::TextureView {
		&self.surfaces[index].1
	}

	pub fn texture(&self, index: usize) -> &wgpu::Texture {
		&self.surfaces[index].0
	}

	pub fn views(&self) -> impl Iterator<Item = &wgpu::TextureView> {
		self.surfaces.iter().map(|(_, _, sampled)| sampled)
	}
}
