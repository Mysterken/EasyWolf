use super::*;
use crate::font_engine::FontEngine;
use crate::framebuffer::FrameBuffer;
use crate::gpu::{Command, DrawList};
use crate::picture::{BilinearCache, InlineImages, PictureLayer, PictureOrder, PictureSlot};
use crate::test_support::bitmap_fonts;
use pretty_assertions::assert_eq;
use std::cell::RefCell;
use wolf_core::compat::PictureBox;
use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
use wolf_core::picture_effect::PictureEffect;

fn image(width: u32, height: u32, pixels: Vec<Color>) -> Texture {
    Texture::from_rgba(width, height, pixels).unwrap()
}

fn filtered(pixels: &[Color], filters: &[PictureFilter]) -> Vec<Color> {
    let width = u32::try_from(pixels.len()).unwrap();
    apply_filters(&image(width, 1, pixels.to_vec()), filters).pixels
}

fn relative(hue: i32, saturation: i32, brightness: i32) -> PictureFilter {
    PictureFilter::HsbRelative {
        hue,
        saturation,
        brightness,
    }
}

fn absolute(hue: i32, saturation: i32, brightness: i32) -> PictureFilter {
    PictureFilter::HsbAbsolute {
        hue,
        saturation,
        brightness,
    }
}

const SAMPLES: [Color; 4] = [
    Color::rgba(200, 40, 90, 255),
    Color::rgba(0, 0, 0, 128),
    Color::rgba(255, 255, 255, 1),
    Color::rgba(7, 130, 66, 0),
];

fn alphas(pixels: &[Color]) -> Vec<u8> {
    pixels.iter().map(|pixel| pixel.a).collect()
}

#[test]
fn full_relative_brightness_gives_white_or_black_and_keeps_alpha() {
    for (brightness, level) in [(255, 255), (-255, 0)] {
        let out = filtered(&SAMPLES, &[relative(0, 0, brightness)]);
        for pixel in out.iter().filter(|pixel| pixel.a != 0) {
            assert_eq!([pixel.r, pixel.g, pixel.b], [level; 3], "{brightness}");
        }
        assert_eq!(alphas(&out), alphas(&SAMPLES));
    }
}

#[test]
fn an_hsb_filter_without_changes_keeps_every_color() {
    let colors: Vec<Color> = (0..=255_u8)
        .map(|v| Color::rgb(v, v.wrapping_mul(7), v.wrapping_mul(31)))
        .collect();
    assert_eq!(filtered(&colors, &[relative(0, 0, 0)]), colors);
    assert_eq!(filtered(&colors, &[relative(360, 0, 0)]), colors);
}

#[test]
fn a_relative_hue_turns_the_color_wheel_both_ways() {
    let red = [Color::rgb(255, 0, 0)];
    assert_eq!(
        filtered(&red, &[relative(120, 0, 0)]),
        [Color::rgb(0, 255, 0)]
    );
    assert_eq!(
        filtered(&red, &[relative(-120, 0, 0)]),
        [Color::rgb(0, 0, 255)]
    );
}

#[test]
fn an_absolute_hue_colorizes_and_negative_saturation_desaturates() {
    let colors = [Color::rgb(255, 0, 0), Color::rgb(0, 255, 0)];
    assert_eq!(
        filtered(&colors, &[absolute(240, 0, 0)]),
        [Color::rgb(0, 0, 255); 2]
    );
    assert_eq!(
        filtered(&colors, &[absolute(-120, 0, 0)]),
        [Color::rgb(0, 0, 255); 2]
    );
    assert_eq!(
        filtered(&colors, &[absolute(240, -255, 0)]),
        [Color::rgb(128, 128, 128); 2]
    );
    // Desaturated and darkened, as a disabled icon.
    let dimmed = filtered(&colors, &[absolute(-100, -100, -100)])[0];
    assert!(
        dimmed.r < 128 && dimmed.b > dimmed.r && dimmed.b < 200,
        "{dimmed:?}"
    );
    // A positive saturation lifts a muted color toward full saturation.
    let muted = [Color::rgb(140, 116, 116)];
    assert_eq!(
        filtered(&muted, &[absolute(0, 255, 0)]),
        [Color::rgb(255, 1, 1)]
    );
}

