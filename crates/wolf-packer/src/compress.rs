//! Pure-Rust asset compression for the packages: `--compress none|lossless|balanced|lossy`.
//!
//! * [`CompressProfile::None`] leaves every byte alone.
//! * [`CompressProfile::Lossless`] rewrites a PNG without its non-visual chunks and with its pixel
//!   data recompressed at the maximum zlib level; the decoded image is identical, and the
//!   original bytes are kept whenever the result is not strictly smaller.
//! * [`CompressProfile::Lossy`] also quantizes the PNGs that are not map tile sheets
//!   (`MapChip/`, `TileSet/`) to an 8-bit indexed image of at most 256 colors.
//! * [`CompressProfile::Balanced`] is `Lossless` plus, for a folder on disk, a lossless remux of
//!   `.ogg` and `.wav` files when `ffmpeg` is on `PATH` (without `ffmpeg` the audio is left as is).
//!
//! Nothing here fails on a strange file: a PNG that cannot be parsed, decoded or made smaller
//! comes back byte for byte.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use color_quant::NeuQuant;

use crate::error::{PackError, Result};

/// The `\x89PNG\r\n\x1a\n` file signature.
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
/// The zlib level of the recompressed pixel data (`miniz_oxide`'s "uber" level).
const MAX_LEVEL: u8 = 10;
/// Chunks that do not change a single pixel and are dropped by the lossless pass.
const DROPPED_CHUNKS: [&[u8; 4]; 5] = [b"tEXt", b"zTXt", b"iTXt", b"pHYs", b"tIME"];
/// The largest inflated pixel stream accepted (a guard against decompression bombs).
const MAX_INFLATED: u64 = 1 << 30;
/// Folders (below `Data/`) whose PNGs are tile sheets: the lossy pass leaves their pixels exact.
const EXACT_FOLDERS: [&str; 2] = ["mapchip/", "tileset/"];

/// How hard the assets of a package are compressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompressProfile {
    /// Assets are packaged unchanged.
    #[default]
    None,
    /// PNGs are rewritten losslessly.
    Lossless,
    /// Lossless PNGs, plus audio optimization when `ffmpeg` is available.
    Balanced,
    /// Non-tileset PNGs are quantized to at most 256 colors; tile sheets stay lossless.
    Lossy,
}

/// What [`optimize_data_dir`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CompressReport {
    /// PNG files looked at.
    pub pngs_checked: usize,
    /// PNG files replaced by a smaller version.
    pub pngs_optimized: usize,
    /// Bytes saved over all replaced files (PNG and audio).
    pub bytes_saved: u64,
    /// Audio files replaced by a smaller version.
    pub audio_optimized: usize,
}

// ---------------------------------------------------------------------------------------------
// PNG chunks
// ---------------------------------------------------------------------------------------------

/// One chunk of a PNG file: its type and its data.
struct Chunk<'a> {
    kind: [u8; 4],
    data: &'a [u8],
}

/// The chunks of a PNG file, `None` unless the file is well-formed: the signature, an `IHDR`
/// first, every chunk complete with a matching CRC-32, and an `IEND` last (bytes after it are
/// ignored).
fn parse_chunks(bytes: &[u8]) -> Option<Vec<Chunk<'_>>> {
    if !bytes.starts_with(&PNG_SIGNATURE) {
        return None;
    }
    let mut chunks = Vec::new();
    let mut at = PNG_SIGNATURE.len();
    loop {
        let header = bytes.get(at..at.checked_add(8)?)?;
        let length = usize::try_from(u32::from_be_bytes(header[..4].try_into().ok()?)).ok()?;
        let kind: [u8; 4] = header[4..8].try_into().ok()?;
        let data_start = at + 8;
        let data_end = data_start.checked_add(length)?;
        let data = bytes.get(data_start..data_end)?;
        let crc_bytes = bytes.get(data_end..data_end.checked_add(4)?)?;
        let stored = u32::from_be_bytes(crc_bytes.try_into().ok()?);
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(&kind);
        hasher.update(data);
        if hasher.finalize() != stored {
            return None;
        }
        let end = kind == *b"IEND";
        chunks.push(Chunk { kind, data });
        at = data_end + 4;
        if end {
            break;
        }
    }
    (chunks.first()?.kind == *b"IHDR" && chunks.first()?.data.len() == 13).then_some(chunks)
}

