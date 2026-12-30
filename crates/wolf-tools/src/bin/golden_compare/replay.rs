//! Running a script's operations through the engine.

use crate::collect::{Collector, IDLE_SWEEP_TICKS, idle_sweep, shadow_pass};
use crate::game::{Replay, characters_at, picture_draw_is_bilinear, start_host};
use crate::keys::{Keys, press, step_with_keys};
use crate::options::Options;
use crate::oracle::run_oracle;
use crate::save_golden::{SeedSave, seeded_saves};
use crate::script::{Op, Script, Step, WaitClock, input_holds};
use crate::state::capture_state;
use crate::tapes::lead_ticks;
use crate::timeline::TimelineAudio;
use crate::trace::{
    diagnostic_hides_and_probe, print_font_state, print_map_events, print_pictures,
    trace_map_state, trace_message_state, watch_picture,
};
use std::collections::BTreeSet;
use std::path::Path;
use wolf_host::EngineHost;
use wolf_tools::golden_support::gpu_parity::GpuParity;
use wolf_tools::golden_support::{frame_image, read_burst_info};

pub(crate) fn replay(
    data_dir: &Path,
    goldens: &Path,
    native_root: &Path,
    script: &Script,
    seed: Option<&SeedSave>,
    options: &Options,
) -> Step<Replay> {
    // The game's own saves (command 220) stay in memory: the oracle compares
    // against what the engine wrote, and no file reaches the disk. A script
    // that starts from a saved game finds its files there before the first tick.
    let saves = seeded_saves(seed);
    let audio = options.audio_json.is_some().then(TimelineAudio::default);
    let (mut host, sync) = start_host(data_dir, saves.clone(), options, audio.as_ref())?;
    let mut oracles = Vec::new();
    let mut oracle_steps = 0;
    let mut keys = Keys::new(script.release_latency_ticks);
    let mut checkpoints = Vec::new();
    let mut characters = Vec::new();
    let mut states = Vec::new();
    let mut gpu = options.compare_gpu.then(GpuParity::new).transpose()?;
    if let Some(gpu) = &gpu {
        println!("[sw_vs_gpu] adapter: {}", gpu.adapter());
    }
    let mut parity = Vec::new();
    let list_pictures = options.pictures;
    let trace_map = options.trace_map;
    let trace_every = options.trace_every;
    let trace_message = options.trace_message;
    let trace_font = options.trace_font;
    if trace_font {
        print_font_state(&host, "boot (before the script's first tick)");
    }
    let mut ticks = 0u64;
    let mut clock = WaitClock::new(script.ups_milli);
    let sweeping = options.tick_sweep.is_some() || options.idle_sweep.is_some();
    // The checkpoints whose frames after the plan tick come from the shadow pass.
    let (holds, gives) = input_holds(
        script,
        |name| read_burst_info(native_root, name).is_some(),
        options.tick_slack,
    );
    let held_names: BTreeSet<String> = if sweeping {
        BTreeSet::new()
    } else {
        script
            .steps
            .iter()
            .enumerate()
            .filter_map(|(index, op)| match op {
                Op::Checkpoint(spec) if holds.contains(&index) => Some(spec.name.clone()),
                _ => None,
            })
            .collect()
    };
    let collector = std::cell::RefCell::new(if sweeping {
        Collector::none()
    } else {
        let mut collector = Collector::plan_held(
            script,
            goldens,
            native_root,
            options.tick_slack,
            &held_names,
        );
        collector.bilinear = picture_draw_is_bilinear(data_dir);
        collector
    });
    // The frame of a tick some burst window covers, drawn after the tick's step.
    let collect = |host: &mut EngineHost, tick: u64| {
        if collector.borrow().wants(tick) {
            host.render();
            let frame = std::sync::Arc::new(frame_image(host.presentation()));
            collector.borrow_mut().record(tick, &frame);
        }
    };
    collect(&mut host, 0);
    // The map the replay is on and the script tick it was entered at.
    let map_watch = std::cell::Cell::new((host.events.map_id, 0u64));
    let held = options
        .tape
        .as_ref()
        .map_or(0, |tape| tape.held_ticks(script.ups_milli));
    let run = |host: &mut EngineHost, keys: &mut Keys, count: u32, ticks: &mut u64| {
        for _ in 0..count {
            let before = host.player.position();
            if let Some(audio) = &audio {
                audio.tick.set(ticks.saturating_add(1));
            }
            if *ticks >= held {
                host.events.world.random().set_tape_held(false);
            }
            step_with_keys(host, keys);
            *ticks += 1;
            watch_picture(host, *ticks);
            collect(host, *ticks);
            if let Some((first, last, every)) = trace_message
                && (first..=last).contains(ticks)
                && (*ticks - first).is_multiple_of(every)
            {
                trace_message_state(host, *ticks);
            }
            if host.events.map_id != map_watch.get().0 {
                if trace_map == Some(map_watch.get().0) {
                    trace_map_state(host, *ticks - map_watch.get().1, "left the map");
                }
                map_watch.set((host.events.map_id, *ticks));
                if trace_map == Some(host.events.map_id) {
                    print_map_events(&host.map);
                    trace_map_state(host, 0, "arrived");
                }
            } else if trace_map == Some(host.events.map_id) {
                let since = *ticks - map_watch.get().1;
                if since.is_multiple_of(trace_every) && since <= 2400 {
                    trace_map_state(host, since, "");
                }
            }
            if list_pictures && host.player.position() != before {
                println!(
                    "  hero moved at tick {}: {:?} -> {:?} (map {}, busy {}, scope {:?}, forced route {}, {:?} steps of {} unit(s))",
                    *ticks,
                    before,
                    host.player.position(),
                    host.events.map_id,
                    host.events.is_busy(),
                    host.events.interpreter.scope(),
                    host.events.hero.has_forced_route(),
                    host.events.step_unit,
                    host.events.hero.step_units
                );
            }
        }
    };
    let sweep_name = options.tick_sweep.as_ref().map(|(name, ..)| name.as_str());
    let mut sweep_ready = false;
    for (index, op) in script.steps.iter().enumerate() {
        match op {
            Op::Wait(ms) => {
                let mut count = clock.wait(*ms);
                // The wait before the swept checkpoint stops `first` ticks from it.
                if let (Some((_, first, _)), Some(Op::Checkpoint(next))) =
                    (&options.tick_sweep, script.steps.get(index + 1))
                    && Some(next.name.as_str()) == sweep_name
                {
                    count = count.checked_add_signed(*first).ok_or_else(|| {
                        format!("--tick-sweep: {first} ticks is more than the {count} of the wait")
                    })?;
                    sweep_ready = true;
                }
                run(&mut host, &mut keys, count, &mut ticks);
            }
            Op::KeyDown(key) => press(&mut host, &mut keys, key)?,
            Op::KeyUp(key) => keys.up(key)?,
            Op::MouseMove(x, y) => keys.move_to(*x, *y),
            Op::MouseButton(button, held) => keys.button(*button, *held),
            Op::Tap(key, hold) => {
                press(&mut host, &mut keys, key)?;
                run(&mut host, &mut keys, clock.wait(*hold), &mut ticks);
                keys.tap_up(key)?;
            }
            Op::Oracle(file) => {
                oracle_steps += 1;
                // The promoted run's save first, then every captured run's own.
                let mut sources = vec![("golden".to_owned(), goldens.join("Save").join(file))];
                if let Some(seed) = seed.filter(|seed| seed.bytes(file).is_some()) {
                    sources.insert(0, ("seed".to_owned(), seed.dir.join(file)));
                }
                let mut runs: Vec<_> = std::fs::read_dir(goldens.join("runs"))
                    .into_iter()
                    .flatten()
                    .filter_map(Result::ok)
                    .map(|run| run.path())
                    .collect();
                runs.sort();
                for run in runs {
                    let label = run
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    sources.push((label, run.join("Save").join(file)));
                }
                for (source, path) in sources {
                    if path.is_file() {
                        oracles.push(run_oracle(&host, &saves, &path, &source, file, ticks, seed));
                    }
                }
            }
            Op::Checkpoint(spec) => {
                let name = &spec.name;
                if let Some(id) = options.idle_event {
                    let (map, entered) = map_watch.get();
                    let since = ticks - entered;
                    match host.events.actors.iter().find(|a| a.event_id == Some(id)) {
                        Some(actor) => {
                            let (accumulator, cycle) = actor.idle_progress();
                            println!(
                                "  idle at {name}: map {map} entered at script tick {entered}, {since} tick(s) ago \
                                 (script tick {ticks}, + {} sync + {} pre); event {id} accumulator {accumulator}, \
                                 cycle {cycle}, column {}, frequency {}",
                                sync,
                                lead_ticks(options, sync),
                                actor.sheet_column(),
                                actor.animation_frequency
                            );
                        }
                        None => println!("  idle at {name}: map {map} has no event {id}"),
                    }
                }
                let sweep = match (&options.tick_sweep, &options.idle_sweep) {
                    (Some((swept, first, last)), _) if swept == name => {
                        if !sweep_ready {
                            return Err(format!("--tick-sweep: {name} must follow a wait"));
                        }
                        Some((*first, *last))
                    }
                    (_, Some(swept)) if swept == name => {
                        Some((0, i32::try_from(IDLE_SWEEP_TICKS).unwrap_or(i32::MAX)))
                    }
                    _ => None,
                };
                if let Some(range) = sweep {
                    let detail = options.shift_clusters.iter().any(|n| n == name);
                    idle_sweep(
                        &mut host,
                        &keys.input,
                        goldens,
                        name,
                        options.idle_event,
                        range,
                        detail,
                    );
                    return Ok(Replay {
                        oracle_steps,
                        sync,
                        oracles,
                        checkpoints,
                        bursts: Vec::new(),
                        characters,
                        parity,
                        ticks,
                        tape: host.events.world.random().tape_stats(),
                        clock: host.events.world.variables.clock_tape().stats(),
                        alignment: host.events.world.random().tape_alignment(),
                        states,
                        audio: audio.clone(),
                    });
                }
                diagnostic_hides_and_probe(&mut host, name);
                host.render();
                let at = format!(
                    "tick {ticks:>4}, map {} ({}, {}) {:?}, step {} ticks; busy {}, tone {:?}, frozen {}",
                    host.events.map_id,
                    host.player.tile_x,
                    host.player.tile_y,
                    host.player.facing,
                    host.player.step_duration,
                    host.events.is_busy(),
                    host.events.world.screen_tone.offsets(),
                    host.events.world.screen_transition.frozen
                );
                if trace_font {
                    print_font_state(&host, name);
                }
                if list_pictures {
                    print_pictures(&host, name);
                }
                if list_pictures {
                    let hero = &host.events.hero;
                    println!(
                        "  hero at {name}: tile ({}, {}) half {:?} {:?}, graphic {} ({:?}), opacity {}, idle effects {}",
                        host.player.tile_x,
                        host.player.tile_y,
                        host.player.position(),
                        host.player.facing,
                        host.player_texture().is_some(),
                        host.events.world.party.leader(),
                        hero.opacity,
                        hero.effects.is_idle()
                    );
                    println!(
                        "    busy {}, running {}, key permissions {:?}, input down {}",
                        host.events.is_busy(),
                        host.events.interpreter.is_running(),
                        host.events.world.key_permissions,
                        keys.input.down
                    );
                    for actor in &host.events.actors {
                        println!(
                            "    event {:?}: {:?} page {:?} opacity {} sheet column {} pattern {} animation frequency {}",
                            actor.event_id,
                            actor.position(),
                            actor.page,
                            actor.opacity,
                            actor.sheet_column(),
                            actor.pattern,
                            actor.animation_frequency
                        );
                    }
                }
                characters.push(characters_at(&host));
                if options.state_json.is_some() {
                    states.push(capture_state(&host, &spec.name, ticks));
                }
                checkpoints.push((spec.clone(), frame_image(host.presentation()), at));
                if let Some(gpu) = gpu.as_mut() {
                    let both = gpu
                        .compare(&mut host)
                        .map_err(|why| format!("{name}: {why}"))?;
                    parity.push((name.clone(), both));
                }
                run(
                    &mut host,
                    &mut keys,
                    clock.wait(script.checkpoint_ms()),
                    &mut ticks,
                );
            }
        }
    }
    let mut collector = collector.into_inner();
    if !held_names.is_empty() {
        shadow_pass(
            data_dir,
            script,
            seed,
            options,
            (&holds, &gives),
            &mut collector,
        );
    }
    collector.finish();
    Ok(Replay {
        oracle_steps,
        sync,
        oracles,
        checkpoints,
        bursts: collector.results,
        characters,
        parity,
        ticks,
        tape: host.events.world.random().tape_stats(),
        clock: host.events.world.variables.clock_tape().stats(),
        alignment: host.events.world.random().tape_alignment(),
        states,
        audio,
    })
}

// ---------------------------------------------------------------------------
// Per-target run
// ---------------------------------------------------------------------------
