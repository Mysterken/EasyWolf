//! What each checkpoint scored: the JSON report, the baseline comparison and the printed table.

use crate::clusters::{JSON_CLUSTER_MIN_PX, JSON_CLUSTERS};
use crate::collect::BurstReport;
use crate::tapes::TapeReport;
use std::path::PathBuf;
use wolf_tools::golden_support::{SceneClass, Score, SettledKind, Verdict, WorstTile};

pub(crate) struct Outcome {
    pub(crate) target: String,
    pub(crate) name: String,
    pub(crate) class: SceneClass,
    /// The checkpoint's score, or why it cannot be compared (no golden frame, sizes differ).
    pub(crate) result: Result<Score, String>,
    /// Misses inside the checkpoint's declared `mask` regions (`--masks`).
    pub(crate) masked: Option<usize>,
    pub(crate) mask: Option<PathBuf>,
    /// The engine's map and hero tile at the checkpoint, for diagnosing diffs.
    pub(crate) engine_at: String,
    /// The reference-games folder of the game whose save-state catalog the checkpoint belongs to (`None` for a script's
    /// checkpoint): checkpoint names repeat across games, so the results file says which one.
    pub(crate) save_folder: Option<String>,
    /// The fewest pixels the engine's frame differs by from any native run: how
    /// close it came to the native phase it might have been captured in.
    pub(crate) best_run: Option<usize>,
    /// Layout probe of the diff (only for checkpoints that do not pass).
    pub(crate) probe: Option<String>,
    /// Bounding boxes of the diff's pixel clusters, as text (`--masks`).
    pub(crate) cluster_lines: Vec<String>,
    /// The diff's pixel clusters as `(pixels, (x0, y0, x1, y1))`; the JSON lists the
    /// `JSON_CLUSTERS` largest of at least `JSON_CLUSTER_MIN_PX`.
    pub(crate) clusters: Vec<(usize, (u32, u32, u32, u32))>,
    /// The class mask written beside the diff (`NAME_gold_mask.png`).
    pub(crate) class_mask: Option<PathBuf>,
    /// The best pair of a checkpoint scored against a native burst.
    pub(crate) burst: Option<BurstReport>,
    /// The single-frame similarity: the engine frame at the plan tick against `NAME.png`.
    pub(crate) last_frame_similarity: Option<f64>,
    /// The engine frame and the native frame of the scored pair, as written to `renders/`.
    pub(crate) engine_frame: Option<PathBuf>,
    pub(crate) native_frame: Option<PathBuf>,
    /// The 32 x 32 tile of the scored pair with the largest share of judged pixels that still
    /// differ (measurement only).
    pub(crate) worst_tile: Option<WorstTile>,
}

impl Outcome {
    pub(crate) fn verdict(&self) -> &'static str {
        self.result
            .as_ref()
            .map_or("uncomparable", |score| score.verdict.label())
    }

    pub(crate) fn scored(&self, verdict: Verdict) -> bool {
        self.result
            .as_ref()
            .is_ok_and(|score| score.verdict == verdict)
    }
}

/// The most a checkpoint's similarity may drop from a `--against` file, in percentage points.
pub(crate) const MAX_DROP: f64 = 0.5;

pub(crate) fn json_escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The results as JSON, one checkpoint per line (what [`baseline`] reads back).
pub(crate) fn results_json(
    outcomes: &[Outcome],
    tick_slack: u32,
    tape: Option<&TapeReport>,
) -> String {
    let rows: Vec<String> = outcomes
        .iter()
        .map(|o| {
            let (target, name) = (json_escape(&o.target), json_escape(&o.name));
            let name = match &o.save_folder {
                Some(folder) => format!("{name}\",\"save_folder\":\"{}", json_escape(folder)),
                None => name,
            };
            match &o.result {
                Ok(score) => format!(
                    "{{\"target\":\"{target}\",\"name\":\"{name}\",\"similarity\":{:.2},\"exact_similarity\":{:.2},\"judged_percent\":{:.1},\"verdict\":\"{}\"{}}}",
                    score.similarity,
                    score.exact_similarity,
                    score.judged_percent,
                    score.verdict.label(),
                    burst_json(o, tick_slack)
                ),
                Err(why) => format!(
                    "{{\"target\":\"{target}\",\"name\":\"{name}\",\"verdict\":\"uncomparable\",\"error\":\"{}\"}}",
                    json_escape(why)
                ),
            }
        })
        .collect();
    let tape = tape.map_or_else(String::new, |tape| {
        format!(
            "\"rng_tape\":{{\"tape_rolls\":{},\"consumed\":{},\"fallbacks\":{},\"path\":\"{}\"}},",
            tape.total,
            tape.consumed,
            tape.fallbacks,
            json_escape(&tape.path.display().to_string())
        )
    });
    format!(
        "{{\"metric\":1,{tape}\"checkpoints\":[\n{}\n]}}\n",
        rows.join(",\n")
    )
}

