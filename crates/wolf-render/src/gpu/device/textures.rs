//! The textures in VRAM: of an atlas, one 2D texture per page and per standalone image, and the
//! uploads [`ShelfAtlas`] asks for; of a planar picture, one per plane ([`PlaneTextures`]).
//!
//! Pages are separate 2D textures rather than layers of one array texture: `wgpu`'s OpenGL ES and
//! WebGL2 backend cannot view a single-layer texture as an array, and a new page then needs no
//! copy of the old ones. A draw call binds one color page and one mask page. A page the atlas
//! grows is the one case of a copy: its texels move to the top-left of a larger texture.

use crate::gpu::atlas::{AtlasConfig, Placement, ShelfAtlas};
use crate::gpu::draw_list::Binding;
use crate::gpu::key::TextureKey;
use crate::yuv::chroma_size;

/// A texture and its view.
pub(super) struct Surface {
    pub(super) texture: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
}

impl Surface {
    pub(super) fn new(
        device: &wgpu::Device,
        label: &str,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        usage: wgpu::TextureUsages,
    ) -> Self {
        Self::with_view_formats(device, label, format, size, usage, &[])
    }

    /// [`Self::new`] for a texture that may also be viewed as `view_formats`.
    pub(super) fn with_view_formats(
        device: &wgpu::Device,
        label: &str,
        format: wgpu::TextureFormat,
        (width, height): (u32, u32),
        usage: wgpu::TextureUsages,
        view_formats: &[wgpu::TextureFormat],
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats,
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self { texture, view }
    }

    pub(super) fn size(&self) -> (u32, u32) {
        (self.texture.width(), self.texture.height())
    }

    /// Bytes the texture holds at `bytes_per_pixel`.
    pub(super) fn bytes(&self, bytes_per_pixel: u32) -> u64 {
        let (width, height) = self.size();
        u64::from(width) * u64::from(height) * u64::from(bytes_per_pixel)
    }
}

/// How many renders a standalone texture stays after the last one that drew it.
const STANDALONE_KEPT_FRAMES: u64 = 300;
/// The standalone pixels kept however long they go undrawn (16 MiB of video memory).
const STANDALONE_KEPT_PIXELS: u64 = 4 << 20;

/// One atlas in VRAM.
pub(super) struct AtlasTextures {
    label: &'static str,
    format: wgpu::TextureFormat,
    bytes_per_pixel: u32,
    pub(super) atlas: ShelfAtlas,
    pages: Vec<Surface>,
    standalone: Vec<Option<Surface>>,
    /// Bumped whenever a texture is replaced or dropped, so cached bind groups are rebuilt.
    pub(super) generation: u64,
    /// Textures uploaded since the renderer last reset the count (once per frame).
    pub(super) uploads: u32,
    /// Bytes those uploads wrote.
    pub(super) upload_bytes: u64,
}

/// Where a resolved texture is: what to bind and its top-left there.
#[derive(Debug, Clone, Copy)]
pub(super) struct Resident {
    pub(super) binding: Binding,
    pub(super) origin: (u32, u32),
}

impl AtlasTextures {
    pub(super) fn new(
        label: &'static str,
        format: wgpu::TextureFormat,
        bytes_per_pixel: u32,
        config: AtlasConfig,
    ) -> Self {
        Self {
            label,
            format,
            bytes_per_pixel,
            atlas: ShelfAtlas::new(config),
            pages: Vec::new(),
            standalone: Vec::new(),
            generation: 0,
            uploads: 0,
            upload_bytes: 0,
        }
    }

