// crates/wolf-host/examples/mem_report.rs
//! Where a game's memory goes, headless (feature `mem-stats`).
//!
//! ```text
//! cargo run -p wolf-host --release --features mem-stats --example mem_report -- \
//!     (--data-dir DATA | --zip FILE | --probe-font FILE) [--ticks N] [--enter-map]
//!     [--no-system-fonts] [--font FILE]... [--eager-zip] [--texture-budget-mib N]
//!     [--cycle-pictures N]
//! ```
//!
//! The run follows the Android library's `start`: open the files (a folder read on demand, or a ZIP
//! read whole and inflated into a `MemoryFiles`), `AssetLoader::load_from`, `EngineHost::new`, the
//! game's fonts and the host's, then `--ticks` ticks (default 120) with a render each; with
//! `--enter-map` the confirm key is then pressed until the hero is on another map (at most 2400
//! ticks). After every stage the table shows the exact heap (a counting global allocator: live
//! now and the peak so far) and the kernel's `VmRSS` and `VmHWM`; at the end it shows what the
//! host reports per owner (`EngineHost::memory_report`).
//!
//! The ZIP of a game is built outside, with Python's `zipfile` (deflate), in a scratch folder:
//!
//! ```text
//! python3 - <<'PY'
//! import os, zipfile
//! root = ".targets/v300_utf8"   # the folder holding Game.exe, Game.ini and Data
//! with zipfile.ZipFile("/tmp/game.zip", "w", zipfile.ZIP_DEFLATED) as z:
//!     for name in ("Game.exe", "Game.ini"):
//!         z.write(os.path.join(root, name), "Game/" + name)
//!     for base, _, files in os.walk(os.path.join(root, "Data")):
//!         for f in files:
//!             p = os.path.join(base, f)
//!             z.write(p, "Game/" + os.path.relpath(p, root))
//! PY
//! ```
//!
//! # Phase 1 report: where a game's memory goes
//!
//! Measured with this tool on the host (Linux x86-64, release build, no audio and no GPU), the
//! fonts being the phone's own (`NotoSansCJK-Regular.ttc`, `NotoSerifCJK-Regular.ttc` and
//! `Roboto-Regular.ttf` pulled from `/system/fonts` and passed with `--no-system-fonts --font`).
//! Process numbers are `VmHWM`, without the phone app's own 215-262 MiB (window, wgpu, audio).
//!
//! | game, source              | at the title | after the first map |
//! |---------------------------|-------------:|--------------------:|
//! | `v300_utf8` Data, folder  |    1188 MiB  |           1197 MiB  |
//! | `v300_utf8` Data, zip     |    1464 MiB  |           1472 MiB  |
//! | `wolf_game_v224z_en`, dir |     452 MiB  |            452 MiB  |
//! | `wolf_game_v224z_en`, zip |     464 MiB  |            464 MiB  |
//! | `v200` (a v2.x Wolf game), dir  |     642 MiB  |  (not reached: 1)   |
//! | `wolf_game_v3733_ja`, dir |     454 MiB  |            454 MiB  |
//!
//! (1) Mashing confirm for 2400 ticks does not leave a v2.x Wolf game's title.
//!
//! Measured, in the order of size:
//!
//! 1. **Parsed fonts, 90 % of the fixed cost.** `fontdue` outlines every glyph of a face when it
//!    loads it and keeps the lot: one `NotoSansCJK-Regular.ttc` face (31 MiB file, 65 535 glyphs)
//!    keeps **330 MiB**, `Meiryo` 104 MiB for 9 MiB, `Arial` 13 MiB for 1 MiB. The engine parses a
//!    face for every slot that resolves to it, so `v300_utf8`'s four font names (three of which
//!    the phone resolves to Noto) hold 1000 MiB, a v2.x Wolf game's three `Meiryo` slots 316 MiB, and a
//!    game that names one font and has a Latin sub-font still pays for two. `assign_fonts` also
//!    runs three times while a session starts (host, game fonts, system fonts), and a slot is
//!    parsed before the previous one is dropped, so the peak is one face above the steady state.
//! 2. **Zip games keep the whole decompressed `Data` in a `MemoryFiles`** for as long as they play
//!    (275 MiB for `v300_utf8`: the folder-to-zip difference above), and read the zip whole
//!    first (270 MiB more, gone before the fonts load; it only sets the early peak).
//!    `Data.wolf` and `SE.wolf` are held whole too (`SE.wolf`: 33 MiB of `v300_utf8`).
//! 3. **Decoded pictures are never dropped.** At the title the textures are small (5 MiB in
//!    `v300_utf8` after its first map: pictures, tileset, sheets), but the cache only grows:
//!    `v300_utf8`'s 1379 pictures are 2.3 GiB decoded (283 MiB of files), a v2.x Wolf game's 184 are 149 MiB
//!    and its 21 fogs 41 MiB. A long session reaches whatever the game shows.
//! 4. Frame buffers (0.3-1.2 MiB, four times that for the enlarged UI layer of a small game), the
//!    glyph caches (kilobytes, bounded by `CACHE_LIMIT`), the databases and maps (6 MiB for the
//!    Sample Game) are small. The GPU side (one texture per frame, sized as the frame) was not
//!    measured: no GPU here.
//!
//! Double-held, measured: a font's file bytes (`FontFace::bytes`, a copy of the mapped file: 31 MiB
//! for Noto) next to its parsed form while a slot is assigned; a zip's bytes next to the entries
//! inflated from it while the game opens. Inferred, not measured: `BitmapStrikes` keeps copies of
//! the `EBLC`/`EBDT` tables of every slot (5 MiB with `v300_utf8`'s MS fonts), and the decoded RGBA
//! of a picture sits next to its GPU copy on the phone.
//!
//! The avoidable part: all of the duplicate font parses (a face parsed once serves every slot),
//! the zip's resident copy (entries can be inflated when read), and everything past a byte budget
//! in the picture caches. The 330 MiB of one parsed CJK face (every glyph outlined at load) is
//! avoided by building a face from the glyphs drawn (`wolf_render`'s `lazy_face`): the face is
//! then the file's 31 MiB plus the outlines of a few thousand glyphs. `--probe-font` reports the
//! builds (how many, how long, the longest) next to the raster digest.
//!
//! Not measured here: audio (the MIDI SoundFont and decoded music live in `wolf-android`), the GPU
//! and the process's idle cost; the phone's own peak is the number to compare.

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use wolf_core::InputSnapshot;
use wolf_host::mem_stats::{ProcessMemory, mib};
use wolf_host::{AssetLoader, ContainerRegistry, EngineHost, FontLibrary, GameFiles, assign_fonts};
use wolf_render::FontEngine;

