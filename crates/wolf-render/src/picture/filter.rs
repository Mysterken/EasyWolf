//! The image filters of file pictures (command 290 types 21..=24 and 26,
//! [`PictureFilter`]) and the cache of the images they give ([`FilteredTextureCache`]).
//!
//! A picture's filters apply to its whole image in their order, and every pixel keeps its alpha.
//! HSB works in HSL space; the Gaussian blur is separable and weighs each neighbour by its alpha,
//! so the color of invisible pixels never bleeds into the visible ones. The blur's radius is half
//! the filter's pixel width (a model: the kernel is not matched sample for sample).

use std::borrow::Cow;
use std::collections::HashMap;

use wolf_core::picture::{PictureSource, Pictures};
use wolf_core::picture_effect::PictureFilter;

use crate::color::Color;
use crate::gpu::TextureKey;
use crate::texture::Texture;

/// How many filtered images the cache keeps, beyond those the latest frame draws.
pub const FILTERED_MAX_ENTRIES: usize = 64;

/// How many bytes of filtered images the cache keeps, beyond those the latest frame draws.
pub const FILTERED_BUDGET: usize = 64 << 20;

/// `texture` with `filters` applied to it in their order.
#[must_use]
pub fn apply_filters(texture: &Texture, filters: &[PictureFilter]) -> Texture {
    let mut filtered = texture.clone();
    let width = filtered.width as usize;
    for &filter in filters {
        apply_filter(&mut filtered.pixels, width, filter);
    }
    filtered.refresh_content_bounds();
    filtered
}

fn apply_filter(pixels: &mut [Color], width: usize, filter: PictureFilter) {
    match filter {
        PictureFilter::HsbRelative {
            hue,
            saturation,
            brightness,
        } => adjust_hsb(pixels, Hue::Shift(hue), (saturation, brightness)),
        PictureFilter::HsbAbsolute {
            hue,
            saturation,
            brightness,
        } => adjust_hsb(pixels, Hue::Set(hue), (saturation, brightness)),
        PictureFilter::Gauss { strength } => gauss(pixels, width, strength),
        PictureFilter::Invert => map_channels(pixels, |channel| u8::MAX - channel),
        PictureFilter::Level {
            before_min,
            before_max,
            after_min,
            after_max,
        } => {
            let table = level_table((before_min, before_max), (after_min, after_max));
            map_channels(pixels, |channel| table[usize::from(channel)]);
        }
    }
}

/// Maps the red, green and blue channels of every pixel through `map`.
fn map_channels(pixels: &mut [Color], map: impl Fn(u8) -> u8) {
    for pixel in pixels {
        pixel.r = map(pixel.r);
        pixel.g = map(pixel.g);
        pixel.b = map(pixel.b);
    }
}

/// `value` rounded and clamped to a channel.
fn channel(value: f32) -> u8 {
    // The clamp keeps the cast in range (NaN gives 0).
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let byte = value.round().clamp(0.0, 255.0) as u8;
    byte
}

/// A command's integer parameter as the float the filter arithmetic uses.
fn float(value: i32) -> f32 {
    // Filter parameters are small; a huge one only loses digits the clamps discard.
    #[allow(clippy::cast_precision_loss)]
    let float = value as f32;
    float
}

/// Type 26's output for every input level.
fn level_table(
    (before_min, before_max): (i32, i32),
    (after_min, after_max): (i32, i32),
) -> [u8; 256] {
    let mut table = [0; 256];
    for (level, out) in (0_i32..).zip(&mut table) {
        let mapped = if before_max <= before_min {
            float(if level < before_min {
                after_min
            } else {
                after_max
            })
        } else {
            let t = (float(level - before_min) / float(before_max - before_min)).clamp(0.0, 1.0);
            float(after_min) + t * float(after_max - after_min)
        };
        *out = channel(mapped);
    }
    table
}

