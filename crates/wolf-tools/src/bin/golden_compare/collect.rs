//! Scoring the engine's frames against a checkpoint's golden and its burst.

use crate::DEFAULT_SETTLE_MS;
use crate::clusters::{diff_clusters, message_band_ink};
use crate::game::{characters_at, start_host};
use crate::keys::{Keys, press, step_with_keys};
use crate::options::Options;
use crate::save_golden::{SeedSave, seeded_saves};
use crate::script::{Op, Script, Step, WaitClock, checkpoint_ticks};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use wolf_core::InputSnapshot;
use wolf_host::EngineHost;
use wolf_tools::golden_support;
use wolf_tools::golden_support::{
    BurstInfo, DistinctFrames, Judge, MOTION_MS, SceneClass, Score, SettledKind, best_pair,
    diff_images, frame_hash, frame_image, load_burst_frames, native_runs, read_burst_info,
    score_with, settledness, volatile_mask,
};

/// Extra ticks the idle sweep steps on past the checkpoint: the idle cycle's
/// 132 frames at animation frequency 4 (4 steps of 33).
pub(crate) const IDLE_SWEEP_TICKS: u32 = 132;

/// Steps `first..=last` extra ticks around checkpoint `name` (the host is already `first`
/// ticks from its script tick) and prints each frame's diff against its golden, then the
/// windows of extra ticks that give the least (the replay stops after this).
pub(crate) fn idle_sweep(
    host: &mut EngineHost,
    input: &InputSnapshot,
    goldens: &Path,
    name: &str,
    event: Option<u32>,
    (first, last): (i32, i32),
    detail: bool,
) {
    let Ok(golden) = image::open(goldens.join(format!("{name}.png"))) else {
        println!("  idle sweep: no golden for {name}");
        return;
    };
    let golden = golden.to_rgba8();
    println!(
        "  idle sweep before {name} (extra ticks: px vs golden, event column/accumulator/cycle):"
    );
    let mut results = Vec::new();
    for extra in first..=last {
        if extra > first {
            host.input = *input;
            host.step();
        }
        host.render();
        let (px, mask) = diff_images(&frame_image(host.presentation()), &golden);
        let idle = event
            .and_then(|id| host.events.actors.iter().find(|a| a.event_id == Some(id)))
            .map(|actor| {
                let (accumulator, cycle) = actor.idle_progress();
                format!("{}/{accumulator}/{cycle}", actor.sheet_column())
            })
            .unwrap_or_default();
        println!("    {extra:+4}: {px:6} px  {idle}");
        if detail {
            for cluster in diff_clusters(&mask) {
                println!("          cluster {cluster}");
            }
            for character in characters_at(host)
                .iter()
                .filter(|c| c.text.starts_with("hero"))
            {
                println!("          {}", character.text);
            }
        }
        results.push(px);
    }
    let least = results.iter().copied().min().unwrap_or(0);
    let mut windows: Vec<(i32, i32)> = Vec::new();
    for (extra, &px) in (first..=last).zip(&results) {
        if px == least {
            match windows.last_mut() {
                Some(window) if window.1 + 1 == extra => window.1 = extra,
                _ => windows.push((extra, extra)),
            }
        }
    }
    println!("  idle sweep: least {least} px, at extra ticks {windows:?}");
}

// ---------------------------------------------------------------------------
// Burst windows
// ---------------------------------------------------------------------------