#[test]
fn invert_flips_the_channels_and_keeps_alpha() {
    let out = filtered(&SAMPLES, &[PictureFilter::Invert]);
    assert_eq!(out[0], Color::rgba(55, 215, 165, 255));
    assert_eq!(out[1], Color::rgba(255, 255, 255, 128));
    assert_eq!(alphas(&out), alphas(&SAMPLES));
    assert_eq!(filtered(&out, &[PictureFilter::Invert]), SAMPLES);
}

#[test]
fn level_maps_the_input_range_onto_the_output_range() {
    let grays = [0, 50, 125, 200, 255].map(|v| Color::rgba(v, v, v, 90));
    let levels = |filter| -> Vec<u8> {
        let out = filtered(&grays, &[filter]);
        assert_eq!(alphas(&out), [90; 5]);
        out.iter().map(|pixel| pixel.g).collect()
    };
    assert_eq!(
        levels(PictureFilter::level(50, 200, 0, 255)),
        [0, 0, 128, 255, 255]
    );
    assert_eq!(
        levels(PictureFilter::level(0, 255, 255, 0)),
        [255, 205, 130, 55, 0]
    );
    // An empty input range is a threshold.
    assert_eq!(
        levels(PictureFilter::level(125, 125, 10, 240)),
        [10, 10, 240, 240, 240]
    );
}

#[test]
fn gauss_spreads_a_dot_evenly_and_keeps_alpha() {
    let black = Color::rgb(0, 0, 0);
    let mut pixels = vec![black; 11 * 11];
    pixels[5 * 11 + 5] = Color::WHITE;
    let source = image(11, 11, pixels);
    let out = apply_filters(&source, &[PictureFilter::Gauss { strength: 4 }]);
    let level = |x: u32, y: u32| out.get_pixel(x, y).r;
    assert!(
        level(5, 5) < 255 && level(5, 5) > level(4, 5),
        "{}",
        level(5, 5)
    );
    assert!(level(4, 5) > level(3, 5) && level(4, 5) > 0);
    for (x, y) in [(6, 5), (5, 4), (5, 6)] {
        assert_eq!(level(x, y), level(4, 5), "({x}, {y})");
    }
    assert_eq!(alphas(&out.pixels), [255; 121]);
    for strength in [0, -3] {
        let same = apply_filters(&source, &[PictureFilter::Gauss { strength }]);
        assert_eq!(same, source, "{strength}");
    }
}

#[test]
fn gauss_takes_no_color_from_invisible_pixels_and_clamps_at_the_edges() {
    let hidden = Color::rgba(255, 0, 0, 0);
    let blue = Color::rgb(0, 0, 255);
    let out = filtered(
        &[hidden, blue, blue, hidden],
        &[PictureFilter::Gauss { strength: 20 }],
    );
    assert_eq!(out, [hidden, blue, blue, hidden]);
    // A flat image stays flat up to its edges, whatever the strength.
    let flat = [Color::rgba(90, 140, 20, 200); 5];
    for strength in [1, 9, i32::MAX] {
        let out = filtered(&flat, &[PictureFilter::Gauss { strength }]);
        assert_eq!(out, flat, "{strength}");
    }
}

#[test]
fn filters_apply_in_their_order() {
    let gray = [Color::rgb(50, 50, 50)];
    let raise = PictureFilter::level(0, 255, 100, 255);
    let inverted_first = filtered(&gray, &[PictureFilter::Invert, raise]);
    let raised_first = filtered(&gray, &[raise, PictureFilter::Invert]);
    assert_eq!(inverted_first, [Color::rgb(225, 225, 225)]);
    assert_eq!(raised_first, [Color::rgb(125, 125, 125)]);
}

const FILE: &str = "icon.png";
const FRAME: (u32, u32) = (16, 12);