/// Counts the live and peak heap bytes of the process.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(by: usize) {
    let now = LIVE.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

// SAFETY: every call forwards unchanged to `System`, which upholds the `GlobalAlloc` contract; the
// counters are only bookkeeping.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: `layout` is the caller's, passed on as it came.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grew(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as `alloc`.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            grew(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: `ptr` and `layout` are the pair the caller got from this allocator.
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the arguments are the caller's, passed on as they came.
        let moved = unsafe { System.realloc(ptr, layout, new_size) };
        if !moved.is_null() {
            if new_size >= layout.size() {
                grew(new_size - layout.size());
            } else {
                LIVE.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        moved
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

struct Options {
    source: Source,
    ticks: u32,
    enter_map: bool,
    system_fonts: bool,
    /// Font files handed to `add_game_fonts`, as a front end hands the fonts beside the game's
    /// `Data` folder: with `--no-system-fonts` they stand in for the device's own (a phone's
    /// Noto Sans CJK pulled with adb, say).
    fonts: Vec<PathBuf>,
    /// Open a zip the way `open_zip_file` does (inflated whole into memory), for comparison.
    eager_zip: bool,
    /// The byte budget of decoded pictures, in MiB (default: none).
    budget_mib: Option<usize>,
    /// Show this many of the game's `Picture` files one after the other, a tick each: the
    /// growth of a long session.
    cycle_pictures: usize,
}

enum Source {
    Dir(PathBuf),
    Zip(PathBuf),
    /// No game: only parse the font file at the path (every face index in turn).
    Font(PathBuf),
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut source = None;
    let mut ticks = 120;
    let mut enter_map = false;
    let mut system_fonts = true;
    let mut fonts = Vec::new();
    let mut eager_zip = false;
    let mut budget_mib = None;
    let mut cycle_pictures = 0;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--data-dir" => source = Some(Source::Dir(PathBuf::from(value()?))),
            "--zip" => source = Some(Source::Zip(PathBuf::from(value()?))),
            "--probe-font" => source = Some(Source::Font(PathBuf::from(value()?))),
            "--ticks" => ticks = value()?.parse().map_err(|_| "bad --ticks")?,
            "--enter-map" => enter_map = true,
            "--no-system-fonts" => system_fonts = false,
            "--font" => fonts.push(PathBuf::from(value()?)),
            "--eager-zip" => eager_zip = true,
            "--texture-budget-mib" => {
                budget_mib = Some(value()?.parse().map_err(|_| "bad budget")?)
            }
            "--cycle-pictures" => cycle_pictures = value()?.parse().map_err(|_| "bad count")?,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(Options {
        source: source.ok_or("give --data-dir DATA or --zip FILE")?,
        ticks,
        enter_map,
        system_fonts,
        fonts,
        eager_zip,
        budget_mib,
        cycle_pictures,
    })
}

/// One line of the stage table.
struct Stage {
    name: &'static str,
    live: usize,
    peak: usize,
    process: ProcessMemory,
    seconds: f64,
}

struct Run {
    started: Instant,
    stages: Vec<Stage>,
}

impl Run {
    fn mark(&mut self, name: &'static str) {
        self.stages.push(Stage {
            name,
            live: LIVE.load(Ordering::Relaxed),
            peak: PEAK.load(Ordering::Relaxed),
            process: ProcessMemory::read(),
            seconds: self.started.elapsed().as_secs_f64(),
        });
    }

    fn print(&self) {
        println!(
            "  {:<26} {:>12} {:>12} {:>12} {:>12} {:>7}",
            "stage", "heap live", "heap peak", "VmRSS", "VmHWM", "secs"
        );
        for s in &self.stages {
            println!(
                "  {:<26} {:>12} {:>12} {:>12} {:>12} {:>7.2}",
                s.name,
                mib(s.live),
                mib(s.peak),
                mib(s.process.rss),
                mib(s.process.hwm),
                s.seconds
            );
        }
    }
}

/// What the fonts cost, by allocator deltas: indexing the host's fonts, then loading the slots the
/// game's names resolve to into a fresh engine (the work `use_system_fonts` does).
fn font_probe(host: &EngineHost) {
    let names: [String; 4] = std::array::from_fn(|slot| host.font_name(slot).to_owned());
    let before = LIVE.load(Ordering::Relaxed);
    let system = FontLibrary::system();
    let indexed = LIVE.load(Ordering::Relaxed).saturating_sub(before);
    let mut engine = FontEngine::new();
    let before = LIVE.load(Ordering::Relaxed);
    let assigned = assign_fonts(&mut engine, &names, &FontLibrary::new(), Some(&system));
    let loaded = LIVE.load(Ordering::Relaxed).saturating_sub(before);
    println!("-- fonts: names {names:?}");
    println!(
        "  host font index (clone of the cached one): {}",
        mib(indexed)
    );
    println!(
        "  parsed into the engine: {} for {} fonts",
        mib(loaded),
        assigned.len()
    );
    for found in &assigned {
        let file = system
            .find(&found.family)
            .map_or(0, |face| face.bytes.len());
        println!(
            "    slot {:?}: {} (file {})",
            found.slot,
            found.family,
            mib(file)
        );
    }
}

/// The files of the game and the font files found beside its `Data` folder.
type Opened = (Rc<dyn GameFiles>, Vec<Vec<u8>>);

fn open_files(
    source: &Source,
    registry: &ContainerRegistry,
    eager: bool,
) -> Result<Opened, String> {
    match source {
        Source::Dir(dir) => Ok((wolf_host::open_dir_files_with(dir, registry), Vec::new())),
        Source::Font(_) => Err("no files to open".to_owned()),
        Source::Zip(path) if eager => {
            let loaded =
                wolf_host::sideload::open_zip_file(path).map_err(|error| error.to_string())?;
            let files = wolf_host::open_memory_files_with(loaded.files, registry);
            Ok((files, loaded.fonts))
        }
        Source::Zip(path) => {
            let game = wolf_host::zip_files::open_zip_game(path, registry)
                .map_err(|error| error.to_string())?;
            Ok((game.files, game.fonts))
        }
    }
}

/// An FNV-1a digest of what the engine draws for a spread of characters (Latin, kana, a run of
/// kanji, full-width forms) at four sizes, and how many glyphs that was. It is the same before and
/// after a change to how fonts are parsed if the pixels are the same.
fn raster_digest(engine: &FontEngine) -> (u64, usize) {
    use wolf_render::font_engine::GlyphPaint;
    use wolf_render::{Color, FrameBuffer};
    let ranges = [
        0x20..0x7f,
        0x3041..0x3100,
        0x4e00..0x5400,
        0x7000..0x7100,
        0xff01..0xff5f,
    ];
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut glyphs = 0;
    for c in ranges.into_iter().flatten().filter_map(char::from_u32) {
        for size in [12, 16, 24, 40] {
            let mut frame = FrameBuffer::new(64, 64);
            engine.draw_glyph_painted(
                &mut frame,
                (4, 4),
                0,
                c,
                size,
                &GlyphPaint::new(Color::WHITE),
            );
            for pixel in &frame.pixels {
                for byte in [pixel.r, pixel.g, pixel.b, pixel.a] {
                    hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
                }
            }
            glyphs += 1;
        }
    }
    (hash, glyphs)
}

/// Parses face `index` of the font file at `path` into a fresh engine and prints what it cost: the
/// file, the heap the parsed font keeps, and the time.
fn probe_font_file(path: &std::path::Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    println!("font file {} ({})", path.display(), mib(bytes.len()));
    for index in 0..8 {
        let mut engine = FontEngine::new();
        let before = LIVE.load(Ordering::Relaxed);
        let started = Instant::now();
        if engine.load_font_face(0, &bytes, index).is_err() {
            break;
        }
        println!(
            "  face {index}: parsed font keeps {} ({:.2} s)",
            mib(LIVE.load(Ordering::Relaxed).saturating_sub(before)),
            started.elapsed().as_secs_f64()
        );
        let started = Instant::now();
        let before = LIVE.load(Ordering::Relaxed);
        let (digest, glyphs) = raster_digest(&engine);
        println!(
            "    raster digest {digest:016x} over {glyphs} glyphs ({:.2} s); heap after drawing them {}",
            started.elapsed().as_secs_f64(),
            mib(LIVE.load(Ordering::Relaxed).saturating_sub(before))
        );
        let memory = engine.memory();
        println!(
            "    face builds: {} in {:.2} s, the longest {:.1} ms",
            memory.face_builds,
            memory.face_build_total.as_secs_f64(),
            memory.face_build_worst.as_secs_f64() * 1000.0
        );
    }
    println!("  peak heap {}", mib(PEAK.load(Ordering::Relaxed)));
    Ok(())
}

fn run(options: &Options) -> Result<(), String> {
    if let Source::Font(path) = &options.source {
        return probe_font_file(path);
    }
    let registry = ContainerRegistry::builtin();
    let mut run = Run {
        started: Instant::now(),
        stages: Vec::new(),
    };
    run.mark("start");
    let (files, mut fonts) = open_files(&options.source, &registry, options.eager_zip)?;
    for path in &options.fonts {
        fonts.push(std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?);
    }
    run.mark("files opened");
    let held = {
        #[cfg(feature = "mem-stats")]
        {
            files.held_bytes()
        }
    };
    let loaded = AssetLoader::load_from(Some(Rc::clone(&files)));
    run.mark("AssetLoader::load_from");
    let title = loaded.title.clone();
    let mut host = EngineHost::new(loaded);
    run.mark("EngineHost::new");
    host.set_clock(Rc::new(wolf_host::InstantClock::new()));
    host.add_game_fonts(fonts);
    run.mark("game fonts");
    if options.system_fonts {
        host.use_system_fonts();
        run.mark("system fonts");
    }
    host.set_texture_budget(options.budget_mib.map(|mib| mib * 1024 * 1024));
    let picture_files: Vec<String> = files
        .list("Picture")
        .into_iter()
        .filter(|name| name.to_lowercase().ends_with(".png"))
        .collect();
    drop(files);
    for _ in 0..options.ticks {
        host.step();
        host.render();
    }
    run.mark("title (ticks+render)");
    println!("game: {title}");
    println!("files layer holds: {}", mib(held));
    println!("-- host report at the title");
    println!("{}", host.memory_report());

    if options.enter_map {
        let start = host.events.map_id;
        let mut entered = None;
        for tick in 0..2400u32 {
            host.input = InputSnapshot {
                action: tick % 10 < 2,
                ..InputSnapshot::default()
            };
            host.step();
            host.render();
            if host.events.map_id != start {
                entered = Some(tick);
                break;
            }
        }
        host.input = InputSnapshot::default();
        for _ in 0..60 {
            host.step();
            host.render();
        }
        run.mark("first map entered");
        match entered {
            Some(tick) => println!("-- host report after the first map (entered at tick {tick})"),
            None => println!("-- host report: the map did not change in 2400 ticks"),
        }
        println!("{}", host.memory_report());
    }
    if options.cycle_pictures > 0 {
        use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
        for file in picture_files.iter().take(options.cycle_pictures) {
            host.events.world.pictures.apply(PictureCommand {
                ids: (900, 900),
                delay: 0,
                action: PictureAction::Show {
                    source: PictureSource::File(file.clone()),
                    change: PictureChange::default(),
                },
            });
            host.step();
            host.render();
        }
        run.mark("pictures cycled");
        println!(
            "-- host report after showing {} pictures (dropped to the budget: {})",
            options.cycle_pictures.min(picture_files.len()),
            host.texture_evictions()
        );
        println!("{}", host.memory_report());
    }
    println!("-- stages");
    run.print();
    if options.system_fonts {
        font_probe(&host);
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = parse(&args).and_then(|options| run(&options));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("mem_report: {message}");
            ExitCode::FAILURE
        }
    }
}