/// The numbers of a checkpoint scored against a native burst.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BurstReport {
    /// The tick of the engine frame in the best pair, and its distance from the plan tick.
    pub(crate) best_tick: u64,
    pub(crate) tick_offset: i64,
    /// Where the burst's scene counters put the matched frame (`T_c - (c_last - c)`) and how far
    /// the best tick is from it; `None` where the build has no counter.
    pub(crate) expected_tick: Option<i64>,
    pub(crate) sync_residual: Option<i64>,
    /// The matched native frame.
    pub(crate) present: u64,
    pub(crate) counter: Option<i64>,
    pub(crate) native_frames: usize,
    pub(crate) distinct_native: usize,
    /// The native frames that decide the verdict and the distinct ones among them: always the one
    /// golden frame (kept in the results file for the readers of the earlier stages).
    pub(crate) scored_native_frames: usize,
    pub(crate) scored_distinct: usize,
    /// Ticks of the window the replay reached, and the distinct frames among them.
    pub(crate) engine_ticks: usize,
    pub(crate) distinct_engine: usize,
    /// The window the engine side was taken over.
    pub(crate) window: (u64, u64),
    /// `|tick_offset| > slack / 2`: the match is too far from the plan tick to trust the timing.
    pub(crate) timing_suspect: bool,
    /// How long before the request the newest native frame that differs from the final one was
    /// presented (`golden_support::settled_ms`): how long the scene had been unchanged.
    pub(crate) settled_ms: u64,
    /// Why the scene counts as settled: unchanged for `settle_ms`, a recurring final frame, or not.
    pub(crate) settled_kind: SettledKind,
    /// A static or text checkpoint whose settled kind is `no`.
    pub(crate) unsettled: bool,
    /// With the best tick fixed, the share of the last second's native frames the engine matches at
    /// the aligned tick, the lowest similarity with that frame's age in ms, and the frames skipped
    /// because their tick was not rendered (a diagnostic, never the verdict).
    pub(crate) motion_agreement: Option<f64>,
    pub(crate) motion_worst: Option<(f64, u64)>,
    pub(crate) motion_skipped: usize,
    /// The factors the native and the engine frames were resampled by to be compared at one size;
    /// `None` when both already had it.
    pub(crate) scale: Option<(f64, f64)>,
}

/// A checkpoint's best pair, with the frames and the diff to write.
pub(crate) struct BurstMatch {
    pub(crate) report: BurstReport,
    pub(crate) score: Score,
    pub(crate) mask: image::RgbaImage,
    pub(crate) engine: image::RgbaImage,
    pub(crate) native: image::RgbaImage,
}

/// The engine frames of the window `[lo, hi]` around a burst checkpoint, collected while the
/// replay runs and scored when the window closes.
pub(crate) struct Window {
    pub(crate) index: usize,
    pub(crate) name: String,
    pub(crate) t_c: u64,
    /// The first tick rendered: the motion span before the search window.
    pub(crate) lo: u64,
    /// The first tick the best tick is searched at, `T_c - S`.
    pub(crate) search_lo: u64,
    pub(crate) hi: u64,
    pub(crate) slack: u32,
    pub(crate) class: SceneClass,
    /// The time the scene must have been unchanged for the checkpoint not to be `unsettled`.
    pub(crate) settle_ms: u32,
    /// The checkpoint's input is held: the main pass renders `lo..=t_c`, the shadow pass the
    /// ticks after (`input_holds`).
    pub(crate) held: bool,
    pub(crate) info: BurstInfo,
    /// Every rendered tick of `lo..=hi`: the motion check reads them.
    pub(crate) frames: DistinctFrames,
    /// The ticks of `search_lo..=hi`: the only ones the verdict is searched in.
    pub(crate) searched: DistinctFrames,
}

/// Collects the windows of every checkpoint that has a burst.
pub(crate) struct Collector {
    pub(crate) windows: Vec<Window>,
    /// The scored pair of every checkpoint, by its place in the script.
    pub(crate) results: Vec<Option<Step<BurstMatch>>>,
    pub(crate) goldens: PathBuf,
    pub(crate) native_root: PathBuf,
    /// The game scales its frame bilinearly (the picture draw mode setting); otherwise it picks the
    /// nearest source pixel, and a frame of another size is resampled the same way to be compared.
    pub(crate) bilinear: bool,
}

impl Collector {
    /// The windows of the checkpoints of `script` whose native side under `native_root` has a burst.
    #[cfg(test)]
    pub(crate) fn plan(script: &Script, goldens: &Path, native_root: &Path, slack: u32) -> Self {
        Self::plan_held(script, goldens, native_root, slack, &BTreeSet::new())
    }

