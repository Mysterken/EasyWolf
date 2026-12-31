//! The render pipelines: a quad pipeline per blend mode, one more per blend mode for planar
//! (video) pictures, and a pipeline per full-screen effect, all drawing into `Rgba8Unorm` targets
//! holding premultiplied alpha.
//!
//! Compiling a pipeline is the slow part of a renderer's start on some drivers (Direct3D 12 above
//! all), so only the normal-blend quad pipeline is built up front. Every other pipeline is built
//! the first time a frame needs it, or earlier by [`Pipelines::warm_next`], which a caller drives
//! once the first frame is on screen so that no later frame waits for one.
//!
//! A front end that keeps the driver's compiled pipelines between runs hands the renderer a
//! [`wgpu::PipelineCache`], which every one of them is then compiled through.

use std::sync::OnceLock;

use wolf_core::picture::BlendMode;

use crate::gpu::layout::{EffectParams, QuadInstance};
use crate::gpu::shaders;

/// The format of every target the renderer draws into: plain bytes, so the shaders' integer
/// arithmetic on `0..=255` is what lands (an sRGB target would re-encode it).
pub const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// The full-screen effects that draw, each with a pipeline of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EffectKind {
    Tone,
    Flash,
    Transition,
    Rule,
    Upscale,
}

impl EffectKind {
    /// Every effect, in the order of [`Pipelines`]'s slots.
    const ALL: [Self; 5] = [
        Self::Tone,
        Self::Flash,
        Self::Transition,
        Self::Rule,
        Self::Upscale,
    ];

    const fn index(self) -> usize {
        match self {
            Self::Tone => 0,
            Self::Flash => 1,
            Self::Transition => 2,
            Self::Rule => 3,
            Self::Upscale => 4,
        }
    }

    /// The fragment entry point of the effect in `effect.wgsl`.
    const fn fragment(self) -> &'static str {
        match self {
            Self::Tone => shaders::FS_TONE,
            Self::Flash => shaders::FS_FLASH,
            Self::Transition => shaders::FS_TRANSITION,
            Self::Rule => shaders::FS_RULE,
            Self::Upscale => shaders::FS_UPSCALE,
        }
    }
}

/// One of the renderer's pipelines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PipelineKind {
    /// The quad pipeline of a blend mode.
    Quad(BlendMode),
    /// The quad pipeline of a blend mode for quads placed at fractions of a pixel only.
    Smooth(BlendMode),
    /// The quad pipeline of a blend mode that reads a planar picture.
    Planar(BlendMode),
    /// The pipeline of a full-screen effect.
    Effect(EffectKind),
}

/// The blend modes, in the order of [`Pipelines`]'s quad slots.
const BLENDS: [BlendMode; 4] = [
    BlendMode::Normal,
    BlendMode::Add,
    BlendMode::Subtract,
    BlendMode::Multiply,
];

const fn blend_index(blend: BlendMode) -> usize {
    match blend {
        BlendMode::Normal => 0,
        BlendMode::Add => 1,
        BlendMode::Subtract => 2,
        BlendMode::Multiply => 3,
    }
}

/// How many pipelines the renderer has in all.
pub(super) const PIPELINE_COUNT: usize = 3 * BLENDS.len() + EffectKind::ALL.len();

/// The order [`Pipelines::warm_next`] builds the pipelines in: the normal quads (built with the
/// renderer), then the same for quads at fractions of a pixel, the effects a frame meets soonest (the high-resolution upscale and the screen
/// fades) and a video picture's, then the other blend modes, the rule transition, and the other
/// blend modes of a video.
pub(super) const WARM_ORDER: [PipelineKind; PIPELINE_COUNT] = [
    PipelineKind::Quad(BlendMode::Normal),
    PipelineKind::Smooth(BlendMode::Normal),
    PipelineKind::Effect(EffectKind::Upscale),
    PipelineKind::Effect(EffectKind::Transition),
    PipelineKind::Effect(EffectKind::Tone),
    PipelineKind::Effect(EffectKind::Flash),
    PipelineKind::Planar(BlendMode::Normal),
    PipelineKind::Quad(BlendMode::Add),
    PipelineKind::Quad(BlendMode::Subtract),
    PipelineKind::Quad(BlendMode::Multiply),
    PipelineKind::Smooth(BlendMode::Add),
    PipelineKind::Smooth(BlendMode::Subtract),
    PipelineKind::Smooth(BlendMode::Multiply),
    PipelineKind::Effect(EffectKind::Rule),
    PipelineKind::Planar(BlendMode::Add),
    PipelineKind::Planar(BlendMode::Subtract),
    PipelineKind::Planar(BlendMode::Multiply),
];