/// What an HSB filter does to each pixel's hue, in degrees.
#[derive(Debug, Clone, Copy)]
enum Hue {
    /// Type 21: turned by this much.
    Shift(i32),
    /// Type 22: replaced by this.
    Set(i32),
}

/// An HSB parameter (255 is the full scale) as a percentage in `-100..=100`.
fn percentage(amount: i32) -> f32 {
    (float(amount) * 100.0 / 255.0).clamp(-100.0, 100.0)
}

/// `value` (in `0..=1`) moved by `percent`: a positive one covers that part of the way to 1, a
/// negative one takes that part of the way to 0.
fn adjusted(value: f32, percent: f32) -> f32 {
    let part = percent / 100.0;
    let moved = if part >= 0.0 {
        value + (1.0 - value) * part
    } else {
        value * (1.0 + part)
    };
    moved.clamp(0.0, 1.0)
}

fn adjust_hsb(pixels: &mut [Color], turn: Hue, (saturation, brightness): (i32, i32)) {
    let (saturation, brightness) = (percentage(saturation), percentage(brightness));
    // Pictures hold long runs of one color: the last conversion serves the next equal pixel.
    let mut last: Option<([u8; 3], [u8; 3])> = None;
    for pixel in pixels.iter_mut().filter(|pixel| pixel.a != 0) {
        let rgb = [pixel.r, pixel.g, pixel.b];
        let out = match last {
            Some((from, to)) if from == rgb => to,
            _ => {
                let [h, s, l] = rgb_to_hsl(rgb);
                let h = match turn {
                    Hue::Shift(degrees) => (h + float(degrees)).rem_euclid(360.0),
                    Hue::Set(degrees) => float(degrees.rem_euclid(360)),
                };
                hsl_to_rgb([h, adjusted(s, saturation), adjusted(l, brightness)])
            }
        };
        last = Some((rgb, out));
        [pixel.r, pixel.g, pixel.b] = out;
    }
}