    /// Where `key` is, uploading `bytes` (`size` pixels, row by row) when the atlas asks for it:
    /// a key not resident, or resident at another `revision`, which is overwritten in place.
    /// `None`, with a log line, when the texture gets no place or its bytes are short.
    pub(super) fn resolve(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        (key, revision): (TextureKey, u64),
        bytes: &[u8],
        size: (u32, u32),
    ) -> Option<Resident> {
        let needed = u64::from(size.0) * u64::from(size.1) * u64::from(self.bytes_per_pixel);
        if (bytes.len() as u64) < needed {
            log::warn!(
                "{}: texture {key:?} has fewer bytes than its size",
                self.label
            );
            return None;
        }
        let limit = device.limits().max_texture_dimension_2d;
        if size.0.max(size.1) > limit {
            log::warn!(
                "{}: texture {key:?} {size:?} is past the device limit",
                self.label
            );
            return None;
        }
        let placed = match self.atlas.place_revision(key, size, revision) {
            Ok(placed) => placed,
            Err(error) => {
                log::warn!(
                    "{}: texture {key:?} {size:?} not drawn: {error}",
                    self.label
                );
                return None;
            }
        };
        let (binding, origin, target) = match placed.placement {
            Placement::Page { layer, x, y } => {
                if placed.fresh {
                    self.sync_pages(device, queue);
                }
                (Binding::Page(layer), (x, y), self.pages.get(layer as usize))
            }
            Placement::Standalone { slot } => {
                if placed.fresh {
                    self.replace_standalone(device, slot, size);
                }
                let target = self.standalone.get(slot as usize).and_then(Option::as_ref);
                (Binding::Standalone(slot), (0, 0), target)
            }
        };
        if placed.fresh {
            let target = target?;
            write(queue, target, origin, size, (bytes, self.bytes_per_pixel));
            self.uploads = self.uploads.saturating_add(1);
            self.upload_bytes = self.upload_bytes.saturating_add(needed);
        }
        Some(Resident { binding, origin })
    }

    /// The view `binding` names, if it exists.
    pub(super) fn view(&self, binding: Binding) -> Option<&wgpu::TextureView> {
        match binding {
            Binding::Page(page) => self.pages.get(page as usize).map(|s| &s.view),
            Binding::Standalone(slot) => self
                .standalone
                .get(slot as usize)
                .and_then(Option::as_ref)
                .map(|s| &s.view),
            // No atlas holds planes.
            Binding::Planar(_) => None,
        }
    }

    /// Starts a render. Standalone textures no render drew for a long while give their video
    /// memory back once they add up to much: a game holds on to few full-screen pictures at a
    /// time, and one drawn again is uploaded again from the pixels the draw list carries.
    pub(super) fn begin_frame(&mut self) {
        self.atlas.begin_frame();
        if self
            .atlas
            .evict_idle_standalone(STANDALONE_KEPT_FRAMES, STANDALONE_KEPT_PIXELS)
            > 0
        {
            self.drop_free_standalone();
            self.generation += 1;
        }
    }

    /// Gives back the video memory of the standalone slots the atlas no longer fills; whether
    /// there was any.
    fn drop_free_standalone(&mut self) -> bool {
        let mut dropped = false;
        for (slot, surface) in self.standalone.iter_mut().enumerate() {
            if surface.is_some() && !self.atlas.standalone_in_use(slot) {
                *surface = None;
                dropped = true;
            }
        }
        dropped
    }

    /// Forgets the textures the last frame did not draw and gives their VRAM back: the empty
    /// trailing pages and the free standalone textures. Returns how many textures went.
    pub(super) fn trim(&mut self) -> usize {
        let evicted = self.atlas.evict_unused();
        let pages = self.atlas.page_count() as usize;
        let mut changed = self.pages.len() > pages;
        self.pages.truncate(pages);
        changed |= self.drop_free_standalone();
        if changed || evicted > 0 {
            self.generation += 1;
        }
        evicted
    }

    /// Bytes of VRAM the pages and standalone textures hold.
    pub(super) fn vram_bytes(&self) -> u64 {
        self.pages
            .iter()
            .chain(self.standalone.iter().flatten())
            .map(|surface| surface.bytes(self.bytes_per_pixel))
            .sum()
    }

    /// Standalone textures allocated.
    pub(super) fn standalone_count(&self) -> u32 {
        let count = self.standalone.iter().flatten().count();
        u32::try_from(count).unwrap_or(u32::MAX)
    }

    /// `COPY_SRC` for a page's growth (and the tests' readbacks).
    fn usage() -> wgpu::TextureUsages {
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC
    }

