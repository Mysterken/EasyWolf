//! Pixel diffing against native `Game.exe` goldens, shared by `audit_v200`
//! and `golden_compare`: the similarity score of a checkpoint, the plain diff and the image helpers.

pub mod gpu_parity;

use std::path::Path;

use wolf_render::FrameBuffer;

/// The Windows host the native goldens were captured on when they say nothing else: an English one
/// (code page 1252, the desktop). Every tool that scores the engine against goldens runs on it
/// ([`use_golden_host`]) unless the golden carries a host stamp ([`resolve_golden_host`]); the
/// engine's own default is Japanese, which is what a player's machine is assumed to be.
pub const GOLDEN_HOST_LOCALE: wolf_core::HostLocale = wolf_core::HostLocale::English;

/// The file a capture writes beside a native run: the code page and locale of the host that
/// recorded it (`host_stamp.json`).
pub const HOST_STAMP_FILE: &str = "host_stamp.json";

/// Makes `host` the machine the goldens came from ([`GOLDEN_HOST_LOCALE`]). Call it before the
/// fonts are loaded.
pub fn use_golden_host(host: &mut wolf_host::EngineHost) {
    host.set_host_locale(GOLDEN_HOST_LOCALE);
}

/// Where a golden's host locale came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostSource {
    /// The golden has no readable host stamp: [`GOLDEN_HOST_LOCALE`].
    Default,
    /// The stamp's ANSI code page, read from this file.
    Stamp { acp: u32, path: std::path::PathBuf },
    /// Asked for on the command line (`--host-locale`).
    Override,
}

/// The host locale a golden is replayed under, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoldenHost {
    /// The locale the engine runs as.
    pub locale: wolf_core::HostLocale,
    /// Where it came from.
    pub source: HostSource,
}

impl GoldenHost {
    /// One line for the tool's output.
    pub fn describe(&self) -> String {
        let name = self.locale.name();
        match &self.source {
            HostSource::Default => format!("host locale {name} (no host stamp: default)"),
            HostSource::Stamp { acp, path } => {
                format!("host locale {name} (ACP {acp} from {})", path.display())
            }
            HostSource::Override => format!("host locale {name} (--host-locale)"),
        }
    }
}

/// The locale of a host whose ANSI code page is `acp`: 932 is Japanese, 1252 English, any other
/// one has no emulation.
pub fn locale_for_acp(acp: u32) -> Option<wolf_core::HostLocale> {
    match acp {
        932 => Some(wolf_core::HostLocale::Japanese),
        1252 => Some(wolf_core::HostLocale::English),
        _ => None,
    }
}

/// The ANSI code page of the first host stamp found in `dirs`, with its file. A stamp that does not
/// parse, or has no code page, is passed over.
pub fn read_host_stamp(dirs: &[std::path::PathBuf]) -> Option<(u32, std::path::PathBuf)> {
    dirs.iter().find_map(|dir| {
        let path = dir.join(HOST_STAMP_FILE);
        let text = std::fs::read_to_string(&path).ok()?;
        let value: serde_json::Value =
            serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        let acp = u32::try_from(value.get("acp")?.as_u64()?).ok()?;
        Some((acp, path))
    })
}

/// The host locale of a golden: `requested` when given, else the one its host stamp in `dirs`
/// names, else [`GOLDEN_HOST_LOCALE`] (a golden captured before stamps, or on an unknown code page).
pub fn resolve_golden_host(
    requested: Option<wolf_core::HostLocale>,
    dirs: &[std::path::PathBuf],
) -> GoldenHost {
    if let Some(locale) = requested {
        return GoldenHost {
            locale,
            source: HostSource::Override,
        };
    }
    match read_host_stamp(dirs).and_then(|(acp, path)| Some((locale_for_acp(acp)?, acp, path))) {
        Some((locale, acp, path)) => GoldenHost {
            locale,
            source: HostSource::Stamp { acp, path },
        },
        None => GoldenHost {
            locale: GOLDEN_HOST_LOCALE,
            source: HostSource::Default,
        },
    }
}

/// The per-channel difference below which two pixels count as equal:
/// Direct3D 9 rasterization rounds a blend by one or two levels off the
/// software blend.
pub const CHANNEL_TOLERANCE: u8 = 2;

/// Side of the aligned blocks the font allowance judges.
pub const BLOCK: u32 = 4;

/// The most a block's mean colour may differ from the native block's, per channel,
/// for its differing pixels to be forgiven.
pub const BLOCK_TOLERANCE: u32 = 12;

/// The similarity a checkpoint passes at, in tenths of a percent (98.0 %).
pub const PASS_THRESHOLD_TENTHS: u64 = 980;

/// A checkpoint is inconclusive when fewer than this share of its frame (1 in 2) is judged.
pub const MIN_JUDGED_DENOMINATOR: u64 = 2;

/// The most two aspect ratios may differ, relative to the native one, for frames of different
/// sizes to be compared resampled.
pub const ASPECT_TOLERANCE: f64 = 0.01;

/// The size a `native` and an `engine` frame are compared at: the smaller of the two, so neither
/// is enlarged. `None` when their aspect ratios differ by more than [`ASPECT_TOLERANCE`].
#[must_use]
pub fn common_size(native: (u32, u32), engine: (u32, u32)) -> Option<(u32, u32)> {
    if native == engine {
        return Some(native);
    }
    let aspect = |(w, h): (u32, u32)| (w > 0 && h > 0).then(|| f64::from(w) / f64::from(h));
    let (a, b) = (aspect(native)?, aspect(engine)?);
    ((a - b).abs() <= a * ASPECT_TOLERANCE).then(|| {
        let area = |(w, h): (u32, u32)| u64::from(w) * u64::from(h);
        if area(native) < area(engine) {
            native
        } else {
            engine
        }
    })
}

/// `image` at `size`, as the game's presentation filter scales a frame: bilinear games (the
/// picture draw mode setting, byte 18 of Game.dat) with a triangle kernel widened by the scale
/// factor (a weighted area average when shrinking), the others by the source pixel under each
/// destination pixel's centre. An image of that size is returned as it is.
#[must_use]
pub fn resample(image: &image::RgbaImage, size: (u32, u32), bilinear: bool) -> image::RgbaImage {
    if image.dimensions() == size {
        return image.clone();
    }
    if bilinear {
        return image::imageops::resize(
            image,
            size.0,
            size.1,
            image::imageops::FilterType::Triangle,
        );
    }
    let (width, height) = image.dimensions();
    let source = |at: u32, from: u32, to: u32| {
        u32::try_from(
            (u64::from(2 * at + 1) * u64::from(from) / u64::from(2 * to)).min(u64::from(from - 1)),
        )
        .unwrap_or(0)
    };
    image::RgbaImage::from_fn(size.0, size.1, |x, y| {
        *image.get_pixel(source(x, width, size.0), source(y, height, size.1))
    })
}

/// Mask colours: native runs disagree (blue), forgiven by the font allowance (amber), miss (red).
pub const VOLATILE_COLOR: [u8; 4] = [40, 90, 255, 255];
pub const FORGIVEN_COLOR: [u8; 4] = [255, 160, 0, 255];
pub const MISS_COLOR: [u8; 4] = [255, 0, 0, 255];
/// The class mask's palette, by index: unchanged (transparent), differs, forgiven, volatile.
pub const CLASS_PALETTE: [[u8; 4]; 4] = [[0, 0, 0, 0], MISS_COLOR, FORGIVEN_COLOR, VOLATILE_COLOR];

/// What a checkpoint shows, as a label only: the verdict ignores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneClass {
    /// Nothing animates: room geometry and standing actors.
    Static,
    /// A message window.
    Text,
    /// Ambient light auras that cycle their opacity.
    Light,
    /// Floating particles or a scrolling backdrop.
    Particles,
}

impl SceneClass {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "static" => Self::Static,
            "text" => Self::Text,
            "light" => Self::Light,
            "particles" => Self::Particles,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Text => "text",
            Self::Light => "light",
            Self::Particles => "particles",
        }
    }
}

/// How a scored checkpoint ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
    /// Too little of the frame could be judged.
    Inconclusive,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Inconclusive => "inconclusive",
        }
    }
}

/// The similarity of an engine frame to a golden.
#[derive(Debug, Clone, PartialEq)]
pub struct Score {
    /// Pixels in the frame.
    pub total: usize,
    /// Pixels where a repeat native capture differs from the golden: not judged.
    pub volatile: usize,
    /// Differing judged pixels, before the font allowance.
    pub exact_misses: usize,
    /// Differing judged pixels the font allowance forgives.
    pub forgiven: usize,
    /// Differing judged pixels that stay.
    pub misses: usize,
    /// 100 x (1 - misses / judged).
    pub similarity: f64,
    /// The same without the font allowance.
    pub exact_similarity: f64,
    /// The judged share of the frame, in percent.
    pub judged_percent: f64,
    pub verdict: Verdict,
}

impl Score {
    pub fn judged(&self) -> usize {
        self.total - self.volatile
    }
}

/// The pixels where any of the native `runs` differs from `golden` (true = volatile, not judged),
/// row by row. Runs of another size than the golden are ignored.
pub fn volatile_mask(golden: &image::RgbaImage, runs: &[image::RgbaImage]) -> Vec<bool> {
    let (width, height) = golden.dimensions();
    let runs: Vec<_> = runs
        .iter()
        .filter(|run| run.dimensions() == golden.dimensions())
        .collect();
    let mut volatile = vec![false; (width as usize) * (height as usize)];
    for (x, y, native) in golden.enumerate_pixels() {
        volatile[(y as usize) * (width as usize) + x as usize] = runs
            .iter()
            .any(|run| pixel_differs(run.get_pixel(x, y), native));
    }
    volatile
}

/// Scores `engine` against `golden`, leaving out the pixels where any of the native `runs`
/// differs from the golden. Also returns the diff mask: the golden dimmed, volatile pixels
/// blue, forgiven ones amber, misses red. `Err` when the engine frame and the golden differ
/// in size (runs of another size are ignored).
pub fn score(
    engine: &image::RgbaImage,
    golden: &image::RgbaImage,
    runs: &[image::RgbaImage],
) -> Result<(Score, image::RgbaImage), String> {
    score_with(engine, golden, &volatile_mask(golden, runs))
}