/// Appends a chunk with its length and CRC-32.
fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    let length = u32::try_from(data.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(kind);
    hasher.update(data);
    out.extend_from_slice(&hasher.finalize().to_be_bytes());
}

/// The most bytes the inflated pixel data of the image described by `ihdr` can have (twice the
/// size of the unfiltered scanlines, which covers the extra filter bytes of an interlaced image).
fn inflated_limit(ihdr: &[u8]) -> usize {
    let width = u64::from(u32::from_be_bytes([ihdr[0], ihdr[1], ihdr[2], ihdr[3]]));
    let height = u64::from(u32::from_be_bytes([ihdr[4], ihdr[5], ihdr[6], ihdr[7]]));
    let depth = u64::from(ihdr[8]);
    let channels = match ihdr[9] {
        0 | 3 => 1,
        4 => 2,
        2 => 3,
        _ => 4,
    };
    let row = (width * channels * depth).div_ceil(8) + 1;
    let total = row
        .saturating_mul(height)
        .saturating_mul(2)
        .saturating_add(1024);
    usize::try_from(total.min(MAX_INFLATED)).unwrap_or(usize::MAX)
}

/// `bytes` as a smaller PNG with the same pixels, or `None` when that is not possible.
fn rewrite_lossless(bytes: &[u8]) -> Option<Vec<u8>> {
    let chunks = parse_chunks(bytes)?;
    let limit = inflated_limit(chunks.first()?.data);

    let mut idat = Vec::new();
    let mut idat_seen = false;
    let mut idat_ended = false;
    for chunk in &chunks {
        if chunk.kind == *b"IDAT" {
            if idat_ended {
                return None; // IDAT chunks must be consecutive
            }
            idat_seen = true;
            idat.extend_from_slice(chunk.data);
        } else if idat_seen {
            idat_ended = true;
        }
    }
    if !idat_seen {
        return None;
    }
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&idat, limit).ok()?;
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(&raw, MAX_LEVEL);

    let mut out = PNG_SIGNATURE.to_vec();
    let mut idat_written = false;
    for chunk in &chunks {
        if chunk.kind == *b"IDAT" {
            if !idat_written {
                push_chunk(&mut out, b"IDAT", &packed);
                idat_written = true;
            }
        } else if !DROPPED_CHUNKS.contains(&&chunk.kind) {
            push_chunk(&mut out, &chunk.kind, chunk.data);
        }
    }
    (out.len() < bytes.len()).then_some(out)
}

/// The PNG `bytes` rewritten without its non-visual chunks and with maximal zlib compression;
/// `bytes` itself when it is not a PNG this module can read or the result is not smaller.
#[must_use]
pub fn optimize_png_lossless(bytes: &[u8]) -> Vec<u8> {
    rewrite_lossless(bytes).unwrap_or_else(|| bytes.to_vec())
}

// ---------------------------------------------------------------------------------------------
// Lossy quantization
// ---------------------------------------------------------------------------------------------

/// An 8-bit indexed PNG: `palette` entries are RGBA, `indices` hold `width * height` bytes.
/// Entries are put in ascending alpha so that `tRNS` stays as short as possible, and `tRNS` is
/// left out when every entry is opaque.
fn encode_indexed(width: u32, height: u32, palette: &[[u8; 4]], indices: &[u8]) -> Vec<u8> {
    let mut order: Vec<usize> = (0..palette.len()).collect();
    order.sort_by_key(|&entry| palette[entry][3]);
    let mut remap = vec![0u8; palette.len()];
    for (new, &old) in order.iter().enumerate() {
        remap[old] = u8::try_from(new).unwrap_or(u8::MAX);
    }

    let mut plte = Vec::with_capacity(palette.len() * 3);
    let mut trns = Vec::new();
    for &entry in &order {
        plte.extend_from_slice(&palette[entry][..3]);
        trns.push(palette[entry][3]);
    }
    while trns.last() == Some(&255) {
        trns.pop();
    }

    let columns = usize::try_from(width).unwrap_or(0).max(1);
    let mut raw = Vec::with_capacity(indices.len() + indices.len() / columns + 1);
    for row in indices.chunks(columns) {
        raw.push(0); // filter type 0: None
        raw.extend(row.iter().map(|&index| remap[usize::from(index)]));
    }

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 3, 0, 0, 0]);
    let mut out = PNG_SIGNATURE.to_vec();
    push_chunk(&mut out, b"IHDR", &ihdr);
    push_chunk(&mut out, b"PLTE", &plte);
    if !trns.is_empty() {
        push_chunk(&mut out, b"tRNS", &trns);
    }
    push_chunk(
        &mut out,
        b"IDAT",
        &miniz_oxide::deflate::compress_to_vec_zlib(&raw, MAX_LEVEL),
    );
    push_chunk(&mut out, b"IEND", &[]);
    out
}