fn pictures(filters: &[PictureFilter]) -> Pictures {
    let mut pictures = Pictures::new();
    let show = PictureAction::Show {
        source: PictureSource::File(FILE.to_owned()),
        change: PictureChange::default(),
    };
    let filters = filters
        .iter()
        .map(|&filter| PictureAction::Effect(PictureEffect::Filter(filter)));
    for action in std::iter::once(show).chain(filters) {
        pictures.apply(PictureCommand {
            ids: (1, 1),
            delay: 0,
            action,
        });
    }
    pictures
}

fn textures(color: Color) -> HashMap<String, Texture> {
    HashMap::from([(FILE.to_owned(), image(4, 3, vec![color; 12]))])
}

struct Borrowed {
    fonts: FontEngine,
    textures: HashMap<String, Texture>,
    images: InlineImages,
}

impl Borrowed {
    fn new(color: Color) -> Self {
        Self {
            fonts: bitmap_fonts(),
            textures: textures(color),
            images: InlineImages::new(),
        }
    }

    fn layer<'a>(
        &'a self,
        pictures: &'a Pictures,
        filtered: Option<&'a FilteredTextureCache>,
    ) -> PictureLayer<'a> {
        PictureLayer {
            fonts: &self.fonts,
            pictures,
            textures: &self.textures,
            images: &self.images,
            scroll: (0, 0),
            origin: (0, 0),
            scale: 1,
            order: PictureOrder::default(),
            bilinear: false,
            bilinear_cache: None,
            filtered,
            text_cache: None,
            mask: None,
            attached: None,
            pattern_last_cell: true,
            picture_box: PictureBox::default(),
            pma_textures: false,
            centre_sampling: false,
        }
    }
}

#[test]
fn the_cache_builds_a_filtered_image_once_per_file_and_stack() {
    let textures = textures(Color::rgb(10, 20, 30));
    let invert = [PictureFilter::Invert];
    let twice = [PictureFilter::Invert; 2];
    let mut cache = FilteredTextureCache::new();
    for _ in 0..3 {
        cache.prepare(&pictures(&invert), &textures);
    }
    assert_eq!((cache.len(), cache.builds()), (1, 1));
    let (texture, key) = cache.get(FILE, &invert).unwrap();
    assert_eq!(texture.get_pixel(0, 0), Color::rgb(245, 235, 225));
    assert_eq!(key, TextureKey::of_texture(texture));
    assert!(cache.get(FILE, &twice).is_none());
    cache.prepare(&pictures(&twice), &textures);
    assert_eq!((cache.len(), cache.builds()), (2, 2));
    assert_ne!(cache.get(FILE, &twice).unwrap().1, key);
    assert_eq!(cache.bytes(), 2 * 12 * 4);
    // An unfiltered picture needs no image.
    cache.prepare(&pictures(&[]), &textures);
    assert_eq!(cache.builds(), 2);
}

#[test]
fn a_replaced_or_dropped_source_gives_a_new_filtered_image() {
    let invert = [PictureFilter::Invert];
    let pictures = pictures(&invert);
    let mut cache = FilteredTextureCache::new();
    cache.prepare(&pictures, &textures(Color::BLACK));
    cache.invalidate(FILE);
    assert!(cache.is_empty() && cache.bytes() == 0);
    cache.prepare(&pictures, &textures(Color::WHITE));
    let (texture, _) = cache.get(FILE, &invert).unwrap();
    assert_eq!(texture.get_pixel(0, 0), Color::BLACK);
    cache.retain_files(|file| file == FILE);
    assert_eq!(cache.len(), 1);
    cache.retain_files(|_| false);
    assert!(cache.is_empty() && cache.bytes() == 0);
    cache.prepare(&pictures, &textures(Color::WHITE));
    cache.clear();
    assert!(cache.is_empty() && cache.textures().next().is_none());
}