/// [`score`] with the volatile pixels given (`volatile_mask`): a burst scores many native frames
/// against the one mask measured on the checkpoint's repeat captures.
pub fn score_with(
    engine: &image::RgbaImage,
    golden: &image::RgbaImage,
    volatile: &[bool],
) -> Result<(Score, image::RgbaImage), String> {
    if engine.dimensions() != golden.dimensions() {
        return Err(format!(
            "size mismatch: engine {}x{}, native {}x{}",
            engine.width(),
            engine.height(),
            golden.width(),
            golden.height()
        ));
    }
    let (width, height) = golden.dimensions();
    let cells = (width as usize) * (height as usize);
    if volatile.len() != cells {
        return Err(format!(
            "the volatile mask has {} pixels, the frame {cells}",
            volatile.len()
        ));
    }
    let at = |x: u32, y: u32| (y as usize) * (width as usize) + x as usize;
    let volatile = volatile.to_vec();
    let mut differs = vec![false; cells];
    for (x, y, native) in golden.enumerate_pixels() {
        if !volatile[at(x, y)] {
            differs[at(x, y)] = pixel_differs(engine.get_pixel(x, y), native);
        }
    }

    // A differing pixel is forgiven when its block holds as much colour as the native block.
    let mut forgiven = vec![false; cells];
    for by in (0..height).step_by(BLOCK as usize) {
        for bx in (0..width).step_by(BLOCK as usize) {
            let block = (by..(by + BLOCK).min(height))
                .flat_map(|y| (bx..(bx + BLOCK).min(width)).map(move |x| (x, y)))
                .filter(|&(x, y)| !volatile[at(x, y)]);
            let (mut count, mut sums) = (0u32, [0i64; 3]);
            let mut bad = Vec::new();
            for (x, y) in block {
                count += 1;
                bad.extend(differs[at(x, y)].then_some((x, y)));
                let (e, g) = (engine.get_pixel(x, y), golden.get_pixel(x, y));
                for (c, sum) in sums.iter_mut().enumerate() {
                    *sum += i64::from(e[c]) - i64::from(g[c]);
                }
            }
            let tolerance = i64::from(BLOCK_TOLERANCE) * i64::from(count);
            if !bad.is_empty() && sums.iter().all(|sum| sum.abs() <= tolerance) {
                for (x, y) in bad {
                    forgiven[at(x, y)] = true;
                }
            }
        }
    }

    let count_of = |flags: &[bool]| flags.iter().filter(|&&flag| flag).count();
    let (volatile_px, exact_misses) = (count_of(&volatile), count_of(&differs));
    let forgiven_px = count_of(&forgiven);
    let misses = exact_misses - forgiven_px;
    let (total, judged) = (cells, cells - volatile_px);
    let percent = |misses: usize| {
        if judged == 0 {
            0.0
        } else {
            100.0 * (judged - misses) as f64 / judged as f64
        }
    };
    // Integer arithmetic: a checkpoint exactly at the threshold passes.
    let verdict = if (judged as u64) * MIN_JUDGED_DENOMINATOR < total as u64 {
        Verdict::Inconclusive
    } else if ((judged - misses) as u64) * 1000 >= PASS_THRESHOLD_TENTHS * (judged as u64) {
        Verdict::Pass
    } else {
        Verdict::Fail
    };

    let mut mask = image::RgbaImage::new(width, height);
    for (x, y, pixel) in mask.enumerate_pixels_mut() {
        let i = at(x, y);
        let g = golden.get_pixel(x, y);
        *pixel = image::Rgba(if volatile[i] {
            VOLATILE_COLOR
        } else if forgiven[i] {
            FORGIVEN_COLOR
        } else if differs[i] {
            MISS_COLOR
        } else {
            [g[0] / 3, g[1] / 3, g[2] / 3, 255]
        });
    }
    let score = Score {
        total,
        volatile: volatile_px,
        exact_misses,
        forgiven: forgiven_px,
        misses,
        similarity: percent(misses),
        exact_similarity: percent(exact_misses),
        judged_percent: 100.0 * judged as f64 / total.max(1) as f64,
        verdict,
    };
    Ok((score, mask))
}

/// The repeat native captures of checkpoint `name`: `goldens/runs/run*/NAME.png`.
pub fn native_runs(goldens: &Path, name: &str) -> Vec<image::RgbaImage> {
    let Ok(runs) = std::fs::read_dir(goldens.join("runs")) else {
        return Vec::new();
    };
    runs.filter_map(Result::ok)
        .filter_map(|run| image::open(run.path().join(format!("{name}.png"))).ok())
        .map(|image| image.to_rgba8())
        .collect()
}

// ---------------------------------------------------------------------------
// Bursts
// ---------------------------------------------------------------------------

/// One frame of a native burst, as `burst.json` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BurstFrame {
    /// The Present index the file `frame_<present>.png` is named by.
    pub present: u64,
    /// The epoch millisecond the frame was presented at.
    pub ms: u64,
    /// The game's scene update counter at that Present; `None` where the build has none.
    pub counter: Option<i64>,
}

/// `NAME/burst.json`: the native frames of a checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BurstInfo {
    /// The length of wall time the burst covers, ending at the checkpoint's request.
    pub window_ms: u32,
    /// The epoch millisecond of the checkpoint's request; `None` in a file that does not say.
    pub request_ms: Option<u64>,
    pub frames: Vec<BurstFrame>,
}

impl BurstInfo {
    /// The burst's frames that were presented in the last `score_ms` before the request, as their
    /// indices in [`Self::frames`] (the frames of a burst lie in `(request - window, request]`, so
    /// these are the ones in `(request - score_ms, request]`). A burst whose request is unknown is
    /// measured from its last frame; one with no frame that recent keeps its last frame, so a
    /// checkpoint always has a candidate.
    pub fn scored_frames(&self, score_ms: u32) -> Vec<usize> {
        let Some(last) = self.frames.len().checked_sub(1) else {
            return Vec::new();
        };
        let request = self.request_ms.unwrap_or(self.frames[last].ms);
        let from = request.saturating_sub(u64::from(score_ms));
        let recent: Vec<usize> = self
            .frames
            .iter()
            .enumerate()
            .filter(|(_, frame)| frame.ms > from)
            .map(|(index, _)| index)
            .collect();
        if recent.is_empty() {
            vec![last]
        } else {
            recent
        }
    }
}

/// The text of `burst.json` after `"key":`.
pub fn json_after<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let at = text.find(&format!("\"{key}\""))? + key.len() + 2;
    text[at..]
        .trim_start()
        .strip_prefix(':')
        .map(str::trim_start)
}

