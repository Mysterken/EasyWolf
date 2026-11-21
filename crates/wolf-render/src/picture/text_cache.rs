//! Text pictures kept from frame to frame: their layout and, for those drawn from an image of
//! their text (turned, zoomed, or on the retro logical layer), that image.
//!
//! A text picture's layout and its image follow from its text, the fonts' state
//! ([`FontEngine::generation`]), the surface it is laid out for and the sizes of its icons and
//! images; its paint (opacity, tint, blend) is applied when it is drawn. While none of those
//! change, a picture is laid out and rasterised once and the frames after it draw what was kept.
//! The image is of what the picture's typewriter shows, so it is drawn again when that grows.
//!
//! Entries are by picture ID, and every entry holds what it was built from, which is compared
//! with the picture's own each frame: a picture erased and shown again under its ID with
//! another text is laid out again, never drawn from the old entry. An entry the frame did not
//! draw (an erased or hidden picture) is dropped by [`TextPictureCache::end_frame`].

use super::*;
use crate::text_layout::TextView;
use wolf_core::message::Reveal;

/// The surface a text picture is laid out for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextMode {
    /// The surface drawn on, `scale` times the logical screen: glyphs at that size.
    Surface(u32),
    /// The logical layer (retro font mode), enlarged `scale` times afterwards.
    Logical(u32),
}

/// What an entry was built from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TextKey {
    text: ExpandedText,
    mode: TextMode,
    /// [`FontEngine::generation`] at the build.
    fonts: u64,
    /// The icons and images the layout asked for, and the size each had (`None`: not loaded).
    images: Vec<(InlineImage, Option<(u32, u32)>)>,
}

impl TextKey {
    /// Whether an entry built from this key holds for `text` now.
    fn holds(
        &self,
        text: &ExpandedText,
        mode: TextMode,
        fonts: &FontEngine,
        images: &InlineImages,
    ) -> bool {
        self.mode == mode
            && self.fonts == fonts.generation()
            && self
                .images
                .iter()
                .all(|(image, size)| image_size(images, image) == *size)
            && self.text == *text
    }
}

/// One text picture laid out, and the images of it drawn so far.
#[derive(Debug)]
pub(super) struct TextEntry {
    key: TextKey,
    /// The frame it was last drawn in ([`TextPictureCache::end_frame`]).
    used: u64,
    /// The whole text laid out; a typewriter shows part of it ([`TextLayout::view`]).
    pub(super) layout: TextLayout,
    /// [`padded_text_texture`] of what a typewriter showed, and its margin.
    padded: Option<(Option<Reveal>, Texture, (u32, u32))>,
    /// [`logical_blocks`] of what a typewriter showed (`None` for an empty box).
    logical: Option<(Option<Reveal>, Option<Texture>)>,
}

impl TextEntry {
    /// `text` laid out for `mode`.
    pub(super) fn build(
        text: &ExpandedText,
        mode: TextMode,
        fonts: &FontEngine,
        images: &InlineImages,
    ) -> Self {
        let asked = RefCell::new(Vec::new());
        let size_of = |image: &InlineImage| {
            let size = image_size(images, image);
            let mut asked = asked.borrow_mut();
            if !asked.iter().any(|(seen, _)| seen == image) {
                asked.push((image.clone(), size));
            }
            size
        };
        let layout = match mode {
            TextMode::Surface(scale) => layout_with_images_scaled(fonts, text, size_of, scale),
            TextMode::Logical(_) => {
                fonts.on_logical_layer(|| layout_with_images(fonts, text, size_of))
            }
        };
        Self {
            key: TextKey {
                text: text.clone(),
                mode,
                fonts: fonts.generation(),
                images: asked.into_inner(),
            },
            used: 0,
            layout,
            padded: None,
            logical: None,
        }
    }

