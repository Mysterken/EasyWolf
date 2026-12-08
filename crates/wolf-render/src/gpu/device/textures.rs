//! The VRAM side of an atlas: one 2D texture per page and per standalone image, and the uploads
//! [`ShelfAtlas`] asks for.
//!
//! Pages are separate 2D textures rather than layers of one array texture: `wgpu`'s OpenGL ES and
//! WebGL2 backend cannot view a single-layer texture as an array, and a new page then needs no
//! copy of the old ones. A draw call binds one color page and one mask page.

use crate::gpu::atlas::{AtlasConfig, Placement, ShelfAtlas};
use crate::gpu::draw_list::Binding;
use crate::gpu::key::TextureKey;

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
        (width, height): (u32, u32),
        usage: wgpu::TextureUsages,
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
            view_formats: &[],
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

/// One atlas in VRAM.
pub(super) struct AtlasTextures {
    label: &'static str,
    format: wgpu::TextureFormat,
    bytes_per_pixel: u32,
    pub(super) atlas: ShelfAtlas,
    pages: Vec<Surface>,
    standalone: Vec<Option<Surface>>,
    /// Bumped whenever a standalone texture is replaced, so cached bind groups are rebuilt.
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

    /// Where `key` is, uploading `bytes` (`size` pixels, row by row) when the atlas asks for it.
    /// `None`, with a log line, when the texture gets no place or its bytes are short.
    pub(super) fn resolve(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        key: TextureKey,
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
        let placed = match self.atlas.place(key, size) {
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
                self.ensure_pages(device, layer);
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
        }
    }

    /// Forgets the textures the last frame did not draw and gives their VRAM back: the empty
    /// trailing pages and the free standalone textures. Returns how many textures went.
    pub(super) fn trim(&mut self) -> usize {
        let evicted = self.atlas.evict_unused();
        let pages = self.atlas.page_count() as usize;
        let mut changed = self.pages.len() > pages;
        self.pages.truncate(pages);
        for (slot, surface) in self.standalone.iter_mut().enumerate() {
            if surface.is_some() && !self.atlas.standalone_in_use(slot) {
                *surface = None;
                changed = true;
            }
        }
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

    fn usage() -> wgpu::TextureUsages {
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST
    }

    fn ensure_pages(&mut self, device: &wgpu::Device, page: u32) {
        let edge = self.atlas.config().page_size;
        while self.pages.len() <= page as usize {
            let label = format!("{} page {}", self.label, self.pages.len());
            self.pages.push(Surface::new(
                device,
                &label,
                self.format,
                (edge, edge),
                Self::usage(),
            ));
        }
    }

    fn replace_standalone(&mut self, device: &wgpu::Device, slot: u32, size: (u32, u32)) {
        let slot = slot as usize;
        if self.standalone.len() <= slot {
            self.standalone.resize_with(slot + 1, || None);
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