    /// Opens the pages the atlas has and VRAM does not, each at the atlas's edge for it, and
    /// grows the ones the atlas has grown: their texels are copied to the top-left of the larger
    /// texture.
    ///
    /// The copy is submitted here: the uploads already queued for the old texture run before it,
    /// and the ones queued for the new texture after it.
    fn sync_pages(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        for page in 0..self.atlas.page_count() {
            let Some(edge) = self.atlas.page_edge(page) else {
                break;
            };
            let index = page as usize;
            let held = self.pages.get(index).map(Surface::size);
            if held == Some((edge, edge)) {
                continue;
            }
            let label = format!("{} page {page}", self.label);
            let surface = Surface::new(device, &label, self.format, (edge, edge), Self::usage());
            let Some(old) = self.pages.get_mut(index) else {
                self.pages.push(surface);
                continue;
            };
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("gpu atlas growth"),
            });
            let (width, height) = old.size();
            encoder.copy_texture_to_texture(
                old.texture.as_image_copy(),
                surface.texture.as_image_copy(),
                wgpu::Extent3d {
                    width: width.min(edge),
                    height: height.min(edge),
                    depth_or_array_layers: 1,
                },
            );
            queue.submit([encoder.finish()]);
            *old = surface;
            self.generation += 1;
        }
    }

    /// Readies standalone slot `slot` for a `size` upload. A texture already of that size is kept:
    /// the upload overwrites all of it, and the bind groups naming it stay valid.
    fn replace_standalone(&mut self, device: &wgpu::Device, slot: u32, size: (u32, u32)) {
        let slot = slot as usize;
        if self.standalone.len() <= slot {
            self.standalone.resize_with(slot + 1, || None);
        }
        if self.standalone[slot]
            .as_ref()
            .is_some_and(|surface| surface.size() == size)
        {
            return;
        }
        let label = format!("{} standalone {slot}", self.label);
        self.standalone[slot] = Some(Surface::new(
            device,
            &label,
            self.format,
            size,
            Self::usage(),
        ));
        self.generation += 1;
    }
}

/// How many renders a planar picture no quad drew keeps its textures.
const PLANES_KEPT_FRAMES: u64 = 600;

/// The textures of one planar picture: luma, Cb and Cr.
struct Planes {
    key: TextureKey,
    revision: u64,
    size: (u32, u32),
    surfaces: [Surface; 3],
    /// The last render that drew it.
    used: u64,
}

/// The planar 4:2:0 pictures (video frames) in VRAM: each key has three single-channel textures
/// of its own, which every new revision is written over, so a playing video allocates nothing
/// after its first frame.
#[derive(Default)]
pub(super) struct PlaneTextures {
    slots: Vec<Option<Planes>>,
    frame: u64,
    /// Bumped whenever a texture is made or dropped, so cached bind groups are rebuilt.
    pub(super) generation: u64,
    /// Pictures uploaded since the renderer last reset the count (once per frame).
    pub(super) uploads: u32,
    /// Bytes those uploads wrote.
    pub(super) upload_bytes: u64,
}

impl PlaneTextures {
    /// Starts a render; the pictures no render drew for a long while give their textures back.
    pub(super) fn begin_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        self.drop_unused_since(frame.saturating_sub(PLANES_KEPT_FRAMES));
    }

    /// The slot holding the planes of `key`, uploading `planes` (of a `size` picture) when it is
    /// new or held at another `revision`. `None`, with a log line, when the picture is larger
    /// than the device takes or a plane is short.
    pub(super) fn resolve(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        (key, revision): (TextureKey, u64),
        planes: [&[u8]; 3],
        size: (u32, u32),
    ) -> Option<u32> {
        let (width, height) = chroma_size(size.0, size.1);
        let sizes = [size, (width, height), (width, height)];
        let limit = device.limits().max_texture_dimension_2d;
        let short = planes
            .iter()
            .zip(sizes)
            .any(|(plane, (w, h))| (plane.len() as u64) < u64::from(w) * u64::from(h));
        if size.0 == 0 || size.1 == 0 || size.0.max(size.1) > limit || short {
            log::warn!("planar picture {key:?} {size:?} not drawn");
            return None;
        }
        let held = self
            .slots
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|planes| planes.key == key));
        let slot = held.unwrap_or_else(|| {
            let free = self.slots.iter().position(Option::is_none);
            free.unwrap_or_else(|| {
                self.slots.push(None);
                self.slots.len() - 1
            })
        });
        let entry = &mut self.slots[slot];
        let fresh = entry.as_ref().is_none_or(|planes| planes.size != size);
        if fresh {
            let surface = |(label, size): (&str, (u32, u32))| {
                let format = wgpu::TextureFormat::R8Unorm;
                Surface::new(device, label, format, size, AtlasTextures::usage())
            };
            let labels = ["gpu luma", "gpu blue difference", "gpu red difference"];
            *entry = Some(Planes {
                key,
                revision,
                size,
                surfaces: std::array::from_fn(|i| surface((labels[i], sizes[i]))),
                used: self.frame,
            });
            self.generation += 1;
        }
        let held = entry.as_mut()?;
        held.used = self.frame;
        if fresh || held.revision != revision {
            held.revision = revision;
            for ((surface, plane), size) in held.surfaces.iter().zip(planes).zip(sizes) {
                write(queue, surface, (0, 0), size, (plane, 1));
                self.upload_bytes = self
                    .upload_bytes
                    .saturating_add(u64::from(size.0) * u64::from(size.1));
            }
            self.uploads = self.uploads.saturating_add(1);
        }
        u32::try_from(slot).ok()
    }

    /// The views of the planes of `slot`, if it holds a picture.
    pub(super) fn views(&self, slot: u32) -> Option<[&wgpu::TextureView; 3]> {
        let planes = self.slots.get(slot as usize)?.as_ref()?;
        Some(planes.surfaces.each_ref().map(|surface| &surface.view))
    }

    /// Gives back the textures of the pictures the last render did not draw; how many went.
    pub(super) fn trim(&mut self) -> usize {
        self.drop_unused_since(self.frame)
    }

    fn drop_unused_since(&mut self, frame: u64) -> usize {
        let mut dropped = 0;
        for slot in &mut self.slots {
            if slot.as_ref().is_some_and(|planes| planes.used < frame) {
                *slot = None;
                dropped += 1;
            }
        }
        if dropped > 0 {
            self.generation += 1;
        }
        dropped
    }

    /// Pictures held.
    pub(super) fn len(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    /// Bytes of VRAM their textures hold.
    pub(super) fn vram_bytes(&self) -> u64 {
        self.slots
            .iter()
            .flatten()
            .flat_map(|planes| &planes.surfaces)
            .map(|surface| surface.bytes(1))
            .sum()
    }
}

