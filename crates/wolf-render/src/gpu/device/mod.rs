//! `GpuRenderer`: executes a [`DrawList`] with `wgpu` 30 into an offscreen `Rgba8Unorm` target.

mod captures;
mod effects;
mod headless;
mod output;
mod pipelines;
mod textures;

use std::collections::HashMap;
use std::time::Duration;

use crate::color::Color;
use crate::framebuffer::FrameBuffer;
use crate::gpu::TextureKey;
use crate::gpu::atlas::AtlasConfig;
use crate::gpu::draw_list::{
    Binding, CaptureSlot, Command, DrawList, Effect, Quad, ResolvedQuad, Source, Step, instance,
    plan,
};
use crate::gpu::layout::{EFFECT_PARAMS_STRIDE, EffectParams, Globals, QuadInstance, flag};
use crate::gpu::stats::GpuFrameStats;
use crate::texture::Texture;

pub use headless::{block_on, headless_device};
pub use output::OutputView;
pub use pipelines::TARGET_FORMAT;

use effects::RuleSource;
use pipelines::Pipelines;
use textures::{AtlasTextures, PlaneTextures, Resident, Surface};

/// The GPU scene renderer: atlases in VRAM, pipelines, and a pair of offscreen targets the
/// effects ping-pong between.
pub struct GpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: Pipelines,
    colors: AtlasTextures,
    masks: AtlasTextures,
    planes: PlaneTextures,
    globals: wgpu::Buffer,
    globals_group: wgpu::BindGroup,
    instances: wgpu::Buffer,
    params: wgpu::Buffer,
    targets: Vec<Surface>,
    /// The sRGB views of [`Self::targets`], where the backend has them ([`Self::output_view`]).
    srgb_targets: Vec<wgpu::TextureView>,
    /// Which allocation of the targets this is ([`OutputView::targets`]).
    targets_id: u64,
    /// Whether the targets can be viewed as sRGB.
    srgb_views: bool,
    current: usize,
    captures: HashMap<CaptureSlot, Surface>,
    texture_groups: HashMap<(Option<Binding>, Option<Binding>), wgpu::BindGroup>,
    groups_generation: (u64, u64, u64),
    blank_color: Surface,
    blank_mask: Surface,
    stats: GpuFrameStats,
    budget: Option<u64>,
    /// The [`DrawList::fingerprint`] of the frame the target holds, when
    /// [`Self::render_if_changed`] may leave it there.
    held: Option<u128>,
    /// Draws every quad with the general pipeline, to compare it with the smooth one.
    #[cfg(test)]
    general_only: bool,
    /// [`Self::output_revision`].
    output_revision: u64,
}

impl std::fmt::Debug for GpuRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuRenderer")
            .field("color_atlas", &self.colors.atlas)
            .field("mask_atlas", &self.masks.atlas)
            .field("captures", &self.captures.len())
            .finish_non_exhaustive()
    }
}

const TARGET_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::TEXTURE_BINDING)
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::COPY_DST);

