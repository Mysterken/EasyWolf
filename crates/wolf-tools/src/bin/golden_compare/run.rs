//! One target from its script to its printed verdicts.

use crate::clusters::{
    best_run_diff, cluster_boxes, diff_clusters, layout_probe, masked_misses, print_run_clusters,
    print_shift_clusters,
};
use crate::collect::BurstMatch;
use crate::game::{Replay, mean_level};
use crate::options::Options;
use crate::replay::replay;
use crate::results::Outcome;
use crate::save_golden::{
    SAVE_GOLDEN_RENDERS, SeedSave, find_save_golden, has_golden, save_golden_script,
};
use crate::script::{CheckpointSpec, Step, parse_script, plan_rows};
use crate::targets::{
    PARITY_REPORT_PERCENT, PRIVATE_SCRIPTS_DIR, PRIVATE_SCRIPTS_ENV, TARGETS_DIR, capture_command,
    find_script, script_dirs, target_folder,
};
use std::path::{Path, PathBuf};
use wolf_tools::golden_support::gpu_parity::{Parity, exact_mask};
use wolf_tools::golden_support::{
    Verdict, class_indices, frame_hash, native_runs, save_image, score_with, volatile_mask,
    worst_tile,
};
use wolf_tools::{game_data, golden_support, png_out};

pub(crate) enum TargetRun {
    Skipped(String),
    Done(Vec<Outcome>, Box<Replay>),
}