/// Uploads `size` pixels of `bytes` to `target` at `origin`.
fn write(
    queue: &wgpu::Queue,
    target: &Surface,
    origin: (u32, u32),
    (width, height): (u32, u32),
    (bytes, bytes_per_pixel): (&[u8], u32),
) {
    let row = width * bytes_per_pixel;
    let len = (row as usize) * (height as usize);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &target.texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: origin.0,
                y: origin.1,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        },
        &bytes[..len],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(row),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;
    use crate::framebuffer::FrameBuffer;
    use crate::gpu::device::headless::{headless_device, read_texture};

    fn textures(config: AtlasConfig) -> AtlasTextures {
        AtlasTextures::new("test atlas", wgpu::TextureFormat::Rgba8Unorm, 4, config)
    }

    fn byte(value: u32) -> u8 {
        u8::try_from(value % 256).unwrap()
    }

    /// Opaque pixels that differ by position and by `seed`.
    fn pattern((width, height): (u32, u32), seed: u8) -> Vec<u8> {
        (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| [byte(x), byte(y), seed, 255])
            .collect()
    }

    /// Asserts the `size` texture at `origin` of `frame` holds [`pattern`] of `seed`.
    fn assert_holds(frame: &FrameBuffer, origin: (u32, u32), size: (u32, u32), seed: u8) {
        for y in 0..size.1 {
            for x in 0..size.0 {
                assert_eq!(
                    frame.get_pixel(origin.0 + x, origin.1 + y),
                    Some(Color::rgba(byte(x), byte(y), seed, 255)),
                    "({x}, {y}) of texture {seed}"
                );
            }
        }
    }

    #[test]
    fn a_grown_page_keeps_its_texels_where_they_were() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("skipped: no wgpu adapter");
            return;
        };
        let gpu = (&device, &queue);
        let mut atlas = textures(AtlasConfig {
            initial_page_size: 32,
            page_size: 64,
            standalone_min: (65, 65),
            ..AtlasConfig::default()
        });
        let size = (32, 32);
        atlas.atlas.begin_frame();
        let first = atlas
            .resolve(gpu, (TextureKey(1), 0), &pattern(size, 1), size)
            .unwrap();
        assert_eq!(atlas.vram_bytes(), 32 * 32 * 4);
        let generation = atlas.generation;
        let second = atlas
            .resolve(gpu, (TextureKey(2), 0), &pattern(size, 2), size)
            .unwrap();
        assert_eq!(atlas.vram_bytes(), 64 * 64 * 4);
        assert!(atlas.generation > generation, "the page's view is new");
        assert_eq!(first.binding, second.binding);
        let page = read_texture(&device, &queue, &atlas.pages[0].texture).unwrap();
        assert_holds(&page, first.origin, size, 1);
        assert_holds(&page, second.origin, size, 2);
    }

    #[test]
    fn a_texture_past_the_device_limit_gets_no_place_instead_of_a_panic() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("skipped: no wgpu adapter");
            return;
        };
        let gpu = (&device, &queue);
        let limit = device.limits().max_texture_dimension_2d;
        let mut atlas = textures(AtlasConfig::default());
        atlas.atlas.begin_frame();
        let size = (1, limit + 1);
        let bytes = pattern(size, 1);
        assert!(
            atlas
                .resolve(gpu, (TextureKey(1), 0), &bytes, size)
                .is_none()
        );
        assert_eq!(atlas.standalone_count(), 0);
    }

    #[test]
    fn a_standalone_slot_keeps_its_texture_for_an_image_of_the_same_size() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("skipped: no wgpu adapter");
            return;
        };
        let gpu = (&device, &queue);
        let mut atlas = textures(AtlasConfig {
            standalone_min: (8, 8),
            max_standalone: 1,
            ..AtlasConfig::default()
        });
        let mut upload = |key: u8, size: (u32, u32)| {
            atlas.atlas.begin_frame();
            let resident = atlas
                .resolve(gpu, (TextureKey(key.into()), 0), &pattern(size, key), size)
                .unwrap();
            assert_eq!(resident.binding, Binding::Standalone(0));
            let surface = atlas.standalone[0].as_ref().unwrap();
            (surface.texture.clone(), atlas.generation)
        };
        let (first, first_generation) = upload(1, (16, 8));
        let (same, same_generation) = upload(2, (16, 8));
        assert_eq!(first, same, "no new texture");
        assert_eq!(first_generation, same_generation, "bind groups stay");
        let pixels = read_texture(&device, &queue, &same).unwrap();
        assert_holds(&pixels, (0, 0), (16, 8), 2);
        let (other, other_generation) = upload(3, (8, 16));
        assert_ne!(same, other);
        assert!(other_generation > same_generation);
    }

    #[test]
    fn a_new_revision_overwrites_its_key_in_place() {
        let Some((device, queue)) = headless_device() else {
            eprintln!("skipped: no wgpu adapter");
            return;
        };
        let gpu = (&device, &queue);
        let mut atlas = textures(AtlasConfig {
            initial_page_size: 64,
            page_size: 64,
            standalone_min: (48, 48),
            ..AtlasConfig::default()
        });
        // One stream on a page and one with a texture of its own.
        let (paged, alone) = ((32, 16), (48, 48));
        let mut frame = |revision: u64, seed: u8| {
            atlas.atlas.begin_frame();
            atlas.uploads = 0;
            let a = atlas
                .resolve(gpu, (TextureKey(1), revision), &pattern(paged, seed), paged)
                .unwrap();
            let b = atlas
                .resolve(gpu, (TextureKey(2), revision), &pattern(alone, seed), alone)
                .unwrap();
            let Binding::Standalone(slot) = b.binding else {
                panic!("the large image has its own texture");
            };
            let surface = atlas.standalone[slot as usize].as_ref().unwrap();
            let page = read_texture(&device, &queue, &atlas.pages[0].texture).unwrap();
            assert_holds(&page, a.origin, paged, seed);
            let own = read_texture(&device, &queue, &surface.texture).unwrap();
            assert_holds(&own, (0, 0), alone, seed);
            let held = (
                (a.binding, a.origin, slot),
                surface.texture.clone(),
                atlas.generation,
                (
                    atlas.standalone_count(),
                    atlas.atlas.len(),
                    atlas.vram_bytes(),
                ),
            );
            (held, atlas.uploads)
        };
        let (first, uploads) = frame(1, 1);
        assert_eq!(uploads, 2);
        for revision in 2..6 {
            let (next, uploads) = frame(revision, u8::try_from(revision).unwrap());
            assert_eq!(uploads, 2, "each new frame is written");
            assert_eq!(next, first, "same places, textures and bind groups");
        }
        let (still, uploads) = frame(5, 5);
        assert_eq!((still, uploads), (first, 0), "an unchanged frame is not");
    }
}
