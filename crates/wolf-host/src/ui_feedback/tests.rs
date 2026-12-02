use super::*;

const RATES: [u32; 5] = [8_000, 22_050, 44_100, 48_000, 96_000];

fn settings(master: u32, se: u32) -> PlayerSettings {
    PlayerSettings {
        master_volume: master,
        se_volume: se,
        ..PlayerSettings::default()
    }
}

#[test]
fn each_cue_lasts_what_it_promises_at_every_rate() {
    for rate in RATES {
        for cue in UiCue::ALL {
            let samples = synthesize(cue, rate);
            let expected = u64::from(rate) * u64::from(cue.duration_ms()) / 1_000;
            assert_eq!(samples.len() as u64, expected, "{cue:?} at {rate} Hz");
        }
    }
    assert_eq!(UiCue::FocusTick.duration_ms(), 6);
    assert_eq!(UiCue::ToggleLatch.duration_ms(), 10);
    assert_eq!(UiCue::SheetThud.duration_ms(), 15);
    assert_eq!(UiCue::LaunchChime.duration_ms(), 100);
}

#[test]
fn every_sample_is_finite_and_well_under_full_scale() {
    for rate in RATES {
        for cue in UiCue::ALL {
            let samples = synthesize(cue, rate);
            assert!(
                samples.iter().all(|s| s.is_finite()),
                "{cue:?} at {rate} Hz"
            );
            let peak = samples.iter().fold(0.0_f32, |top, s| top.max(s.abs()));
            assert!(peak <= 0.6, "{cue:?} peaks at {peak}: headroom for the mix");
            assert!(peak >= 0.2, "{cue:?} peaks at {peak}: it must be heard");
        }
    }
}

#[test]
fn no_cue_clicks_at_its_start_or_end() {
    for rate in RATES {
        for cue in UiCue::ALL {
            let samples = synthesize(cue, rate);
            let (first, last) = (samples[0], samples[samples.len() - 1]);
            assert!(first.abs() < 1e-6, "{cue:?} starts at {first}");
            assert!(last.abs() < 1e-6, "{cue:?} ends at {last}");
            // No step anywhere: the biggest jump between neighbours stays a fraction of the peak
            // (the tick's own partial is near 2.6 kHz, a few samples a cycle at the lowest rate).
            let jump = samples
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).abs())
                .fold(0.0_f32, f32::max);
            assert!(jump < 0.45, "{cue:?} at {rate} Hz jumps {jump}");
        }
    }
}

#[test]
fn no_cue_leaves_a_dc_offset() {
    for rate in RATES {
        for cue in UiCue::ALL {
            let samples = synthesize(cue, rate);
            let mean = samples.iter().sum::<f32>() / samples.len() as f32;
            assert!(mean.abs() < 0.005, "{cue:?} at {rate} Hz has mean {mean}");
        }
    }
}

#[test]
fn a_cue_sounds_from_its_first_few_samples() {
    // Under 16 ms to playing: the sound does not wait on a long fade-in (the chime's is 3 ms).
    for cue in UiCue::ALL {
        let samples = synthesize(cue, 48_000);
        let first_audible = samples.iter().position(|s| s.abs() > 0.02).unwrap();
        assert!(
            first_audible < 48 * 4,
            "{cue:?} starts at sample {first_audible}"
        );
    }
}

#[test]
fn the_cues_are_distinct_and_the_chime_is_the_longest() {
    let sounds = UiSounds::new(48_000);
    for (i, a) in UiCue::ALL.iter().enumerate() {
        for b in &UiCue::ALL[i + 1..] {
            assert_ne!(sounds.samples(*a).len(), sounds.samples(*b).len());
        }
    }
    let longest = UiCue::ALL
        .iter()
        .max_by_key(|cue| sounds.samples(**cue).len())
        .unwrap();
    assert_eq!(*longest, UiCue::LaunchChime);
}