/// The `NeuQuant` sampling interval for an image of `pixels` pixels: every pixel for small images,
/// fewer for big ones to bound the time.
fn sample_interval(pixels: usize) -> i32 {
    match pixels {
        0..=65_536 => 1,
        65_537..=1_048_576 => 4,
        _ => 10,
    }
}

/// `bytes` as an indexed PNG of at most 256 colors; `None` when it cannot be decoded.
///
/// An image that already has at most 256 distinct colors keeps them exactly. Fully transparent
/// pixels are all made the same color (they cannot be seen).
fn quantize(bytes: &[u8]) -> Option<Vec<u8>> {
    let decoded = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).ok()?;
    let rgba = decoded.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let pixels: Vec<[u8; 4]> = rgba
        .pixels()
        .map(|pixel| if pixel.0[3] == 0 { [0; 4] } else { pixel.0 })
        .collect();

    // Exact palette when the image has few enough colors.
    let mut exact: HashMap<[u8; 4], u8> = HashMap::new();
    let mut palette: Vec<[u8; 4]> = Vec::new();
    for pixel in &pixels {
        if !exact.contains_key(pixel) {
            let Ok(next) = u8::try_from(palette.len()) else {
                exact.clear();
                palette.clear();
                break;
            };
            exact.insert(*pixel, next);
            palette.push(*pixel);
        }
    }
    if !palette.is_empty() {
        let indices: Vec<u8> = pixels.iter().map(|pixel| exact[pixel]).collect();
        return Some(encode_indexed(width, height, &palette, &indices));
    }

    let flat: Vec<u8> = pixels.iter().flatten().copied().collect();
    let quantizer = NeuQuant::new(sample_interval(pixels.len()), 256, &flat);
    let colors = quantizer.color_map_rgba();
    let (entries, _) = colors.as_chunks::<4>();
    let palette: Vec<[u8; 4]> = entries.to_vec();
    if palette.is_empty() || palette.len() > 256 {
        return None;
    }
    let mut cache: HashMap<[u8; 4], u8> = HashMap::new();
    let indices: Vec<u8> = pixels
        .iter()
        .map(|pixel| {
            *cache
                .entry(*pixel)
                .or_insert_with(|| u8::try_from(quantizer.index_of(pixel)).unwrap_or(0))
        })
        .collect();
    Some(encode_indexed(width, height, &palette, &indices))
}

/// Whether the `Data`-relative `rel_path` is inside a folder of tile sheets. Separators may be
/// `/` or `\`, case is ignored, and a leading `Data/` is skipped.
fn is_exact_path(rel_path: &str) -> bool {
    let lower = rel_path.replace('\\', "/").to_ascii_lowercase();
    let trimmed = lower.trim_start_matches(['/', '.']);
    let relative = trimmed.strip_prefix("data/").unwrap_or(trimmed);
    EXACT_FOLDERS
        .iter()
        .any(|folder| relative.starts_with(folder))
}

// ---------------------------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------------------------

/// The PNG `bytes` of the file `rel_path` (relative to `Data/`, or starting with `Data/`)
/// optimized for `profile`; `bytes` itself when nothing smaller can be made.
///
/// [`CompressProfile::Lossy`] quantizes unless `rel_path` is below `MapChip/` or `TileSet/`,
/// where it does what [`CompressProfile::Lossless`] does.
#[must_use]
pub fn optimize_png(rel_path: &str, bytes: &[u8], profile: CompressProfile) -> Vec<u8> {
    match profile {
        CompressProfile::None => bytes.to_vec(),
        CompressProfile::Lossless | CompressProfile::Balanced => optimize_png_lossless(bytes),
        CompressProfile::Lossy => {
            if parse_chunks(bytes).is_none() {
                return bytes.to_vec(); // not a clean PNG: not worth a decoder's guess
            }
            let lossless = optimize_png_lossless(bytes);
            if is_exact_path(rel_path) {
                return lossless;
            }
            match quantize(bytes) {
                Some(indexed) if indexed.len() < lossless.len() => indexed,
                _ => lossless,
            }
        }
    }
}