    /// `Self::plan` with the checkpoints named in `held` taking their frames after the plan tick
    /// from the shadow pass.
    pub(crate) fn plan_held(
        script: &Script,
        goldens: &Path,
        native_root: &Path,
        slack: u32,
        held: &BTreeSet<String>,
    ) -> Self {
        let ticks = checkpoint_ticks(script);
        let specs = script.steps.iter().filter_map(|op| match op {
            Op::Checkpoint(spec) => Some(spec),
            _ => None,
        });
        let mut collector = Self {
            windows: Vec::new(),
            results: (0..ticks.len()).map(|_| None).collect(),
            goldens: goldens.to_owned(),
            native_root: native_root.to_owned(),
            bilinear: false,
        };
        for (index, (spec, &t_c)) in specs.zip(&ticks).enumerate() {
            match read_burst_info(native_root, &spec.name) {
                None => {}
                Some(Err(why)) => collector.results[index] = Some(Err(why)),
                Some(Ok(info)) => {
                    // The native side is one frame; the engine side absorbs the timing around the plan
                    // tick. The ticks of the motion span before the search window are rendered too.
                    let span =
                        (u64::from(MOTION_MS) * u64::from(script.ups_milli)).div_ceil(1_000_000);
                    collector.windows.push(Window {
                        index,
                        name: spec.name.clone(),
                        t_c,
                        lo: t_c.saturating_sub(span + u64::from(slack)),
                        search_lo: t_c.saturating_sub(u64::from(slack)),
                        hi: t_c + u64::from(slack),
                        slack,
                        class: spec.class,
                        settle_ms: script.settle_ms_of(spec),
                        held: held.contains(&spec.name),
                        info,
                        frames: DistinctFrames::default(),
                        searched: DistinctFrames::default(),
                    });
                }
            }
        }
        collector
    }

    /// No windows: the replay of a sweep, which stops at its checkpoint.
    pub(crate) fn none() -> Self {
        Self {
            windows: Vec::new(),
            results: Vec::new(),
            goldens: PathBuf::new(),
            native_root: PathBuf::new(),
            bilinear: false,
        }
    }

    /// Whether some open window takes the frame of `tick`.
    pub(crate) fn wants(&self, tick: u64) -> bool {
        self.windows.iter().any(|w| (w.lo..=w.hi).contains(&tick))
    }

    /// Adds the engine frame of `tick` to the windows it falls in; scores and frees a window at its last tick.
    pub(crate) fn record(&mut self, tick: u64, frame: &std::sync::Arc<image::RgbaImage>) {
        let hash = frame_hash(frame);
        for window in &mut self.windows {
            if (window.lo..=window.hi).contains(&tick) && !(window.held && tick > window.t_c) {
                window
                    .frames
                    .push_hashed(hash, std::sync::Arc::clone(frame), tick);
                if tick >= window.search_lo {
                    window
                        .searched
                        .push_hashed(hash, std::sync::Arc::clone(frame), tick);
                }
            }
        }
        let (closing, open): (Vec<_>, Vec<_>) = std::mem::take(&mut self.windows)
            .into_iter()
            .partition(|w| w.hi == tick && !w.held);
        self.windows = open;
        for window in closing {
            self.close(window);
        }
    }

    /// The shadow pass wants the engine frame of `tick`: the ticks after the plan tick of a held window.
    pub(crate) fn wants_after(&self, tick: u64) -> bool {
        self.windows
            .iter()
            .any(|w| w.held && (w.t_c + 1..=w.hi).contains(&tick))
    }

    /// The last tick the shadow pass has to run to.
    pub(crate) fn last_held_tick(&self) -> Option<u64> {
        self.windows.iter().filter(|w| w.held).map(|w| w.hi).max()
    }

    /// Adds the shadow pass's engine frame of `tick` to the held windows it falls after the plan tick of.
    pub(crate) fn record_after(&mut self, tick: u64, frame: &std::sync::Arc<image::RgbaImage>) {
        let hash = frame_hash(frame);
        for window in &mut self.windows {
            if window.held && (window.t_c + 1..=window.hi).contains(&tick) {
                window
                    .frames
                    .push_hashed(hash, std::sync::Arc::clone(frame), tick);
                window
                    .searched
                    .push_hashed(hash, std::sync::Arc::clone(frame), tick);
            }
        }
    }

    /// The replay ended: scores the windows it did not reach the end of.
    pub(crate) fn finish(&mut self) {
        for window in std::mem::take(&mut self.windows) {
            self.close(window);
        }
    }

    pub(crate) fn close(&mut self, window: Window) {
        let index = window.index;
        self.results[index] = Some(self.score_window(window));
    }

