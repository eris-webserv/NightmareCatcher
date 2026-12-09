// never sRGB: BYOND blends raw color values
pub mod atlas;
mod particles;
pub mod passes;
mod surfaces;
mod upload;

use std::{
	borrow::Cow,
	num::NonZeroU64,
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
};

use bytemuck::{Pod, Zeroable};
use parking_lot::Mutex;

use self::{
	atlas::{LAYER_SIZE, LAYERS, Upload},
	surfaces::Pool,
};
use crate::{
	compose::{Blend, Composed, Frame, Op, Source},
	types::FastMap,
};

pub mod flags {
	pub const PM: u32 = 64;
	pub const STRAIGHT: u32 = 256;
	pub const LINEAR: u32 = 512;
	pub const UNPM: u32 = 1024;
	pub const FILL: u32 = 2048;
	pub const SURFACE: u32 = 4096;
	pub const CLEAR: u32 = 8192;
	pub const ANISOTROPIC: u32 = 16384;
}

pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SPLIT: usize = 64;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Sprite {
	pub origin: [f32; 2],
	pub axis_a: [f32; 2],
	pub axis_b: [f32; 2],
	pub layer: u32,
	pub flags: u32,
	pub rect: [f32; 4],
	pub step: u32,
	pub pad: [u32; 3],
	pub warp: [f32; 2],
	pub warp_pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct View {
	origin: [f32; 2],
	scale: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct BlitParams {
	pub origin: [f32; 2],
	pub size: [f32; 2],
	pub height: f32,
	pub srgb: u32,
	pub pad: [u32; 2],
}

pub struct Output {
	texture: wgpu::Texture,
	pub view: wgpu::TextureView,
}

pub struct Gpu {
	pipelines: FastMap<Blend, wgpu::RenderPipeline>,
	layout0: wgpu::BindGroupLayout,
	layout1: wgpu::BindGroupLayout,
	view: wgpu::Buffer,
	sprites: wgpu::Buffer,
	steps: wgpu::Buffer,
	bind0: wgpu::BindGroup,
	atlas: wgpu::Texture,
	atlas_view: wgpu::TextureView,
	bind1: Vec<wgpu::BindGroup>,
	bind1_atlas: wgpu::BindGroup,
	sampler: wgpu::Sampler,
	linear_sampler: wgpu::Sampler,
	particles: particles::Textures,
	pool: Pool,
	passes: passes::Passes,
	out: Option<Arc<Output>>,
	outputs: Vec<Arc<Output>>,
	uploads: upload::Uploads,
	pub last: Option<(Frame, usize)>,
	timer: Option<Timer>,
}

struct Timer {
	queries: wgpu::QuerySet,
	resolved: wgpu::Buffer,
	readback: wgpu::Buffer,
	stage: TimerStage,
	mapped: Arc<AtomicBool>,
	period_ns: f64,
	out: Arc<Mutex<Option<f64>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TimerStage {
	Idle,
	Mapping,
}

impl Timer {
	fn new(
		device: &wgpu::Device,
		queue: &wgpu::Queue,
		out: Arc<Mutex<Option<f64>>>,
	) -> Option<Self> {
		if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
			return None;
		}
		Some(Self {
			queries: device.create_query_set(&wgpu::QuerySetDescriptor {
				label: Some("frame time"),
				ty: wgpu::QueryType::Timestamp,
				count: 2,
			}),
			resolved: device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("frame time"),
				size: 16,
				usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
				mapped_at_creation: false,
			}),
			readback: device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("frame time"),
				size: 16,
				usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
				mapped_at_creation: false,
			}),
			stage: TimerStage::Idle,
			mapped: Arc::new(AtomicBool::new(false)),
			period_ns: f64::from(queue.get_timestamp_period()),
			out,
		})
	}

	// no polling here: the presenting thread's submits fire the map callback, and a poll would wait on them
	fn advance(&mut self) -> bool {
		match self.stage {
			TimerStage::Idle => return true,
			TimerStage::Mapping => {
				if !self.mapped.swap(false, Ordering::Acquire) {
					return false;
				}
				if let Ok(data) = self.readback.slice(..).get_mapped_range() {
					let times: &[u64] = bytemuck::cast_slice(&data);
					let ms = times[1].saturating_sub(times[0]) as f64 * self.period_ns / 1e6;
					nc_tracy::plot!("map GPU ms", ms);
					*self.out.lock() = Some(ms);
				}
				self.readback.unmap();
				self.stage = TimerStage::Idle;
				true
			}
		}
	}
}