/// The first pipeline of [`WARM_ORDER`] that `built` says is not built yet; `None` when every
/// one is.
pub(super) fn next_to_warm(built: impl Fn(PipelineKind) -> bool) -> Option<PipelineKind> {
    WARM_ORDER.into_iter().find(|&kind| !built(kind))
}

/// Every pipeline, each built at most once and only when first asked for, and the layouts of their
/// bind groups (built up front: they are cheap, and every bind group needs one).
pub(super) struct Pipelines {
    pub(super) globals_layout: wgpu::BindGroupLayout,
    pub(super) textures_layout: wgpu::BindGroupLayout,
    /// The bind group of a planar picture: its three planes.
    pub(super) planes_layout: wgpu::BindGroupLayout,
    pub(super) effect_layout: wgpu::BindGroupLayout,
    device: wgpu::Device,
    /// The driver cache every pipeline is compiled through, when the front end has one.
    cache: Option<wgpu::PipelineCache>,
    quad_layout: wgpu::PipelineLayout,
    quad_module: wgpu::ShaderModule,
    planar_layout: wgpu::PipelineLayout,
    /// The planar quads' module, parsed with the first pipeline of it built.
    planar_module: OnceLock<wgpu::ShaderModule>,
    effect_pipeline_layout: wgpu::PipelineLayout,
    /// `effect.wgsl`, parsed with the first effect pipeline built.
    effect_module: OnceLock<wgpu::ShaderModule>,
    quads: [OnceLock<wgpu::RenderPipeline>; BLENDS.len()],
    smooth: [OnceLock<wgpu::RenderPipeline>; BLENDS.len()],
    planar: [OnceLock<wgpu::RenderPipeline>; BLENDS.len()],
    effects: [OnceLock<wgpu::RenderPipeline>; EffectKind::ALL.len()],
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
    /// The values of the fragment shader's overrides.
    constants: &'a [(&'a str, f64)],
    blend: Option<wgpu::BlendState>,
    buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
}