impl GpuRenderer {
    /// A renderer on `device`, with the default atlas sizes (a first page of 1024 pixels that
    /// grows to 2048).
    #[must_use]
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self::new_with_cache(device, queue, None)
    }

    /// [`Self::new`], compiling every pipeline through `cache`: the one built now and those built
    /// later ([`Self::warm_next_pipeline`] or the first frame that needs one). The front end owns
    /// the cache's data ([`wgpu::PipelineCache::get_data`]), so that a later run can start from
    /// what this one compiled. What is drawn does not depend on the cache.
    #[must_use]
    pub fn new_with_cache(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache: Option<wgpu::PipelineCache>,
    ) -> Self {
        let mask_config = AtlasConfig {
            max_pages: 4,
            ..AtlasConfig::default()
        };
        Self::build(device, queue, (AtlasConfig::default(), mask_config), cache)
    }

    /// A renderer whose color (RGBA) and mask (single-channel) atlases use `colors` and `masks`.
    /// The page sizes are capped to the device's largest texture.
    #[must_use]
    pub fn with_atlases(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        colors: AtlasConfig,
        masks: AtlasConfig,
    ) -> Self {
        Self::build(device, queue, (colors, masks), None)
    }

    fn build(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        (colors, masks): (AtlasConfig, AtlasConfig),
        cache: Option<wgpu::PipelineCache>,
    ) -> Self {
        let limit = device.limits().max_texture_dimension_2d;
        let cap = |config: AtlasConfig| AtlasConfig {
            page_size: config.page_size.min(limit),
            ..config
        };
        let pipelines = Pipelines::new(device, cache);
        let globals = buffer(device, "gpu globals", wgpu::BufferUsages::UNIFORM, 16);
        let globals_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gpu globals"),
            layout: &pipelines.globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        let sampled = wgpu::TextureUsages::TEXTURE_BINDING;
        Self {
            colors: AtlasTextures::new("gpu colors", TARGET_FORMAT, 4, cap(colors)),
            masks: AtlasTextures::new("gpu masks", wgpu::TextureFormat::R8Unorm, 1, cap(masks)),
            instances: buffer(device, "gpu instances", wgpu::BufferUsages::VERTEX, 4096),
            params: buffer(
                device,
                "gpu effect params",
                wgpu::BufferUsages::UNIFORM,
                1024,
            ),
            blank_color: Surface::new(device, "gpu blank", TARGET_FORMAT, (1, 1), sampled),
            blank_mask: Surface::new(
                device,
                "gpu blank mask",
                wgpu::TextureFormat::R8Unorm,
                (1, 1),
                sampled,
            ),
            device: device.clone(),
            queue: queue.clone(),
            pipelines,
            globals,
            globals_group,
            targets: Vec::new(),
            srgb_targets: Vec::new(),
            targets_id: 0,
            srgb_views: output::srgb_views_supported(device),
            current: 0,
            captures: HashMap::new(),
            texture_groups: HashMap::new(),
            groups_generation: (0, 0, 0),
            planes: PlaneTextures::default(),
            stats: GpuFrameStats::default(),
            budget: None,
            held: None,
            output_revision: 0,
            #[cfg(test)]
            general_only: false,
        }
    }

    /// Builds one more of the renderer's pipelines that no frame has needed yet, and reports
    /// whether all of them are built now ([`Self::pipelines_warm`]).
    ///
    /// A new renderer builds only the pipeline nearly every frame draws with; any other is built
    /// the first time a frame needs it, which can stall that frame on drivers whose pipelines
    /// are slow to compile. A caller that calls this once per idle moment after its first frame
    /// is on screen, until it returns `true`, has every pipeline ready before the game asks for
    /// it. Calling it again once all are built does nothing.
    pub fn warm_next_pipeline(&self) -> bool {
        self.pipelines.warm_next()
    }

    /// Whether every pipeline is built, so that no frame waits for one.
    #[must_use]
    pub fn pipelines_warm(&self) -> bool {
        self.pipelines.built() == pipelines::PIPELINE_COUNT
    }

    /// How many of the renderer's pipelines are built, and how many it has in all.
    #[must_use]
    pub fn pipelines_built(&self) -> (usize, usize) {
        (self.pipelines.built(), pipelines::PIPELINE_COUNT)
    }

    /// Textures resident in the color and mask atlases.
    #[must_use]
    pub fn resident(&self) -> (usize, usize) {
        (self.colors.atlas.len(), self.masks.atlas.len())
    }

    /// The widest and tallest frame [`Self::render`] can draw on this device.
    #[must_use]
    pub fn max_texture_size(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    /// Puts `textures` (straight-alpha, under the keys the frames will name them by) into the
    /// color atlas ahead of the frame that first draws them, so that frame does not upload them
    /// all at once. Stops once `budget` is spent; what is left is uploaded when drawn.
    pub fn prewarm_textures(&mut self, textures: &[(TextureKey, &Texture)], budget: Duration) {
        let clock = Budget::start(budget);
        for &(key, texture) in textures {
            if clock.spent() {
                break;
            }
            let size = (texture.width, texture.height);
            if size.0 == 0 || size.1 == 0 {
                continue;
            }
            let gpu = (&self.device, &self.queue);
            let bytes: &[u8] = bytemuck::cast_slice(&texture.pixels);
            clock.uploaded(bytes.len());
            // A texture with no place is reported, and tried again by the frame that draws it.
            let _ = self.colors.resolve(gpu, (key, 0), bytes, size);
        }
    }

    /// Draws `list` into a `size` target and submits the work. The frame stays in VRAM
    /// ([`Self::output`]) until the next frame drawn.
    pub fn render(&mut self, list: &DrawList<'_>, size: (u32, u32)) {
        self.invalidate_frame();
        self.draw_list(list, (size.0.max(1), size.1.max(1)));
    }

    /// [`Self::render`] for a caller that draws frame after frame: when the target already holds
    /// exactly this frame ([`DrawList::fingerprint`]), nothing is drawn or submitted. Returns
    /// whether it drew.
    ///
    /// It always draws the first frame, a frame that writes a capture slot
    /// ([`DrawList::writes_capture`]), the frame after a quad or wipe could not be drawn, and the
    /// frame after anything [`Self::invalidate_frame`] stands for.
    pub fn render_if_changed(&mut self, list: &DrawList<'_>, size: (u32, u32)) -> bool {
        let size = (size.0.max(1), size.1.max(1));
        let print = (!list.writes_capture()).then(|| list.fingerprint(size));
        if print.is_some() && print == self.held {
            self.stats.uploads = 0;
            self.stats.upload_bytes = 0;
            return false;
        }
        self.invalidate_frame();
        if self.draw_list(list, size) {
            self.held = print;
        }
        true
    }

    /// Forgets which frame the target holds, so that the next [`Self::render_if_changed`] draws.
    /// The renderer calls it when it changes what a frame is drawn from (captures, atlases,
    /// targets); a caller does when it cannot vouch that what was on screen still is.
    pub fn invalidate_frame(&mut self) {
        self.held = None;
        self.output_revision = self.output_revision.wrapping_add(1);
    }

    /// Changes whenever [`Self::output`] may show something else than before: with every frame
    /// drawn and every [`Self::invalidate_frame`].
    #[must_use]
    pub const fn output_revision(&self) -> u64 {
        self.output_revision
    }

    /// Draws `list` into a `size` target; whether all of it was drawn (no quad or wipe was left
    /// out for want of a texture).
    fn draw_list(&mut self, list: &DrawList<'_>, size: (u32, u32)) -> bool {
        self.ensure_targets(size);
        self.colors.begin_frame();
        self.masks.begin_frame();
        self.planes.begin_frame();
        let rules = self.resolve_rules(list);
        let wipes = list
            .commands()
            .iter()
            .filter(|command| matches!(command, Command::Effect(Effect::RuleTransition { .. })));
        let mut complete = rules.len() == wipes.count();
        let (steps, quads) = plan(list.commands(), |quad| {
            let resolved = self.resolve_quad(list, quad);
            complete &= resolved.is_some();
            resolved
        });
        self.refresh_texture_groups();
        self.prepare_groups(&steps);
        self.upload_frame(size, &quads, list, &rules);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("gpu frame"),
            });
        self.encode(&mut encoder, list, (&steps, &rules), &quads);
        self.queue.submit([encoder.finish()]);
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let draws = steps
            .iter()
            .filter(|step| matches!(step, Step::Draw { .. }))
            .count();
        let effects = steps.len() - draws;
        self.finish_stats((count(draws), count(quads.len()), count(effects)));
        complete
    }

    /// The last rendered frame (premultiplied alpha, [`TARGET_FORMAT`]).
    #[must_use]
    pub fn output(&self) -> Option<&wgpu::Texture> {
        self.targets
            .get(self.current)
            .map(|surface| &surface.texture)
    }

    /// Reads the last rendered frame back to the CPU, straight alpha like the CPU rasterizer's
    /// [`FrameBuffer`]. Blocks until the GPU is done; meant for tests and screenshots.
    #[must_use]
    pub fn read_back(&self) -> Option<FrameBuffer> {
        let target = self.targets.get(self.current)?;
        headless::read_texture(&self.device, &self.queue, &target.texture)
    }

    fn resolve_rules(&mut self, list: &DrawList<'_>) -> HashMap<usize, RuleSource> {
        let gpu = (&self.device, &self.queue);
        let mut rules = HashMap::new();
        for (index, command) in list.commands().iter().enumerate() {
            let Command::Effect(Effect::RuleTransition { rule, .. }) = command else {
                continue;
            };
            let Some(entry) = list.texture_entry(*rule) else {
                continue;
            };
            let Source::Mask { size, bytes } = entry.source else {
                log::warn!("a rule transition needs a mask texture");
                continue;
            };
            let id = (entry.key, entry.revision);
            if let Some(resident) = self.masks.resolve(gpu, id, bytes, size) {
                rules.insert(index, RuleSource { resident, size });
            }
        }
        rules
    }

    fn resolve_quad(&mut self, list: &DrawList<'_>, quad: &Quad) -> Option<ResolvedQuad> {
        let entry = list.texture_entry(quad.texture)?;
        let gpu = (&self.device, &self.queue);
        let size = entry.source.size();
        let id = (entry.key, entry.revision);
        let limit = self.max_texture_size();
        let (resident, mask, quad, size) = match entry.source {
            Source::Yuv420 { planes, .. } => {
                let slot = self.planes.resolve(gpu, id, planes, size)?;
                let resident = Resident {
                    binding: Binding::Planar(slot),
                    origin: (0, 0),
                };
                (resident, false, *quad, size)
            }
            Source::Rgba { pixels, .. } => {
                let bytes: &[u8] = bytemuck::cast_slice(pixels);
                let Cut {
                    bytes,
                    id,
                    size,
                    quad,
                } = cropped_to_cell(bytes, (id, size, 4), quad, limit)?;
                (
                    self.colors.resolve(gpu, id, &bytes, size)?,
                    false,
                    quad,
                    size,
                )
            }
            Source::Mask { bytes, .. } => {
                let Cut {
                    bytes,
                    id,
                    size,
                    quad,
                } = cropped_to_cell(bytes, (id, size, 1), quad, limit)?;
                (self.masks.resolve(gpu, id, &bytes, size)?, true, quad, size)
            }
        };
        let Resident { binding, origin } = resident;
        let page = match binding {
            Binding::Page(page) => page,
            Binding::Standalone(_) | Binding::Planar(_) => 0,
        };
        Some(ResolvedQuad {
            color: (!mask).then_some(binding),
            mask: mask.then_some(binding),
            instance: instance(&quad, (origin, size), page, mask),
            blend: quad.paint.blend,
        })
    }

    fn refresh_texture_groups(&mut self) {
        let generation = (
            self.colors.generation,
            self.masks.generation,
            self.planes.generation,
        );
        if generation != self.groups_generation {
            self.texture_groups.clear();
            self.groups_generation = generation;
        }
    }

    fn upload_frame(
        &mut self,
        size: (u32, u32),
        quads: &[QuadInstance],
        list: &DrawList<'_>,
        rules: &HashMap<usize, RuleSource>,
    ) {
        let globals = Globals {
            target: [size.0 as f32, size.1 as f32, 0.0, 0.0],
        };
        self.queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        let instance_bytes: &[u8] = bytemuck::cast_slice(quads);
        grow(
            &self.device,
            &mut self.instances,
            instance_bytes.len() as u64,
        );
        if !instance_bytes.is_empty() {
            self.queue.write_buffer(&self.instances, 0, instance_bytes);
        }
        let params: Vec<EffectParams> = list
            .commands()
            .iter()
            .enumerate()
            .filter_map(|(index, command)| match command {
                Command::Effect(effect) => Some(effects::params(effect, rules.get(&index))),
                Command::Quad(_) => None,
            })
            .collect();
        let stride = usize::try_from(EFFECT_PARAMS_STRIDE).unwrap_or(256);
        let mut bytes = vec![0; params.len() * stride];
        for (slot, param) in bytes.chunks_exact_mut(stride).zip(&params) {
            slot[..size_of::<EffectParams>()].copy_from_slice(bytemuck::bytes_of(param));
        }
        grow(&self.device, &mut self.params, bytes.len() as u64);
        if !bytes.is_empty() {
            self.queue.write_buffer(&self.params, 0, &bytes);
        }
    }

    fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        list: &DrawList<'_>,
        (steps, rules): (&[Step], &HashMap<usize, RuleSource>),
        quads: &[QuadInstance],
    ) {
        self.current = 0;
        let mut clear = Some(list.clear_color());
        let mut effect_slot = 0;
        let mut at = 0;
        while at < steps.len() {
            if let Step::Effect(index) = steps[at] {
                self.clear_if_pending(encoder, &mut clear);
                if let Some(Command::Effect(effect)) = list.commands().get(index) {
                    let offset = effect_slot * EFFECT_PARAMS_STRIDE;
                    self.run_effect(encoder, effect, (offset, rules.get(&index)));
                }
                effect_slot += 1;
                at += 1;
                continue;
            }
            let end = steps[at..]
                .iter()
                .position(|step| matches!(step, Step::Effect(_)))
                .map_or(steps.len(), |run| at + run);
            self.draw_pass(encoder, (&steps[at..end], quads), clear.take());
            at = end;
        }
        self.clear_if_pending(encoder, &mut clear);
    }

    fn clear_if_pending(&self, encoder: &mut wgpu::CommandEncoder, clear: &mut Option<Color>) {
        if let Some(color) = clear.take() {
            self.draw_pass(encoder, (&[], &[]), Some(color));
        }
    }

    /// One render pass on the current target drawing the draw steps `steps`, cleared to `clear`
    /// first when given.
    fn draw_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        (steps, quads): (&[Step], &[QuadInstance]),
        clear: Option<Color>,
    ) {
        let Some(target) = self.targets.get(self.current) else {
            return;
        };
        let load = clear.map_or(wgpu::LoadOp::Load, |c| {
            let channel = |v: u8| f64::from(v) / 255.0;
            let alpha = channel(c.a);
            // Premultiplied, like everything the target holds.
            wgpu::LoadOp::Clear(wgpu::Color {
                r: channel(c.r) * alpha,
                g: channel(c.g) * alpha,
                b: channel(c.b) * alpha,
                a: alpha,
            })
        });
        let mut pass = begin_pass(encoder, &target.view, load, "gpu quads");
        pass.set_bind_group(0, &self.globals_group, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        for step in steps {
            let Step::Draw {
                color,
                mask,
                blend,
                instances,
            } = step
            else {
                continue;
            };
            let Some(group) = self.texture_groups.get(&(*color, *mask)) else {
                continue;
            };
            pass.set_pipeline(match color {
                Some(Binding::Planar(_)) => self.pipelines.planar(*blend),
                _ if self.may_use_smooth() && all_smooth(quads, instances) => {
                    self.pipelines.smooth(*blend)
                }
                _ => self.pipelines.quads(*blend),
            });
            pass.set_bind_group(1, group, &[]);
            pass.draw(0..6, instances.clone());
        }
    }

    /// Always `true` outside the tests that compare the two quad pipelines.
    #[cfg_attr(not(test), expect(clippy::unused_self, reason = "a test switch"))]
    const fn may_use_smooth(&self) -> bool {
        #[cfg(test)]
        let allowed = !self.general_only;
        #[cfg(not(test))]
        let allowed = true;
        allowed
    }

    /// Builds the texture bind groups the plan's draw steps need (before encoding, which only
    /// borrows them).
    fn prepare_groups(&mut self, steps: &[Step]) {
        for step in steps {
            let Step::Draw { color, mask, .. } = step else {
                continue;
            };
            let key = (*color, *mask);
            if self.texture_groups.contains_key(&key) {
                continue;
            }
            if let Some(Binding::Planar(slot)) = color {
                if let Some(views) = self.planes.views(*slot) {
                    let group = self.plane_group(views);
                    self.texture_groups.insert(key, group);
                }
                continue;
            }
            let color_view = color
                .and_then(|binding| self.colors.view(binding))
                .unwrap_or(&self.blank_color.view);
            let mask_view = mask
                .and_then(|binding| self.masks.view(binding))
                .unwrap_or(&self.blank_mask.view);
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("gpu quad textures"),
                layout: &self.pipelines.textures_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(color_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(mask_view),
                    },
                ],
            });
            self.texture_groups.insert(key, group);
        }
    }

    /// The bind group of a planar picture's quads.
    fn plane_group(&self, views: [&wgpu::TextureView; 3]) -> wgpu::BindGroup {
        let [luma, blue, red] = [0, 1, 2].map(|binding| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(views[binding as usize]),
        });
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gpu planar textures"),
            layout: &self.pipelines.planes_layout,
            entries: &[luma, blue, red],
        })
    }

    fn run_effect(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        effect: &Effect,
        (offset, rule): (u64, Option<&RuleSource>),
    ) {
        match *effect {
            Effect::Capture(slot) => return self.capture(encoder, slot),
            Effect::Paste { slot, at } => return self.paste(encoder, slot, at),
            _ => {}
        }
        let frozen = match *effect {
            Effect::Transition { frozen, .. } | Effect::RuleTransition { frozen, .. } => {
                let Some(capture) = self.captures.get(&frozen) else {
                    log::warn!("transition from capture {frozen:?}, which holds no frame");
                    return;
                };
                &capture.view
            }
            _ => &self.blank_color.view,
        };
        if matches!(effect, Effect::RuleTransition { .. }) && rule.is_none() {
            return;
        }
        let mask = rule
            .and_then(|rule| self.masks.view(rule.resident.binding))
            .unwrap_or(&self.blank_mask.view);
        let source = &self.targets[self.current].view;
        let next = 1 - self.current;
        let group = self.effect_group(source, frozen, mask);
        let Some(kind) = effects::kind(effect) else {
            return;
        };
        let pipeline = self.pipelines.effect(kind);
        {
            let load = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
            let mut pass = begin_pass(encoder, &self.targets[next].view, load, "gpu effect");
            pass.set_pipeline(pipeline);
            let dynamic = u32::try_from(offset).unwrap_or(0);
            pass.set_bind_group(0, &group, &[dynamic]);
            pass.draw(0..3, 0..1);
        }
        self.current = next;
    }

    /// The bind group of an effect reading `source`, `frozen` and `mask`.
    fn effect_group(
        &self,
        source: &wgpu::TextureView,
        frozen: &wgpu::TextureView,
        mask: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gpu effect"),
            layout: &self.pipelines.effect_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.params,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<EffectParams>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(frozen),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(mask),
                },
            ],
        })
    }

    /// [`Effect::Paste`]: the part of capture `slot` that lands on the target from `at` on,
    /// copied.
    fn paste(&mut self, encoder: &mut wgpu::CommandEncoder, slot: CaptureSlot, at: (i32, i32)) {
        let (Some(target), Some(capture)) =
            (self.targets.get(self.current), self.captures.get(&slot))
        else {
            log::warn!("paste from capture {slot:?}, which holds no frame");
            return;
        };
        let Some(copy) = paste_region(capture.size(), target.size(), at) else {
            return;
        };
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d {
                    x: copy.from.0,
                    y: copy.from.1,
                    z: 0,
                },
                ..capture.texture.as_image_copy()
            },
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d {
                    x: copy.to.0,
                    y: copy.to.1,
                    z: 0,
                },
                ..target.texture.as_image_copy()
            },
            wgpu::Extent3d {
                width: copy.size.0,
                height: copy.size.1,
                depth_or_array_layers: 1,
            },
        );
    }

    fn capture(&mut self, encoder: &mut wgpu::CommandEncoder, slot: CaptureSlot) {
        let size = self.targets[self.current].size();
        self.capture_surface(slot, size);
        let (Some(target), Some(capture)) =
            (self.targets.get(self.current), self.captures.get(&slot))
        else {
            return;
        };
        encoder.copy_texture_to_texture(
            target.texture.as_image_copy(),
            capture.texture.as_image_copy(),
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
        );
    }
}