    pub(crate) fn score_window(&self, mut window: Window) -> Step<BurstMatch> {
        let name = &window.name.clone();
        if window.searched.is_empty() {
            return Err(format!(
                "{name}: the replay never reached the burst's window"
            ));
        }
        let mut frames = load_burst_frames(&self.native_root, name, &window.info)?;
        let size = frames[0].dimensions();
        // The volatile pixels are measured on the repeat captures against the checkpoint's golden.
        let reference_path = self.goldens.join(format!("{name}.png"));
        let mut reference = if reference_path.is_file() {
            image::open(&reference_path)
                .map_err(|error| format!("{}: {error}", reference_path.display()))?
                .to_rgba8()
        } else {
            frames[frames.len() - 1].clone()
        };
        if reference.dimensions() != size {
            return Err(format!(
                "{name}: the burst's frames are {}x{}, the golden {}x{}",
                size.0,
                size.1,
                reference.width(),
                reference.height()
            ));
        }
        // The native reference is one frame, the golden `NAME.png` (the burst's last frame); the rest
        // of the burst is hashed for the counts and feeds the settledness and the motion.
        let final_path = self.native_root.join(format!("{name}.png"));
        let mut native_frame = if final_path.is_file() {
            image::open(&final_path)
                .map_err(|error| format!("{}: {error}", final_path.display()))?
                .to_rgba8()
        } else {
            frames[frames.len() - 1].clone()
        };
        if native_frame.dimensions() != size {
            return Err(format!(
                "{name}: the burst's frames are {}x{}, the golden {}x{}",
                size.0,
                size.1,
                native_frame.width(),
                native_frame.height()
            ));
        }
        let engine_size = window.searched.images[0].dimensions();
        let common = golden_support::common_size(size, engine_size).ok_or_else(|| {
            format!(
                "{name}: the engine frame and the burst differ in size and aspect ratio ({}x{} and {}x{})",
                engine_size.0, engine_size.1, size.0, size.1
            )
        })?;
        let mut runs = native_runs(&self.goldens, name);
        let scale = (size != engine_size).then(|| {
            (
                f64::from(common.0) / f64::from(size.0),
                f64::from(common.0) / f64::from(engine_size.0),
            )
        });
        if common != size {
            for image in frames.iter_mut().chain(runs.iter_mut()) {
                // A run of another size than the golden was never judged; keep it that way.
                if image.dimensions() == size {
                    *image = golden_support::resample(image, common, self.bilinear);
                }
            }
            reference = golden_support::resample(&reference, common, self.bilinear);
            native_frame = golden_support::resample(&native_frame, common, self.bilinear);
        }
        if common != engine_size {
            for set in [&mut window.searched, &mut window.frames] {
                for image in &mut set.images {
                    *image = Arc::new(golden_support::resample(image, common, self.bilinear));
                }
            }
        }
        let volatile = volatile_mask(&reference, &runs);
        let judge = Judge::new(common.0, common.1, volatile.clone())?;
        let last_index = window.info.frames.len() - 1;
        let mut burst = DistinctFrames::default();
        for (index, frame) in frames.iter().enumerate() {
            burst.push(std::sync::Arc::new(frame.clone()), index as u64);
        }
        let mut native = DistinctFrames::default();
        native.push(std::sync::Arc::new(native_frame.clone()), last_index as u64);
        if std::env::var_os("TRACE_WINDOW_SCORES").is_some() {
            for (index, ticks) in window.searched.labels.iter().enumerate() {
                if let Ok((score, _)) =
                    score_with(&window.searched.images[index], &native_frame, &volatile)
                {
                    let ink = message_band_ink(&window.searched.images[index]);
                    println!(
                        "  window score {} {name}: ink {ink} ticks {}..{} similarity {:.2} exact {:.2} misses {}",
                        self.native_root.display(),
                        ticks.first().copied().unwrap_or(0),
                        ticks.last().copied().unwrap_or(0),
                        score.similarity,
                        score.exact_similarity,
                        score.misses
                    );
                }
            }
        }
        let best = best_pair(&judge, &window.searched, &native, window.t_c, true)
            .ok_or_else(|| format!("{name}: no pair to score"))?;
        let engine = (*window.searched.images[best.engine]).clone();
        let (score, mask) = score_with(&engine, &native_frame, &volatile)?;
        if score.misses != best.misses {
            return Err(format!(
                "{name}: the pruned search counted {} misses, the full score {}",
                best.misses, score.misses
            ));
        }
        let matched = &window.info.frames[last_index];
        let t_c = i64::try_from(window.t_c).unwrap_or(i64::MAX);
        let best_tick = i64::try_from(best.tick).unwrap_or(i64::MAX);
        // The golden is the frame of the checkpoint's request: where the counters put it is the plan tick.
        let expected_tick = matched.counter.map(|_| t_c);
        let tick_offset = best_tick - t_c;
        // A checkpoint with `settle_ms = 0` is exempt from the flag, not from the measurement: its kind
        // is judged at the default, so scrolling credits are reported as `no`, not as `still`.
        let measured_at = match window.settle_ms {
            0 => DEFAULT_SETTLE_MS,
            ms => ms,
        };
        let (settled_kind, settled_ms) =
            settledness(&judge, &window.info, &frames, &native_frame, measured_at);
        let motion =
            golden_support::motion(&judge, &window.info, &frames, &window.frames, best.tick);
        Ok(BurstMatch {
            report: BurstReport {
                best_tick: best.tick,
                tick_offset,
                expected_tick,
                sync_residual: expected_tick.map(|expected| best_tick - expected),
                present: matched.present,
                counter: matched.counter,
                native_frames: window.info.frames.len(),
                distinct_native: burst.len(),
                scored_native_frames: 1,
                scored_distinct: 1,
                engine_ticks: window.searched.pushed(),
                distinct_engine: window.searched.len(),
                window: (window.search_lo, window.hi),
                timing_suspect: tick_offset.unsigned_abs() * 2 > u64::from(window.slack),
                settled_ms,
                settled_kind,
                unsettled: matches!(window.class, SceneClass::Static | SceneClass::Text)
                    && settled_kind == SettledKind::No
                    && window.settle_ms != 0,
                motion_agreement: motion.agreement,
                motion_worst: motion.worst,
                motion_skipped: motion.skipped,
                scale,
            },
            score,
            mask,
            engine,
            native: native_frame,
        })
    }
}