#[test]
fn over_its_limits_the_cache_drops_the_images_the_latest_frame_does_not_draw() {
    let textures = textures(Color::BLACK);
    let stacks: [&[PictureFilter]; 3] = [
        &[PictureFilter::Invert],
        &[PictureFilter::Invert; 2],
        &[PictureFilter::Invert; 3],
    ];
    for mut cache in [
        FilteredTextureCache::with_limits(2, usize::MAX),
        FilteredTextureCache::with_limits(usize::MAX, 2 * 12 * 4),
    ] {
        for stack in stacks {
            cache.prepare(&pictures(stack), &textures);
        }
        assert_eq!(cache.len(), 2);
        assert!(cache.get(FILE, stacks[0]).is_none(), "the oldest went");
        assert!(cache.get(FILE, stacks[1]).is_some());
    }
    // What the frame draws stays, limits or not.
    let mut cache = FilteredTextureCache::with_limits(0, 0);
    cache.prepare(&pictures(stacks[0]), &textures);
    assert_eq!(cache.len(), 1);
}

#[test]
fn the_cpu_draws_the_filtered_image_cached_or_not() {
    let source = Borrowed::new(Color::rgb(10, 20, 30));
    let pictures = pictures(&[PictureFilter::Invert]);
    let mut cache = FilteredTextureCache::new();
    cache.prepare(&pictures, &source.textures);
    let slot = PictureOrder::default().slot_of(1);
    for filtered in [None, Some(&cache)] {
        let mut frame = FrameBuffer::new(FRAME.0, FRAME.1);
        source.layer(&pictures, filtered).draw(&mut frame, slot);
        assert_eq!(frame.pixels[0], Color::rgb(245, 235, 225));
    }
}

#[test]
fn a_filtered_stretch_stays_out_of_the_bilinear_cache() {
    let source = Borrowed::new(Color::rgb(10, 20, 30));
    let mut stretched = pictures(&[PictureFilter::Invert]);
    stretched.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Move(PictureChange {
            zoom_width: Some(200),
            zoom_height: Some(200),
            ..PictureChange::default()
        }),
    });
    let bilinear = RefCell::new(BilinearCache::default());
    let mut layer = source.layer(&stretched, None);
    layer.bilinear = true;
    layer.bilinear_cache = Some(&bilinear);
    let mut frame = FrameBuffer::new(FRAME.0, FRAME.1);
    for _ in 0..8 {
        layer.draw(&mut frame, PictureSlot::AfterScene);
    }
    assert_eq!(frame.pixels[0], Color::rgb(245, 235, 225));
    assert!(bilinear.borrow().is_empty());
}

#[test]
fn gpu_quads_bind_the_cached_filtered_image_under_its_key() {
    let source = Borrowed::new(Color::rgb(10, 20, 30));
    let invert = [PictureFilter::Invert];
    let pictures = pictures(&invert);
    let mut cache = FilteredTextureCache::new();
    cache.prepare(&pictures, &source.textures);
    let (_, key) = cache.get(FILE, &invert).unwrap();
    let slot = PictureOrder::default().slot_of(1);
    let mut named = 0;
    let mut keys = |_: &str, texture: &Texture| {
        named += 1;
        TextureKey::of_texture(texture)
    };
    let layer = source.layer(&pictures, Some(&cache));
    let mut list = DrawList::new(Color::BLACK);
    assert!(
        layer
            .gpu_quads(&mut list, slot, FRAME, &mut keys)
            .is_empty()
    );
    assert!(matches!(list.commands(), [Command::Quad(_)]));
    let bound: Vec<TextureKey> = list.textures().iter().map(|entry| entry.key).collect();
    assert_eq!(bound, [key]);
    // Without the cached image the picture is the caller's to draw.
    let uncached = source.layer(&pictures, None);
    let mut list = DrawList::new(Color::BLACK);
    assert_eq!(uncached.gpu_quads(&mut list, slot, FRAME, &mut keys), [1]);
    assert!(list.commands().is_empty());
    assert_eq!(
        named, 0,
        "the entry's key is bound, not one worked out again"
    );
}