/// Whether every quad of a draw is placed at fractions of a pixel and needs nothing that
/// [`Pipelines::smooth`] leaves out.
fn all_smooth(quads: &[QuadInstance], instances: &std::ops::Range<u32>) -> bool {
    let other = flag::AFFINE | flag::PRE_TONE;
    quads
        .get(instances.start as usize..instances.end as usize)
        .is_some_and(|drawn| {
            drawn
                .iter()
                .all(|quad| quad.flags[0] & (flag::FLOAT_AXIS | other) == flag::FLOAT_AXIS)
        })
}

/// The copy of an [`Effect::Paste`]: from the source's `from`, to the target's `to`, `size`
/// texels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PasteRegion {
    from: (u32, u32),
    to: (u32, u32),
    size: (u32, u32),
}

/// The part of a `source`-sized capture placed with its top-left at `at` that lies on a
/// `target`-sized frame; `None` when none does.
fn paste_region(source: (u32, u32), target: (u32, u32), at: (i32, i32)) -> Option<PasteRegion> {
    let axis = |source: u32, target: u32, at: i32| -> Option<(u32, u32, u32)> {
        let from = at.min(0).unsigned_abs();
        let to = u32::try_from(at.max(0)).ok()?;
        let size = source.checked_sub(from)?.min(target.checked_sub(to)?);
        (size > 0).then_some((from, to, size))
    };
    let (from_x, to_x, width) = axis(source.0, target.0, at.0)?;
    let (from_y, to_y, height) = axis(source.1, target.1, at.1)?;
    Some(PasteRegion {
        from: (from_x, from_y),
        to: (to_x, to_y),
        size: (width, height),
    })
}

