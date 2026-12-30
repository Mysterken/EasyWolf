//! The overlay layer on the GPU.

use super::*;

/// What `layer.wgsl` reads: the layer's place and its slide. 48 bytes, as the shader's struct.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct LayerUniforms {
    rect: [f32; 4],
    target_size: [f32; 2],
    padding: [f32; 2],
    /// The first column drawn, how far right it is drawn, and the alpha of the black over the
    /// screen; all 0 for a layer drawn as it is.
    slide: [f32; 4],
}

impl LayerUniforms {
    fn new(screen: (u32, u32), slide: Option<LayerSlide>) -> Self {
        #[allow(clippy::cast_precision_loss)]
        let (width, height) = (screen.0 as f32, screen.1 as f32);
        #[allow(clippy::cast_precision_loss)]
        let slide = slide.map_or([0.0; 4], |slide| {
            [
                slide.left as f32,
                slide.offset as f32,
                f32::from(slide.dim) / 255.0,
                0.0,
            ]
        });
        Self {
            rect: [0.0, 0.0, width, height],
            target_size: [width, height],
            padding: [0.0; 2],
            slide,
        }
    }
}

/// The overlay layer on the GPU: the window-sized RGBA layer of [`OverlayLayer`] in a texture of
/// its own, kept up to date by uploading only the rectangles that changed (nothing while the layer
/// stands still), and blended over the frame and the gamepad by one quad, cut to the rectangle that
/// holds what the layer draws.
pub(super) struct LayerOverlay {
    pub(super) pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    uniforms: wgpu::Buffer,
    /// The texture, its bind group and the screen size it was made for.
    pub(super) texture: Option<(wgpu::Texture, wgpu::BindGroup, (u32, u32))>,
    /// The layer revision the texture holds; `None` while it holds nothing.
    uploaded_revision: Option<u64>,
    /// The part of the screen the layer draws in; `None` while it shows nothing.
    pub(super) shown: Option<LayerRect>,
    /// What the uniforms hold; `None` until they are first written.
    written: Option<LayerUniforms>,
    scratch: Vec<u8>,
}

impl LayerOverlay {
    pub(super) fn new(
        device: &wgpu::Device,
        target: wgpu::TextureFormat,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let layout = bind_group_layout(device, "layer layout", size_of::<LayerUniforms>());
        let pipeline = quad_pipeline(
            device,
            "layer pipeline",
            include_str!("../layer.wgsl"),
            &layout,
            target,
            Some(layer_blend()),
            cache,
        );
        Self {
            pipeline,
            layout,
            uniforms: uniform_buffer(device, "layer uniforms", size_of::<LayerUniforms>()),
            texture: None,
            uploaded_revision: None,
            shown: None,
            written: None,
            scratch: Vec::new(),
        }
    }

    /// Makes the texture show `layer` on a `screen` sized screen: whole when the texture is new,
    /// else what changed since the last upload, and nothing when that is nothing. A missing layer,
    /// one made for another size and one that draws nothing show nothing, and upload nothing.
    pub(super) fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layer: Option<&OverlayLayer>,
        screen: (u32, u32),
    ) {
        let Some(layer) = layer.filter(|layer| {
            layer.size() == screen && screen.0 > 0 && screen.1 > 0 && !layer.drawn().is_empty()
        }) else {
            self.shown = None;
            return;
        };
        let slide = layer.slide();
        self.shown = match slide {
            // The dimming under a sliding card covers the screen.
            Some(_) => Some(LayerRect {
                x: 0,
                y: 0,
                width: screen.0,
                height: screen.1,
            }),
            None => bounding(layer.drawn()),
        };
        let uniforms = LayerUniforms::new(screen, slide);
        if self.written != Some(uniforms) {
            queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));
            self.written = Some(uniforms);
        }
        let fresh = self
            .texture
            .as_ref()
            .is_none_or(|(_, _, size)| *size != screen);
        if fresh {
            let texture = create_texture(device, "overlay layer", screen, PICTURE_FORMAT);
            let bind_group = bind_group(
                device,
                "overlay layer",
                &self.layout,
                &self.uniforms,
                &texture,
            );
            self.texture = Some((texture, bind_group, screen));
            self.uploaded_revision = None;
        }
        let Some((texture, _, _)) = &self.texture else {
            return;
        };
        let whole = [LayerRect {
            x: 0,
            y: 0,
            width: screen.0,
            height: screen.1,
        }];
        let rects: &[LayerRect] = match layer.upload_since(self.uploaded_revision) {
            LayerUpload::Current => &[],
            LayerUpload::Changed(rects) => rects,
            LayerUpload::Whole => &whole,
        };
        for rect in rects {
            let bytes = layer.rect_bytes(*rect, &mut self.scratch);
            write_region(queue, texture, *rect, 4, bytes);
        }
        self.uploaded_revision = Some(layer.revision());
    }
}