pub struct Blitter {
	pipeline: wgpu::RenderPipeline,
	layout: wgpu::BindGroupLayout,
	params: wgpu::Buffer,
	bind: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}

fn storage_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
	wgpu::BindGroupLayoutEntry {
		binding,
		visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
		ty: wgpu::BindingType::Buffer {
			ty: wgpu::BufferBindingType::Storage { read_only: true },
			has_dynamic_offset: false,
			min_binding_size: None,
		},
		count: None,
	}
}

fn texture_entry(
	binding: u32,
	dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
	wgpu::BindGroupLayoutEntry {
		binding,
		visibility: wgpu::ShaderStages::FRAGMENT,
		ty: wgpu::BindingType::Texture {
			sample_type: wgpu::TextureSampleType::Float { filterable: true },
			view_dimension: dimension,
			multisampled: false,
		},
		count: None,
	}
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
	wgpu::BindGroupLayoutEntry {
		binding,
		visibility,
		ty: wgpu::BindingType::Buffer {
			ty: wgpu::BufferBindingType::Uniform,
			has_dynamic_offset: false,
			min_binding_size: None,
		},
		count: None,
	}
}

pub(super) fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
	wgpu::BindGroupLayoutEntry {
		binding,
		visibility: wgpu::ShaderStages::FRAGMENT,
		ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
		count: None,
	}
}

fn blend_state(blend: Blend) -> Option<wgpu::BlendState> {
	use wgpu::{BlendComponent as C, BlendFactor as F, BlendOperation as O};
	let c = |src_factor, dst_factor, operation| C {
		src_factor,
		dst_factor,
		operation,
	};
	let keep_alpha = c(F::Zero, F::One, O::Add);
	match blend {
		Blend::Default => Some(wgpu::BlendState {
			color: c(F::One, F::OneMinusSrcAlpha, O::Add),
			alpha: c(F::One, F::OneMinusSrcAlpha, O::Add),
		}),
		Blend::Add => Some(wgpu::BlendState {
			color: c(F::One, F::One, O::Add),
			alpha: c(F::OneMinusDstAlpha, F::One, O::Add),
		}),
		Blend::Subtract => Some(wgpu::BlendState {
			color: c(F::One, F::One, O::ReverseSubtract),
			alpha: keep_alpha,
		}),
		Blend::Multiply => Some(wgpu::BlendState {
			color: c(F::Dst, F::OneMinusSrcAlpha, O::Add),
			alpha: keep_alpha,
		}),
		Blend::InsetOverlay => Some(wgpu::BlendState {
			color: c(F::One, F::OneMinusSrcAlpha, O::Add),
			alpha: keep_alpha,
		}),
		Blend::Replace => None,
	}
}

fn buffer(
	device: &wgpu::Device,
	label: &str,
	size: u64,
	usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
	device.create_buffer(&wgpu::BufferDescriptor {
		label: Some(label),
		size,
		usage: usage | wgpu::BufferUsages::COPY_DST,
		mapped_at_creation: false,
	})
}