/// How much of [`GpuRenderer::prewarm_textures`]'s time is left.
#[cfg(not(target_arch = "wasm32"))]
struct Budget {
    started: std::time::Instant,
    limit: Duration,
}

#[cfg(not(target_arch = "wasm32"))]
impl Budget {
    fn start(limit: Duration) -> Self {
        Self {
            started: std::time::Instant::now(),
            limit,
        }
    }

    fn spent(&self) -> bool {
        self.started.elapsed() >= self.limit
    }

    /// The clock already counts an upload.
    #[expect(clippy::unused_self, reason = "the other target counts bytes")]
    fn uploaded(&self, _bytes: usize) {}
}

/// The browser has no [`std::time::Instant`]: the budget is counted in bytes uploaded, about a
/// mebibyte a millisecond.
#[cfg(target_arch = "wasm32")]
struct Budget {
    bytes: std::cell::Cell<u128>,
    limit: u128,
}

#[cfg(target_arch = "wasm32")]
impl Budget {
    fn start(limit: Duration) -> Self {
        Self {
            bytes: std::cell::Cell::new(0),
            limit: limit.as_millis() << 20,
        }
    }

    fn spent(&self) -> bool {
        self.bytes.get() >= self.limit
    }

    fn uploaded(&self, bytes: usize) {
        self.bytes.set(self.bytes.get() + bytes as u128);
    }
}