/// The content of any asset: [`optimize_png`] for a `.png` file name, else `bytes` unchanged.
#[must_use]
pub fn optimize_asset_bytes(rel_path: &str, bytes: &[u8], profile: CompressProfile) -> Vec<u8> {
    if has_extension(rel_path, "png") {
        optimize_png(rel_path, bytes, profile)
    } else {
        bytes.to_vec()
    }
}

fn has_extension(name: &str, extension: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|found| found.eq_ignore_ascii_case(extension))
}

// ---------------------------------------------------------------------------------------------
// Folders on disk
// ---------------------------------------------------------------------------------------------

/// The `ffmpeg` program in the folders of `path_var` (a `PATH` value), if any.
fn find_ffmpeg(path_var: Option<&OsStr>) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["ffmpeg.exe", "ffmpeg.cmd", "ffmpeg.bat"]
    } else {
        &["ffmpeg"]
    };
    std::env::split_paths(path_var?)
        .flat_map(|folder| names.iter().map(move |name| folder.join(name)))
        .find(|candidate| candidate.is_file())
}

/// Whether a RIFF/WAVE file carries loop or cue points, which a remux would drop.
fn wav_has_markers(bytes: &[u8]) -> bool {
    bytes
        .windows(4)
        .any(|window| window == b"smpl" || window == b"cue ")
}