impl Gpu {
	pub fn new(
		device: &wgpu::Device,
		queue: &wgpu::Queue,
		gpu_ms: Arc<Mutex<Option<f64>>>,
	) -> Self {
		let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
			label: Some("sprite"),
			source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("sprite.wgsl"))),
		});
		let layout0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("sprite frame"),
			entries: &[
				uniform_entry(0, wgpu::ShaderStages::VERTEX),
				storage_entry(1),
				storage_entry(2),
				sampler_entry(3),
			],
		});
		let layout1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("sprite textures"),
			entries: &[
				texture_entry(0, wgpu::TextureViewDimension::D2Array),
				sampler_entry(2),
			],
		});
		let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
			label: Some("sprite"),
			bind_group_layouts: &[Some(&layout0), Some(&layout1)],
			immediate_size: 0,
		});
		let pipelines = [
			Blend::Default,
			Blend::Add,
			Blend::Subtract,
			Blend::Multiply,
			Blend::InsetOverlay,
			Blend::Replace,
		]
		.into_iter()
		.map(|blend| {
			let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
				label: Some("sprite"),
				layout: Some(&pipeline_layout),
				vertex: wgpu::VertexState {
					module: &shader,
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
					module: &shader,
					entry_point: Some("fs"),
					compilation_options: wgpu::PipelineCompilationOptions::default(),
					targets: &[Some(wgpu::ColorTargetState {
						format: FORMAT,
						blend: blend_state(blend),
						write_mask: wgpu::ColorWrites::ALL,
					})],
				}),
				multiview_mask: None,
				cache: None,
			});
			(blend, pipeline)
		})
		.collect();
		let view = buffer(device, "view", 16, wgpu::BufferUsages::UNIFORM);
		let sprites = buffer(device, "sprites", 64 * 1024, wgpu::BufferUsages::STORAGE);
		let steps = buffer(device, "steps", 80 * 256, wgpu::BufferUsages::STORAGE);
		let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
			label: Some("linear"),
			address_mode_u: wgpu::AddressMode::ClampToEdge,
			address_mode_v: wgpu::AddressMode::ClampToEdge,
			address_mode_w: wgpu::AddressMode::ClampToEdge,
			mag_filter: wgpu::FilterMode::Linear,
			min_filter: wgpu::FilterMode::Linear,
			mipmap_filter: wgpu::MipmapFilterMode::Nearest,
			..Default::default()
		});
		let bind0 = Self::bind0(device, &layout0, &view, &sprites, &steps, &linear_sampler);
		let atlas = device.create_texture(&wgpu::TextureDescriptor {
			label: Some("atlas"),
			size: wgpu::Extent3d {
				width: LAYER_SIZE,
				height: LAYER_SIZE,
				depth_or_array_layers: LAYERS,
			},
			mip_level_count: 1,
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format: FORMAT,
			usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
			view_formats: &[],
		});
		let atlas_view = atlas.create_view(&wgpu::TextureViewDescriptor {
			dimension: Some(wgpu::TextureViewDimension::D2Array),
			..wgpu::TextureViewDescriptor::default()
		});
		let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
			label: Some("particle anisotropic"),
			address_mode_u: wgpu::AddressMode::ClampToEdge,
			address_mode_v: wgpu::AddressMode::ClampToEdge,
			mag_filter: wgpu::FilterMode::Linear,
			min_filter: wgpu::FilterMode::Linear,
			mipmap_filter: wgpu::MipmapFilterMode::Linear,
			anisotropy_clamp: 16,
			..Default::default()
		});
		let bind1_atlas = Self::bind1(device, &layout1, &atlas_view, &sampler);
		Self {
			pipelines,
			layout0,
			layout1,
			view,
			sprites,
			steps,
			bind0,
			atlas,
			atlas_view,
			bind1: Vec::new(),
			bind1_atlas,
			sampler,
			linear_sampler: linear_sampler.clone(),
			particles: particles::Textures::default(),
			pool: Pool::default(),
			passes: passes::Passes::new(device, linear_sampler),
			out: None,
			outputs: Vec::new(),
			uploads: upload::Uploads::new(device),
			last: None,
			timer: nc_tracy::ENABLED.then(|| Timer::new(device, queue, gpu_ms)).flatten(),
		}
	}

	fn bind0(
		device: &wgpu::Device,
		layout: &wgpu::BindGroupLayout,
		view: &wgpu::Buffer,
		sprites: &wgpu::Buffer,
		steps: &wgpu::Buffer,
		linear_sampler: &wgpu::Sampler,
	) -> wgpu::BindGroup {
		device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("sprite frame"),
			layout,
			entries: &[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: view.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: sprites.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 2,
					resource: steps.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 3,
					resource: wgpu::BindingResource::Sampler(linear_sampler),
				},
			],
		})
	}

	fn bind1(
		device: &wgpu::Device,
		layout: &wgpu::BindGroupLayout,
		source: &wgpu::TextureView,
		sampler: &wgpu::Sampler,
	) -> wgpu::BindGroup {
		device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("sprite textures"),
			layout,
			entries: &[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: wgpu::BindingResource::TextureView(source),
				},
				wgpu::BindGroupEntry {
					binding: 2,
					resource: wgpu::BindingResource::Sampler(sampler),
				},
			],
		})
	}

	fn upload(&mut self, encoder: &mut wgpu::CommandEncoder, uploads: &[Upload]) {
		nc_tracy::zone!("gpu::atlas upload");
		for upload in uploads {
			let (w, h) = (upload.sheet.width, upload.sheet.height);
			for (k, cell) in upload.sheet.cells(upload.state).iter().enumerate() {
				let k = k as u32;
				let (x, y) = (
					upload.x + k % upload.cols * w,
					upload.y + k / upload.cols * h,
				);
				if cell.width() != w || cell.height() != h {
					continue;
				}
				self.uploads.texture(encoder,
					wgpu::TexelCopyTextureInfo {
						texture: &self.atlas,
						mip_level: 0,
						origin: wgpu::Origin3d {
							x,
							y,
							z: upload.layer,
						},
						aspect: wgpu::TextureAspect::All,
					},
					cell.as_raw(),
					wgpu::Extent3d {
						width: w,
						height: h,
						depth_or_array_layers: 1,
					},
				);
			}
		}
	}

	pub fn run(
		&mut self,
		device: &wgpu::Device,
		_queue: &wgpu::Queue,
		encoder: &mut wgpu::CommandEncoder,
		composed: &Composed,
		frame: Frame,
		uploads: &[Upload],
	) -> Vec<wgpu::CommandBuffer> {
		nc_tracy::zone!("gpu::run");
		nc_tracy::plot!("map sprites", composed.sprites.len() as f64);
		nc_tracy::plot!("map surfaces", composed.surfaces as f64);
		nc_tracy::plot!("map filter passes", composed.passes.len() as f64);
		if nc_tracy::ENABLED {
			let mut counts = [0u32; 5];
			for op in &composed.ops {
				if let Op::Pass { shader, .. } = op {
					use passes::Shader;
					let group = match shader {
						Shader::Mask => 0,
						Shader::Color => 1,
						Shader::BlurPrep | Shader::BlurConv | Shader::BlurFinal | Shader::BlurLine => 2,
						Shader::Displace => 3,
						_ => 4,
					};
					counts[group] += 1;
				}
			}
			nc_tracy::plot!("map mask passes", counts[0]);
			nc_tracy::plot!("map color passes", counts[1]);
			nc_tracy::plot!("map blur passes", counts[2]);
			nc_tracy::plot!("map displacement passes", counts[3]);
			nc_tracy::plot!("map other effect passes", counts[4]);
		}
		self.upload(encoder, uploads);
		self.particles.prepare(device, encoder, &mut self.uploads, &self.layout1, &self.sampler, &composed.particle_textures);
		{
			nc_tracy::zone!("gpu::surface resources");
			if self.pool.fit(device, frame.w, frame.h, composed.surfaces) {
				self.bind1 = self
					.pool
					.views()
					.map(|surface| Self::bind1(device, &self.layout1, surface, &self.sampler))
					.collect();
				self.passes.forget_surfaces();
			}
		}
		{
			nc_tracy::zone!("gpu::filter resources");
			self.passes.upload(device, encoder, &mut self.uploads, frame, &composed.passes, &composed.taps);
			for op in &composed.ops {
				if let Op::Pass {
					shader, src, aux, ..
				} = op
				{
					self.passes
						.ensure(device, &self.atlas_view, &self.pool, *shader, *src, *aux);
				}
			}
		}
		{
			nc_tracy::zone!("gpu::instance buffers");
			let sprites: &[u8] = bytemuck::cast_slice(&composed.sprites);
			let steps: &[u8] = bytemuck::cast_slice(&composed.steps);
			nc_tracy::plot!("map sprite upload bytes", sprites.len() as f64);
			nc_tracy::plot!("map step upload bytes", steps.len() as f64);
			let mut grown = false;
			if sprites.len() as u64 > self.sprites.size() {
				self.sprites = buffer(
					device,
					"sprites",
					(sprites.len() as u64).next_power_of_two(),
					wgpu::BufferUsages::STORAGE,
				);
				grown = true;
			}
			if steps.len() as u64 > self.steps.size() {
				self.steps = buffer(
					device,
					"steps",
					(steps.len() as u64).next_power_of_two(),
					wgpu::BufferUsages::STORAGE,
				);
				grown = true;
			}
			if grown {
				self.bind0 = Self::bind0(
					device,
					&self.layout0,
					&self.view,
					&self.sprites,
					&self.steps,
					&self.linear_sampler,
				);
			}
			self.uploads.buffer(encoder, &self.sprites, sprites);
			self.uploads.buffer(encoder, &self.steps, steps);
			let view = View {
				origin: [frame.x0, frame.y0],
				scale: [2.0 / frame.w as f32, 2.0 / frame.h as f32],
			};
			self.uploads.buffer(encoder, &self.view, bytemuck::bytes_of(&view));
		}

		let passes = {
			nc_tracy::zone!("gpu::plan render passes");
			let mut passes = Vec::new();
			let mut at = 0;
			while at < composed.ops.len() {
				let target = match &composed.ops[at] {
					Op::Clear { target, .. } | Op::Run { target, .. } | Op::Pass { target, .. } => {
						*target
					}
				};
				let mut end = at + 1;
				while let Some(Op::Run { target: t, .. } | Op::Pass { target: t, .. }) =
					composed.ops.get(end)
					&& *t == target
				{
					end += 1;
				}
				passes.push((at, end));
				at = end;
			}
			passes
		};
		nc_tracy::plot!("map render passes", passes.len() as f64);
		nc_tracy::plot!("map draw runs", composed.runs as f64);
		let timed = match &mut self.timer {
			Some(timer) => timer.advance(),
			None => false,
		};
		let mut _draws = 0u32;
		self.uploads.finish(encoder);
		let mut early = Vec::new();
		{
			nc_tracy::zone!("gpu::encode render passes");
			for (index, &(at, end)) in passes.iter().enumerate() {
				// finishing holds a wgpu lock that presenting needs, so a long frame lets go of it now and then
				if index > 0 && index % SPLIT == 0 {
					nc_tracy::zone!("map encoder split");
					let next = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("map") });
					early.push(std::mem::replace(encoder, next).finish());
				}
				let (target, clear) = match &composed.ops[at] {
					Op::Clear { target, rgba } => (*target, Some(*rgba)),
					Op::Run { target, .. } | Op::Pass { target, .. } => (*target, None),
				};
				let (first, last) = (index == 0, index == passes.len() - 1);
				let timestamp_writes = self
					.timer
					.as_ref()
					.filter(|_| timed && (first || last))
					.map(|timer| wgpu::RenderPassTimestampWrites {
						query_set: &timer.queries,
						beginning_of_pass_write_index: first.then_some(0),
						end_of_pass_write_index: last.then_some(1),
					});
				let load = match clear {
					Some([r, g, b, a]) => wgpu::LoadOp::Clear(wgpu::Color {
						r: f64::from(r),
						g: f64::from(g),
						b: f64::from(b),
						a: f64::from(a),
					}),
					None => wgpu::LoadOp::Load,
				};
				let mut pass = {
					nc_tracy::zone!("gpu::begin render pass");
					encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
						label: Some("surface"),
						color_attachments: &[Some(wgpu::RenderPassColorAttachment {
							view: self.pool.view(target),
							depth_slice: None,
							resolve_target: None,
							ops: wgpu::Operations {
								load,
								store: wgpu::StoreOp::Store,
							},
						})],
						depth_stencil_attachment: None,
						timestamp_writes,
						occlusion_query_set: None,
						multiview_mask: None,
					})
				};
				_draws += self.draw_ops(&mut pass, &composed.ops[at..end], &composed.particle_textures);
				{
					nc_tracy::zone!("gpu::end render pass");
					drop(pass);
				}
			}
		}
		nc_tracy::plot!("map encoded draw calls", _draws);
		if timed
			&& !passes.is_empty()
			&& let Some(timer) = &mut self.timer
		{
			encoder.resolve_query_set(&timer.queries, 0..2, &timer.resolved, 0);
			encoder.copy_buffer_to_buffer(&timer.resolved, 0, &timer.readback, 0, 16);
			let mapped = timer.mapped.clone();
			encoder.map_buffer_on_submit(&timer.readback, wgpu::MapMode::Read, .., move |result| {
				mapped.store(result.is_ok(), Ordering::Release);
			});
			timer.stage = TimerStage::Mapping;
		}
		self.last = Some((frame, composed.root));
		self.copy_out(device, encoder, frame, composed.root);
		early
	}

	fn draw_ops(&self, pass: &mut wgpu::RenderPass<'_>, ops: &[Op], textures: &[crate::compose::ParticleTexture]) -> u32 {
		nc_tracy::zone!("gpu::draw ops");
		let mut draws = 0;
		let mut bound: Option<(Blend, Source)> = None;
		let mut ops = ops.iter().peekable();
		while let Some(op) = ops.next() {
			match op {
				Op::Clear { .. } => {}
				Op::Run { blend, source, from, n, .. } => {
					if bound.is_none_or(|(b, _)| b != *blend) { pass.set_pipeline(&self.pipelines[blend]); }
					if bound.is_none() { pass.set_bind_group(0, Some(&self.bind0), &[]); }
					if bound.is_none_or(|(_, s)| s != *source) {
						let bind = match source {
							Source::Atlas => &self.bind1_atlas,
							Source::Particle(index) => self.particles.bind(&textures[*index]),
							Source::Surface(s) => &self.bind1[*s],
						};
						pass.set_bind_group(1, Some(bind), &[]);
					}
					bound = Some((*blend, *source));
					pass.draw(0..4, *from..*from + *n);
					draws += 1;
				}
				Op::Pass { shader, src, aux, index, .. } => {
					let mut last = *index;
					while let Some(Op::Pass { shader: s, src: f, aux: x, index: i, .. }) = ops.peek()
						&& (s, f, x, *i) == (shader, src, aux, last + 1)
					{
						last += 1;
						ops.next();
					}
					self.passes.draw(pass, *shader, *src, *aux, *index..last + 1);
					draws += 1;
					bound = None;
				}
			}
		}
		draws
	}

	fn copy_out(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, frame: Frame, root: usize) {
		nc_tracy::zone!("gpu::copy output");
		let size = wgpu::Extent3d {
			width: frame.w.max(1),
			height: frame.h.max(1),
			depth_or_array_layers: 1,
		};
		self.out = None;
		self.outputs.retain(|out| out.texture.size() == size || Arc::strong_count(out) > 1);
		let available = self.outputs.iter().find(|out| out.texture.size() == size && Arc::strong_count(out) == 1).cloned();
		self.out = Some(available.unwrap_or_else(|| {
			let texture = device.create_texture(&wgpu::TextureDescriptor {
				label: Some("map out"),
				size,
				mip_level_count: 1,
				sample_count: 1,
				dimension: wgpu::TextureDimension::D2,
				format: FORMAT,
				usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
				view_formats: &[],
			});
			let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
			let out = Arc::new(Output { texture, view });
			self.outputs.push(out.clone());
			out
		}));
		let out = self.out.as_ref().expect("made above").clone();
		encoder.copy_texture_to_texture(self.pool.texture(root).as_image_copy(), out.texture.as_image_copy(), size);
		encoder.on_submitted_work_done(move || drop(out));
	}

	pub fn output(&self) -> Option<Arc<Output>> {
		self.out.clone()
	}

	pub fn read(
		&self,
		device: &wgpu::Device,
		queue: &wgpu::Queue,
		x0: u32,
		y0: u32,
		w: u32,
		h: u32,
	) -> Result<image::RgbaImage, String> {
		self.read_with_submit(device, x0, y0, w, h, |buffer| { queue.submit([buffer]); Ok(()) })
	}

	pub fn read_with_submit(
		&self,
		device: &wgpu::Device,
		x0: u32,
		y0: u32,
		w: u32,
		h: u32,
		submit: impl FnOnce(wgpu::CommandBuffer) -> Result<(), String>,
	) -> Result<image::RgbaImage, String> {
		let (frame, root) = self.last.ok_or("nothing drawn yet")?;
		if x0 + w > frame.w || y0 + h > frame.h {
			return Err(format!(
				"{w}x{h} at {x0},{y0} is outside the {}x{} frame",
				frame.w, frame.h
			));
		}
		let row = (4 * w).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
		let out = buffer(
			device,
			"read",
			u64::from(row * h),
			wgpu::BufferUsages::MAP_READ,
		);
		let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
			label: Some("read"),
		});
		encoder.copy_texture_to_buffer(
			wgpu::TexelCopyTextureInfo {
				texture: self.pool.texture(root),
				mip_level: 0,
				origin: wgpu::Origin3d {
					x: x0,
					y: frame.h - y0 - h,
					z: 0,
				},
				aspect: wgpu::TextureAspect::All,
			},
			wgpu::TexelCopyBufferInfo {
				buffer: &out,
				layout: wgpu::TexelCopyBufferLayout {
					offset: 0,
					bytes_per_row: Some(row),
					rows_per_image: Some(h),
				},
			},
			wgpu::Extent3d {
				width: w,
				height: h,
				depth_or_array_layers: 1,
			},
		);
		submit(encoder.finish())?;
		let slice = out.slice(..);
		slice.map_async(wgpu::MapMode::Read, |_| {});
		device
			.poll(wgpu::PollType::wait_indefinitely())
			.map_err(|err| err.to_string())?;
		let data = slice.get_mapped_range().map_err(|err| err.to_string())?;
		let mut pixels = Vec::with_capacity((4 * w * h) as usize);
		for y in 0..h {
			let start = (y * row) as usize;
			pixels.extend_from_slice(&data[start..start + (4 * w) as usize]);
		}
		drop(data);
		out.unmap();
		image::RgbaImage::from_raw(w, h, pixels).ok_or_else(|| "a short read".to_owned())
	}
}