fn begin_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
    label: &str,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

fn buffer(
    device: &wgpu::Device,
    label: &str,
    usage: wgpu::BufferUsages,
    size: u64,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Replaces `buffer` with a larger one (the next power of two) when `needed` bytes do not fit.
fn grow(device: &wgpu::Device, buffer: &mut wgpu::Buffer, needed: u64) {
    if needed <= buffer.size() {
        return;
    }
    let size = needed.next_power_of_two();
    *buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("gpu grown buffer"),
        size,
        usage: buffer.usage(),
        mapped_at_creation: false,
    });
}

/// The bytes, key, size and quad to resolve for `quad`, which reads a `size` texture of
/// `bytes_per_pixel` bytes under `key`. A texture the device can hold is left as it is. One
/// larger than `limit` on an axis (a tall strip of sheets) is cut down to the cell the quad
/// draws, under a key of that cell, and the quad reads it from its top-left: the shader reads
/// nothing outside the cell, and texels past the texture are transparent either way.
/// `None` when nothing of the texture lies in the cell.
/// What [`cropped_to_cell`] resolves.
struct Cut<'a> {
    bytes: std::borrow::Cow<'a, [u8]>,
    id: (TextureKey, u64),
    size: (u32, u32),
    quad: Quad,
}

fn cropped_to_cell<'a>(
    bytes: &'a [u8],
    ((key, revision), size, bytes_per_pixel): ((TextureKey, u64), (u32, u32), usize),
    quad: &Quad,
    limit: u32,
) -> Option<Cut<'a>> {
    if size.0.max(size.1) <= limit {
        return Some(Cut {
            bytes: bytes.into(),
            id: (key, revision),
            size,
            quad: *quad,
        });
    }
    let cell = quad.cell;
    let width = cell.width.min(size.0.checked_sub(cell.x)?);
    let height = cell.height.min(size.1.checked_sub(cell.y)?);
    if width == 0 || height == 0 || width.max(height) > limit {
        return None;
    }
    let stride = size.0 as usize * bytes_per_pixel;
    let row = width as usize * bytes_per_pixel;
    let left = cell.x as usize * bytes_per_pixel;
    let mut cut = Vec::with_capacity(row * height as usize);
    for y in cell.y..cell.y + height {
        let start = y as usize * stride + left;
        cut.extend_from_slice(bytes.get(start..start + row)?);
    }
    let cropped = Quad {
        cell: crate::texture::Rect::new(0, 0, cell.width, cell.height),
        ..*quad
    };
    let key = TextureKey::of_crop(key, (cell.x, cell.y, width, height));
    Some(Cut {
        bytes: cut.into(),
        id: (key, revision),
        size: (width, height),
        quad: cropped,
    })
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod scene_tests;

#[cfg(test)]
mod frame_tests;

#[cfg(test)]
mod smooth_tests;