    /// What `reveal` shows of the text.
    pub(super) fn view(&self, reveal: Option<Reveal>) -> TextView<'_> {
        self.layout.view(reveal)
    }

    /// [`padded_text_texture`] of what `reveal` shows (all its strokes), and its margin.
    pub(super) fn padded_texture(
        &mut self,
        reveal: Option<Reveal>,
        fonts: &FontEngine,
        images: &InlineImages,
    ) -> (&Texture, (u32, u32)) {
        if self
            .padded
            .as_ref()
            .is_some_and(|(shown, ..)| *shown != reveal)
        {
            self.padded = None;
        }
        let (_, texture, margin) = self.padded.get_or_insert_with(|| {
            let (texture, margin) =
                padded_text_texture(self.layout.view(reveal), fonts, images, TextPass::Whole);
            (reveal, texture, margin)
        });
        (texture, *margin)
    }

    /// The logical layer of what `reveal` shows enlarged `scale` times ([`logical_blocks`]);
    /// `None` when the text's box is empty.
    pub(super) fn logical_texture(
        &mut self,
        reveal: Option<Reveal>,
        fonts: &FontEngine,
        images: &InlineImages,
        scale: u32,
    ) -> Option<&Texture> {
        if self
            .logical
            .as_ref()
            .is_none_or(|(shown, _)| *shown != reveal)
        {
            let view = self.layout.view(reveal);
            let layers = fonts.on_logical_layer(|| {
                (view.width > 0 && view.height > 0).then(|| {
                    [TextPass::LogicalShadows, TextPass::LogicalFaces]
                        .map(|pass| text_texture(view, fonts, images, pass))
                })
            });
            let distance = u32::try_from(fonts.shadow_distance()).unwrap_or(1);
            let texture =
                layers.map(|[shadows, faces]| logical_blocks(&shadows, &faces, scale, distance));
            self.logical = Some((reveal, texture));
        }
        self.logical
            .as_ref()
            .and_then(|(_, texture)| texture.as_ref())
    }
}

/// Text pictures laid out and drawn, kept by picture ID from frame to frame (see the module
/// documentation); [`PictureLayer::text_cache`] draws from it.
///
/// The owner calls [`Self::end_frame`] once a frame is drawn, and [`Self::clear`] when it replaces
/// an icon or inline image's pixels without changing its size (the entries compare sizes only).
#[derive(Debug, Default)]
pub struct TextPictureCache {
    entries: HashMap<i32, TextEntry>,
    /// The frames ended so far.
    frame: u64,
}

impl TextPictureCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// The entry of picture `id` showing `text` for `mode`, built again when what it was built
    /// from changed, and marked as drawn this frame.
    pub(super) fn entry(
        &mut self,
        id: i32,
        text: &ExpandedText,
        mode: TextMode,
        fonts: &FontEngine,
        images: &InlineImages,
    ) -> &mut TextEntry {
        let frame = self.frame;
        let entry = self
            .entries
            .entry(id)
            .and_modify(|entry| {
                if !entry.key.holds(text, mode, fonts, images) {
                    *entry = TextEntry::build(text, mode, fonts, images);
                }
            })
            .or_insert_with(|| TextEntry::build(text, mode, fonts, images));
        entry.used = frame;
        entry
    }

    /// Ends a frame: the entries of pictures it did not draw (erased, hidden, or no longer text)
    /// are dropped.
    pub fn end_frame(&mut self) {
        let frame = self.frame;
        self.entries.retain(|_, entry| entry.used == frame);
        self.frame = frame.wrapping_add(1);
    }

    /// Drops every entry.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// How many text pictures are kept.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no text picture is kept.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The bytes of the images kept (the layouts are not counted).
    pub fn texture_bytes(&self) -> usize {
        let bytes = |texture: &Texture| texture.pixels.len() * size_of::<Color>();
        self.entries
            .values()
            .map(|entry| {
                entry
                    .padded
                    .as_ref()
                    .map_or(0, |(_, texture, _)| bytes(texture))
                    + entry
                        .logical
                        .as_ref()
                        .and_then(|(_, texture)| texture.as_ref())
                        .map_or(0, bytes)
            })
            .sum()
    }
}
