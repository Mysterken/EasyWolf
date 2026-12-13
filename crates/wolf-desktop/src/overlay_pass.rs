//! The overlay layer on the GPU: the window-sized RGBA layer of `wolf_host::OverlayLayer` lives in
//! a texture, only the rectangles that changed are uploaded (nothing while the layer stands
//! still), and a fullscreen pass blends it over the scaled game frame while it draws anything.

use wolf_host::{LayerRect, LayerUpload, OverlayLayer};

/// How the layer is blended over the frame: its pixels are premultiplied (see
/// [`wolf_host::overlay_layer`]), so the source counts in full and the frame behind it by what the
/// source leaves clear, `One, OneMinusSrcAlpha`, for the color and the alpha alike.
fn layer_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

/// The layer texture, the pipeline that blends it and the bytes of an upload.
pub struct OverlayPass {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    scratch: Vec<u8>,
    /// The layer revision the texture holds; `None` while it holds nothing.
    uploaded_revision: Option<u64>,
    /// How many rectangles were written to the texture.
    #[cfg(test)]
    uploads: u32,
}

impl OverlayPass {
    /// A pass drawing into targets of `target` format. The layer texture follows it: the frame
    /// bytes are sRGB when the target is, so the overlay's are as well.
    pub fn new(
        device: &wgpu::Device,
        target: wgpu::TextureFormat,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("overlay shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("overlay.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("overlay bind group layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("overlay pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("overlay pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target,
                    blend: Some(layer_blend()),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache,
        });
        let format = if target.has_srgb_suffix() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let size = (1, 1);
        let texture = Self::create_texture(device, size, format);
        let bind_group = Self::create_bind_group(device, &layout, &texture);
        Self {
            pipeline,
            layout,
            texture,
            bind_group,
            size,
            format,
            scratch: Vec::new(),
            uploaded_revision: None,
            #[cfg(test)]
            uploads: 0,
        }
    }

    fn create_texture(
        device: &wgpu::Device,
        (width, height): (u32, u32),
        format: wgpu::TextureFormat,
    ) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("overlay layer"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }

    fn create_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        texture: &wgpu::Texture,
    ) -> wgpu::BindGroup {
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("overlay bind group"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        })
    }

    /// Brings the texture up to date with `layer`: reallocated and filled whole when the layer
    /// changed size, else only what changed since the last upload, and nothing when that is
    /// nothing. False when there is no layer, or it draws nothing: then no pass is due, and the
    /// texture is left as it is until the layer shows again.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layer: &OverlayLayer,
    ) -> bool {
        let size = layer.size();
        if size.0 == 0
            || size.1 == 0
            || layer.pixels().len() < size.0 as usize * size.1 as usize
            || layer.drawn().is_empty()
        {
            return false;
        }
        if size != self.size {
            self.texture = Self::create_texture(device, size, self.format);
            self.bind_group = Self::create_bind_group(device, &self.layout, &self.texture);
            self.size = size;
            self.uploaded_revision = None;
        }
        match layer.upload_since(self.uploaded_revision) {
            LayerUpload::Current => {}
            LayerUpload::Changed(rects) => {
                for rect in rects {
                    self.upload(queue, layer, *rect);
                }
            }
            LayerUpload::Whole => self.upload(
                queue,
                layer,
                LayerRect {
                    x: 0,
                    y: 0,
                    width: size.0,
                    height: size.1,
                },
            ),
        }
        self.uploaded_revision = Some(layer.revision());
        true
    }

    fn upload(&mut self, queue: &wgpu::Queue, layer: &OverlayLayer, rect: LayerRect) {
        #[cfg(test)]
        {
            self.uploads += 1;
        }
        let bytes = layer.rect_bytes(rect, &mut self.scratch);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: rect.x,
                    y: rect.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * rect.width),
                rows_per_image: Some(rect.height),
            },
            wgpu::Extent3d {
                width: rect.width,
                height: rect.height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Blends the layer over what `target` holds.
    pub fn draw(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("overlay pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolf_render::Color;
    use wolf_render::overlay::HudBounds;

    use crate::wgpu_presenter::block_on;

    /// A device without a surface, or `None` where the machine has neither a GPU nor a software
    /// rasterizer (the test then skips rather than fails).
    fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::default();
        let adapter = [false, true]
            .into_iter()
            .find_map(|force_fallback_adapter| {
                block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    force_fallback_adapter,
                    ..Default::default()
                }))
                .ok()
            })?;
        block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
    }

    const WIDTH: u32 = 64;
    const HEIGHT: u32 = 32;
    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// Draws `layer` over a `back` colored 64 x 32 target and returns its bytes.
    fn render(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pass: &mut OverlayPass,
        layer: &OverlayLayer,
        back: wgpu::Color,
    ) -> Vec<u8> {
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test target"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test readback"),
            size: u64::from(WIDTH * 4 * HEIGHT),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        assert!(pass.prepare(device, queue, layer));
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("test clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(back),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        }));
        pass.draw(&mut encoder, &view);
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(WIDTH * 4),
                    rows_per_image: Some(HEIGHT),
                },
            },
            wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                sender.send(result).expect("test receiver is alive");
            });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the test frame");
        receiver
            .recv()
            .expect("map callback ran")
            .expect("readback buffer maps");
        readback
            .slice(..)
            .get_mapped_range()
            .expect("the mapped range is readable")
            .to_vec()
    }

    fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = ((y * WIDTH + x) * 4) as usize;
        [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
    }

    fn region(x: i32, y: i32, width: u32, height: u32) -> HudBounds {
        HudBounds {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn the_layer_blends_over_the_frame_only_where_it_is_drawn() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the overlay pass test");
            return;
        };
        let blue = wgpu::Color {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        };
        let mut layer = OverlayLayer::new();
        layer.update(
            WIDTH,
            HEIGHT,
            &[region(8, 4, 8, 8), region(40, 20, 4, 4)],
            |canvas| {
                canvas.fill_rect(8, 4, 8, 8, Color::rgb(255, 0, 0));
                canvas.fill_rect(40, 20, 4, 4, Color::rgba(255, 255, 255, 128));
            },
        );
        let mut pass = OverlayPass::new(&device, FORMAT, None);
        let bytes = render(&device, &queue, &mut pass, &layer, blue);
        // Untouched pixels show the frame; an opaque overlay pixel replaces it.
        assert_eq!(pixel(&bytes, 0, 0), [0, 0, 255, 255]);
        assert_eq!(pixel(&bytes, 63, 31), [0, 0, 255, 255]);
        assert_eq!(pixel(&bytes, 8, 4), [255, 0, 0, 255]);
        assert_eq!(pixel(&bytes, 15, 11), [255, 0, 0, 255]);
        assert_eq!(pixel(&bytes, 16, 12), [0, 0, 255, 255]);
        // Half white over blue: red and green about 128, blue stays.
        let mixed = pixel(&bytes, 41, 21);
        assert!(
            mixed[0].abs_diff(128) <= 2 && mixed[1].abs_diff(128) <= 2,
            "{mixed:?}"
        );
        assert_eq!(mixed[2], 255);

        // The overlay moves: only the changed rectangles are uploaded, and the old place clears.
        layer.update(WIDTH, HEIGHT, &[region(20, 10, 4, 4)], |canvas| {
            canvas.fill_rect(20, 10, 4, 4, Color::rgb(0, 255, 0));
        });
        let bytes = render(&device, &queue, &mut pass, &layer, blue);
        assert_eq!(
            pixel(&bytes, 8, 4),
            [0, 0, 255, 255],
            "the old place is clear"
        );
        assert_eq!(pixel(&bytes, 41, 21), [0, 0, 255, 255]);
        assert_eq!(pixel(&bytes, 20, 10), [0, 255, 0, 255]);
    }

    #[test]
    fn the_layer_is_blended_as_premultiplied_alpha() {
        let blend = layer_blend();
        for component in [blend.color, blend.alpha] {
            assert_eq!(component.src_factor, wgpu::BlendFactor::One);
            assert_eq!(component.dst_factor, wgpu::BlendFactor::OneMinusSrcAlpha);
            assert_eq!(component.operation, wgpu::BlendOperation::Add);
        }
    }

    #[test]
    fn a_premultiplied_pixel_neither_darkens_nor_fringes_a_light_frame() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the overlay pass test");
            return;
        };
        let mut layer = OverlayLayer::new();
        layer.update_slice(WIDTH, HEIGHT, &[region(0, 0, 4, 1)], |pixels| {
            // The pixels a Slint frame holds: half-clear white is (128, 128, 128, 128), and the
            // pixel it is clear beside is all zeros, whatever the color it fades from.
            pixels[0] = Color::rgba(128, 128, 128, 128);
            pixels[1] = Color::rgba(0, 0, 0, 0);
            pixels[2] = Color::rgba(0, 0, 0, 128);
            pixels[3] = Color::rgba(255, 255, 255, 255);
        });
        let white = wgpu::Color::WHITE;
        let mut pass = OverlayPass::new(&device, FORMAT, None);
        let bytes = render(&device, &queue, &mut pass, &layer, white);
        let near =
            |got: [u8; 4], want: [u8; 4]| got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 2);
        assert!(
            near(pixel(&bytes, 0, 0), [255, 255, 255, 255]),
            "white on white"
        );
        assert_eq!(pixel(&bytes, 1, 0), [255, 255, 255, 255], "clear is clear");
        assert!(
            near(pixel(&bytes, 2, 0), [127, 127, 127, 255]),
            "half black"
        );
        assert_eq!(pixel(&bytes, 3, 0), [255, 255, 255, 255]);
    }

    #[test]
    fn a_resized_layer_is_uploaded_whole() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the overlay pass test");
            return;
        };
        let mut pass = OverlayPass::new(&device, FORMAT, None);
        let mut empty = OverlayLayer::new();
        assert!(
            !pass.prepare(&device, &queue, &empty),
            "no layer, nothing to draw"
        );
        empty.update(WIDTH, HEIGHT, &[region(0, 0, WIDTH, HEIGHT)], |canvas| {
            canvas.fill_rect(0, 0, WIDTH, HEIGHT, Color::rgb(9, 9, 9));
        });
        let black = wgpu::Color::BLACK;
        let bytes = render(&device, &queue, &mut pass, &empty, black);
        assert_eq!(pixel(&bytes, 33, 17), [9, 9, 9, 255]);
        // A new size starts a new texture with everything the layer holds.
        let uploads = pass.uploads;
        empty.update(WIDTH, HEIGHT + 8, &[region(0, 0, 4, 4)], |_| {});
        assert!(pass.prepare(&device, &queue, &empty));
        assert_eq!(pass.uploads, uploads + 1);
        assert_eq!(pass.size, (WIDTH, HEIGHT + 8));
    }

    #[test]
    fn an_unchanged_layer_is_not_uploaded_again() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the overlay pass test");
            return;
        };
        let green = [region(2, 2, 4, 4)];
        let paint = |layer: &mut OverlayLayer| {
            layer.update(WIDTH, HEIGHT, &green, |canvas| {
                canvas.fill_rect(2, 2, 4, 4, Color::rgb(0, 255, 0));
            });
        };
        let mut layer = OverlayLayer::new();
        paint(&mut layer);
        let mut pass = OverlayPass::new(&device, FORMAT, None);
        let black = wgpu::Color::BLACK;
        render(&device, &queue, &mut pass, &layer, black);
        assert_eq!(pass.uploads, 1);
        // The frames after it: the dirty rectangles are still listed, nothing is written, and
        // the texture still draws.
        assert!(!layer.dirty().is_empty());
        for _ in 0..3 {
            let bytes = render(&device, &queue, &mut pass, &layer, black);
            assert_eq!(pixel(&bytes, 2, 2), [0, 255, 0, 255]);
        }
        assert_eq!(pass.uploads, 1);
        paint(&mut layer);
        render(&device, &queue, &mut pass, &layer, black);
        assert_eq!(pass.uploads, 2, "a redraw is one rectangle");
        // A layer made anew in its place (a new overlay font) is another layer.
        let mut anew = OverlayLayer::new();
        anew.update(WIDTH, HEIGHT, &[region(20, 20, 2, 2)], |canvas| {
            canvas.fill_rect(20, 20, 2, 2, Color::rgb(255, 0, 0));
        });
        let bytes = render(&device, &queue, &mut pass, &anew, black);
        assert_eq!(pass.uploads, 3);
        assert_eq!(pixel(&bytes, 20, 20), [255, 0, 0, 255]);
        assert_eq!(pixel(&bytes, 2, 2), [0, 0, 0, 255]);
    }

    #[test]
    fn a_layer_that_draws_nothing_gets_no_pass_and_leaves_no_ghost() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("no GPU adapter; skipping the overlay pass test");
            return;
        };
        let mut layer = OverlayLayer::new();
        layer.update(WIDTH, HEIGHT, &[region(2, 2, 4, 4)], |canvas| {
            canvas.fill_rect(2, 2, 4, 4, Color::rgb(0, 255, 0));
        });
        let mut pass = OverlayPass::new(&device, FORMAT, None);
        let black = wgpu::Color::BLACK;
        render(&device, &queue, &mut pass, &layer, black);
        // The overlay goes away: no upload, no pass.
        layer.update(WIDTH, HEIGHT, &[], |_| {});
        assert!(!pass.prepare(&device, &queue, &layer));
        assert_eq!(pass.uploads, 1);
        // It shows somewhere else: the clear the texture missed must still reach it, though
        // this update's dirty rectangles do not cover the old place.
        layer.update(WIDTH, HEIGHT, &[region(40, 20, 4, 4)], |canvas| {
            canvas.fill_rect(40, 20, 4, 4, Color::rgb(255, 0, 0));
        });
        let bytes = render(&device, &queue, &mut pass, &layer, black);
        assert_eq!(pixel(&bytes, 40, 20), [255, 0, 0, 255]);
        assert_eq!(pixel(&bytes, 2, 2), [0, 0, 0, 255], "no ghost");
    }
}