#[test]
fn the_four_sounds_fit_in_fifty_kibibytes_at_any_rate() {
    for rate in RATES {
        let sounds = UiSounds::new(rate);
        assert!(
            sounds.footprint_bytes() <= 50 * 1024,
            "{rate} Hz holds {} bytes",
            sounds.footprint_bytes()
        );
    }
    // A rate beyond the range is brought into it, and the footprint with it.
    let huge = UiSounds::new(u32::MAX);
    assert_eq!(huge.rate(), MAX_RATE);
    assert!(huge.footprint_bytes() <= 50 * 1024);
    assert_eq!(UiSounds::new(0).rate(), MIN_RATE);
    // The usual rate is about half the budget.
    assert!(UiSounds::default().footprint_bytes() < 30 * 1024);
}

#[test]
fn synthesis_is_deterministic() {
    for cue in UiCue::ALL {
        assert_eq!(synthesize(cue, 44_100), synthesize(cue, 44_100));
    }
}

#[test]
fn the_players_sliders_scale_the_cue_and_zero_mutes_it() {
    assert_eq!(cue_gain(&settings(100, 100)), Some(1.0));
    assert_eq!(cue_gain(&settings(50, 50)), Some(0.25));
    assert_eq!(cue_gain(&settings(100, 0)), None, "sound effects muted");
    assert_eq!(cue_gain(&settings(0, 100)), None, "master muted");
    assert_eq!(cue_gain(&settings(0, 0)), None);
    // A slider past its end is held at it.
    assert_eq!(cue_gain(&settings(900, 100)), Some(1.0));
}

#[test]
fn the_ui_sounds_switch_mutes_the_cues_and_nothing_else() {
    let mut muted = settings(100, 100);
    muted.ui_sounds = false;
    assert_eq!(cue_gain(&muted), None, "switched off");
    // The sliders are not touched: the sound effects' own gain is still full.
    assert_eq!(Volumes::from_settings(&muted).effects(), 1.0);
    // Switched on again, the sliders scale the cue as before.
    muted.ui_sounds = true;
    assert_eq!(cue_gain(&muted), Some(1.0));
    let mut half = settings(50, 50);
    assert_eq!(cue_gain(&half), Some(0.25));
    half.ui_sounds = false;
    assert_eq!(cue_gain(&half), None);
}

#[test]
fn a_frame_plays_its_strongest_cue_and_the_first_of_equals() {
    use UiCue::*;
    assert_eq!(UiCue::strongest(&[]), None);
    assert_eq!(UiCue::strongest(&[FocusTick]), Some(FocusTick));
    assert_eq!(UiCue::strongest(&[FocusTick, SheetThud]), Some(SheetThud));
    assert_eq!(
        UiCue::strongest(&[LaunchChime, SheetThud]),
        Some(LaunchChime)
    );
    assert_eq!(
        UiCue::strongest(&[FocusTick, ToggleLatch, FocusTick]),
        Some(ToggleLatch)
    );
    assert_eq!(UiCue::strongest(&[SheetThud, SheetThud]), Some(SheetThud));
}

#[test]
fn the_queue_keeps_order_drops_repeats_and_is_bounded() {
    use UiCue::*;
    let mut queue = CueQueue::new();
    assert!(queue.is_empty());
    queue.push(FocusTick);
    queue.push(FocusTick);
    queue.push(SheetThud);
    queue.push(FocusTick);
    assert!(!queue.is_empty());
    assert_eq!(queue.take(), vec![FocusTick, SheetThud, FocusTick]);
    assert!(queue.is_empty(), "taking empties it");
    assert_eq!(queue.take(), Vec::new());

    for i in 0..100 {
        queue.push(if i % 2 == 0 { FocusTick } else { ToggleLatch });
    }
    assert_eq!(queue.take().len(), CueQueue::LIMIT);
    queue.push(LaunchChime);
    queue.clear();
    assert!(queue.is_empty());
}