/// Reads the `window_ms` and `frames` (`[present, ms, counter]` rows) of a `burst.json`.
pub fn parse_burst(text: &str) -> Result<BurstInfo, String> {
    let window = json_after(text, "window_ms").ok_or("burst.json has no window_ms")?;
    let digits = window.len()
        - window
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .len();
    let window_ms = window[..digits]
        .parse()
        .map_err(|_| "burst.json: window_ms is not a number".to_owned())?;
    let request_ms = json_after(text, "request_ms").and_then(|raw| {
        let digits = raw.len() - raw.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        raw[..digits].parse().ok()
    });
    let rest = json_after(text, "frames").ok_or("burst.json has no frames")?;
    let (mut depth, mut token) = (0, String::new());
    let (mut row, mut rows): (Vec<Option<i64>>, Vec<Vec<Option<i64>>>) = (Vec::new(), Vec::new());
    let flush = |token: &mut String, row: &mut Vec<Option<i64>>| -> Result<(), String> {
        if !token.is_empty() {
            row.push(match token.as_str() {
                "null" => None,
                number => Some(
                    number
                        .parse()
                        .map_err(|_| format!("burst.json: bad frame field {number:?}"))?,
                ),
            });
            token.clear();
        }
        Ok(())
    };
    for c in rest.chars() {
        match c {
            '[' => {
                depth += 1;
                row.clear();
            }
            ']' => {
                flush(&mut token, &mut row)?;
                if depth == 2 {
                    rows.push(row.clone());
                }
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            ',' => flush(&mut token, &mut row)?,
            c if c.is_whitespace() => flush(&mut token, &mut row)?,
            c => token.push(c),
        }
    }
    let frames = rows
        .into_iter()
        .map(|row| match row[..] {
            [Some(present), Some(ms), ref counter @ ..] => Ok(BurstFrame {
                present: u64::try_from(present).map_err(|_| "negative Present index")?,
                ms: u64::try_from(ms).map_err(|_| "negative frame time")?,
                // -1 marks "no counter" as well as null.
                counter: counter.first().copied().flatten().filter(|&c| c >= 0),
            }),
            _ => Err("burst.json: a frame row needs [present, ms, counter]".to_owned()),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if frames.is_empty() {
        return Err("burst.json lists no frames".to_owned());
    }
    Ok(BurstInfo {
        window_ms,
        request_ms,
        frames,
    })
}

/// The folder `NAME/` next to `NAME.png`.
pub fn burst_dir(root: &Path, name: &str) -> std::path::PathBuf {
    root.join(name)
}

/// The burst of checkpoint `name` under `root`: `None` for a golden promoted before bursts existed
/// (no `NAME/burst.json`), which keeps the single-frame rule.
pub fn read_burst_info(root: &Path, name: &str) -> Option<Result<BurstInfo, String>> {
    let path = burst_dir(root, name).join("burst.json");
    path.is_file().then(|| {
        std::fs::read_to_string(&path)
            .map_err(|error| format!("{}: {error}", path.display()))
            .and_then(|text| parse_burst(&text).map_err(|why| format!("{}: {why}", path.display())))
    })
}

/// The PNG of every frame of `info`, in order.
pub fn load_burst_frames(
    root: &Path,
    name: &str,
    info: &BurstInfo,
) -> Result<Vec<image::RgbaImage>, String> {
    use rayon::prelude::*;
    info.frames
        .par_iter()
        .map(|frame| {
            let path = burst_dir(root, name).join(format!("frame_{:06}.png", frame.present));
            image::open(&path)
                .map(|image| image.to_rgba8())
                .map_err(|error| format!("{}: {error}", path.display()))
        })
        .collect()
}

/// A hash of the frame's pixels, to find equal frames without comparing all pairs.
pub fn frame_hash(image: &image::RgbaImage) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write(image.as_raw());
    hasher.finish()
}

/// Frames with equal pixels collapsed to one, each with the labels (a tick, a burst index) it shows at.
#[derive(Debug, Default)]
pub struct DistinctFrames {
    pub images: Vec<std::sync::Arc<image::RgbaImage>>,
    pub labels: Vec<Vec<u64>>,
    by_hash: std::collections::HashMap<u64, Vec<usize>>,
    pushed: usize,
}

impl DistinctFrames {
    pub fn push(&mut self, image: std::sync::Arc<image::RgbaImage>, label: u64) {
        let hash = frame_hash(&image);
        self.push_hashed(hash, image, label);
    }

    /// [`Self::push`] for a frame whose [`frame_hash`] is known.
    pub fn push_hashed(&mut self, hash: u64, image: std::sync::Arc<image::RgbaImage>, label: u64) {
        self.pushed += 1;
        let known = self.by_hash.entry(hash).or_default();
        if let Some(&index) = known
            .iter()
            .find(|&&i| self.images[i].as_raw() == image.as_raw())
        {
            self.labels[index].push(label);
            return;
        }
        known.push(self.images.len());
        self.images.push(image);
        self.labels.push(vec![label]);
    }

    pub fn len(&self) -> usize {
        self.images.len()
    }

    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
    }

    /// Frames pushed, repeats included.
    pub fn pushed(&self) -> usize {
        self.pushed
    }
}

/// What a pair of frames is judged by: the volatile pixels, and per 4x4 block the colour sums
/// that decide whether the font allowance can forgive the block.
///
/// A block is forgiven when its differing pixels' mean colour is within [`BLOCK_TOLERANCE`] of
/// the native block's, which is a statement about the two blocks' colour sums alone. So a block
/// whose sums agree contributes no miss whatever its pixels do, and only a block whose sums
/// disagree has to be counted pixel by pixel (it holds at least one differing pixel).
#[derive(Debug)]
pub struct Judge {
    width: usize,
    height: usize,
    /// Blocks per row.
    columns: usize,
    volatile: Vec<bool>,
    /// `BLOCK_TOLERANCE x judged pixels` per block, row-major blocks.
    tolerance: Vec<i32>,
    /// The blocks in the order [`Self::misses`] visits them: spread over the frame, so a pair that
    /// disagrees reaches its limit after few blocks.
    order: Vec<usize>,
}

/// The step of the block visiting order: 97 is prime, so it reaches every block of any frame whose
/// block count is not a multiple of it (the order is completed by a plain sweep otherwise).
const BLOCK_STRIDE: usize = 97;

impl Judge {
    pub fn new(width: u32, height: u32, volatile: Vec<bool>) -> Result<Self, String> {
        let (width, height) = (width as usize, height as usize);
        if volatile.len() != width * height {
            return Err(format!(
                "the volatile mask has {} pixels, the frame {}",
                volatile.len(),
                width * height
            ));
        }
        let block = BLOCK as usize;
        let columns = width.div_ceil(block);
        let blocks = columns * height.div_ceil(block);
        let mut tolerance = Vec::with_capacity(blocks);
        for by in (0..height).step_by(block) {
            for bx in (0..width).step_by(block) {
                let mut judged = 0;
                for y in by..(by + block).min(height) {
                    judged += (bx..(bx + block).min(width))
                        .filter(|&x| !volatile[y * width + x])
                        .count();
                }
                tolerance.push(i32::try_from(judged).unwrap_or(i32::MAX) * BLOCK_TOLERANCE as i32);
            }
        }
        let mut seen = vec![false; blocks];
        let mut order = Vec::with_capacity(blocks);
        for start in 0..blocks.min(BLOCK_STRIDE) {
            let mut at = start;
            while at < blocks && !seen[at] {
                seen[at] = true;
                order.push(at);
                at += BLOCK_STRIDE;
            }
        }
        Ok(Self {
            width,
            height,
            columns,
            volatile,
            tolerance,
            order,
        })
    }

    /// Pixels of the frame that are judged (not volatile).
    pub fn judged(&self) -> usize {
        self.volatile.iter().filter(|&&volatile| !volatile).count()
    }

    /// The colour sums of a frame's judged pixels, per block.
    pub fn sums(&self, image: &image::RgbaImage) -> Vec<[i32; 3]> {
        let (width, block) = (self.width, BLOCK as usize);
        let raw = image.as_raw();
        let mut sums = Vec::with_capacity(self.tolerance.len());
        for by in (0..self.height).step_by(block) {
            for bx in (0..width).step_by(block) {
                sums.push(self.block_sum(raw, (bx, by)));
            }
        }
        sums
    }

    /// The colour sum of the judged pixels of the block at `(bx, by)` of `raw` (RGBA).
    fn block_sum(&self, raw: &[u8], (bx, by): (usize, usize)) -> [i32; 3] {
        let (width, block) = (self.width, BLOCK as usize);
        let mut sum = [0i32; 3];
        for y in by..(by + block).min(self.height) {
            for i in (bx..(bx + block).min(width)).map(|x| y * width + x) {
                if !self.volatile[i] {
                    let pixel = &raw[i * 4..i * 4 + 3];
                    sum[0] += i32::from(pixel[0]);
                    sum[1] += i32::from(pixel[1]);
                    sum[2] += i32::from(pixel[2]);
                }
            }
        }
        sum
    }

    /// The misses of `engine` against `native` (the [`Score::misses`] of [`score_with`]), or `None`
    /// as soon as they are known to reach `limit` (at least 1). `usize::MAX` never stops early.
    pub fn misses(
        &self,
        engine: (&image::RgbaImage, &[[i32; 3]]),
        native: (&image::RgbaImage, &[[i32; 3]]),
        limit: usize,
    ) -> Option<usize> {
        let (width, block) = (self.width, BLOCK as usize);
        let (raw_e, raw_n) = (engine.0.as_raw(), native.0.as_raw());
        let tolerance = i32::from(CHANNEL_TOLERANCE);
        let mut misses = 0;
        for &index in &self.order {
            let (e, n) = (engine.1[index], native.1[index]);
            let allowed = self.tolerance[index];
            if (e[0] - n[0]).abs() <= allowed
                && (e[1] - n[1]).abs() <= allowed
                && (e[2] - n[2]).abs() <= allowed
            {
                continue;
            }
            let (bx, by) = (
                (index % self.columns) * block,
                (index / self.columns) * block,
            );
            let columns = bx..(bx + block).min(width);
            let pixels = (by..(by + block).min(self.height))
                .flat_map(|y| columns.clone().map(move |x| y * width + x));
            for i in pixels {
                if self.volatile[i] {
                    continue;
                }
                let (a, b) = (&raw_e[i * 4..i * 4 + 3], &raw_n[i * 4..i * 4 + 3]);
                misses += usize::from(
                    (i32::from(a[0]) - i32::from(b[0])).abs() > tolerance
                        || (i32::from(a[1]) - i32::from(b[1])).abs() > tolerance
                        || (i32::from(a[2]) - i32::from(b[2])).abs() > tolerance,
                );
            }
            if misses >= limit {
                return None;
            }
        }
        Some(misses)
    }
}

/// The best pair of a window of engine frames and a burst of native frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BestPair {
    /// Index into the engine's distinct frames, and the tick it is taken at (the one of its ticks
    /// nearest the checkpoint's).
    pub engine: usize,
    pub tick: u64,
    /// Index into the native distinct frames, and the burst index of its latest occurrence.
    pub native: usize,
    pub native_index: u64,
    pub misses: usize,
}

/// The best pair of `engine` (labels are ticks) and `native` (labels are burst indices) around the
/// checkpoint's tick `t_c`: fewest misses (highest similarity, as the judged area is the same for
/// every pair); ties go to the smaller `|tick - t_c|`, then the earlier tick, then the later native
/// frame. `early_abort` stops counting a pair once it exceeds the best count found so far, from any
/// thread; a pair that merely ties is still counted in full, so the result is the same as without it.
pub fn best_pair(
    judge: &Judge,
    engine: &DistinctFrames,
    native: &DistinctFrames,
    t_c: u64,
    early_abort: bool,
) -> Option<BestPair> {
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Each distinct frame at its most favourable tick, best first.
    let mut engines: Vec<(u64, u64, usize)> = engine
        .labels
        .iter()
        .enumerate()
        .filter_map(|(index, ticks)| {
            ticks
                .iter()
                .map(|&tick| (tick.abs_diff(t_c), tick, index))
                .min()
        })
        .collect();
    engines.sort_unstable();
    let mut natives: Vec<(u64, usize)> = native
        .labels
        .iter()
        .enumerate()
        .filter_map(|(index, labels)| Some((*labels.iter().max()?, index)))
        .collect();
    natives.sort_unstable_by(|a, b| b.cmp(a));
    let engine_sums: Vec<_> = engine.images.par_iter().map(|i| judge.sums(i)).collect();
    let native_sums: Vec<_> = native.images.par_iter().map(|i| judge.sums(i)).collect();
    let bound = AtomicUsize::new(usize::MAX);
    // (misses, engine rank, native rank) orders the candidates; the smallest wins.
    let found = engines
        .par_iter()
        .enumerate()
        .filter_map(|(engine_rank, &(_, tick, e))| {
            let mut best: Option<(usize, usize, BestPair)> = None;
            for (native_rank, &(native_index, n)) in natives.iter().enumerate() {
                let limit = if early_abort {
                    bound.load(Ordering::Relaxed).saturating_add(1)
                } else {
                    usize::MAX
                };
                let Some(misses) = judge.misses(
                    (&engine.images[e], &engine_sums[e]),
                    (&native.images[n], &native_sums[n]),
                    limit,
                ) else {
                    continue;
                };
                bound.fetch_min(misses, Ordering::Relaxed);
                if best.as_ref().is_none_or(|(m, ..)| misses < *m) {
                    best = Some((
                        misses,
                        native_rank,
                        BestPair {
                            engine: e,
                            tick,
                            native: n,
                            native_index,
                            misses,
                        },
                    ));
                }
            }
            best.map(|(misses, native_rank, pair)| (misses, engine_rank, native_rank, pair))
        })
        .min_by_key(|&(misses, engine_rank, native_rank, _)| (misses, engine_rank, native_rank));
    found.map(|(.., pair)| pair)
}

// ---------------------------------------------------------------------------
// Settledness, motion and localized content (stage B3)
// ---------------------------------------------------------------------------

