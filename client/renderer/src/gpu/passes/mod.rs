use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};

use super::{
	FORMAT, buffer, sampler_entry, storage_entry, surfaces::Pool, texture_entry, uniform_entry,
};
use crate::{compose::Frame, types::FastMap};

const COMMON: &str = include_str!("common.wgsl");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shader {
	Mask,
	Color,
	BlurPrep,
	BlurConv,
	BlurFinal,
	BlurLine,
	Displace,
	Layer,
	Rays,
	Wave,
	Ripple,
	FxLine,
	Swap,
}

impl Shader {
	fn program(self) -> (&'static str, &'static str, &'static str) {
		const MASK: (&str, &str) = ("mask", include_str!("mask.wgsl"));
		const COLOR: (&str, &str) = ("color", include_str!("color.wgsl"));
		const BLUR: (&str, &str) = ("blur", include_str!("blur.wgsl"));
		const EFFECTS: (&str, &str) = ("effects", include_str!("effects.wgsl"));
		let ((name, source), entry) = match self {
			Self::Mask => (MASK, "fs_mask"),
			Self::Color => (COLOR, "fs_color"),
			Self::BlurPrep => (BLUR, "fs_blur_prep"),
			Self::BlurConv => (BLUR, "fs_blur_conv"),
			Self::BlurFinal => (BLUR, "fs_blur_final"),
			Self::BlurLine => (BLUR, "fs_blur_line"),
			Self::Displace => (EFFECTS, "fs_displace"),
			Self::Layer => (EFFECTS, "fs_layer"),
			Self::Rays => (EFFECTS, "fs_rays"),
			Self::Wave => (EFFECTS, "fs_wave"),
			Self::Ripple => (EFFECTS, "fs_ripple"),
			Self::FxLine => (EFFECTS, "fs_fx_line"),
			Self::Swap => (EFFECTS, "fs_swap"),
		};
		(name, source, entry)
	}
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct PassParams {
	pub rect: [f32; 4],
	pub bx: [f32; 4],
	pub img: [f32; 4],
	pub info: [i32; 4],
	pub ints: [i32; 4],
	pub v: [[f32; 4]; 16],
}

pub const NO_AUX: i32 = 0;
pub const AUX_SURFACE: i32 = 1;
pub const AUX_ATLAS: i32 = 2;

pub struct Passes {
	layout0: wgpu::BindGroupLayout,
	layout1: wgpu::BindGroupLayout,
	pipeline_layout: wgpu::PipelineLayout,
	frame: wgpu::Buffer,
	params: wgpu::Buffer,
	taps: wgpu::Buffer,
	linear_sampler: wgpu::Sampler,
	bind0: wgpu::BindGroup,
	modules: FastMap<&'static str, wgpu::ShaderModule>,
	pipelines: FastMap<Shader, wgpu::RenderPipeline>,
	binds: FastMap<(usize, Option<usize>), wgpu::BindGroup>,
	none: wgpu::TextureView,
}

impl Passes {
	pub fn new(device: &wgpu::Device, linear_sampler: wgpu::Sampler) -> Self {
		let vertex_fragment = wgpu::ShaderStages::VERTEX_FRAGMENT;
		let layout0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("pass frame"),
			entries: &[
				uniform_entry(0, vertex_fragment),
				storage_entry(1),
				storage_entry(2),
				sampler_entry(3),
			],
		});
		let layout1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("pass textures"),
			entries: &[
				texture_entry(0, wgpu::TextureViewDimension::D2),
				texture_entry(1, wgpu::TextureViewDimension::D2),
				texture_entry(2, wgpu::TextureViewDimension::D2Array),
			],
		});
		let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
			label: Some("pass"),
			bind_group_layouts: &[Some(&layout0), Some(&layout1)],
			immediate_size: 0,
		});
		let frame = buffer(device, "pass frame", 16, wgpu::BufferUsages::UNIFORM);
		let params = buffer(
			device,
			"passes",
			size_of::<PassParams>() as u64 * 16,
			wgpu::BufferUsages::STORAGE,
		);
		let taps = buffer(device, "taps", 1024, wgpu::BufferUsages::STORAGE);
		let bind0 = Self::bind0(device, &layout0, &frame, &params, &taps, &linear_sampler);
		let none = device
			.create_texture(&wgpu::TextureDescriptor {
				label: Some("no second image"),
				size: wgpu::Extent3d {
					width: 1,
					height: 1,
					depth_or_array_layers: 1,
				},
				mip_level_count: 1,
				sample_count: 1,
				dimension: wgpu::TextureDimension::D2,
				format: FORMAT,
				usage: wgpu::TextureUsages::TEXTURE_BINDING,
				view_formats: &[],
			})
			.create_view(&wgpu::TextureViewDescriptor::default());
		Self {
			layout0,
			layout1,
			pipeline_layout,
			frame,
			params,
			taps,
			linear_sampler,
			bind0,
			modules: FastMap::default(),
			pipelines: FastMap::default(),
			binds: FastMap::default(),
			none,
		}
	}

	fn bind0(
		device: &wgpu::Device,
		layout: &wgpu::BindGroupLayout,
		frame: &wgpu::Buffer,
		params: &wgpu::Buffer,
		taps: &wgpu::Buffer,
		linear_sampler: &wgpu::Sampler,
	) -> wgpu::BindGroup {
		fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
			wgpu::BindGroupEntry {
				binding,
				resource: buffer.as_entire_binding(),
			}
		}
		device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("pass frame"),
			layout,
			entries: &[
				entry(0, frame),
				entry(1, params),
				entry(2, taps),
				wgpu::BindGroupEntry {
					binding: 3,
					resource: wgpu::BindingResource::Sampler(linear_sampler),
				},
			],
		})
	}

	pub fn upload(
		&mut self,
		device: &wgpu::Device,
		encoder: &mut wgpu::CommandEncoder,
		uploads: &mut super::upload::Uploads,
		frame: Frame,
		passes: &[PassParams],
		taps: &[f32],
	) {
		let frame = [frame.x0, frame.y0, frame.w as f32, frame.h as f32];
		uploads.buffer(encoder, &self.frame, bytemuck::bytes_of(&frame));
		let params: &[u8] = bytemuck::cast_slice(passes);
		let taps: &[u8] = bytemuck::cast_slice(taps);
		let mut grown = false;
		for (buf, bytes, label, usage) in [
			(
				&mut self.params,
				params,
				"passes",
				wgpu::BufferUsages::STORAGE,
			),
			(&mut self.taps, taps, "taps", wgpu::BufferUsages::STORAGE),
		] {
			if bytes.len() as u64 > buf.size() {
				*buf = buffer(
					device,
					label,
					(bytes.len() as u64).next_power_of_two(),
					usage,
				);
				grown = true;
			}
			if !bytes.is_empty() {
				uploads.buffer(encoder, buf, bytes);
			}
		}
		if grown {
			self.bind0 = Self::bind0(
				device,
				&self.layout0,
				&self.frame,
				&self.params,
				&self.taps,
				&self.linear_sampler,
			);
		}
	}

	pub fn forget_surfaces(&mut self) {
		self.binds.clear();
	}

	pub fn ensure(
		&mut self,
		device: &wgpu::Device,
		atlas: &wgpu::TextureView,
		pool: &Pool,
		shader: Shader,
		src: usize,
		aux: Option<usize>,
	) {
		if !self.pipelines.contains_key(&shader) {
			let (name, source, entry) = shader.program();
			let module = self.modules.entry(name).or_insert_with(|| {
				device.create_shader_module(wgpu::ShaderModuleDescriptor {
					label: Some(name),
					source: wgpu::ShaderSource::Wgsl(Cow::Owned(format!("{COMMON}\n{source}"))),
				})
			});
			let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
				label: Some(entry),
				layout: Some(&self.pipeline_layout),
				vertex: wgpu::VertexState {
					module,
					entry_point: Some("vs"),
					compilation_options: wgpu::PipelineCompilationOptions::default(),
					buffers: &[],
				},
				primitive: wgpu::PrimitiveState {
					topology: wgpu::PrimitiveTopology::TriangleStrip,
					..wgpu::PrimitiveState::default()
				},
				depth_stencil: None,
				multisample: wgpu::MultisampleState::default(),
				fragment: Some(wgpu::FragmentState {
					module,
					entry_point: Some(entry),
					compilation_options: wgpu::PipelineCompilationOptions::default(),
					targets: &[Some(wgpu::ColorTargetState {
						format: FORMAT,
						blend: None,
						write_mask: wgpu::ColorWrites::ALL,
					})],
				}),
				multiview_mask: None,
				cache: None,
			});
			self.pipelines.insert(shader, pipeline);
		}
		self.binds.entry((src, aux)).or_insert_with(|| {
			device.create_bind_group(&wgpu::BindGroupDescriptor {
				label: Some("pass textures"),
				layout: &self.layout1,
				entries: &[
					wgpu::BindGroupEntry {
						binding: 0,
						resource: wgpu::BindingResource::TextureView(pool.view(src)),
					},
					wgpu::BindGroupEntry {
						binding: 1,
						resource: wgpu::BindingResource::TextureView(
							aux.map_or(&self.none, |aux| pool.view(aux)),
						),
					},
					wgpu::BindGroupEntry {
						binding: 2,
						resource: wgpu::BindingResource::TextureView(atlas),
					},
				],
			})
		});
	}

	pub fn draw(
		&self,
		pass: &mut wgpu::RenderPass<'_>,
		shader: Shader,
		src: usize,
		aux: Option<usize>,
		instances: std::ops::Range<u32>,
	) {
		pass.set_pipeline(&self.pipelines[&shader]);
		pass.set_bind_group(0, &self.bind0, &[]);
		pass.set_bind_group(1, &self.binds[&(src, aux)], &[]);
		pass.draw(0..4, instances);
	}
}