/// Remuxes the audio file `path` through `ffmpeg` without re-encoding (same streams and tags,
/// no padding or extra metadata) and replaces it when that is smaller. Returns the bytes saved;
/// any failure leaves the file as it was.
fn remux_audio(ffmpeg: &Path, path: &Path, original: u64) -> u64 {
    let Some(name) = path.file_name().and_then(OsStr::to_str) else {
        return 0;
    };
    let extension = path
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let temp = path.with_file_name(format!("{name}.ewopt.{extension}"));
    let status = Command::new(ffmpeg)
        .args(["-nostdin", "-v", "error", "-y", "-i"])
        .arg(path)
        .args(["-map", "0:a", "-map_metadata", "0", "-c", "copy"])
        .args(["-fflags", "+bitexact"])
        .arg(&temp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let saved = match (status, fs::metadata(&temp)) {
        (Ok(status), Ok(meta)) if status.success() && meta.len() > 0 && meta.len() < original => {
            match fs::rename(&temp, path) {
                Ok(()) => original - meta.len(),
                Err(_) => 0,
            }
        }
        _ => 0,
    };
    let _ = fs::remove_file(&temp);
    saved
}

/// Every regular file below `folder` (symbolic links are not followed), sorted.
fn walk_files(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(current) = pending.pop() {
        let entries = fs::read_dir(&current).map_err(|source| PackError::io(&current, source))?;
        for entry in entries {
            let entry = entry.map_err(|source| PackError::io(&current, source))?;
            let kind = entry
                .file_type()
                .map_err(|source| PackError::io(&entry.path(), source))?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    Ok(files)
}

/// The path of `file` below `folder`, `/`-separated.
fn relative_name(folder: &Path, file: &Path) -> String {
    file.strip_prefix(folder)
        .unwrap_or(file)
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn optimize_data_dir_with(
    data_dir: &Path,
    profile: CompressProfile,
    ffmpeg: Option<&Path>,
) -> Result<CompressReport> {
    let mut report = CompressReport::default();
    if profile == CompressProfile::None {
        return Ok(report);
    }
    let ffmpeg = ffmpeg.filter(|_| profile == CompressProfile::Balanced);
    for file in walk_files(data_dir)? {
        let name = relative_name(data_dir, &file);
        if has_extension(&name, "png") {
            report.pngs_checked += 1;
            let original = fs::read(&file).map_err(|source| PackError::io(&file, source))?;
            let optimized = optimize_png(&name, &original, profile);
            if optimized.len() < original.len() {
                fs::write(&file, &optimized).map_err(|source| PackError::io(&file, source))?;
                report.pngs_optimized += 1;
                report.bytes_saved += (original.len() - optimized.len()) as u64;
            }
        } else if let Some(ffmpeg) = ffmpeg
            && (has_extension(&name, "ogg") || has_extension(&name, "wav"))
        {
            let Ok(meta) = fs::metadata(&file) else {
                continue;
            };
            if has_extension(&name, "wav") && fs::read(&file).is_ok_and(|b| wav_has_markers(&b)) {
                continue;
            }
            let saved = remux_audio(ffmpeg, &file, meta.len());
            if saved > 0 {
                report.audio_optimized += 1;
                report.bytes_saved += saved;
            }
        }
    }
    Ok(report)
}

/// Optimizes the files of the folder `data_dir` in place for `profile`: the PNGs as
/// [`optimize_png`] does (a file is only rewritten when the result is smaller) and, for
/// [`CompressProfile::Balanced`] with `ffmpeg` on `PATH`, `.ogg` and `.wav` files by a lossless
/// remux. A missing `ffmpeg` skips the audio without an error.
///
/// # Errors
/// I/O errors reading the folder or writing a file.
pub fn optimize_data_dir(data_dir: &Path, profile: CompressProfile) -> Result<CompressReport> {
    let ffmpeg = (profile == CompressProfile::Balanced)
        .then(|| find_ffmpeg(std::env::var_os("PATH").as_deref()))
        .flatten();
    optimize_data_dir_with(data_dir, profile, ffmpeg.as_deref())
}

#[cfg(test)]
pub(crate) mod fixture {
    use std::fs;
    use std::path::Path;

    use super::{PNG_SIGNATURE, push_chunk};

    /// Adds `Data/MapChip/Tiles.png` and `Data/Pic/Face.png` (both [`noisy_png`]) to the game
    /// folder `root`.
    pub(crate) fn add_pngs(root: &Path) {
        for name in ["MapChip/Tiles.png", "Pic/Face.png"] {
            let path = root.join("Data").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, noisy_png()).unwrap();
        }
    }

    /// The color type byte of the `IHDR` of `png`.
    pub(crate) fn color_type(png: &[u8]) -> u8 {
        png[25]
    }

    /// A 128 x 128 RGBA PNG with far more than 256 colors and some translucent pixels, its pixel
    /// data stored without compression and with a `tEXt` and a `pHYs` chunk.
    pub(crate) fn noisy_png() -> Vec<u8> {
        let (width, height) = (128u32, 128u32);
        let mut raw = Vec::new();
        for y in 0..height {
            raw.push(0);
            for x in 0..width {
                let alpha = if x < 16 { 128 } else { 255 };
                raw.extend_from_slice(&[
                    u8::try_from(x * 2).unwrap(),
                    u8::try_from(y * 2).unwrap(),
                    u8::try_from((x * y) % 251).unwrap(),
                    alpha,
                ]);
            }
        }
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut out = PNG_SIGNATURE.to_vec();
        push_chunk(&mut out, b"IHDR", &ihdr);
        push_chunk(&mut out, b"tEXt", b"Comment\0made by a test");
        push_chunk(&mut out, b"pHYs", &[0, 0, 0x0b, 0x13, 0, 0, 0x0b, 0x13, 1]);
        // Stored deflate blocks: a valid zlib stream that is as large as the pixels.
        push_chunk(
            &mut out,
            b"IDAT",
            &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 0),
        );
        push_chunk(&mut out, b"IEND", &[]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::noisy_png;
    use super::*;

    fn pixels(png: &[u8]) -> image::RgbaImage {
        image::load_from_memory(png).unwrap().to_rgba8()
    }

    fn kinds(png: &[u8]) -> Vec<String> {
        parse_chunks(png)
            .unwrap()
            .iter()
            .map(|chunk| String::from_utf8_lossy(&chunk.kind).into_owned())
            .collect()
    }

    fn chunk_data(png: &[u8], kind: &[u8; 4]) -> Option<Vec<u8>> {
        parse_chunks(png)?
            .iter()
            .find(|chunk| chunk.kind == *kind)
            .map(|chunk| chunk.data.to_vec())
    }

    #[test]
    fn lossless_shrinks_a_stored_png_without_changing_a_pixel() {
        let original = noisy_png();
        assert_eq!(kinds(&original), ["IHDR", "tEXt", "pHYs", "IDAT", "IEND"]);
        let better = optimize_png("Pic/a.png", &original, CompressProfile::Lossless);
        assert!(
            better.len() < original.len(),
            "{} !< {}",
            better.len(),
            original.len()
        );
        assert_eq!(kinds(&better), ["IHDR", "IDAT", "IEND"]);
        assert_eq!(pixels(&better), pixels(&original));
        // An already optimal file is kept as it is.
        assert_eq!(optimize_png_lossless(&better), better);
        assert_eq!(
            optimize_png("a.png", &better, CompressProfile::Balanced),
            better
        );
    }

    #[test]
    fn lossless_keeps_color_chunks_and_joins_split_idat_chunks() {
        let original = noisy_png();
        let chunks = parse_chunks(&original).unwrap();
        let idat = chunks.iter().find(|c| c.kind == *b"IDAT").unwrap().data;
        let (first, second) = idat.split_at(idat.len() / 2);
        let mut out = PNG_SIGNATURE.to_vec();
        push_chunk(&mut out, b"IHDR", chunks[0].data);
        push_chunk(&mut out, b"gAMA", &[0, 1, 0x86, 0xa0]);
        push_chunk(&mut out, b"sRGB", &[0]);
        push_chunk(&mut out, b"tIME", &[7, 0xe9, 1, 2, 3, 4, 5]);
        push_chunk(&mut out, b"IDAT", first);
        push_chunk(&mut out, b"IDAT", second);
        push_chunk(&mut out, b"IEND", &[]);
        let better = optimize_png_lossless(&out);
        assert_eq!(kinds(&better), ["IHDR", "gAMA", "sRGB", "IDAT", "IEND"]);
        assert_eq!(pixels(&better), pixels(&original));
    }

    #[test]
    fn lossy_quantizes_to_an_indexed_png_smaller_than_lossless() {
        let original = noisy_png();
        let lossless = optimize_png("Pic/a.png", &original, CompressProfile::Lossless);
        let lossy = optimize_png("Data/Pic/a.png", &original, CompressProfile::Lossy);
        assert!(
            lossy.len() < lossless.len(),
            "{} !< {}",
            lossy.len(),
            lossless.len()
        );
        let ihdr = chunk_data(&lossy, b"IHDR").unwrap();
        assert_eq!((ihdr[8], ihdr[9]), (8, 3), "8-bit indexed");
        let palette = chunk_data(&lossy, b"PLTE").unwrap();
        assert!(palette.len().is_multiple_of(3) && palette.len() / 3 <= 256);
        assert!(
            chunk_data(&lossy, b"tRNS").is_some(),
            "translucent pixels keep alpha"
        );
        let (before, after) = (pixels(&original), pixels(&lossy));
        assert_eq!(before.dimensions(), after.dimensions());
        // Opaque and translucent areas stay that way.
        assert_eq!(after.get_pixel(3, 5).0[3], before.get_pixel(3, 5).0[3]);
        assert_eq!(after.get_pixel(100, 5).0[3], 255);
    }

    #[test]
    fn lossy_keeps_the_exact_colors_of_a_small_palette() {
        let mut image = image::RgbaImage::new(40, 30);
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            *pixel = match (x * 7 + y * y * 13 + x * y) % 11 % 3 {
                0 => image::Rgba([200, 10, 10, 255]),
                1 => image::Rgba([10, 200, 10, 255]),
                _ => image::Rgba([0, 0, 0, 0]),
            };
        }
        let mut raw = Vec::new();
        for row in image.rows() {
            raw.push(0);
            for pixel in row {
                raw.extend_from_slice(&pixel.0);
            }
        }
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&40u32.to_be_bytes());
        ihdr.extend_from_slice(&30u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut png = PNG_SIGNATURE.to_vec();
        push_chunk(&mut png, b"IHDR", &ihdr);
        push_chunk(
            &mut png,
            b"IDAT",
            &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 0),
        );
        push_chunk(&mut png, b"IEND", &[]);
        let lossy = optimize_png("Pic/small.png", &png, CompressProfile::Lossy);
        assert_eq!(chunk_data(&lossy, b"IHDR").unwrap()[9], 3);
        assert_eq!(pixels(&lossy), image);
    }

    #[test]
    fn tile_sheets_stay_pixel_exact_whatever_the_spelling() {
        let original = noisy_png();
        let lossless = optimize_png("x.png", &original, CompressProfile::Lossless);
        for path in [
            "MapChip/Tiles.png",
            "TileSet/Town.png",
            "Data/MapChip/sub/Tiles.png",
            "mapchip\\Tiles.png",
            "DATA/TILESET/Town.png",
            "./tileset/a.png",
        ] {
            let kept = optimize_png(path, &original, CompressProfile::Lossy);
            assert_eq!(kept, lossless, "{path}");
            assert_eq!(chunk_data(&kept, b"IHDR").unwrap()[9], 6, "{path}");
            assert_eq!(pixels(&kept), pixels(&original), "{path}");
        }
        // Folders that merely resemble the names are quantized.
        for path in ["MapChips/a.png", "Pic/MapChip/a.png", "TileSets/a.png"] {
            let lossy = optimize_png(path, &original, CompressProfile::Lossy);
            assert_eq!(chunk_data(&lossy, b"IHDR").unwrap()[9], 3, "{path}");
        }
    }

    #[test]
    fn none_changes_nothing_and_other_files_are_left_alone() {
        let original = noisy_png();
        assert_eq!(
            optimize_png("a.png", &original, CompressProfile::None),
            original
        );
        assert_eq!(CompressProfile::default(), CompressProfile::None);
        for profile in [
            CompressProfile::None,
            CompressProfile::Lossless,
            CompressProfile::Balanced,
            CompressProfile::Lossy,
        ] {
            assert_eq!(
                optimize_asset_bytes("Data/a.dat", b"data", profile),
                b"data"
            );
            assert_eq!(optimize_asset_bytes("a.mps", &original, profile), original);
        }
        assert!(
            optimize_asset_bytes("A.PNG", &original, CompressProfile::Lossless).len()
                < original.len()
        );
    }

    #[test]
    fn corrupt_pngs_come_back_unchanged() {
        let good = noisy_png();
        let mut bad_crc = good.clone();
        let last_idat_byte = good.len() - 12 - 5;
        bad_crc[last_idat_byte] ^= 0xff;
        let mut not_zlib = PNG_SIGNATURE.to_vec();
        push_chunk(&mut not_zlib, b"IHDR", &good[16..29]);
        push_chunk(&mut not_zlib, b"IDAT", b"this is not a zlib stream at all");
        push_chunk(&mut not_zlib, b"IEND", &[]);
        let mut no_idat = PNG_SIGNATURE.to_vec();
        push_chunk(&mut no_idat, b"IHDR", &good[16..29]);
        push_chunk(&mut no_idat, b"IEND", &[]);
        let samples: Vec<Vec<u8>> = vec![
            Vec::new(),
            b"not a png".to_vec(),
            PNG_SIGNATURE.to_vec(),
            good[..good.len() / 2].to_vec(),
            good[..good.len() - 1].to_vec(),
            bad_crc,
            not_zlib,
            no_idat,
            vec![0xff; 1000],
        ];
        for profile in [
            CompressProfile::None,
            CompressProfile::Lossless,
            CompressProfile::Balanced,
            CompressProfile::Lossy,
        ] {
            for sample in &samples {
                assert_eq!(&optimize_png("Pic/a.png", sample, profile), sample);
                assert_eq!(&optimize_asset_bytes("Pic/a.png", sample, profile), sample);
            }
        }
    }

    #[test]
    fn a_data_folder_is_optimized_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        fs::create_dir_all(data.join("MapChip")).unwrap();
        fs::create_dir_all(data.join("Pic")).unwrap();
        let original = noisy_png();
        fs::write(data.join("MapChip/Tiles.png"), &original).unwrap();
        fs::write(data.join("Pic/Face.png"), &original).unwrap();
        fs::write(data.join("Pic/broken.png"), b"junk").unwrap();
        fs::write(data.join("Pic/Face.PNG.bak"), &original).unwrap();
        fs::write(data.join("Game.dat"), b"dat").unwrap();

        let none = optimize_data_dir(data, CompressProfile::None).unwrap();
        assert_eq!(none, CompressReport::default());
        assert_eq!(fs::read(data.join("Pic/Face.png")).unwrap(), original);

        let report = optimize_data_dir(data, CompressProfile::Lossy).unwrap();
        assert_eq!(report.pngs_checked, 3);
        assert_eq!(report.pngs_optimized, 2);
        assert_eq!(report.audio_optimized, 0);
        let tiles = fs::read(data.join("MapChip/Tiles.png")).unwrap();
        let face = fs::read(data.join("Pic/Face.png")).unwrap();
        assert_eq!(pixels(&tiles), pixels(&original));
        assert_eq!(chunk_data(&tiles, b"IHDR").unwrap()[9], 6);
        assert_eq!(chunk_data(&face, b"IHDR").unwrap()[9], 3);
        assert_eq!(
            report.bytes_saved,
            (original.len() - tiles.len() + original.len() - face.len()) as u64
        );
        assert_eq!(fs::read(data.join("Pic/broken.png")).unwrap(), b"junk");
        assert_eq!(fs::read(data.join("Game.dat")).unwrap(), b"dat");
        assert_eq!(fs::read(data.join("Pic/Face.PNG.bak")).unwrap(), original);

        // A second run finds nothing more to save in the lossless files.
        let again = optimize_data_dir(data, CompressProfile::Lossless).unwrap();
        assert_eq!(again.pngs_optimized, 0);
        assert_eq!(again.bytes_saved, 0);
    }

    #[test]
    fn a_missing_data_folder_is_an_io_error_but_a_missing_ffmpeg_is_not() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            optimize_data_dir(&dir.path().join("none"), CompressProfile::Lossless),
            Err(PackError::Io { .. })
        ));
        let empty = std::env::join_paths([dir.path()]).unwrap();
        assert_eq!(find_ffmpeg(Some(&empty)), None);
        assert_eq!(find_ffmpeg(None), None);
        fs::write(dir.path().join("a.ogg"), b"OggS").unwrap();
        let report = optimize_data_dir_with(dir.path(), CompressProfile::Balanced, None).unwrap();
        assert_eq!(report, CompressReport::default());
    }

    #[test]
    fn wav_files_with_loop_points_are_recognized() {
        assert!(wav_has_markers(b"RIFF....WAVEfmt smpl...."));
        assert!(wav_has_markers(b"RIFF....WAVEcue ...."));
        assert!(!wav_has_markers(b"RIFF....WAVEfmt data...."));
    }

    #[cfg(unix)]
    #[test]
    fn audio_is_replaced_only_by_a_smaller_ffmpeg_output() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let tools = dir.path().join("bin");
        let data = dir.path().join("Data");
        fs::create_dir_all(&tools).unwrap();
        fs::create_dir_all(&data).unwrap();
        // A stand-in for ffmpeg: its output (the last argument) is the first 4 bytes of the input
        // (the argument after -i), or 100 bytes more than it when the input starts with "BIG".
        let script = "#!/bin/sh\nwhile [ \"$1\" != \"-i\" ]; do shift; done\ninput=\"$2\"\nfor last; do :; done\nif head -c 3 \"$input\" | grep -q BIG; then cat \"$input\" > \"$last\"; head -c 100 \"$input\" >> \"$last\"; else head -c 4 \"$input\" > \"$last\"; fi\n";
        let ffmpeg = tools.join("ffmpeg");
        fs::write(&ffmpeg, script).unwrap();
        fs::set_permissions(&ffmpeg, fs::Permissions::from_mode(0o755)).unwrap();
        let small: &[u8] = b"OggS-------------------";
        let big: &[u8] = b"BIG--------------------";
        let looped: &[u8] = b"RIFF....WAVEsmpl-------";
        let tone: &[u8] = b"RIFF....WAVEdata-------";
        let midi: &[u8] = b"MThd-------------------";
        for (name, bytes) in [
            ("small.ogg", small),
            ("big.ogg", big),
            ("loop.wav", looped),
            ("tone.wav", tone),
            ("song.mid", midi),
        ] {
            fs::write(data.join(name), bytes).unwrap();
        }

        let report =
            optimize_data_dir_with(&data, CompressProfile::Balanced, Some(&ffmpeg)).unwrap();
        assert_eq!(report.audio_optimized, 2);
        assert_eq!(fs::read(data.join("small.ogg")).unwrap(), b"OggS");
        assert_eq!(fs::read(data.join("tone.wav")).unwrap(), b"RIFF");
        assert_eq!(fs::read(data.join("big.ogg")).unwrap(), big);
        assert_eq!(fs::read(data.join("loop.wav")).unwrap(), looped);
        assert_eq!(fs::read(data.join("song.mid")).unwrap(), midi);
        assert_eq!(
            report.bytes_saved,
            (small.len() - 4 + tone.len() - 4) as u64
        );
        let names = walk_files(&data).unwrap();
        assert!(
            names
                .iter()
                .all(|path| !path.to_string_lossy().contains("ewopt"))
        );
        // Other profiles never run ffmpeg.
        fs::write(data.join("again.ogg"), small).unwrap();
        let lossless =
            optimize_data_dir_with(&data, CompressProfile::Lossless, Some(&ffmpeg)).unwrap();
        assert_eq!(lossless.audio_optimized, 0);
        assert_eq!(fs::read(data.join("again.ogg")).unwrap(), small);
    }
}