/// A native frame is equivalent to the final frame at this similarity (99.5 %), in tenths of a percent.
pub const SETTLED_SIMILARITY_TENTHS: u64 = 995;

/// The part of a burst, in milliseconds before the request, whose native frames the motion
/// agreement looks at.
pub const MOTION_MS: u32 = 1000;

/// Ticks per second that elapsed time becomes ticks at where a burst has no scene counter.
pub const COUNTERLESS_TICK_HZ: u64 = 60;

/// Side of the tiles `worst_tile` measures.
pub const WORST_TILE_SIZE: u32 = 32;

/// The age of `frame` in milliseconds: the time from its Present to the checkpoint's request (to
/// the last frame where the burst does not say).
fn age_ms(info: &BurstInfo, frame: &BurstFrame) -> u64 {
    let last = info.frames.last().map_or(0, |last| last.ms);
    info.request_ms.unwrap_or(last).saturating_sub(frame.ms)
}

/// Whether `frame` is equivalent to the final frame: at most `allowed` misses under the judge's mask.
fn equivalent(
    judge: &Judge,
    frame: &image::RgbaImage,
    last: &image::RgbaImage,
    last_sums: &[[i32; 3]],
    allowed: u64,
) -> bool {
    judge
        .misses(
            (frame, &judge.sums(frame)),
            (last, last_sums),
            usize::try_from(allowed).map_or(usize::MAX, |allowed| allowed.saturating_add(1)),
        )
        .is_some()
}

/// Misses at which two frames are still equivalent (a similarity of 99.5 %).
fn equivalent_misses(judge: &Judge) -> u64 {
    judge.judged() as u64 * (1000 - SETTLED_SIMILARITY_TENTHS) / 1000
}

/// How long the scene has been settled when the checkpoint is requested: the age in milliseconds of
/// the newest frame of `frames` (in the order of `info.frames`) that is not equivalent to `last`, the
/// final frame, where equivalent means a section 6.1 similarity of 99.5 % or more under the judge's
/// volatile mask. A burst whose frames are all equivalent has been settled for as long as it reaches
/// back: the age of its oldest frame.
pub fn settled_ms(
    judge: &Judge,
    info: &BurstInfo,
    frames: &[image::RgbaImage],
    last: &image::RgbaImage,
) -> u64 {
    let allowed = equivalent_misses(judge);
    let last_sums = judge.sums(last);
    for (frame, native) in frames.iter().zip(&info.frames).rev() {
        if !equivalent(judge, frame, last, &last_sums, allowed) {
            return age_ms(info, native);
        }
    }
    info.frames.first().map_or(0, |oldest| age_ms(info, oldest))
}

/// Why a burst's scene counts as settled (section 11 of the burst scoring spec).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettledKind {
    /// Unchanged for at least `settle_ms` at the request.
    Still,
    /// Not unchanged, but the final frame recurs: it is equivalent to a frame at least `settle_ms`
    /// older inside the burst (an idle animation loop).
    Cycle,
    /// Neither: a fade or typed text, whose final state was seen nowhere earlier.
    No,
}

impl SettledKind {
    /// The word the results file and the console table use.
    pub fn label(self) -> &'static str {
        match self {
            Self::Still => "still",
            Self::Cycle => "cycle",
            Self::No => "no",
        }
    }
}

/// The kind of settledness of a burst and `settled_ms`: [`SettledKind::Still`] when the scene had
/// been unchanged for `settle_ms` (0 is always still), else [`SettledKind::Cycle`] when a frame at
/// least `settle_ms` older than the final one is equivalent to `last`, else [`SettledKind::No`].
pub fn settledness(
    judge: &Judge,
    info: &BurstInfo,
    frames: &[image::RgbaImage],
    last: &image::RgbaImage,
    settle_ms: u32,
) -> (SettledKind, u64) {
    let unchanged = settled_ms(judge, info, frames, last);
    if unchanged >= u64::from(settle_ms) {
        return (SettledKind::Still, unchanged);
    }
    let Some(final_frame) = info.frames.last() else {
        return (SettledKind::No, unchanged);
    };
    let allowed = equivalent_misses(judge);
    let last_sums = judge.sums(last);
    let older = frames.len().min(info.frames.len()).saturating_sub(1);
    let recurs = frames[..older]
        .iter()
        .zip(&info.frames)
        .filter(|(_, native)| final_frame.ms.saturating_sub(native.ms) >= u64::from(settle_ms))
        .any(|(frame, _)| equivalent(judge, frame, last, &last_sums, allowed));
    let kind = if recurs {
        SettledKind::Cycle
    } else {
        SettledKind::No
    };
    (kind, unchanged)
}

/// How well the engine plays the native burst's last second with the best tick fixed.
#[derive(Debug, Clone, PartialEq)]
pub struct Motion {
    /// The share of the compared frames at or above the pass threshold, in percent; `None` when no
    /// frame could be compared.
    pub agreement: Option<f64>,
    /// The lowest similarity among them, and the age in milliseconds of that frame (the oldest of
    /// equally low ones).
    pub worst: Option<(f64, u64)>,
    /// Frames whose engine tick was not rendered.
    pub skipped: usize,
}

/// The motion agreement of a burst. Every frame of the last [`MOTION_MS`] is scored against the
/// engine frame of the tick `best_tick - n`, where `n` is how many scene updates the native game ran
/// between that frame and the last one (the difference of the counters; elapsed time at
/// [`COUNTERLESS_TICK_HZ`] where a frame has none). `engine` holds the rendered ticks as labels.
pub fn motion(
    judge: &Judge,
    info: &BurstInfo,
    frames: &[image::RgbaImage],
    engine: &DistinctFrames,
    best_tick: u64,
) -> Motion {
    let by_tick: std::collections::HashMap<u64, usize> = engine
        .labels
        .iter()
        .enumerate()
        .flat_map(|(index, ticks)| ticks.iter().map(move |&tick| (tick, index)))
        .collect();
    let Some(final_frame) = info.frames.last() else {
        return Motion {
            agreement: None,
            worst: None,
            skipped: 0,
        };
    };
    let judged = judge.judged() as u64;
    let sums: Vec<_> = engine
        .images
        .iter()
        .map(|image| judge.sums(image))
        .collect();
    let (mut compared, mut agreeing, mut skipped) = (0usize, 0usize, 0usize);
    let mut worst: Option<(f64, u64)> = None;
    for index in info.scored_frames(MOTION_MS) {
        let native = &info.frames[index];
        let updates = match (native.counter, final_frame.counter) {
            (Some(counter), Some(last)) => u64::try_from(last - counter).ok(),
            _ => {
                Some((final_frame.ms.saturating_sub(native.ms) * COUNTERLESS_TICK_HZ + 500) / 1000)
            }
        };
        let engine_index = updates
            .and_then(|updates| best_tick.checked_sub(updates))
            .and_then(|tick| by_tick.get(&tick));
        let Some(&engine_index) = engine_index else {
            skipped += 1;
            continue;
        };
        let frame = &frames[index];
        let misses = judge
            .misses(
                (&engine.images[engine_index], &sums[engine_index]),
                (frame, &judge.sums(frame)),
                usize::MAX,
            )
            .unwrap_or(0) as u64;
        compared += 1;
        if (judged - misses) * 1000 >= PASS_THRESHOLD_TENTHS * judged {
            agreeing += 1;
        }
        let similarity = if judged == 0 {
            0.0
        } else {
            100.0 * (judged - misses) as f64 / judged as f64
        };
        if worst.is_none_or(|(lowest, _)| similarity < lowest) {
            worst = Some((similarity, age_ms(info, native)));
        }
    }
    Motion {
        agreement: (compared > 0).then_some(100.0 * agreeing as f64 / compared as f64),
        worst,
        skipped,
    }
}

/// The tile of a diff where the engine is furthest from the native frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorstTile {
    /// The share of the tile's judged pixels that still differ after the font allowance, in percent.
    pub share: f64,
    /// The tile's top-left pixel.
    pub x: u32,
    pub y: u32,
}

/// The worst [`WORST_TILE_SIZE`] tile of a diff `mask` (as [`score_with`] paints it): per tile, the red
/// pixels over the pixels that are not volatile. Ties go to the first tile in reading order; `None`
/// where no pixel is judged. Measurement only: no verdict reads it.
pub fn worst_tile(mask: &image::RgbaImage) -> Option<WorstTile> {
    let (width, height) = mask.dimensions();
    let mut worst: Option<(f64, u32, u32)> = None;
    for y in (0..height).step_by(WORST_TILE_SIZE as usize) {
        for x in (0..width).step_by(WORST_TILE_SIZE as usize) {
            let (mut judged, mut misses) = (0u32, 0u32);
            let columns = x..(x + WORST_TILE_SIZE).min(width);
            let cells = (y..(y + WORST_TILE_SIZE).min(height))
                .flat_map(|ty| columns.clone().map(move |tx| (tx, ty)));
            for (tx, ty) in cells {
                let pixel = mask.get_pixel(tx, ty).0;
                if pixel != VOLATILE_COLOR {
                    judged += 1;
                    misses += u32::from(pixel == MISS_COLOR);
                }
            }
            if judged == 0 {
                continue;
            }
            let share = 100.0 * f64::from(misses) / f64::from(judged);
            if worst.is_none_or(|(highest, ..)| share > highest) {
                worst = Some((share, x, y));
            }
        }
    }
    worst.map(|(share, x, y)| WorstTile { share, x, y })
}

/// The pixels where `actual` and `golden` differ by more than
/// `CHANNEL_TOLERANCE` in a colour channel, and a mask: the golden dimmed,
/// with every differing pixel painted red. Images of different sizes differ
/// everywhere they do not overlap.
pub fn diff_images(
    actual: &image::RgbaImage,
    golden: &image::RgbaImage,
) -> (usize, image::RgbaImage) {
    let (width, height) = (
        actual.width().max(golden.width()),
        actual.height().max(golden.height()),
    );
    let mut mask = image::RgbaImage::new(width, height);
    let mut differing = 0;
    for y in 0..height {
        for x in 0..width {
            let pair = (
                (x < actual.width() && y < actual.height()).then(|| actual.get_pixel(x, y)),
                (x < golden.width() && y < golden.height()).then(|| golden.get_pixel(x, y)),
            );
            let is_diff = match pair {
                (Some(a), Some(g)) => (0..3).any(|c| a[c].abs_diff(g[c]) > CHANNEL_TOLERANCE),
                _ => true,
            };
            let pixel = if is_diff {
                differing += 1;
                image::Rgba([255, 0, 0, 255])
            } else {
                let g = golden.get_pixel(x, y);
                image::Rgba([g[0] / 3, g[1] / 3, g[2] / 3, 255])
            };
            mask.put_pixel(x, y, pixel);
        }
    }
    (differing, mask)
}

