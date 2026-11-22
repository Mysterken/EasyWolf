//! The render pipelines: a quad pipeline per blend mode and a pipeline per full-screen effect, all
//! drawing into `Rgba8Unorm` targets holding premultiplied alpha.

use wolf_core::picture::BlendMode;

use crate::gpu::layout::{EffectParams, QuadInstance};
use crate::gpu::shaders;

/// The format of every target the renderer draws into: plain bytes, so the shaders' integer
/// arithmetic on `0..=255` is what lands (an sRGB target would re-encode it).
pub const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// The effect pipelines, by effect.
pub(super) struct EffectPipelines {
    pub(super) tone: wgpu::RenderPipeline,
    pub(super) flash: wgpu::RenderPipeline,
    pub(super) transition: wgpu::RenderPipeline,
    pub(super) rule: wgpu::RenderPipeline,
    pub(super) zoom: wgpu::RenderPipeline,
    /// The zoom of a layer, composited over the frame (premultiplied source-over).
    pub(super) zoom_over: wgpu::RenderPipeline,
    pub(super) upscale: wgpu::RenderPipeline,
}

/// Every pipeline and the layouts of their bind groups.
pub(super) struct Pipelines {
    pub(super) globals_layout: wgpu::BindGroupLayout,
    pub(super) textures_layout: wgpu::BindGroupLayout,
    pub(super) effect_layout: wgpu::BindGroupLayout,
    normal: wgpu::RenderPipeline,
    add: wgpu::RenderPipeline,
    subtract: wgpu::RenderPipeline,
    multiply: wgpu::RenderPipeline,
    pub(super) effects: EffectPipelines,
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn uniform_entry(binding: u32, dynamic: bool, size: u64) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: wgpu::BufferSize::new(size),
        },
        count: None,
    }
}

const fn component(
    src_factor: wgpu::BlendFactor,
    dst_factor: wgpu::BlendFactor,
    operation: wgpu::BlendOperation,
) -> wgpu::BlendComponent {
    wgpu::BlendComponent {
        src_factor,
        dst_factor,
        operation,
    }
}

/// The blend state finishing `blend` after the fragment shader (see `quad.wgsl`).
fn blend_state(blend: BlendMode) -> wgpu::BlendState {
    use wgpu::BlendFactor::{One, Src, Zero};
    use wgpu::BlendOperation::{Add, ReverseSubtract};
    // The non-normal modes keep the target's alpha, as the CPU's `blend_non_normal`.
    let keep_alpha = component(Zero, One, Add);
    match blend {
        BlendMode::Normal => wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
        BlendMode::Add => wgpu::BlendState {
            color: component(One, One, Add),
            alpha: keep_alpha,
        },
        BlendMode::Subtract => wgpu::BlendState {
            color: component(One, One, ReverseSubtract),
            alpha: keep_alpha,
        },
        BlendMode::Multiply => wgpu::BlendState {
            color: component(Zero, Src, Add),
            alpha: keep_alpha,
        },
    }
}

const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
    0 => Float32x4,
    1 => Float32x4,
    2 => Sint32x4,
    3 => Uint32x4,
    4 => Uint32x4,
    5 => Uint32x4,
    6 => Uint32x4,
];

struct Stage<'a> {
    module: &'a wgpu::ShaderModule,
    fragment: &'a str,
    blend: Option<wgpu::BlendState>,
    buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
}

fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    label: &str,
    stage: &Stage<'_>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: stage.module,
            entry_point: Some(shaders::VERTEX),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: stage.buffers,
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: stage.module,
            entry_point: Some(stage.fragment),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: TARGET_FORMAT,
                blend: stage.blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn layout(
    device: &wgpu::Device,
    label: &str,
    entries: &[wgpu::BindGroupLayoutEntry],
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries,
    })
}

fn module(device: &wgpu::Device, label: &str, source: &str) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

impl Pipelines {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let globals_layout = layout(device, "gpu globals", &[uniform_entry(0, false, 16)]);
        let textures_layout = layout(
            device,
            "gpu quad textures",
            &[texture_entry(0), texture_entry(1)],
        );
        let params_size = size_of::<EffectParams>() as u64;
        let effect_layout = layout(
            device,
            "gpu effect",
            &[
                uniform_entry(0, true, params_size),
                texture_entry(1),
                texture_entry(2),
                texture_entry(3),
            ],
        );
        let quad_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gpu quads"),
            bind_group_layouts: &[Some(&globals_layout), Some(&textures_layout)],
            immediate_size: 0,
        });
        let quad_module = module(device, "quad.wgsl", shaders::QUAD);
        let buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<QuadInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &INSTANCE_ATTRIBUTES,
        })];
        let quad = |label: &str, fragment: &str, blend: BlendMode| {
            let stage = Stage {
                module: &quad_module,
                fragment,
                blend: Some(blend_state(blend)),
                buffers: &buffers,
            };
            pipeline(device, &quad_layout, label, &stage)
        };
        let normal = quad("gpu quads normal", shaders::FS_NORMAL, BlendMode::Normal);
        let add = quad("gpu quads add", shaders::FS_WEIGHTED, BlendMode::Add);
        let subtract = quad(
            "gpu quads subtract",
            shaders::FS_WEIGHTED,
            BlendMode::Subtract,
        );
        let multiply = quad(
            "gpu quads multiply",
            shaders::FS_MULTIPLY,
            BlendMode::Multiply,
        );
        let effects = EffectPipelines::new(device, &effect_layout);
        Self {
            globals_layout,
            textures_layout,
            effect_layout,
            normal,
            add,
            subtract,
            multiply,
            effects,
        }
    }

    /// The quad pipeline of `blend`.
    pub(super) const fn quads(&self, blend: BlendMode) -> &wgpu::RenderPipeline {
        match blend {
            BlendMode::Normal => &self.normal,
            BlendMode::Add => &self.add,
            BlendMode::Subtract => &self.subtract,
            BlendMode::Multiply => &self.multiply,
        }
    }
}

impl EffectPipelines {
    fn new(device: &wgpu::Device, effect_layout: &wgpu::BindGroupLayout) -> Self {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gpu effects"),
            bind_group_layouts: &[Some(effect_layout)],
            immediate_size: 0,
        });
        let effect_module = module(device, "effect.wgsl", shaders::EFFECT);
        let blended = |fragment: &str, blend: Option<wgpu::BlendState>| {
            let stage = Stage {
                module: &effect_module,
                fragment,
                blend,
                buffers: &[],
            };
            pipeline(device, &layout, fragment, &stage)
        };
        let effect = |fragment: &str| blended(fragment, None);
        Self {
            tone: effect(shaders::FS_TONE),
            flash: effect(shaders::FS_FLASH),
            transition: effect(shaders::FS_TRANSITION),
            rule: effect(shaders::FS_RULE),
            zoom: effect(shaders::FS_ZOOM),
            zoom_over: blended(shaders::FS_ZOOM, Some(blend_state(BlendMode::Normal))),
            upscale: effect(shaders::FS_UPSCALE),
        }
    }
}