/// The fields a burst adds after the old ones (`,"key":value` each): the best pair's tick,
/// native frame and counts, the single-frame similarity and the paths of the files written.
pub(crate) fn burst_json(o: &Outcome, tick_slack: u32) -> String {
    let number = |value: Option<i64>| value.map_or_else(|| "null".to_owned(), |n| n.to_string());
    let path = |path: &Option<PathBuf>| {
        path.as_ref().map_or_else(
            || "null".to_owned(),
            |p| format!("\"{}\"", json_escape(&p.display().to_string())),
        )
    };
    let mut fields = vec![format!("\"burst\":{}", o.burst.is_some())];
    if let Some(similarity) = o.last_frame_similarity {
        fields.push(format!("\"last_frame_similarity\":{similarity:.2}"));
    }
    if let Some(b) = &o.burst {
        fields.push(format!("\"best_tick\":{}", b.best_tick));
        fields.push(format!("\"tick_offset\":{}", b.tick_offset));
        fields.push(format!("\"expected_tick\":{}", number(b.expected_tick)));
        fields.push(format!("\"sync_residual\":{}", number(b.sync_residual)));
        fields.push(format!("\"native_present\":{}", b.present));
        fields.push(format!("\"native_counter\":{}", number(b.counter)));
        fields.push(format!("\"native_frames\":{}", b.native_frames));
        fields.push(format!("\"distinct_native_frames\":{}", b.distinct_native));
        fields.push(format!("\"engine_ticks\":{}", b.engine_ticks));
        fields.push(format!("\"distinct_engine_frames\":{}", b.distinct_engine));
        fields.push(format!("\"timing_suspect\":{}", b.timing_suspect));
        fields.push(format!(
            "\"scored_native_frames\":{}",
            b.scored_native_frames
        ));
        fields.push(format!("\"scored_distinct\":{}", b.scored_distinct));
        fields.push(format!("\"settled_ms\":{}", b.settled_ms));
        fields.push(format!("\"settled_kind\":\"{}\"", b.settled_kind.label()));
        fields.push(format!("\"unsettled\":{}", b.unsettled));
        let fixed =
            |value: Option<f64>| value.map_or_else(|| "null".to_owned(), |v| format!("{v:.2}"));
        fields.push(format!(
            "\"motion_agreement\":{}",
            fixed(b.motion_agreement)
        ));
        fields.push(format!(
            "\"motion_worst_similarity\":{}",
            fixed(b.motion_worst.map(|(similarity, _)| similarity))
        ));
        fields.push(format!(
            "\"motion_worst_age_ms\":{}",
            number(b.motion_worst.and_then(|(_, age)| i64::try_from(age).ok()))
        ));
        fields.push(format!("\"motion_skipped\":{}", b.motion_skipped));
        if let Some((native, engine)) = b.scale {
            fields.push(format!("\"native_scale\":{native:.4}"));
            fields.push(format!("\"engine_scale\":{engine:.4}"));
        }
    }
    match &o.worst_tile {
        Some(tile) => {
            fields.push(format!("\"worst_tile_share\":{:.2}", tile.share));
            fields.push(format!("\"worst_tile_x\":{}", tile.x));
            fields.push(format!("\"worst_tile_y\":{}", tile.y));
        }
        None => fields.push("\"worst_tile_share\":null".to_owned()),
    }
    if !o.engine_at.is_empty() {
        fields.push(format!("\"engine_at\":\"{}\"", json_escape(&o.engine_at)));
    }
    fields.push(format!("\"engine_frame\":{}", path(&o.engine_frame)));
    fields.push(format!("\"native_frame\":{}", path(&o.native_frame)));
    fields.push(format!("\"diff\":{}", path(&o.mask)));
    fields.push(format!("\"class_mask\":{}", path(&o.class_mask)));
    let mut largest: Vec<_> = o
        .clusters
        .iter()
        .filter(|&&(pixels, _)| pixels >= JSON_CLUSTER_MIN_PX)
        .collect();
    largest.sort_by_key(|&&(pixels, _)| std::cmp::Reverse(pixels));
    let clusters: Vec<String> = largest
        .iter()
        .take(JSON_CLUSTERS)
        .map(|(pixels, (x0, y0, x1, y1))| format!("[{pixels},{x0},{y0},{x1},{y1}]"))
        .collect();
    fields.push(format!("\"clusters\":[{}]", clusters.join(",")));
    fields.push(format!("\"tick_slack\":{tick_slack}"));
    format!(",{}", fields.join(","))
}