/// Prints what differs between the two rasterizers at each checkpoint, and writes the frames of
/// those that differ into `dir`: the CPU's, the GPU's and the changed pixels.
pub(crate) fn report_parity(alias: &str, dir: &Path, parity: &[(String, Parity)]) -> Step {
    for (name, both) in parity {
        let flag = if both.diff.percent() > PARITY_REPORT_PERCENT {
            "  ABOVE 0.1%"
        } else {
            ""
        };
        println!("[sw_vs_gpu] {alias} {name}: {}{flag}", both.diff);
        if both.diff.differing > 0 {
            let changed = exact_mask(&both.cpu, &both.gpu);
            for (suffix, image) in [("sw", &both.cpu), ("gpu", &both.gpu), ("diff", &changed)] {
                save_image(&dir.join(format!("{name}_{suffix}.png")), image)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn run_target(alias: &str, options: &Options) -> Step<TargetRun> {
    let targets = Path::new(TARGETS_DIR);
    // A catalog checkpoint is looked up when the run starts, after the scripted targets.
    let save = match target_folder(alias) {
        _ if options.game_dir.is_some() => None,
        Some(_) => None,
        None => Some(find_save_golden(targets, alias)?.ok_or_else(|| {
            format!(
                "unknown target {alias:?} (no game, script or save_goldens checkpoint of that name)"
            )
        })?),
    };
    let root = match &options.game_dir {
        Some(dir) => dir.clone(),
        None => {
            let folder = save
                .as_ref()
                .map(|save| save.folder.as_str())
                .or_else(|| target_folder(alias))
                .ok_or_else(|| format!("unknown target {alias:?}"))?;
            targets.join(folder)
        }
    };
    let data_dir = game_data::data_dir(&root);
    if !data_dir.is_dir() {
        return Ok(TargetRun::Skipped(format!(
            "{} not found",
            data_dir.display()
        )));
    }
    let (script, script_label) = match (&options.script, &save) {
        (Some(path), _) => (None, path.clone()),
        (None, Some(save)) => (
            Some(save_golden_script(save, &script_dirs())?),
            save.dir.clone(),
        ),
        (None, None) => {
            let path = find_script(&script_dirs(), alias);
            if !path.is_file() {
                return Ok(TargetRun::Skipped(format!(
                    "{} not found (private scripts: {PRIVATE_SCRIPTS_DIR} or ${PRIVATE_SCRIPTS_ENV})",
                    path.display()
                )));
            }
            (None, path)
        }
    };
    let script = match script {
        Some(script) => script,
        None => {
            let text = std::fs::read_to_string(&script_label)
                .map_err(|error| format!("{}: {error}", script_label.display()))?;
            parse_script(&text).map_err(|why| format!("{}: {why}", script_label.display()))?
        }
    };
    // A script with a `goldens_dir` keeps its goldens, and its renders (`renders_<suffix>`), beside the usual ones;
    // a catalog checkpoint keeps both in its own folders.
    let goldens_dir = script.goldens_dir.clone().unwrap_or("goldens".to_owned());
    let goldens = options.goldens.clone().unwrap_or_else(|| {
        save.as_ref()
            .map_or_else(|| root.join(&goldens_dir), |save| save.dir.clone())
    });
    let renders_dir = options.render_dir.clone().unwrap_or_else(|| {
        save.as_ref().map_or_else(
            || {
                root.join(format!(
                    "renders{}",
                    goldens_dir.strip_prefix("goldens").unwrap_or_default()
                ))
            },
            |save| root.join(SAVE_GOLDEN_RENDERS).join(&save.name),
        )
    });
    let missing_goldens = match &save {
        Some(save) => !goldens.is_dir() || !has_golden(&goldens, &save.name),
        None => !goldens.is_dir(),
    };
    if missing_goldens && !options.engine_only {
        let how = match &save {
            Some(save) => format!(
                "put the native burst of the load in it: {0}.png and {0}/burst.json",
                save.name
            ),
            None => format!("run `{}` on Windows", capture_command(alias)),
        };
        return Ok(TargetRun::Skipped(format!(
            "no goldens in {} ({how})",
            goldens.display(),
        )));
    }
    // How the native side was captured, from the script copy beside it; for a scratch folder
    // (`--native-dir`) its own copy, else its capture log, else the goldens' copy.
    let native_root = options
        .native_dir
        .clone()
        .unwrap_or_else(|| goldens.clone());
    let host = golden_support::resolve_golden_host(
        options.host_locale,
        &[
            native_root.clone(),
            goldens.clone(),
            goldens.join("runs").join("run1"),
        ],
    );
    println!("[host] {alias}: {}", host.describe());
    options.host.set(host.locale);
    let goldens_script = goldens.join("script.toml");
    let goldens_text = if options.engine_only {
        // No native side to read it from: the capture driver's default.
        Some("captured_with = \"hook\"\n".to_owned())
    } else if options.native_dir.is_none() {
        std::fs::read_to_string(&goldens_script).ok()
    } else {
        std::fs::read_to_string(native_root.join("script.toml"))
            .ok()
            .or_else(|| {
                let log = std::fs::read_to_string(native_root.join("capture_log.json")).ok()?;
                golden_support::json_after(&log, "capture")?
                    .starts_with("\"frame_hook\"")
                    .then(|| "captured_with = \"hook\"\n".to_owned())
            })
            .or_else(|| std::fs::read_to_string(&goldens_script).ok())
    };
    let script = script
        .captured_with_goldens(goldens_text.as_deref())
        .map_err(|why| format!("{}: {why}", goldens_script.display()))?;
    if options.print_plan {
        for (tick, row) in plan_rows(&script) {
            println!("{tick:>7}  {row}");
        }
    }
    let seed = match &save {
        Some(save) => Some(SeedSave::from_checkpoint(save)?),
        None => SeedSave::load(&root, &script)?,
    };
    let mut replayed = replay(
        &data_dir,
        &goldens,
        &native_root,
        &script,
        seed.as_ref(),
        options,
    )?;
    let gpu_dir = renders_dir.join("sw_vs_gpu");
    report_parity(alias, &gpu_dir, &replayed.parity)?;
    if options.engine_only {
        let render_root = std::env::var_os("GOLDEN_RENDERS_DIR")
            .map_or_else(|| renders_dir.clone(), PathBuf::from);
        engine_frames(alias, &render_root.join("gold"), &replayed)?;
        return Ok(TargetRun::Done(Vec::new(), Box::new(replayed)));
    }
    // A scratch native folder renders beside, not over, the goldens' renders.
    let render_root = if options.native_dir.is_some() && options.render_dir.is_none() {
        root.join("renders/scratch")
    } else {
        renders_dir
    };
    let (renders, diffs, natives) = (
        render_root.join("gold"),
        render_root.join("diff"),
        render_root.join("best_native"),
    );
    let mut bursts = std::mem::take(&mut replayed.bursts).into_iter();
    let mut outcomes = Vec::new();
    for ((spec, actual, at), characters) in replayed.checkpoints.iter().zip(&replayed.characters) {
        let CheckpointSpec {
            name, class, masks, ..
        } = spec;
        let burst = bursts.next().flatten();
        let golden_path = native_root.join(format!("{name}.png"));
        if options.run_clusters.contains(name) {
            print_run_clusters(alias, &goldens, name, actual);
        }
        if options.shift_clusters.contains(name) {
            print_shift_clusters(alias, &goldens, name, actual, characters);
        }
        let mut outcome = Outcome {
            target: save
                .as_ref()
                .map_or_else(|| alias.to_owned(), |save| save.name.clone()),
            name: name.clone(),
            class: *class,
            result: Err(format!("no golden frame {}", golden_path.display())),
            masked: None,
            mask: None,
            engine_at: at.clone(),
            save_folder: save.as_ref().map(|save| save.folder.clone()),
            best_run: None,
            probe: None,
            cluster_lines: Vec::new(),
            clusters: Vec::new(),
            class_mask: None,
            burst: None,
            last_frame_similarity: None,
            engine_frame: None,
            native_frame: None,
            worst_tile: None,
        };
        // The pair that decides the checkpoint: the best of the burst, or the engine frame at the
        // plan tick against the golden.
        let scored = match burst {
            Some(Err(why)) => {
                outcome.result = Err(why);
                None
            }
            Some(Ok(found)) => {
                let BurstMatch {
                    report,
                    score,
                    mask,
                    engine,
                    native,
                } = found;
                outcome.last_frame_similarity =
                    last_frame_similarity(&goldens, &golden_path, name, actual);
                outcome.burst = Some(report);
                Some((score, mask, engine, native))
            }
            None if golden_path.is_file() => {
                let golden = image::open(&golden_path)
                    .map_err(|error| format!("{}: {error}", golden_path.display()))?
                    .to_rgba8();
                let reference = reference_frame(&goldens, name, &golden)?;
                let volatile = volatile_mask(&reference, &native_runs(&goldens, name));
                match score_with(actual, &golden, &volatile) {
                    Ok((score, mask)) => {
                        outcome.last_frame_similarity = Some(score.similarity);
                        Some((score, mask, actual.clone(), golden))
                    }
                    Err(why) => {
                        outcome.result = Err(why);
                        None
                    }
                }
            }
            None => None,
        };
        let engine_path = renders.join(format!("{name}.png"));
        match scored {
            Some((score, mask, engine, native)) => {
                save_image(&engine_path, &engine)?;
                let native_path = natives.join(format!("{name}.png"));
                save_image(&native_path, &native)?;
                let mask_path = diffs.join(format!("{name}_gold_diff.png"));
                save_image(&mask_path, &mask)?;
                let class_path = diffs.join(format!("{name}_gold_mask.png"));
                png_out::save_indexed_png(
                    &class_path,
                    &class_indices(&mask),
                    &golden_support::CLASS_PALETTE,
                )?;
                outcome.class_mask = Some(class_path);
                outcome.clusters = cluster_boxes(&mask);
                outcome.worst_tile = worst_tile(&mask);
                outcome.engine_frame = Some(engine_path);
                outcome.native_frame = Some(native_path);
                outcome.mask = Some(mask_path);
                outcome.best_run = best_run_diff(&goldens, name, &engine);
                if score.verdict != Verdict::Pass {
                    outcome.probe = layout_probe(&engine, &native);
                }
                if options.masks {
                    outcome.cluster_lines = diff_clusters(&mask);
                    if !masks.is_empty() {
                        outcome.masked = Some(masked_misses(&mask, masks));
                    }
                }
                outcome.result = Ok(score);
            }
            None => save_image(&engine_path, actual)?,
        }
        outcomes.push(outcome);
    }
    Ok(TargetRun::Done(outcomes, Box::new(replayed)))
}

/// `--engine-only`: writes each checkpoint's engine frame to `renders` and lists its key numbers (the
/// tick, the mean level of [`mean_level`] and the frame hash), which stand in for a score.
pub(crate) fn engine_frames(alias: &str, renders: &Path, replayed: &Replay) -> Step<()> {
    for (spec, frame, at) in &replayed.checkpoints {
        let path = renders.join(format!("{}.png", spec.name));
        save_image(&path, frame)?;
        println!(
            "[engine] {alias} {:<22} {at}  mean level {:>6.2}  hash {:016x}  {}",
            spec.name,
            mean_level(frame),
            frame_hash(frame),
            path.display()
        );
    }
    Ok(())
}

/// The frame whose repeat captures give the checkpoint's volatile pixels: the goldens' own
/// `NAME.png`, which is the golden itself unless `--native-dir` points the native side elsewhere.
pub(crate) fn reference_frame(
    goldens: &Path,
    name: &str,
    fallback: &image::RgbaImage,
) -> Step<image::RgbaImage> {
    let path = goldens.join(format!("{name}.png"));
    if path.is_file() {
        Ok(image::open(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?
            .to_rgba8())
    } else {
        Ok(fallback.clone())
    }
}

/// The single-frame similarity of a burst checkpoint: the engine frame at the plan tick against the
/// burst's last frame (`NAME.png`), as the checkpoint was scored before bursts. `None` when that
/// frame is missing or cannot be compared.
pub(crate) fn last_frame_similarity(
    goldens: &Path,
    golden_path: &Path,
    name: &str,
    actual: &image::RgbaImage,
) -> Option<f64> {
    let golden = image::open(golden_path).ok()?.to_rgba8();
    let reference = reference_frame(goldens, name, &golden).ok()?;
    let volatile = volatile_mask(&reference, &native_runs(goldens, name));
    score_with(actual, &golden, &volatile)
        .ok()
        .map(|(score, _)| score.similarity)
}