pub fn frame_image(frame: &FrameBuffer) -> image::RgbaImage {
    image::RgbaImage::from_raw(frame.width, frame.height, frame.to_rgba_bytes())
        .expect("a frame holds width x height pixels")
}

/// The class of each pixel of a diff image as an index into [`CLASS_PALETTE`]: 1 differs, 2
/// forgiven, 3 volatile, 0 anything else (the dimmed native pixel of an unchanged one).
pub fn class_indices(diff: &image::RgbaImage) -> image::GrayImage {
    image::GrayImage::from_fn(diff.width(), diff.height(), |x, y| {
        image::Luma([match diff.get_pixel(x, y).0 {
            MISS_COLOR => 1,
            FORGIVEN_COLOR => 2,
            VOLATILE_COLOR => 3,
            _ => 0,
        }])
    })
}

pub fn save_image(path: &Path, image: &image::RgbaImage) -> Result<(), String> {
    crate::png_out::save_png(path, image)
}

/// The largest shift `shift_probe` tries, in pixels.
pub const SHIFT_RANGE: i32 = 4;
/// The tile `shift_probe` judges at a time, and the fewest differing pixels
/// that make a tile worth probing.
const TILE: (u32, u32) = (64, 32);
const DENSE_TILE_PIXELS: usize = 40;

/// Where a diff is dense and whether a plain shift explains it.
pub struct ShiftProbe {
    /// Tiles with a dense diff, and the differing pixels in them.
    pub dense_tiles: usize,
    pub dense_pixels: usize,
    /// The bounding box of the dense tiles: x0, y0, x1, y1.
    pub bbox: (u32, u32, u32, u32),
    /// The native content's offset from the engine's, `(dx, dy)`, that cuts most
    /// of the dense tiles' differences, with the pixels before and after in the
    /// tiles it helps (it must at least halve a tile's count).
    pub best_shift: (i32, i32),
    pub shifted_before: usize,
    pub shifted_after: usize,
}

fn pixel_differs(a: &image::Rgba<u8>, g: &image::Rgba<u8>) -> bool {
    (0..3).any(|c| a[c].abs_diff(g[c]) > CHANNEL_TOLERANCE)
}