/// The string value of `"key":"..."` in one line of [`results_json`].
pub(crate) fn json_string(line: &str, key: &str) -> Option<String> {
    let rest = &line[line.find(&format!("\"{key}\":\""))? + key.len() + 4..];
    let mut value = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(value),
            '\\' => value.push(chars.next()?),
            c => value.push(c),
        }
    }
    None
}

/// The number value of `"key":N` in one line of [`results_json`].
pub(crate) fn json_number(line: &str, key: &str) -> Option<f64> {
    let rest = &line[line.find(&format!("\"{key}\":"))? + key.len() + 3..];
    let end = rest.find([',', '}']).unwrap_or(rest.len());
    rest[..end].trim().parse().ok()
}

/// `(target, checkpoint, similarity)` of every scored checkpoint of a [`results_json`] file.
pub(crate) fn baseline(text: &str) -> Vec<(String, String, f64)> {
    text.lines()
        .filter_map(|line| {
            Some((
                json_string(line, "target")?,
                json_string(line, "name")?,
                json_number(line, "similarity")?,
            ))
        })
        .collect()
}

/// The checkpoints whose similarity dropped by more than [`MAX_DROP`] from `baseline`; a
/// checkpoint this run did not score is not compared.
pub(crate) fn regressions(baseline: &[(String, String, f64)], outcomes: &[Outcome]) -> Vec<String> {
    outcomes
        .iter()
        .filter_map(|o| {
            let score = o.result.as_ref().ok()?;
            let (_, _, before) = baseline
                .iter()
                .find(|(target, name, _)| *target == o.target && *name == o.name)?;
            (before - score.similarity > MAX_DROP).then(|| {
                format!(
                    "[{}] {}: similarity {:.2} -> {:.2}",
                    o.target, o.name, before, score.similarity
                )
            })
        })
        .collect()
}