fn pipeline(
    device: &wgpu::Device,
    cache: Option<&wgpu::PipelineCache>,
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
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: stage.constants,
                ..Default::default()
            },
            targets: &[Some(wgpu::ColorTargetState {
                format: TARGET_FORMAT,
                blend: stage.blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache,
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

/// The layout of the per-instance vertex buffer the quad pipelines read.
const QUAD_BUFFERS: [Option<wgpu::VertexBufferLayout<'static>>; 1] =
    [Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<QuadInstance>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &INSTANCE_ATTRIBUTES,
    })];

impl Pipelines {
    /// The layouts and shader modules of `device`, with only the normal-blend quad pipeline built:
    /// the one nearly every frame draws with. The rest wait for [`Self::quads`],
    /// [`Self::effect`] or [`Self::warm_next`].
    pub(super) fn new(device: &wgpu::Device, cache: Option<wgpu::PipelineCache>) -> Self {
        let globals_layout = layout(device, "gpu globals", &[uniform_entry(0, false, 16)]);
        let textures_layout = layout(
            device,
            "gpu quad textures",
            &[texture_entry(0), texture_entry(1)],
        );
        let planes_layout = layout(
            device,
            "gpu planar textures",
            &[texture_entry(0), texture_entry(1), texture_entry(2)],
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
        let planar_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gpu planar quads"),
            bind_group_layouts: &[Some(&globals_layout), Some(&planes_layout)],
            immediate_size: 0,
        });
        let effect_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("gpu effects"),
                bind_group_layouts: &[Some(&effect_layout)],
                immediate_size: 0,
            });
        let pipelines = Self {
            quad_module: module(device, "quad.wgsl", shaders::QUAD),
            device: device.clone(),
            cache,
            globals_layout,
            textures_layout,
            planes_layout,
            effect_layout,
            quad_layout,
            planar_layout,
            planar_module: OnceLock::new(),
            planar: Default::default(),
            smooth: Default::default(),
            effect_pipeline_layout,
            effect_module: OnceLock::new(),
            quads: Default::default(),
            effects: Default::default(),
        };
        pipelines.quads(BlendMode::Normal);
        pipelines
    }

    /// The quad pipeline of `blend`, built now if this is the first time it is asked for.
    pub(super) fn quads(&self, blend: BlendMode) -> &wgpu::RenderPipeline {
        self.quads[blend_index(blend)].get_or_init(|| {
            let (module, layout) = (&self.quad_module, &self.quad_layout);
            self.quad_pipeline(module, layout, "gpu quads", (blend, &[]))
        })
    }

    /// [`Self::quads`] for a draw of quads placed at fractions of a pixel only.
    pub(super) fn smooth(&self, blend: BlendMode) -> &wgpu::RenderPipeline {
        self.smooth[blend_index(blend)].get_or_init(|| {
            let (module, layout) = (&self.quad_module, &self.quad_layout);
            let constants = [("FLOAT_ONLY", 1.0)];
            self.quad_pipeline(module, layout, "gpu smooth quads", (blend, &constants))
        })
    }

    /// [`Self::quads`] for a planar picture.
    pub(super) fn planar(&self, blend: BlendMode) -> &wgpu::RenderPipeline {
        self.planar[blend_index(blend)].get_or_init(|| {
            let module = self
                .planar_module
                .get_or_init(|| module(&self.device, "quad_yuv.wgsl", shaders::QUAD_YUV));
            let layout = &self.planar_layout;
            self.quad_pipeline(module, layout, "gpu planar quads", (blend, &[]))
        })
    }

    fn quad_pipeline(
        &self,
        module: &wgpu::ShaderModule,
        layout: &wgpu::PipelineLayout,
        label: &str,
        (blend, constants): (BlendMode, &[(&str, f64)]),
    ) -> wgpu::RenderPipeline {
        let (mode, fragment) = match blend {
            BlendMode::Normal => ("normal", shaders::FS_NORMAL),
            BlendMode::Add => ("add", shaders::FS_WEIGHTED),
            BlendMode::Subtract => ("subtract", shaders::FS_WEIGHTED),
            BlendMode::Multiply => ("multiply", shaders::FS_MULTIPLY),
        };
        let stage = Stage {
            module,
            fragment,
            constants,
            blend: Some(blend_state(blend)),
            buffers: &QUAD_BUFFERS,
        };
        let cache = self.cache.as_ref();
        pipeline(
            &self.device,
            cache,
            layout,
            &format!("{label} {mode}"),
            &stage,
        )
    }

    /// The pipeline of the effect `kind`, built now if this is the first time it is asked for.
    pub(super) fn effect(&self, kind: EffectKind) -> &wgpu::RenderPipeline {
        self.effects[kind.index()].get_or_init(|| {
            let module = self
                .effect_module
                .get_or_init(|| module(&self.device, "effect.wgsl", shaders::EFFECT));
            let stage = Stage {
                module,
                fragment: kind.fragment(),
                constants: &[],
                blend: None,
                buffers: &[],
            };
            pipeline(
                &self.device,
                self.cache.as_ref(),
                &self.effect_pipeline_layout,
                kind.fragment(),
                &stage,
            )
        })
    }

    /// Whether the pipeline `kind` is built.
    pub(super) fn is_built(&self, kind: PipelineKind) -> bool {
        match kind {
            PipelineKind::Quad(blend) => self.quads[blend_index(blend)].get().is_some(),
            PipelineKind::Smooth(blend) => self.smooth[blend_index(blend)].get().is_some(),
            PipelineKind::Planar(blend) => self.planar[blend_index(blend)].get().is_some(),
            PipelineKind::Effect(effect) => self.effects[effect.index()].get().is_some(),
        }
    }

    /// How many of the [`PIPELINE_COUNT`] pipelines are built.
    pub(super) fn built(&self) -> usize {
        WARM_ORDER
            .into_iter()
            .filter(|&kind| self.is_built(kind))
            .count()
    }

    /// Builds the next pipeline of [`WARM_ORDER`] not built yet, one per call so that a caller
    /// can spread them over idle moments; whether every pipeline is built afterwards.
    pub(super) fn warm_next(&self) -> bool {
        match next_to_warm(|kind| self.is_built(kind)) {
            Some(PipelineKind::Quad(blend)) => {
                self.quads(blend);
            }
            Some(PipelineKind::Smooth(blend)) => {
                self.smooth(blend);
            }
            Some(PipelineKind::Planar(blend)) => {
                self.planar(blend);
            }
            Some(PipelineKind::Effect(effect)) => {
                self.effect(effect);
            }
            None => return true,
        }
        next_to_warm(|kind| self.is_built(kind)).is_none()
    }
}