/// The second pass of the checkpoints whose input is held ([`input_holds`](crate::script::input_holds)): the script again,
/// with each such checkpoint's taps `tick_slack` ticks late (the wait after them gives the ticks
/// back, so the later checkpoints stay on their plan ticks), feeding the frames after the plan
/// ticks to the held windows. The main pass renders no frame there: its taps run at the plan
/// tick, which the native burst never saw.
pub(crate) fn shadow_pass(
    data_dir: &Path,
    script: &Script,
    seed: Option<&SeedSave>,
    options: &Options,
    (holds, gives): (&BTreeSet<usize>, &std::collections::BTreeMap<usize, u32>),
    collector: &mut Collector,
) {
    let Some(last) = collector.last_held_tick() else {
        return;
    };
    // The replay that fed `collector` has refused a game that does not load.
    let Ok((mut host, _)) = start_host(data_dir, seeded_saves(seed), options, None) else {
        return;
    };
    let mut keys = Keys::new(script.release_latency_ticks);
    let mut clock = WaitClock::new(script.ups_milli);
    let mut ticks = 0u64;
    let held = options
        .tape
        .as_ref()
        .map_or(0, |tape| tape.held_ticks(script.ups_milli));
    let mut run = |host: &mut EngineHost, keys: &mut Keys, count: u32, ticks: &mut u64| {
        for _ in 0..count {
            if *ticks >= held {
                host.events.world.random().set_tape_held(false);
            }
            step_with_keys(host, keys);
            *ticks += 1;
            if collector.wants_after(*ticks) {
                host.render();
                let frame = std::sync::Arc::new(frame_image(host.presentation()));
                collector.record_after(*ticks, &frame);
            }
        }
    };
    for (index, op) in script.steps.iter().enumerate() {
        if ticks >= last {
            break;
        }
        match op {
            Op::Wait(ms) => {
                let count = clock.wait(*ms);
                run(
                    &mut host,
                    &mut keys,
                    count.saturating_sub(gives.get(&index).copied().unwrap_or(0)),
                    &mut ticks,
                );
            }
            Op::KeyDown(key) => {
                let _ = press(&mut host, &mut keys, key);
            }
            Op::KeyUp(key) => {
                let _ = keys.up(key);
            }
            Op::MouseMove(x, y) => keys.move_to(*x, *y),
            Op::MouseButton(button, held) => keys.button(*button, *held),
            Op::Tap(key, hold) => {
                let _ = press(&mut host, &mut keys, key);
                run(&mut host, &mut keys, clock.wait(*hold), &mut ticks);
                let _ = keys.tap_up(key);
            }
            Op::Checkpoint(_) => {
                run(
                    &mut host,
                    &mut keys,
                    clock.wait(script.checkpoint_ms()),
                    &mut ticks,
                );
                if holds.contains(&index) {
                    run(&mut host, &mut keys, options.tick_slack, &mut ticks);
                }
            }
            Op::Oracle(_) => {}
        }
    }
}