/// Hue in degrees, saturation and lightness in `0..=1`.
fn rgb_to_hsl(rgb: [u8; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(|value| f32::from(value) / 255.0);
    let high = r.max(g).max(b);
    let low = r.min(g).min(b);
    let (chroma, lightness) = (high - low, f32::midpoint(high, low));
    if chroma <= 0.0 {
        return [0.0, 0.0, lightness];
    }
    let saturation = chroma / (1.0 - (2.0 * lightness - 1.0).abs());
    let sector = if high == r {
        ((g - b) / chroma).rem_euclid(6.0)
    } else if high == g {
        (b - r) / chroma + 2.0
    } else {
        (r - g) / chroma + 4.0
    };
    [sector * 60.0, saturation.clamp(0.0, 1.0), lightness]
}

/// The inverse of [`rgb_to_hsl`].
fn hsl_to_rgb([hue, saturation, lightness]: [f32; 3]) -> [u8; 3] {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let low = lightness - chroma / 2.0;
    // Red, green and blue are the same wave of the hue, a third of a turn apart.
    [0.0, 8.0, 4.0].map(|offset| {
        let k = (offset + hue / 30.0).rem_euclid(12.0);
        let wave = (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        channel((low + chroma / 2.0 * (1.0 - wave)) * 255.0)
    })
}

/// The weights of type 23's blur from the center outwards, `None` for a strength that blurs
/// nothing.
fn gauss_weights(strength: i32) -> Option<Vec<f32>> {
    if strength <= 0 {
        return None;
    }
    let pixel_width: u8 = match strength {
        ..=7 => 8,
        8..=11 => 16,
        _ => 32,
    };
    let param = strength
        .min(16)
        .saturating_mul(strength.saturating_add(1))
        .saturating_mul(10);
    let sigma = (float(param) / 100.0).sqrt().max(0.5);
    let weight = |distance: u8| {
        let distance = f32::from(distance);
        (-(distance * distance) / (2.0 * sigma * sigma)).exp()
    };
    Some((0..=pixel_width / 2).map(weight).collect())
}

/// One pass of the blur along each `line`-long run of `from`, `stride` apart, into `to`; samples
/// past an end take the end's.
fn blur_line(
    from: &[[f32; 4]],
    to: &mut [[f32; 4]],
    (start, stride, line): (usize, usize, usize),
    weights: &[f32],
) {
    let at = |index: usize| from[start + index * stride];
    for index in 0..line {
        let mut sum = at(index).map(|value| value * weights[0]);
        for (distance, &weight) in weights.iter().enumerate().skip(1) {
            let before = at(index.saturating_sub(distance));
            let after = at((index + distance).min(line - 1));
            for ((sum, before), after) in sum.iter_mut().zip(before).zip(after) {
                *sum += (before + after) * weight;
            }
        }
        to[start + index * stride] = sum;
    }
}

fn gauss(pixels: &mut [Color], width: usize, strength: i32) {
    let Some(weights) = gauss_weights(strength) else {
        return;
    };
    if width == 0 {
        return;
    }
    let height = pixels.len() / width;
    // Premultiplied by alpha, so each neighbour weighs as much as it shows.
    let premultiplied: Vec<[f32; 4]> = pixels
        .iter()
        .map(|pixel| {
            let alpha = f32::from(pixel.a);
            let [r, g, b] = [pixel.r, pixel.g, pixel.b].map(|c| f32::from(c) * alpha);
            [r, g, b, alpha]
        })
        .collect();
    let mut across = premultiplied.clone();
    for row in 0..height {
        blur_line(
            &premultiplied,
            &mut across,
            (row * width, 1, width),
            &weights,
        );
    }
    let mut blurred = across.clone();
    for column in 0..width {
        blur_line(&across, &mut blurred, (column, width, height), &weights);
    }
    for (pixel, [r, g, b, alpha]) in pixels.iter_mut().zip(blurred) {
        if pixel.a != 0 && alpha > 0.0 {
            [pixel.r, pixel.g, pixel.b] = [r, g, b].map(|c| channel(c / alpha));
        }
    }
}

#[derive(Debug)]
struct Entry {
    filters: Vec<PictureFilter>,
    texture: Texture,
    key: TextureKey,
    used: u64,
}

impl Entry {
    fn bytes(&self) -> usize {
        std::mem::size_of_val(self.texture.pixels.as_slice())
    }
}

/// The filtered images of file pictures, by file name and filter stack, so a filter costs its
/// arithmetic once and not every frame. The owner of the source images fills it before a frame
/// ([`Self::prepare`]) and must [`Self::invalidate`] a file whose image changes or is dropped.
///
/// Bounded: past [`FILTERED_MAX_ENTRIES`] or [`FILTERED_BUDGET`] the least recently prepared
/// images go; those of the latest [`Self::prepare`] always stay.
#[derive(Debug)]
pub struct FilteredTextureCache {
    files: HashMap<String, Vec<Entry>>,
    max_entries: usize,
    budget: usize,
    entries: usize,
    bytes: usize,
    pass: u64,
    built: u64,
}

impl Default for FilteredTextureCache {
    fn default() -> Self {
        Self::with_limits(FILTERED_MAX_ENTRIES, FILTERED_BUDGET)
    }
}

impl FilteredTextureCache {
    /// An empty cache with the default limits.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty cache keeping at most `max_entries` images of `budget` bytes in all.
    #[must_use]
    pub fn with_limits(max_entries: usize, budget: usize) -> Self {
        Self {
            files: HashMap::new(),
            max_entries,
            budget,
            entries: 0,
            bytes: 0,
            pass: 0,
            built: 0,
        }
    }

    /// Builds the filtered images `pictures` draw that are not cached yet, from the loaded
    /// `textures`, then lets the oldest images over the limits go.
    pub fn prepare(&mut self, pictures: &Pictures, textures: &HashMap<String, Texture>) {
        self.pass += 1;
        for (_, picture) in pictures.iter() {
            if let PictureSource::File(file) = &picture.source
                && !picture.filters.is_empty()
                && let Some(texture) = textures.get(file)
            {
                self.ensure(file, texture, &picture.filters);
            }
        }
        self.evict();
    }

    fn ensure(&mut self, file: &str, source: &Texture, filters: &[PictureFilter]) {
        let pass = self.pass;
        if let Some(entry) = self
            .files
            .get_mut(file)
            .and_then(|entries| entries.iter_mut().find(|e| e.filters == filters))
        {
            entry.used = pass;
            return;
        }
        let texture = apply_filters(source, filters);
        let entry = Entry {
            filters: filters.to_vec(),
            key: TextureKey::of_texture(&texture),
            texture,
            used: pass,
        };
        self.built += 1;
        self.entries += 1;
        self.bytes += entry.bytes();
        self.files.entry(file.to_owned()).or_default().push(entry);
    }

    fn evict(&mut self) {
        while self.entries > self.max_entries || self.bytes > self.budget {
            let oldest = self
                .files
                .iter()
                .flat_map(|(file, entries)| {
                    entries
                        .iter()
                        .enumerate()
                        .map(move |(index, entry)| (entry.used, file, index))
                })
                .filter(|&(used, ..)| used < self.pass)
                .min()
                .map(|(_, file, index)| (file.clone(), index));
            let Some((file, index)) = oldest else {
                return;
            };
            self.remove(&file, index);
        }
    }

    fn remove(&mut self, file: &str, index: usize) {
        let Some(entries) = self.files.get_mut(file) else {
            return;
        };
        let entry = entries.remove(index);
        if entries.is_empty() {
            self.files.remove(file);
        }
        self.entries -= 1;
        self.bytes -= entry.bytes();
    }

    /// The image of `file` under `filters` and the key the GPU knows it by.
    #[must_use]
    pub fn get(&self, file: &str, filters: &[PictureFilter]) -> Option<(&Texture, TextureKey)> {
        self.files
            .get(file)?
            .iter()
            .find(|entry| entry.filters == filters)
            .map(|entry| (&entry.texture, entry.key))
    }

    /// Lets the images made from `file` go: its source image changed or was dropped.
    pub fn invalidate(&mut self, file: &str) {
        if let Some(entries) = self.files.remove(file) {
            self.entries -= entries.len();
            self.bytes -= entries.iter().map(Entry::bytes).sum::<usize>();
        }
    }

    /// Keeps only the images of the files `keep` accepts.
    pub fn retain_files(&mut self, keep: impl Fn(&str) -> bool) {
        let dropped: Vec<String> = self
            .files
            .keys()
            .filter(|file| !keep(file))
            .cloned()
            .collect();
        for file in dropped {
            self.invalidate(&file);
        }
    }

    /// Lets every image go.
    pub fn clear(&mut self) {
        self.files.clear();
        self.entries = 0;
        self.bytes = 0;
    }

    /// The filtered images kept.
    pub fn textures(&self) -> impl Iterator<Item = &Texture> {
        self.files.values().flatten().map(|entry| &entry.texture)
    }

    /// How many filtered images are kept.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entries
    }

    /// Whether no filtered image is kept.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entries == 0
    }

    /// The bytes of the filtered images kept.
    #[must_use]
    pub const fn bytes(&self) -> usize {
        self.bytes
    }

    /// How many filtered images were computed, since the start.
    #[must_use]
    pub const fn builds(&self) -> u64 {
        self.built
    }
}

/// The image of `file` (whose image is `source`) under `filters`: the cached one, or computed for
/// this draw when `cache` does not hold it (the pixels are the same).
pub(super) fn filtered_image<'a>(
    cache: Option<&'a FilteredTextureCache>,
    file: &str,
    source: &Texture,
    filters: &[PictureFilter],
) -> Cow<'a, Texture> {
    cache
        .and_then(|cache| cache.get(file, filters))
        .map_or_else(
            || Cow::Owned(apply_filters(source, filters)),
            |(texture, _)| Cow::Borrowed(texture),
        )
}

#[cfg(test)]
mod tests;
