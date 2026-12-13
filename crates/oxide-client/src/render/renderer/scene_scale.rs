use super::depth_texture;

pub(super) struct ScaledScene {
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    pub size: (u32, u32),
    pub color: wgpu::TextureView,
    pub depth: wgpu::TextureView,
    bindings: wgpu::BindGroup,
}

impl ScaledScene {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, size: (u32, u32)) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("World upscale shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("scene_scale.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("World upscale"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let (color, depth, bindings) = Self::targets(device, format, size, &pipeline, &sampler);
        Self {
            pipeline,
            sampler,
            size,
            color,
            depth,
            bindings,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat, size: (u32, u32)) {
        if self.size != size {
            (self.color, self.depth, self.bindings) =
                Self::targets(device, format, size, &self.pipeline, &self.sampler);
            self.size = size;
        }
    }

    fn targets(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        pipeline: &wgpu::RenderPipeline,
        sampler: &wgpu::Sampler,
    ) -> (wgpu::TextureView, wgpu::TextureView, wgpu::BindGroup) {
        let color = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Scaled world color"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let (_, depth) = depth_texture(device, size);
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Scaled world image"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&color),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        (color, depth, bindings)
    }

    pub fn upscale(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Upscale world before HUD"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        self.encode_upscale(&mut pass);
    }

    pub(super) fn encode_upscale(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bindings, &[]);
        pass.draw(0..3, 0..1);
    }
}
