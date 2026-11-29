pub struct Uploads(wgpu::util::StagingBelt);

impl Uploads {
    pub fn new(device: &wgpu::Device) -> Self {
        Self(wgpu::util::StagingBelt::new(device.clone(), 1024 * 1024))
    }

    pub fn buffer(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::Buffer, bytes: &[u8]) {
        let Some(size) = wgpu::BufferSize::new(bytes.len() as u64) else { return };
        self.0.write_buffer(encoder, target, 0, size).copy_from_slice(bytes);
    }

    pub fn texture(&mut self, encoder: &mut wgpu::CommandEncoder, target: wgpu::TexelCopyTextureInfo<'_>, bytes: &[u8], size: wgpu::Extent3d) {
        let row = size.width * 4;
        let pitch = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let slice = self.0.allocate(wgpu::BufferSize::new(u64::from(pitch) * u64::from(size.height)).unwrap(),
            wgpu::BufferSize::new(u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)).unwrap());
        {
            let mut mapped = slice.get_mapped_range_mut().expect("mapped staging upload");
            for (y, source) in bytes.chunks_exact(row as usize).enumerate() {
                let start = y * pitch as usize;
                mapped.slice(start..start + row as usize).copy_from_slice(source);
            }
        }
        encoder.copy_buffer_to_texture(wgpu::TexelCopyBufferInfo {
            buffer: slice.buffer(), layout: wgpu::TexelCopyBufferLayout {
                offset: slice.offset(), bytes_per_row: Some(pitch), rows_per_image: Some(size.height),
            },
        }, target, size);
    }

    pub fn finish(&mut self, encoder: &wgpu::CommandEncoder) {
        self.0.finish_and_recall_on_submit(encoder);
    }
}