/// Tells a layout offset (shifting the content leaves few differences) from
/// glyph or colour noise (no shift helps), tile by tile where the diff is
/// dense. `None` when no tile is dense.
pub fn shift_probe(actual: &image::RgbaImage, golden: &image::RgbaImage) -> Option<ShiftProbe> {
    let (width, height) = (
        actual.width().min(golden.width()),
        actual.height().min(golden.height()),
    );
    let count_in = |x0: u32, y0: u32, dx: i32, dy: i32| {
        let mut count = 0;
        for y in y0..(y0 + TILE.1).min(height) {
            for x in x0..(x0 + TILE.0).min(width) {
                let target = x
                    .checked_add_signed(dx)
                    .zip(y.checked_add_signed(dy))
                    .filter(|&(gx, gy)| gx < width && gy < height);
                count += usize::from(target.is_none_or(|(gx, gy)| {
                    pixel_differs(actual.get_pixel(x, y), golden.get_pixel(gx, gy))
                }));
            }
        }
        count
    };
    let mut dense = Vec::new();
    for y0 in (0..height).step_by(TILE.1 as usize) {
        for x0 in (0..width).step_by(TILE.0 as usize) {
            let count = count_in(x0, y0, 0, 0);
            if count >= DENSE_TILE_PIXELS {
                dense.push((x0, y0, count));
            }
        }
    }
    if dense.is_empty() {
        return None;
    }
    let bbox = dense
        .iter()
        .fold((u32::MAX, u32::MAX, 0, 0), |b, &(x, y, _)| {
            (
                b.0.min(x),
                b.1.min(y),
                b.2.max(x + TILE.0 - 1),
                b.3.max(y + TILE.1 - 1),
            )
        });
    // Per shift: the pixels removed in the tiles it halves; the largest gain wins.
    let (mut best_shift, mut shifted_before, mut shifted_after) = ((0, 0), 0usize, 0usize);
    for dy in -SHIFT_RANGE..=SHIFT_RANGE {
        for dx in -SHIFT_RANGE..=SHIFT_RANGE {
            if (dx, dy) == (0, 0) {
                continue;
            }
            let (mut before, mut after) = (0, 0);
            for &(x0, y0, count) in &dense {
                let shifted = count_in(x0, y0, dx, dy);
                if shifted * 2 <= count {
                    before += count;
                    after += shifted;
                }
            }
            if before - after > shifted_before - shifted_after {
                (best_shift, shifted_before, shifted_after) = ((dx, dy), before, after);
            }
        }
    }
    Some(ShiftProbe {
        dense_tiles: dense.len(),
        dense_pixels: dense.iter().map(|&(_, _, count)| count).sum(),
        bbox,
        best_shift,
        shifted_before,
        shifted_after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_golden_harness_runs_on_the_english_host_the_goldens_came_from() {
        assert_eq!(GOLDEN_HOST_LOCALE, wolf_core::HostLocale::English);
        let mut host = wolf_host::EngineHost::new(wolf_host::AssetLoader::load_from(None));
        assert_eq!(host.host_locale(), wolf_core::HostLocale::Japanese);
        use_golden_host(&mut host);
        assert_eq!(host.host_locale(), wolf_core::HostLocale::English);
    }

    fn stamp_dir(name: &str, stamp: Option<&str>) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ew_host_stamp_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(text) = stamp {
            std::fs::write(dir.join(HOST_STAMP_FILE), text).unwrap();
        }
        dir
    }

    #[test]
    fn a_golden_takes_the_host_its_stamp_names() {
        let ja = stamp_dir("ja", Some(r#"{"acp":932,"hostname":"laptop"}"#));
        let en = stamp_dir("en", Some("\u{feff}{\"acp\":1252}"));
        let host = resolve_golden_host(None, std::slice::from_ref(&ja));
        assert_eq!(host.locale, wolf_core::HostLocale::Japanese);
        assert_eq!(
            host.source,
            HostSource::Stamp {
                acp: 932,
                path: ja.join(HOST_STAMP_FILE)
            }
        );
        assert!(host.describe().contains("ACP 932"), "{}", host.describe());
        assert_eq!(
            resolve_golden_host(None, &[en]).locale,
            wolf_core::HostLocale::English
        );
    }

    #[test]
    fn a_golden_without_a_usable_stamp_keeps_the_english_default() {
        let none = stamp_dir("none", None);
        let junk = stamp_dir("junk", Some("not json"));
        let no_acp = stamp_dir("no_acp", Some(r#"{"acp":null}"#));
        let other = stamp_dir("other", Some(r#"{"acp":936}"#));
        for dirs in [
            vec![],
            vec![none.clone()],
            vec![junk],
            vec![no_acp],
            vec![other],
        ] {
            let host = resolve_golden_host(None, &dirs);
            assert_eq!(
                (host.locale, host.source),
                (GOLDEN_HOST_LOCALE, HostSource::Default)
            );
        }
        assert!(
            resolve_golden_host(None, &[none])
                .describe()
                .contains("default")
        );
    }

    #[test]
    fn the_first_stamp_found_wins_and_an_override_beats_it() {
        let empty = stamp_dir("first_empty", None);
        let ja = stamp_dir("first_ja", Some(r#"{"acp":932}"#));
        let en = stamp_dir("first_en", Some(r#"{"acp":1252}"#));
        assert_eq!(
            resolve_golden_host(None, &[empty, ja.clone(), en.clone()]).locale,
            wolf_core::HostLocale::Japanese
        );
        let forced = resolve_golden_host(Some(wolf_core::HostLocale::English), &[ja]);
        assert_eq!(
            (forced.locale, forced.source),
            (wolf_core::HostLocale::English, HostSource::Override)
        );
        assert_eq!(locale_for_acp(936), None);
    }

    const BLACK: image::Rgba<u8> = image::Rgba([0, 0, 0, 255]);
    const WHITE: image::Rgba<u8> = image::Rgba([255, 255, 255, 255]);

    fn solid(width: u32, height: u32, pixel: image::Rgba<u8>) -> image::RgbaImage {
        image::RgbaImage::from_pixel(width, height, pixel)
    }

    /// `image` with `count` pixels of the first row painted white.
    fn with_white(mut image: image::RgbaImage, count: u32) -> image::RgbaImage {
        for x in 0..count {
            image.put_pixel(x, 0, WHITE);
        }
        image
    }

    #[test]
    fn frames_of_equal_aspect_are_compared_at_the_smaller_size() {
        // A window shrunk to the monitor: 1280x720 shown as 1080x607.
        assert_eq!(common_size((1080, 607), (1280, 720)), Some((1080, 607)));
        // A native window at 2.5x against an engine frame at 2x.
        assert_eq!(common_size((800, 600), (640, 480)), Some((640, 480)));
        assert_eq!(common_size((640, 480), (640, 480)), Some((640, 480)));
    }

    #[test]
    fn frames_of_other_aspects_have_no_common_size() {
        assert_eq!(common_size((640, 480), (1280, 720)), None);
        assert_eq!(common_size((800, 600), (816, 600)), None);
        assert_eq!(common_size((0, 0), (640, 480)), None);
    }

    #[test]
    fn a_resampled_frame_keeps_its_colours_and_shapes() {
        let mut image = solid(64, 32, BLACK);
        for y in 0..32 {
            for x in 32..64 {
                image.put_pixel(x, y, WHITE);
            }
        }
        for bilinear in [false, true] {
            let small = resample(&image, (32, 16), bilinear);
            assert_eq!(small.dimensions(), (32, 16));
            assert_eq!(*small.get_pixel(2, 8), BLACK);
            assert_eq!(*small.get_pixel(29, 8), WHITE);
            assert_eq!(resample(&image, (64, 32), bilinear), image);
        }
    }

    #[test]
    fn a_point_sampled_frame_takes_the_source_pixel_under_each_pixel_centre() {
        // 1280x720 shown as 1080x607: destination pixel (x, y) reads source
        // (floor((x + 0.5) * sw / dw), floor((y + 0.5) * sh / dh)).
        let (sw, sh, dw, dh) = (1280u32, 720u32, 1080u32, 607u32);
        let mut image = image::RgbaImage::new(sw, sh);
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            *pixel = image::Rgba([
                u8::try_from(x % 251).unwrap(),
                u8::try_from(x / 251).unwrap(),
                u8::try_from(y % 251).unwrap(),
                255,
            ]);
        }
        let small = resample(&image, (dw, dh), false);
        for y in 0..dh {
            for x in 0..dw {
                let sx = u64::from(2 * x + 1) * u64::from(sw) / u64::from(2 * dw);
                let sy = u64::from(2 * y + 1) * u64::from(sh) / u64::from(2 * dh);
                let expected =
                    image.get_pixel(u32::try_from(sx).unwrap(), u32::try_from(sy).unwrap());
                assert_eq!(small.get_pixel(x, y), expected, "pixel ({x}, {y})");
            }
        }
    }

    #[test]
    fn a_bilinear_frame_averages_where_a_point_sampled_one_picks() {
        let mut image = solid(4, 1, BLACK);
        image.put_pixel(1, 0, WHITE);
        image.put_pixel(3, 0, WHITE);
        let picked = resample(&image, (2, 1), false);
        let averaged = resample(&image, (2, 1), true);
        assert_eq!(*picked.get_pixel(0, 0), WHITE);
        assert_ne!(*averaged.get_pixel(0, 0), WHITE);
        assert_ne!(*averaged.get_pixel(0, 0), BLACK);
    }

    #[test]
    fn class_indices_maps_the_three_classes() {
        let mut diff = image::RgbaImage::new(4, 1);
        diff.put_pixel(0, 0, image::Rgba(MISS_COLOR));
        diff.put_pixel(1, 0, image::Rgba(FORGIVEN_COLOR));
        diff.put_pixel(2, 0, image::Rgba(VOLATILE_COLOR));
        diff.put_pixel(3, 0, image::Rgba([20, 20, 20, 255]));
        assert_eq!(class_indices(&diff).as_raw(), &vec![1, 2, 3, 0]);
    }

    #[test]
    fn identical_frames_score_a_hundred() {
        let frame = solid(16, 16, BLACK);
        let (score, mask) = score(&frame, &frame, &[]).unwrap();
        assert_eq!(score.similarity, 100.0);
        assert_eq!(score.exact_similarity, 100.0);
        assert_eq!(score.judged_percent, 100.0);
        assert_eq!(score.verdict, Verdict::Pass);
        assert_eq!(mask.get_pixel(3, 3).0, [0, 0, 0, 255]);
    }

    #[test]
    fn a_difference_within_the_channel_tolerance_is_equal() {
        let golden = solid(8, 8, image::Rgba([100, 100, 100, 255]));
        let engine = solid(8, 8, image::Rgba([102, 98, 100, 255]));
        assert_eq!(score(&engine, &golden, &[]).unwrap().0.exact_misses, 0);
        let engine = solid(8, 8, image::Rgba([103, 100, 100, 255]));
        assert_eq!(score(&engine, &golden, &[]).unwrap().0.exact_misses, 64);
    }

    #[test]
    fn pixels_a_native_run_disagrees_on_are_not_judged() {
        // 4 x 4: the whole first row differs in the engine and in the repeat run.
        let golden = solid(4, 4, BLACK);
        let engine = with_white(golden.clone(), 4);
        let run = with_white(golden.clone(), 4);
        let (score, mask) = score(&engine, &golden, &[run]).unwrap();
        assert_eq!((score.volatile, score.judged()), (4, 12));
        assert_eq!((score.exact_misses, score.misses), (0, 0));
        assert_eq!(score.judged_percent, 75.0);
        assert_eq!(score.similarity, 100.0);
        assert_eq!(mask.get_pixel(2, 0).0, VOLATILE_COLOR);
        // A run that agrees with the golden makes nothing volatile.
        let (score, _) = super::score(&engine, &golden, std::slice::from_ref(&golden)).unwrap();
        assert_eq!((score.volatile, score.exact_misses), (0, 4));
    }

    #[test]
    fn a_run_within_the_tolerance_of_the_golden_is_not_volatile() {
        let golden = solid(4, 4, image::Rgba([50, 50, 50, 255]));
        let run = solid(4, 4, image::Rgba([52, 48, 50, 255]));
        assert_eq!(score(&golden, &golden, &[run]).unwrap().0.volatile, 0);
    }

    #[test]
    fn ink_that_moves_inside_a_block_is_forgiven() {
        // One block of a 16 x 16 frame: the native ink is on its left column, the engine's on the
        // next, so 8 pixels differ and the block holds the same amount of ink.
        let mut golden = solid(16, 16, BLACK);
        let mut engine = golden.clone();
        for y in 0..4 {
            golden.put_pixel(0, y, WHITE);
            engine.put_pixel(1, y, WHITE);
        }
        let (score, mask) = score(&engine, &golden, &[]).unwrap();
        assert_eq!(
            (score.exact_misses, score.forgiven, score.misses),
            (8, 8, 0)
        );
        assert_eq!(score.similarity, 100.0);
        assert!(score.exact_similarity < 100.0);
        assert_eq!(mask.get_pixel(0, 0).0, FORGIVEN_COLOR);
        assert_eq!(mask.get_pixel(1, 0).0, FORGIVEN_COLOR);
    }

    #[test]
    fn ink_that_moves_six_pixels_is_not_forgiven() {
        let mut golden = solid(16, 16, BLACK);
        let mut engine = golden.clone();
        for y in 0..4 {
            golden.put_pixel(0, y, WHITE);
            engine.put_pixel(6, y, WHITE);
        }
        let (score, mask) = score(&engine, &golden, &[]).unwrap();
        assert_eq!(
            (score.exact_misses, score.forgiven, score.misses),
            (8, 0, 8)
        );
        assert_eq!(score.similarity, score.exact_similarity);
        assert_eq!(mask.get_pixel(0, 0).0, MISS_COLOR);
        assert_eq!(mask.get_pixel(6, 0).0, MISS_COLOR);
    }

    #[test]
    fn the_block_mean_leaves_out_volatile_pixels() {
        // The only white pixel of the block is volatile in the native runs, so the engine's
        // ink elsewhere in the block has nothing to be balanced by.
        let golden = solid(4, 4, BLACK);
        let mut engine = golden.clone();
        engine.put_pixel(0, 0, WHITE);
        engine.put_pixel(1, 0, WHITE);
        let mut run = golden.clone();
        run.put_pixel(0, 0, WHITE);
        let (score, _) = score(&engine, &golden, &[run]).unwrap();
        assert_eq!(
            (score.volatile, score.exact_misses, score.misses),
            (1, 1, 1)
        );
    }

    /// A 100 x 100 frame of `misses` isolated white pixels (one per 4 x 4 block row at most
    /// would be forgiven, so the engine's ink is far above the block tolerance).
    fn frame_with_misses(misses: u32) -> (image::RgbaImage, image::RgbaImage) {
        let golden = solid(100, 100, BLACK);
        let mut engine = golden.clone();
        // Whole 4 x 4 white blocks (16 px each, mean 255), so nothing is forgiven.
        let blocks = (0..100u32)
            .step_by(4)
            .flat_map(|by| (0..100u32).step_by(4).map(move |bx| (bx, by)));
        let pixels = blocks
            .flat_map(|(bx, by)| (by..by + 4).flat_map(move |y| (bx..bx + 4).map(move |x| (x, y))));
        for (x, y) in pixels.take(misses as usize) {
            engine.put_pixel(x, y, WHITE);
        }
        (engine, golden)
    }

    #[test]
    fn a_checkpoint_passes_at_exactly_98_percent() {
        let (engine, golden) = frame_with_misses(200);
        let (score, _) = score(&engine, &golden, &[]).unwrap();
        assert_eq!(score.misses, 200);
        assert_eq!(score.similarity, 98.0);
        assert_eq!(score.verdict, Verdict::Pass);
    }

    #[test]
    fn a_checkpoint_fails_just_below_98_percent() {
        let (engine, golden) = frame_with_misses(201);
        let (score, _) = score(&engine, &golden, &[]).unwrap();
        assert_eq!(score.misses, 201);
        assert!(score.similarity < 98.0 && score.similarity > 97.9);
        assert_eq!(score.verdict, Verdict::Fail);
    }

    #[test]
    fn a_checkpoint_with_under_half_its_frame_judged_is_inconclusive() {
        // 10 x 10: 51 volatile pixels leave 49 % judged, 50 leave exactly half.
        let golden = solid(10, 10, BLACK);
        let volatile = |count: u32| {
            let mut run = golden.clone();
            for i in 0..count {
                run.put_pixel(i % 10, i / 10, WHITE);
            }
            run
        };
        let (score, _) = score(&golden, &golden, &[volatile(51)]).unwrap();
        assert_eq!((score.judged(), score.verdict), (49, Verdict::Inconclusive));
        let (score, _) = super::score(&golden, &golden, &[volatile(50)]).unwrap();
        assert_eq!((score.judged(), score.verdict), (50, Verdict::Pass));
    }

    #[test]
    fn frames_of_different_sizes_cannot_be_scored() {
        let error = score(&solid(8, 8, BLACK), &solid(8, 9, BLACK), &[]).unwrap_err();
        assert!(error.contains("8x8") && error.contains("8x9"), "{error}");
    }

    #[test]
    fn a_native_run_of_another_size_is_ignored() {
        let frame = solid(8, 8, BLACK);
        let (score, _) = score(&frame, &frame, &[solid(4, 4, WHITE)]).unwrap();
        assert_eq!(score.volatile, 0);
    }
    // ---- bursts ----

    const SIDE: u32 = 32;

    /// A black frame with the white 4x4 block number `mark` (0..64): two marks differ by 32 misses.
    fn marked(mark: u32) -> image::RgbaImage {
        let mut image = solid(SIDE, SIDE, BLACK);
        let (bx, by) = ((mark % 8) * 4, (mark / 8) * 4);
        for y in by..by + 4 {
            for x in bx..bx + 4 {
                image.put_pixel(x, y, WHITE);
            }
        }
        image
    }

    fn frames(marks: &[(u32, u64)]) -> DistinctFrames {
        let mut set = DistinctFrames::default();
        for &(mark, label) in marks {
            set.push(std::sync::Arc::new(marked(mark)), label);
        }
        set
    }

    fn judge_of(volatile: Vec<bool>) -> Judge {
        Judge::new(SIDE, SIDE, volatile).unwrap()
    }

    fn judged_everywhere() -> Judge {
        judge_of(vec![false; (SIDE * SIDE) as usize])
    }

    /// Small deterministic noise generator (xorshift).
    struct Noise(u64);

    impl Noise {
        /// A number below `bound`.
        fn below(&mut self, bound: u32) -> u32 {
            u32::try_from(self.next() % u64::from(bound)).unwrap()
        }

        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    /// A frame of mid-grey with a few random 4x4 blocks painted (differences the judge must count)
    /// and a few lone pixels set off (differences the font allowance forgives or equal ones).
    fn noisy(noise: &mut Noise) -> image::RgbaImage {
        let mut image = solid(SIDE, SIDE, image::Rgba([100, 100, 100, 255]));
        for _ in 0..(3 + noise.below(5)) {
            let mark = noise.below(64);
            let level = [0u8, 60, 160, 255][noise.below(4) as usize];
            for y in (mark / 8) * 4..(mark / 8) * 4 + 4 {
                for x in (mark % 8) * 4..(mark % 8) * 4 + 4 {
                    image.put_pixel(x, y, image::Rgba([level, 100, level, 255]));
                }
            }
        }
        for _ in 0..noise.below(30) {
            let (x, y) = (noise.below(SIDE), noise.below(SIDE));
            let level = [101, 102, 130][noise.below(3) as usize];
            image.put_pixel(x, y, image::Rgba([level, 100, 100, 255]));
        }
        image
    }

    #[test]
    fn a_burst_json_lists_its_window_and_frames_with_or_without_a_counter() {
        let text = r#"{
 "hook_version": 1,
 "request_ms": 1792781084969,
 "window_ms": 3000,
 "frames": [
  [
   441,
   1792781081985,
   582
  ],
  [442, 1792781082019, null],
  [443, 1792781082052, -1]
 ],
 "contiguous": true
}"#;
        let burst = parse_burst(text).unwrap();
        assert_eq!(burst.window_ms, 3000);
        let counters: Vec<_> = burst
            .frames
            .iter()
            .map(|f| (f.present, f.counter))
            .collect();
        assert_eq!(counters, [(441, Some(582)), (442, None), (443, None)]);
        assert_eq!(burst.frames[0].ms, 1_792_781_081_985);
        assert_eq!(burst.request_ms, Some(1_792_781_084_969));
        assert_eq!(
            parse_burst(r#"{"window_ms": 9, "frames": [[1,2,3]]}"#)
                .unwrap()
                .request_ms,
            None
        );
        assert!(parse_burst(r#"{"window_ms": 1, "frames": []}"#).is_err());
        assert!(parse_burst(r#"{"frames": [[1,2,3]]}"#).is_err());
    }

    #[test]
    fn only_the_frames_of_the_last_score_ms_are_candidates() {
        let frame = |present: u64, ms: u64| BurstFrame {
            present,
            ms,
            counter: None,
        };
        // A frame every 100 ms; the request is at 1000.
        let info = BurstInfo {
            window_ms: 1000,
            request_ms: Some(1000),
            frames: (1..=10).map(|n| frame(n, n * 100)).collect(),
        };
        // (500, 1000] is the last five frames: the one at exactly 500 is out, the one at 1000 in.
        assert_eq!(info.scored_frames(500), [5, 6, 7, 8, 9]);
        assert_eq!(info.scored_frames(1000), (0..10).collect::<Vec<_>>());
        // Nothing that recent: the last frame stays the candidate.
        assert_eq!(info.scored_frames(0), [9]);
        let unknown = BurstInfo {
            request_ms: None,
            ..info
        };
        assert_eq!(unknown.scored_frames(250), [7, 8, 9]);
    }

    #[test]
    fn identical_frames_collapse_and_keep_every_label() {
        let set = frames(&[(1, 10), (2, 11), (1, 12), (1, 13)]);
        assert_eq!((set.len(), set.pushed()), (2, 4));
        assert_eq!(set.labels, [vec![10, 12, 13], vec![11]]);
    }

    #[test]
    fn the_best_pair_is_the_engine_tick_and_native_frame_that_show_the_same_thing() {
        let engine = frames(&(10..20u32).map(|t| (t, u64::from(t))).collect::<Vec<_>>());
        let native = frames(&[(3, 0), (14, 1), (7, 2), (9, 3)]);
        let best = best_pair(&judged_everywhere(), &engine, &native, 15, true).unwrap();
        assert_eq!((best.tick, best.native_index, best.misses), (14, 1, 0));
        // The same pair, found as a distance from the plan tick.
        assert_eq!(best.tick as i64 - 15, -1);
    }

    #[test]
    fn a_frame_shown_at_two_ticks_is_taken_at_the_one_nearest_the_plan_tick() {
        let engine = frames(&[(5, 12), (6, 13), (5, 17)]);
        let native = frames(&[(5, 0)]);
        let best = best_pair(&judged_everywhere(), &engine, &native, 15, true).unwrap();
        assert_eq!(best.tick, 17);
        let best = best_pair(&judged_everywhere(), &engine, &native, 11, true).unwrap();
        assert_eq!(best.tick, 12);
    }

    #[test]
    fn a_static_scene_matches_at_the_plan_tick_and_the_last_native_frame() {
        let engine = frames(&(100..130).map(|t| (4, t)).collect::<Vec<_>>());
        let native = frames(&(0..9).map(|i| (4, i)).collect::<Vec<_>>());
        assert_eq!((engine.len(), native.len()), (1, 1));
        let best = best_pair(&judged_everywhere(), &engine, &native, 115, true).unwrap();
        assert_eq!((best.tick, best.native_index, best.misses), (115, 8, 0));
    }

    #[test]
    fn equally_good_pairs_go_to_the_smaller_offset_then_the_earlier_tick_then_the_later_native_frame()
     {
        // Ticks 13 and 17 show the same frame, as does native 0 and 3; plan tick 15.
        let engine = frames(&[(2, 13), (2, 17)]);
        let native = frames(&[(2, 0), (2, 3)]);
        let best = best_pair(&judged_everywhere(), &engine, &native, 15, true).unwrap();
        assert_eq!((best.tick, best.native_index), (13, 3));
    }

    #[test]
    fn the_early_abort_finds_the_pair_the_full_matrix_finds() {
        let mut noise = Noise(0x9E37_79B9_7F4A_7C15);
        let mut volatile = vec![false; (SIDE * SIDE) as usize];
        for i in 0..40 {
            volatile[noise.below(SIDE * SIDE) as usize] = i % 2 == 0;
        }
        let judge = judge_of(volatile.clone());
        let mut engine = DistinctFrames::default();
        for tick in 0..30 {
            engine.push(std::sync::Arc::new(noisy(&mut noise)), 50 + tick);
        }
        let mut native = DistinctFrames::default();
        for index in 0..14 {
            native.push(std::sync::Arc::new(noisy(&mut noise)), index);
        }
        let pruned = best_pair(&judge, &engine, &native, 62, true).unwrap();
        let full = best_pair(&judge, &engine, &native, 62, false).unwrap();
        assert_eq!(pruned, full);
        // And both are what scoring every pair with the real score gives, ties broken the same way.
        let mut brute: Option<(usize, u64, u64, std::cmp::Reverse<u64>)> = None;
        for (e, ticks) in engine.labels.iter().enumerate() {
            for (n, labels) in native.labels.iter().enumerate() {
                let (score, _) =
                    score_with(&engine.images[e], &native.images[n], &volatile).unwrap();
                let tick = ticks
                    .iter()
                    .copied()
                    .min_by_key(|&t| (t.abs_diff(62), t))
                    .unwrap();
                let key = (
                    score.misses,
                    tick.abs_diff(62),
                    tick,
                    std::cmp::Reverse(*labels.iter().max().unwrap()),
                );
                if brute.as_ref().is_none_or(|b| key < *b) {
                    brute = Some(key);
                }
            }
        }
        let (misses, _, tick, native_index) = brute.unwrap();
        assert_eq!(
            (pruned.misses, pruned.tick, pruned.native_index),
            (misses, tick, native_index.0)
        );
        assert!(misses > 0, "the noise should leave a real choice");
    }

    #[test]
    fn the_block_count_of_the_judge_equals_the_score_of_the_pair() {
        let mut noise = Noise(7);
        let mut volatile = vec![false; (SIDE * SIDE) as usize];
        for _ in 0..80 {
            volatile[noise.below(SIDE * SIDE) as usize] = true;
        }
        let judge = judge_of(volatile.clone());
        let (mut forgiven, mut missed) = (0, 0);
        for _ in 0..40 {
            let (engine, native) = (noisy(&mut noise), noisy(&mut noise));
            let (score, _) = score_with(&engine, &native, &volatile).unwrap();
            forgiven += score.forgiven;
            missed += score.misses;
            let counted = judge.misses(
                (&engine, &judge.sums(&engine)),
                (&native, &judge.sums(&native)),
                usize::MAX,
            );
            assert_eq!(counted, Some(score.misses));
            // A limit at or below the count stops the search, one above it does not.
            let limited = |limit| {
                judge.misses(
                    (&engine, &judge.sums(&engine)),
                    (&native, &judge.sums(&native)),
                    limit,
                )
            };
            if score.misses > 0 {
                assert_eq!(limited(score.misses), None);
            }
            assert_eq!(limited(score.misses + 1), Some(score.misses));
        }
        assert!(forgiven > 0 && missed > 0, "the pairs should exercise both");
    }

    #[test]
    fn ink_that_moves_inside_a_block_is_forgiven_by_the_judge_as_by_the_score() {
        // The same two columns of ink one pixel to the side: differing pixels, equal colour sums.
        let mut half_a = solid(SIDE, SIDE, BLACK);
        let mut half_b = solid(SIDE, SIDE, BLACK);
        for y in 4..8 {
            half_a.put_pixel(4, y, WHITE);
            half_a.put_pixel(5, y, WHITE);
            half_b.put_pixel(5, y, WHITE);
            half_b.put_pixel(6, y, WHITE);
        }
        let judge = judged_everywhere();
        let volatile = vec![false; (SIDE * SIDE) as usize];
        let (score, _) = score_with(&half_a, &half_b, &volatile).unwrap();
        assert_eq!(
            (score.exact_misses, score.forgiven, score.misses),
            (8, 8, 0)
        );
        let counted = judge.misses(
            (&half_a, &judge.sums(&half_a)),
            (&half_b, &judge.sums(&half_b)),
            usize::MAX,
        );
        assert_eq!(counted, Some(0));
    }

    #[test]
    fn volatile_pixels_are_not_judged_and_lower_the_judged_coverage() {
        let (engine, native) = (marked(3), marked(20));
        let all = vec![false; (SIDE * SIDE) as usize];
        let (open, _) = score_with(&engine, &native, &all).unwrap();
        assert_eq!(
            (open.misses, open.volatile, open.judged_percent),
            (32, 0, 100.0)
        );
        // The block of the engine's mark is volatile: its 16 misses go, and so does its 16 pixels of coverage.
        let mut volatile = all;
        for y in 0..4 {
            for x in 12..16 {
                volatile[(y * SIDE + x) as usize] = true;
            }
        }
        let (masked, _) = score_with(&engine, &native, &volatile).unwrap();
        assert_eq!((masked.misses, masked.volatile), (16, 16));
        assert!(masked.judged_percent < open.judged_percent);
        let judge = judge_of(volatile);
        assert_eq!(
            judge.misses(
                (&engine, &judge.sums(&engine)),
                (&native, &judge.sums(&native)),
                usize::MAX
            ),
            Some(16)
        );
    }

    #[test]
    fn scoring_with_a_given_mask_is_scoring_with_the_mask_of_the_runs() {
        let golden = marked(5);
        let run = marked(6);
        let engine = marked(7);
        let (direct, direct_mask) = score(&engine, &golden, std::slice::from_ref(&run)).unwrap();
        let (with, with_mask) = score_with(
            &engine,
            &golden,
            &volatile_mask(&golden, std::slice::from_ref(&run)),
        )
        .unwrap();
        assert_eq!(direct, with);
        assert_eq!(direct_mask, with_mask);
    }

    /// A 640 x 480 black frame with the 32 x 32 tile at `(x, y)` painted white.
    fn with_tile(x: u32, y: u32) -> image::RgbaImage {
        let mut image = solid(640, 480, BLACK);
        for py in y..y + 32 {
            for px in x..x + 32 {
                image.put_pixel(px, py, WHITE);
            }
        }
        image
    }

    #[test]
    fn a_localized_tile_error_passes_the_whole_frame_but_not_the_worst_tile() {
        let golden = solid(640, 480, BLACK);
        let engine = with_tile(64, 96);
        let (score, mask) = score(&engine, &golden, &[]).unwrap();
        assert_eq!(score.verdict, Verdict::Pass, "{}", score.similarity);
        assert!(score.similarity > 99.0);
        let worst = worst_tile(&mask).unwrap();
        assert_eq!((worst.x, worst.y), (64, 96));
        assert_eq!(worst.share, 100.0);
    }

    #[test]
    fn the_worst_tile_counts_judged_pixels_only_and_forgiven_ones_do_not_count() {
        let golden = solid(640, 480, BLACK);
        // The left half of the tile at (0, 0) is volatile; the engine is wrong on all of it.
        let run = {
            let mut run = golden.clone();
            for y in 0..32 {
                for x in 0..16 {
                    run.put_pixel(x, y, WHITE);
                }
            }
            run
        };
        let (_, mask) = score(&with_tile(0, 0), &golden, &[run]).unwrap();
        let worst = worst_tile(&mask).unwrap();
        assert_eq!((worst.x, worst.y, worst.share), (0, 0, 100.0));
        // One block of ink moved inside its 4 x 4 block is forgiven: nothing still differs.
        let mut native = solid(640, 480, BLACK);
        let mut moved = native.clone();
        for y in 0..4 {
            native.put_pixel(0, y, WHITE);
            moved.put_pixel(1, y, WHITE);
        }
        let (_, mask) = score(&moved, &native, &[]).unwrap();
        assert_eq!(worst_tile(&mask).unwrap().share, 0.0);
    }

    #[test]
    fn the_worst_tile_of_a_half_wrong_tile_is_fifty_percent_and_ties_go_to_the_first_tile() {
        let golden = solid(640, 480, BLACK);
        let mut engine = golden.clone();
        for tile in [(32, 0), (320, 224)] {
            for y in tile.1..tile.1 + 16 {
                for x in tile.0..tile.0 + 32 {
                    engine.put_pixel(x, y, WHITE);
                }
            }
        }
        let (_, mask) = score(&engine, &golden, &[]).unwrap();
        let worst = worst_tile(&mask).unwrap();
        assert_eq!((worst.x, worst.y, worst.share), (32, 0, 50.0));
    }

    #[test]
    fn a_frame_with_nothing_judged_has_no_worst_tile() {
        let mask = solid(64, 64, image::Rgba(VOLATILE_COLOR));
        assert_eq!(worst_tile(&mask), None);
    }

    fn burst_of(rows: &[(u64, u64)], request_ms: u64) -> BurstInfo {
        BurstInfo {
            window_ms: 3000,
            request_ms: Some(request_ms),
            frames: rows
                .iter()
                .map(|&(present, ms)| BurstFrame {
                    present,
                    ms,
                    counter: None,
                })
                .collect(),
        }
    }

    /// `base` with `count` pixels of the first row painted white.
    fn nudged(base: &image::RgbaImage, count: u32) -> image::RgbaImage {
        with_white(base.clone(), count)
    }

    #[test]
    fn a_frame_is_equivalent_to_the_final_one_at_99_5_percent_similarity() {
        let judge = judged_everywhere();
        let last = marked(9);
        // 1024 judged pixels: 5 misses are 99.51 % (equivalent), 6 are 99.41 % (not).
        let info = burst_of(&[(1, 1000), (2, 1100), (3, 1200)], 1200);
        let near = |count| vec![marked(3), nudged(&last, count), last.clone()];
        assert_eq!(settled_ms(&judge, &info, &near(5), &last), 200);
        assert_eq!(settled_ms(&judge, &info, &near(6), &last), 100);
    }

    /// A burst with a frame every `spacing` ms, `marks` giving each frame's picture.
    fn spaced(marks: &[u32], spacing: u64) -> (BurstInfo, Vec<image::RgbaImage>) {
        let rows: Vec<(u64, u64)> = (0..marks.len() as u64)
            .map(|i| (i + 1, i * spacing))
            .collect();
        let end = (marks.len() as u64 - 1) * spacing;
        (
            burst_of(&rows, end),
            marks.iter().map(|&mark| marked(mark)).collect(),
        )
    }

    fn kind_of(marks: &[u32], spacing: u64, settle_ms: u32) -> (SettledKind, u64) {
        let (info, frames) = spaced(marks, spacing);
        let last = frames[frames.len() - 1].clone();
        settledness(&judged_everywhere(), &info, &frames, &last, settle_ms)
    }

    #[test]
    fn a_static_burst_is_still() {
        assert_eq!(kind_of(&[7; 6], 500, 500), (SettledKind::Still, 2500));
    }

    #[test]
    fn a_fade_or_typed_text_never_recurs_and_is_not_settled() {
        // Every frame is a new picture: nothing earlier is equivalent to the final one.
        let (kind, unchanged) = kind_of(&[1, 2, 3, 4, 5, 6], 100, 500);
        assert_eq!((kind, unchanged), (SettledKind::No, 100));
        // A fade that ends on the last frame after a long rest on another picture.
        assert_eq!(kind_of(&[3, 3, 3, 3, 3, 9], 100, 500).0, SettledKind::No);
    }

    #[test]
    fn a_two_phase_idle_loop_is_a_cycle() {
        // Phases of 700 ms: the scene never rests for 1000 ms, but the final phase recurs.
        let (kind, unchanged) = kind_of(&[3, 9, 3, 9, 3, 9], 700, 1000);
        assert_eq!((kind, unchanged), (SettledKind::Cycle, 700));
        // Phases of 500 ms against the default 500 ms: unchanged for 500 ms is still enough.
        assert_eq!(kind_of(&[3, 9, 3, 9, 3, 9], 500, 500).0, SettledKind::Still);
        // The same loop seen for less than one period has no older equivalent frame yet.
        assert_eq!(kind_of(&[3, 9], 700, 1000).0, SettledKind::No);
    }

    #[test]
    fn a_recurring_frame_must_be_at_least_settle_ms_older() {
        // [9, 3, 3] at 0, 700 and 1400 ms; the only frame equal to the final 9 is 1400 ms older.
        let (info, frames) = spaced(&[9, 3, 9], 700);
        let last = marked(9);
        let kind =
            |settle_ms| settledness(&judged_everywhere(), &info, &frames, &last, settle_ms).0;
        assert_eq!(kind(1400), SettledKind::Cycle);
        assert_eq!(kind(1401), SettledKind::No);
    }

    #[test]
    fn a_settle_ms_of_zero_is_always_still() {
        assert_eq!(kind_of(&[1, 2, 3], 500, 0).0, SettledKind::Still);
    }

    #[test]
    fn a_burst_of_equivalent_frames_is_settled_for_as_long_as_it_reaches_back() {
        let judge = judged_everywhere();
        let last = marked(9);
        let info = burst_of(&[(1, 400), (2, 800), (3, 1200)], 1500);
        let frames = vec![last.clone(), last.clone(), last.clone()];
        assert_eq!(settled_ms(&judge, &info, &frames, &last), 1100);
        // The volatile pixels are not judged: a frame that differs only there is equivalent.
        let mut volatile = vec![false; (SIDE * SIDE) as usize];
        volatile[..32].fill(true);
        let masked = judge_of(volatile);
        let info = burst_of(&[(1, 1000), (2, 1100)], 1100);
        let frames = vec![nudged(&last, 32), last.clone()];
        assert_eq!(settled_ms(&masked, &info, &frames, &last), 100);
    }
}