pub(crate) fn print_outcomes(outcomes: &[Outcome]) {
    println!(
        "{:<9} {:<28} {:<10} {:>10} {:>8} {:>8} {:>7} {:>10} {:>8} {:>6} {:>6}  verdict",
        "target",
        "checkpoint",
        "class",
        "similarity",
        "exact",
        "judged",
        "offset",
        "last frame",
        "settled",
        "motion",
        "tile"
    );
    for o in outcomes {
        let (similarity, exact, judged) = match &o.result {
            Ok(score) => (
                format!("{:.2}", score.similarity),
                format!("{:.2}", score.exact_similarity),
                format!("{:.1}%", score.judged_percent),
            ),
            Err(_) => ("-".to_owned(), "-".to_owned(), "-".to_owned()),
        };
        let offset = o
            .burst
            .as_ref()
            .map_or_else(|| "-".to_owned(), |b| format!("{:+}", b.tick_offset));
        let last_frame = o
            .last_frame_similarity
            .map_or_else(|| "-".to_owned(), |s| format!("{s:.2}"));
        // Settled time in ms, "cycle" where the final frame recurs, `!` where the checkpoint is flagged unsettled.
        let settled = o.burst.as_ref().map_or_else(
            || "-".to_owned(),
            |b| match b.settled_kind {
                SettledKind::Cycle => "cycle".to_owned(),
                _ => format!("{}{}", b.settled_ms, if b.unsettled { "!" } else { "" }),
            },
        );
        let motion = o
            .burst
            .as_ref()
            .and_then(|b| b.motion_agreement)
            .map_or_else(|| "-".to_owned(), |share| format!("{share:.0}%"));
        let tile = o
            .worst_tile
            .map_or_else(|| "-".to_owned(), |tile| format!("{:.1}%", tile.share));
        let mut notes = String::new();
        if o.burst.as_ref().is_some_and(|b| b.timing_suspect) {
            notes.push_str("  TIMING SUSPECT");
        }
        if o.burst.as_ref().is_some_and(|b| b.unsettled) {
            notes.push_str("  UNSETTLED");
        }
        println!(
            "{:<9} {:<28} {:<10} {:>10} {:>8} {:>8} {:>7} {:>10} {:>8} {:>6} {:>6}  {}{}{}",
            o.target,
            o.name,
            o.class.label(),
            similarity,
            exact,
            judged,
            offset,
            last_frame,
            settled,
            motion,
            tile,
            o.verdict().to_uppercase(),
            notes,
            o.mask
                .as_ref()
                .filter(|_| !o.scored(Verdict::Pass))
                .map_or(String::new(), |m| format!("  mask {}", m.display()))
        );
        println!("{:<9} {:<28} engine at {}", "", "", o.engine_at);
        if let Some(b) = &o.burst {
            let expected = match (b.expected_tick, b.sync_residual) {
                (Some(tick), Some(residual)) => {
                    format!(", counter expects tick {tick} (residual {residual:+})")
                }
                _ => String::new(),
            };
            let counter = b
                .counter
                .map_or_else(String::new, |c| format!(", counter {c}"));
            println!(
                "{:<9} {:<28} burst: best tick {} (window {}..{}){expected}; golden is present {}{counter}; \
                 {} native / {} distinct, {} engine ticks / {} distinct",
                "",
                "",
                b.best_tick,
                b.window.0,
                b.window.1,
                b.present,
                b.native_frames,
                b.distinct_native,
                b.engine_ticks,
                b.distinct_engine
            );
            let worst = b
                .motion_worst
                .map_or_else(String::new, |(similarity, age)| {
                    format!(", worst {similarity:.2} at {age} ms")
                });
            println!(
                "{:<9} {:<28} settled: {} (unchanged for {} ms); motion over the last second: {} agree{worst}, {} skipped",
                "",
                "",
                b.settled_kind.label(),
                b.settled_ms,
                b.motion_agreement
                    .map_or_else(|| "-".to_owned(), |share| format!("{share:.1}%")),
                b.motion_skipped
            );
        }
        if let Err(why) = &o.result {
            println!("{:<9} {:<28} cannot compare: {why}", "", "");
            continue;
        }
        if let Some(tile) = &o.worst_tile {
            println!(
                "{:<9} {:<28} worst 32x32 tile at ({}, {}): {:.2}% of its judged pixels still differ (not used by the verdict)",
                "", "", tile.x, tile.y, tile.share
            );
        }
        if let Some(masked) = o.masked {
            println!(
                "{:<9} {:<28} {masked} missed px inside the declared mask region(s) (not used by the verdict)",
                "", ""
            );
        }
        if !o.scored(Verdict::Pass) {
            let best = o
                .best_run
                .map_or_else(|| "-".to_owned(), |px| px.to_string());
            println!("{:<9} {:<28} best native run {best} px", "", "");
        }
        if let Some(probe) = &o.probe {
            println!("{:<9} {:<28} {probe}", "", "");
        }
        for cluster in &o.cluster_lines {
            println!("{:<9} {:<28} cluster {cluster}", "", "");
        }
    }
}