pub fn device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
	let limits = adapter.limits();
	wgpu::DeviceDescriptor {
		label: Some("replay-native"),
		required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
		required_limits: wgpu::Limits {
			max_texture_dimension_2d: limits.max_texture_dimension_2d,
			..wgpu::Limits::default()
		},
		..wgpu::DeviceDescriptor::default()
	}
}

pub fn headless() -> Result<(wgpu::Device, wgpu::Queue, String), String> {
	let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
	let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
		power_preference: wgpu::PowerPreference::HighPerformance,
		force_fallback_adapter: false,
		compatible_surface: None,
		apply_limit_buckets: false,
	}))
	.map_err(|err| format!("no GPU adapter: {err}"))?;
	let (device, queue) = pollster::block_on(adapter.request_device(&device_descriptor(&adapter)))
		.map_err(|err| format!("no GPU device: {err}"))?;
	Ok((device, queue, adapter.get_info().name))
}

impl Blitter {
	pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
		let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
			label: Some("blit"),
			source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("blit.wgsl"))),
		});
		let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("blit"),
			entries: &[
				uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
				texture_entry(1, wgpu::TextureViewDimension::D2),
			],
		});
		let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
			label: Some("blit"),
			bind_group_layouts: &[Some(&layout)],
			immediate_size: 0,
		});
		let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
			label: Some("blit"),
			layout: Some(&pipeline_layout),
			vertex: wgpu::VertexState {
				module: &shader,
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
				module: &shader,
				entry_point: Some("fs"),
				compilation_options: wgpu::PipelineCompilationOptions::default(),
				targets: &[Some(wgpu::ColorTargetState {
					format,
					blend: None,
					write_mask: wgpu::ColorWrites::ALL,
				})],
			}),
			multiview_mask: None,
			cache: None,
		});
		let params = buffer(
			device,
			"blit",
			NonZeroU64::new(size_of::<BlitParams>() as u64)
				.expect("not empty")
				.get(),
			wgpu::BufferUsages::UNIFORM,
		);
		Self {
			pipeline,
			layout,
			params,
			bind: None,
		}
	}

	pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, params: &BlitParams, view: &wgpu::TextureView) {
		queue.write_buffer(&self.params, 0, bytemuck::bytes_of(params));
		if self.bind.as_ref().is_some_and(|(was, _)| was == view) {
			return;
		}
		let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("blit"),
			layout: &self.layout,
			entries: &[
				wgpu::BindGroupEntry { binding: 0, resource: self.params.as_entire_binding() },
				wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(view) },
			],
		});
		self.bind = Some((view.clone(), bind));
	}

	pub fn paint(&self, pass: &mut wgpu::RenderPass<'static>) {
		let Some((_, bind)) = &self.bind else { return };
		pass.set_pipeline(&self.pipeline);
		pass.set_bind_group(0, bind, &[]);
		pass.draw(0..4, 0..1);
	}
}
