use super::*;
use pretty_assertions::assert_eq;
use wolf_core::picture::{PictureAction, PictureChange, PictureCommand};
use wolf_core::picture_effect::PictureEffect;

fn view<'a>(runner: &'a EventRunner, player: &'a Player) -> HudView<'a> {
    HudView {
        runner,
        player,
        perf: PerfStats {
            fps: 60.0,
            tick_us: 120,
            draw_us: 340,
            ticks: 14_820,
            probe_us: None,
            pacing: None,
            memory: None,
            phases: None,
            gpu: None,
        },
        audio: AudioStatus::default(),
        textures: None,
        stream: None,
        fault_count: 0,
        recent_faults: &[],
        warning_count: 0,
        recent_warnings: &[],
        system: None,
        recent_trace: &[],
    }
}

fn show(runner: &mut EventRunner, id: i32, source: PictureSource) {
    runner.world.pictures.apply(PictureCommand {
        ids: (id, id),
        delay: 0,
        action: PictureAction::Show {
            source,
            change: PictureChange::default(),
        },
    });
}

fn texts(lines: &[Line]) -> Vec<String> {
    lines.iter().map(text_of).collect()
}

#[test]
fn tabs_toggle_cycle_and_close() {
    let mut hud = DiagnosticHud::new();
    assert!(!hud.is_open());
    hud.toggle(HudTab::Pictures);
    assert_eq!(hud.tab(), HudTab::Pictures);
    hud.toggle(HudTab::Variables);
    assert_eq!(hud.tab(), HudTab::Variables);
    hud.toggle(HudTab::Variables);
    assert_eq!(hud.tab(), HudTab::None, "the open tab toggles off");
    let seen: Vec<HudTab> = (0..6)
        .map(|_| {
            hud.cycle();
            hud.tab()
        })
        .collect();
    assert_eq!(
        seen,
        [
            HudTab::Engine,
            HudTab::Pictures,
            HudTab::Variables,
            HudTab::Audio,
            HudTab::Events,
            HudTab::None
        ],
        "the touch gesture's sequence"
    );
    hud.toggle(HudTab::Engine);
    hud.close();
    assert!(!hud.is_open());
}

#[test]
fn the_old_tab_names_are_aliases() {
    assert_eq!(HudTab::EngineOverview, HudTab::Engine);
    assert_eq!(HudTab::PictureStack, HudTab::Pictures);
    assert_eq!(HudTab::VariableAudio, HudTab::Variables);
}

#[test]
fn next_and_prev_are_inverses_around_the_ring() {
    let mut tab = HudTab::None;
    for _ in 0..6 {
        assert_eq!(tab.next().prev(), tab);
        tab = tab.next();
    }
    assert_eq!(tab, HudTab::None);
    assert_eq!(HudTab::Engine.label(), "Engine (F1)");
    assert_eq!(HudTab::None.label(), "");
}

#[test]
fn keys_are_taken_only_when_the_hud_has_a_use_for_them() {
    let mut hud = DiagnosticHud::new();
    assert!(!hud.handle(HudKey::Close), "nothing to close");
    assert!(!hud.handle(HudKey::PageNext), "not on the variable tab");
    assert!(!hud.handle(HudKey::TabNext), "closed");
    assert!(!hud.handle(HudKey::ScrollDown), "closed");
    assert!(hud.handle(HudKey::Engine));
    assert_eq!(hud.tab(), HudTab::Engine);
    assert!(!hud.handle(HudKey::PagePrevious));
    assert!(hud.handle(HudKey::Variables));
    assert!(hud.handle(HudKey::PageNext));
    assert_eq!(hud.page(), 1);
    assert!(hud.handle(HudKey::Close));
    assert!(!hud.is_open());
}

#[test]
fn tab_keys_walk_the_five_tabs_and_wrap_without_closing() {
    let mut hud = DiagnosticHud::new();
    assert!(hud.handle(HudKey::Audio));
    assert_eq!(hud.tab(), HudTab::Audio);
    assert!(hud.handle(HudKey::TabNext));
    assert_eq!(hud.tab(), HudTab::Events);
    assert!(hud.handle(HudKey::TabNext));
    assert_eq!(
        hud.tab(),
        HudTab::Engine,
        "past the last tab, back to the first"
    );
    assert!(hud.handle(HudKey::TabPrev));
    assert_eq!(hud.tab(), HudTab::Events);
    assert!(hud.handle(HudKey::Events));
    assert!(!hud.is_open(), "the events key toggles it off");
}

#[test]
fn scrolling_stays_inside_the_list_and_resets_with_the_tab() {
    let mut hud = DiagnosticHud::new();
    assert!(!hud.handle_scroll(3, 10), "closed panel takes no wheel");
    assert!(!hud.handle_drag(-30, 10), "or drag");
    hud.toggle(HudTab::Pictures);
    assert!(hud.handle_scroll(3, 10));
    assert_eq!(hud.scroll(), 3);
    assert!(hud.handle_scroll(100, 10));
    assert_eq!(hud.scroll(), 9, "the last line stays reachable, no further");
    assert!(hud.handle_scroll(-100, 10));
    assert_eq!(hud.scroll(), 0);
    hud.scroll_down(10);
    hud.toggle(HudTab::Events);
    assert_eq!(hud.scroll(), 0, "a new tab starts at the top");
    hud.scroll_down(10);
    hud.cycle();
    assert_eq!(hud.scroll(), 0);
}

#[test]
fn a_drag_scrolls_one_line_past_a_few_pixels_and_ignores_a_wobble() {
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Events);
    assert!(!hud.handle_drag(8, 10), "a wobble");
    assert!(!hud.handle_drag(-8, 10));
    assert!(hud.handle_drag(-20, 10), "finger up: toward the end");
    assert_eq!(hud.scroll(), 1);
    assert!(hud.handle_drag(20, 10), "finger down: toward the top");
    assert_eq!(hud.scroll(), 0);
}

#[test]
fn the_variable_page_resets_the_scroll() {
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Variables);
    hud.scroll_down(10);
    hud.page_next();
    assert_eq!((hud.page(), hud.scroll()), (1, 0));
}

#[test]
fn paging_wraps_and_only_moves_on_the_variable_tab() {
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Engine);
    hud.page_next();
    assert_eq!(hud.page(), 0);
    hud.toggle(HudTab::Variables);
    hud.page_previous();
    assert_eq!(hud.page(), VARIABLE_PAGES - 1);
    hud.page_next();
    assert_eq!(hud.page(), 0);
}

#[test]
fn a_closed_hud_draws_nothing() {
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let mut frame = FrameBuffer::new(64, 48);
    let before = frame.clone();
    DiagnosticHud::new().render(&mut frame, &view(&runner, &player), 1);
    assert_eq!(frame, before);
    let mut canvas = OverlayCanvas::from_framebuffer(&mut frame);
    DiagnosticHud::new().render_overlay(&mut canvas, &view(&runner, &player));
    assert_eq!(frame, before, "the overlay path writes nothing either");
}

fn window(width: u32, height: u32) -> Vec<Color> {
    vec![Color::TRANSPARENT; width as usize * height as usize]
}

#[test]
fn an_open_panel_dims_the_window_and_draws_a_rounded_card() {
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let (w, h) = (640, 480);
    let mut pixels = window(w, h);
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Engine);
    hud.render_overlay(
        &mut OverlayCanvas::from_slice(w, h, &mut pixels),
        &view(&runner, &player),
    );
    let at = |x: usize, y: usize| pixels[y * w as usize + x];
    assert_eq!(
        at(0, 0),
        BACKDROP.blend_over(Color::TRANSPARENT),
        "the backdrop"
    );
    let layout = DiagnosticLayout::new(w, h);
    let mid = (w as usize / 2, h as usize - 40);
    assert_eq!(
        at(mid.0, mid.1),
        CARD.blend_over(BACKDROP.blend_over(Color::TRANSPARENT)),
        "the card over the backdrop"
    );
    let corner = at(
        usize::try_from(layout.card.x).unwrap(),
        usize::try_from(layout.card.y).unwrap(),
    );
    assert_eq!(
        corner,
        BACKDROP.blend_over(Color::TRANSPARENT),
        "the corner is rounded off"
    );
}

#[test]
fn the_panel_scales_with_the_window_not_the_frame() {
    let small = DiagnosticLayout::new(640, 480);
    let big = DiagnosticLayout::new(2560, 1440);
    assert_eq!(small.scale, 1);
    assert_eq!(big.scale, 3);
    assert!(big.rows() > 0 && big.columns() > small.columns());
    // The row height grows with the glyphs.
    let rows_at = |l: &DiagnosticLayout| l.body.height / (l.scale * ROW_H);
    assert!(rows_at(&big) > 0);
}

#[test]
fn the_layout_stays_inside_the_window_at_every_size() {
    for (w, h) in [
        (0, 0),
        (1, 1),
        (100, 80),
        (320, 240),
        (640, 480),
        (1060, 2376),
        (2344, 2156),
        (1920, 1080),
        (3840, 2160),
    ] {
        let l = DiagnosticLayout::new(w, h);
        let right = |b: HudBounds| i64::from(b.x) + i64::from(b.width);
        let bottom = |b: HudBounds| i64::from(b.y) + i64::from(b.height);
        assert!(right(l.card) <= i64::from(w), "{w}x{h}");
        assert!(bottom(l.card) <= i64::from(h), "{w}x{h}");
        if w >= 320 {
            assert!(right(l.close) <= right(l.card), "{w}x{h} close");
            for (_, tab) in l.tabs.into_iter().flatten() {
                assert!(right(tab) <= right(l.card), "{w}x{h} tab");
                assert!(tab.x >= l.card.x, "{w}x{h} tab");
            }
            assert!(bottom(l.body) <= bottom(l.card), "{w}x{h} body");
        }
        // Drawing any tab into any size never panics.
        let runner = EventRunner::new();
        let player = Player::new(0, 0);
        let mut pixels = window(w, h);
        for tab in HudTab::ALL {
            let mut hud = DiagnosticHud::new();
            hud.toggle(tab);
            hud.render_overlay(
                &mut OverlayCanvas::from_slice(w, h, &mut pixels),
                &view(&runner, &player),
            );
        }
    }
}

#[test]
fn tabs_wrap_onto_more_lines_on_a_narrow_phone() {
    let wide = DiagnosticLayout::new(1280, 720);
    let narrow = DiagnosticLayout::new(280, 560);
    let lines = |l: &DiagnosticLayout| {
        let mut ys: Vec<i32> = l.tabs.into_iter().flatten().map(|(_, b)| b.y).collect();
        ys.dedup();
        ys.len()
    };
    assert_eq!(lines(&wide), 1);
    assert!(lines(&narrow) > 1, "five pills do not fit one 280 px line");
    for (_, tab) in narrow.tabs.into_iter().flatten() {
        assert!(
            i64::from(tab.x) + i64::from(tab.width)
                <= i64::from(narrow.close.x) + i64::from(narrow.close.width)
        );
    }
}

fn center(bounds: HudBounds) -> (i32, i32) {
    (
        bounds.x + i32::try_from(bounds.width / 2).unwrap(),
        bounds.y + i32::try_from(bounds.height / 2).unwrap(),
    )
}

#[test]
fn a_press_while_closed_is_not_taken() {
    let mut hud = DiagnosticHud::new();
    assert!(!hud.handle_click(10, 10, 640, 480));
}

#[test]
fn clicking_a_tab_pill_opens_that_tab() {
    let layout = DiagnosticLayout::new(1280, 720);
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Engine);
    for (tab, bounds) in layout.tabs.into_iter().flatten() {
        if tab == HudTab::Engine {
            continue;
        }
        let (x, y) = center(bounds);
        assert!(hud.handle_click(x, y, 1280, 720));
        assert_eq!(hud.tab(), tab);
        hud.toggle(HudTab::Engine);
    }
}

#[test]
fn the_close_box_and_the_backdrop_close_the_panel() {
    let layout = DiagnosticLayout::new(1280, 720);
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Pictures);
    let (x, y) = center(layout.close);
    assert!(hud.handle_click(x, y, 1280, 720));
    assert!(!hud.is_open());

    hud.toggle(HudTab::Pictures);
    assert!(hud.handle_click(1, 1, 1280, 720), "the backdrop is taken");
    assert!(!hud.is_open(), "and closes it");
}

#[test]
fn a_press_on_the_card_is_taken_and_leaves_it_open() {
    let layout = DiagnosticLayout::new(1280, 720);
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Engine);
    let (x, y) = center(layout.body);
    assert!(hud.handle_click(x, y, 1280, 720));
    assert_eq!(hud.tab(), HudTab::Engine);
}

#[test]
fn the_page_buttons_turn_the_variable_page_only_on_the_variable_tab() {
    let layout = DiagnosticLayout::new(1280, 720);
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Engine);
    let (px, py) = center(layout.next_page);
    assert!(
        hud.handle_click(px, py, 1280, 720),
        "taken, but only a card press"
    );
    assert_eq!(hud.page(), 0);
    assert!(hud.is_open());

    hud.toggle(HudTab::Variables);
    assert!(hud.handle_click(px, py, 1280, 720));
    assert_eq!(hud.page(), 1);
    let (bx, by) = center(layout.prev_page);
    assert!(hud.handle_click(bx, by, 1280, 720));
    assert!(hud.handle_click(bx, by, 1280, 720));
    assert_eq!(hud.page(), VARIABLE_PAGES - 1, "wraps before the first");
}

#[test]
fn the_scroll_extent_counts_the_scrolling_lines_of_the_open_tab() {
    let mut runner = EventRunner::new();
    for id in 1..=7 {
        show(&mut runner, id, PictureSource::File(format!("P{id}.png")));
    }
    let player = Player::new(0, 0);
    let mut hud = DiagnosticHud::new();
    assert_eq!(hud.scroll_extent(&view(&runner, &player)), 0, "closed");
    hud.toggle(HudTab::Pictures);
    assert_eq!(
        hud.scroll_extent(&view(&runner, &player)),
        7,
        "the table, not its titles"
    );
}

fn painted(hud: &DiagnosticHud, runner: &EventRunner, w: u32, h: u32) -> Vec<Color> {
    let player = Player::new(0, 0);
    let mut pixels = window(w, h);
    hud.render_overlay(
        &mut OverlayCanvas::from_slice(w, h, &mut pixels),
        &view(runner, &player),
    );
    pixels
}

#[test]
fn scrolling_changes_what_the_pictures_tab_draws() {
    let mut runner = EventRunner::new();
    for id in 1..=40 {
        show(&mut runner, id, PictureSource::File(format!("P{id}.png")));
    }
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Pictures);
    let top = painted(&hud, &runner, 640, 480);
    hud.scroll_down(40);
    hud.scroll_down(40);
    let scrolled = painted(&hud, &runner, 640, 480);
    assert_ne!(top, scrolled, "the rows moved");
}

#[test]
fn the_engine_tab_reports_the_hero_and_no_clip() {
    let mut runner = EventRunner::new();
    runner.tile_size = 32;
    let mut player = Player::new(15, 21);
    player.facing = wolf_core::Direction::Down;
    let lines = texts(&engine_lines(&view(&runner, &player)));
    assert!(lines[0].contains("FPS: 60.0"), "{lines:?}");
    assert!(lines[0].contains("tick: 120us"), "{lines:?}");
    assert!(lines[0].contains("Ticks: 14820"), "{lines:?}");
    assert!(lines[1].contains("TileSize: 32px"), "{lines:?}");
    assert!(lines[2].contains("Tile (15, 21)"), "{lines:?}");
    assert!(lines[2].contains("Pixel (480, 672)"), "{lines:?}");
    assert!(lines[3].contains("Facing: Down"), "{lines:?}");
    assert!(lines[3].trim_end().ends_with("No-Clip: OFF"), "{lines:?}");
    runner.world.no_clip = true;
    let lines = texts(&engine_lines(&view(&runner, &player)));
    assert!(lines[3].trim_end().ends_with("No-Clip: ON"), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("Main: Idle")), "{lines:?}");
}

#[test]
fn the_engine_tab_shows_the_pacing_line_when_the_host_measures_it() {
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let mut shown = view(&runner, &player);
    let without = texts(&engine_lines(&shown));
    assert!(!without.iter().any(|l| l.contains("Pacing")), "{without:?}");
    shown.perf.pacing = Some(PacingHud {
        present_p95_us: 16_900,
        present_p99_us: 33_300,
        hitches: 2,
        late_1ms: 120,
        late_4ms: 9,
        double_ticks: 3,
    });
    let lines = texts(&engine_lines(&shown));
    assert_eq!(
        lines[1].trim_end(),
        "Pacing: present p95: 16.9ms p99: 33.3ms hitches: 2 late>1ms: 120 late>4ms: 9 double: 3"
    );
    assert_eq!(lines.len(), without.len() + 1);
    assert_eq!(lines[0], without[0], "the FPS line stays first");
}

#[test]
fn the_engine_and_picture_tabs_show_the_memory_line_when_the_host_measures_it() {
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let mut shown = view(&runner, &player);
    let is_memory = |lines: &[String]| lines.iter().any(|l| l.starts_with("Mem:"));
    assert!(!is_memory(&texts(&engine_lines(&shown))));
    assert!(!is_memory(&texts(&picture_lines(&shown))));

    shown.perf.memory = Some(MemoryStats {
        vm_rss_mib: Some(123.4),
        vm_hwm_mib: Some(150.0),
        texture_used_mib: 12.34,
        texture_budget_mib: Some(64.0),
        texture_evictions: 5,
        glyph_cache_count: 420,
    });
    let expected = "Mem: RSS 123M HWM 150M | Textures: 12.3M/64.0M (5 evicted) | Glyphs: 420";
    for lines in [texts(&engine_lines(&shown)), texts(&picture_lines(&shown))] {
        let memory: Vec<&String> = lines.iter().filter(|l| l.starts_with("Mem:")).collect();
        assert_eq!(memory.len(), 1, "{lines:?}");
        assert_eq!(memory[0].trim_end(), expected);
    }
}

#[test]
fn the_engine_tab_breaks_the_frame_into_phases_when_the_host_measures_them() {
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let mut shown = view(&runner, &player);
    let is_phases = |lines: &[String]| lines.iter().any(|l| l.starts_with("Phases:"));
    assert!(!is_phases(&texts(&engine_lines(&shown))));
    let phases = PhaseTimes {
        vm_us: 120,
        scene_prep_us: 15,
        render_us: 640,
        ui_us: 80,
    };
    assert_eq!(phases.total_us(), 855);
    shown.perf.phases = Some(phases);
    let lines = texts(&engine_lines(&shown));
    let found: Vec<&String> = lines.iter().filter(|l| l.starts_with("Phases:")).collect();
    assert_eq!(found.len(), 1, "{lines:?}");
    assert_eq!(
        found[0].trim_end(),
        "Phases: VM 120us | Prep 15us | Render 640us | UI 80us"
    );
    // The Slint panel's engine cards carry it too.
    let snapshot = DiagnosticHud::snapshot_of(HudTab::Engine, 0, &shown, false);
    let cells = format!("{:?}", snapshot.rows);
    assert!(
        cells.contains("Phases") && cells.contains("640us"),
        "{cells}"
    );
}

#[test]
fn the_engine_tab_shows_the_gpu_frame() {
    use crate::gpu::{GpuFrameStats, GpuHud};
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let mut shown = view(&runner, &player);
    let gpu_lines = |shown: &HudView<'_>| -> Vec<String> {
        texts(&engine_lines(shown))
            .into_iter()
            .filter(|l| l.starts_with("GPU:"))
            .map(|l| l.trim_end().to_owned())
            .collect()
    };
    assert!(
        gpu_lines(&shown).is_empty(),
        "no line without a GPU renderer"
    );
    shown.perf.gpu = Some(GpuHud {
        stats: GpuFrameStats {
            draw_calls: 12,
            instances: 840,
            effects: 2,
            uploads: 1,
            upload_bytes: 4000,
            color_pages: 1,
            mask_pages: 0,
            standalone: 1,
            resident: 42,
            vram_bytes: 18 * 1024 * 1024,
        },
        gpu_frames: 900,
    });
    assert_eq!(
        gpu_lines(&shown),
        [
            "GPU: 12 calls 840 quads 2 fx | up 1 (4K) | pages 1+0 std 1 res 42 | VRAM 18.0M | frames 900"
        ]
    );
}

#[test]
fn the_memory_line_dashes_what_the_host_cannot_read() {
    // No process figures off Linux and Android, and no texture budget on a desktop.
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let mut shown = view(&runner, &player);
    shown.perf.memory = Some(MemoryStats::default());
    let lines = texts(&engine_lines(&shown));
    assert!(
        lines
            .iter()
            .any(|l| l.trim_end() == "Mem: RSS - HWM - | Textures: 0.0M/- (0 evicted) | Glyphs: 0"),
        "{lines:?}"
    );
}

#[test]
fn the_memory_line_sits_under_the_pacing_line() {
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let mut shown = view(&runner, &player);
    shown.perf.pacing = Some(PacingHud::default());
    shown.perf.memory = Some(MemoryStats::default());
    let lines = texts(&engine_lines(&shown));
    assert!(lines[0].starts_with("FPS:"), "{lines:?}");
    assert!(lines[1].starts_with("Pacing:"), "{lines:?}");
    assert!(lines[2].starts_with("Mem:"), "{lines:?}");
}

#[test]
fn the_engine_tab_counts_the_faults_and_lists_the_recent_ones() {
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let mut shown = view(&runner, &player);
    let lines = texts(&engine_lines(&shown));
    assert_eq!(lines.last().map(String::as_str), Some("Faults: 0"));
    let recent = [
        "T5 Map 3 (1, 2) MissingPicture: picture \"a.png\" not found".to_owned(),
        "T9 Map 4 (6, 7) Hang: event never ended".to_owned(),
    ];
    shown.fault_count = 12;
    shown.recent_faults = &recent;
    let lines = texts(&engine_lines(&shown));
    let at = lines
        .iter()
        .position(|l| l == "Faults: 12")
        .expect("the count");
    assert_eq!(lines[at + 1], format!("  {}", recent[0]));
    assert_eq!(lines[at + 2], format!("  {}", recent[1]));
    assert_eq!(lines.len(), at + 3);
}

#[test]
fn warnings_are_listed_apart_from_the_fault_count() {
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let mut shown = view(&runner, &player);
    let warnings = [
        "T1 Map 2 (3, 4) MissingSprite: sprite \"a.png\" not found".to_owned(),
        "T2 Map 2 (5, 6) MissingImage: tileset \"b.png\" not found".to_owned(),
    ];
    shown.warning_count = 4;
    shown.recent_warnings = &warnings;
    let lines = engine_lines(&shown);
    let rows = texts(&lines);
    let at = rows
        .iter()
        .position(|l| l == "Faults: 0  Warnings: 4")
        .expect("the header names the warnings");
    assert_eq!(lines[at][1].color, VALUE, "no hard fault, so not red");
    assert_eq!(lines[at][3].color, CAUTION);
    assert_eq!(rows[at + 1], format!("  {}", warnings[0]));
    assert_eq!(rows[at + 2], format!("  {}", warnings[1]));
    assert_eq!(lines[at + 1][0].color, CAUTION);
    assert_eq!(rows.len(), at + 3);

    shown.fault_count = 1;
    let lines = engine_lines(&shown);
    let header = lines
        .iter()
        .find(|line| text_of(line) == "Faults: 1  Warnings: 4")
        .expect("both counts");
    assert_eq!(header[1].color, WARN);
}

#[test]
fn the_fault_header_is_plain_without_warnings() {
    assert_eq!(text_of(&fault_header(0, 0)), "Faults: 0");
    assert_eq!(fault_header(0, 0).len(), 2);
    assert_eq!(text_of(&fault_header(3, 0)), "Faults: 3");
}

#[test]
fn a_streamed_game_shows_how_much_of_it_is_stored() {
    const MB: u64 = 1024 * 1024;
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let mut shown = view(&runner, &player);
    let without = texts(&engine_lines(&shown));
    assert!(!without.iter().any(|l| l.contains("Stream")), "{without:?}");
    shown.stream = Some(StreamProgress {
        cached_bytes: 42 * MB,
        total_bytes: 180 * MB,
        state: StreamState::Downloading,
    });
    let lines = texts(&engine_lines(&shown));
    assert_eq!(lines[4], "Stream: 42/180 MB (23%) [Downloading...]");
    assert_eq!(lines.len(), without.len() + 1);
    shown.stream = Some(StreamProgress {
        cached_bytes: 180 * MB,
        total_bytes: 180 * MB,
        state: StreamState::Complete,
    });
    let lines = texts(&engine_lines(&shown));
    assert_eq!(
        lines[4],
        "Stream: 180/180 MB (100%) [Complete - Offline Ready]"
    );
}

#[test]
fn the_stream_percentage_is_whole_and_never_past_a_hundred() {
    let progress = |cached_bytes, total_bytes| StreamProgress {
        cached_bytes,
        total_bytes,
        state: StreamState::Paused,
    };
    assert_eq!(progress(0, 0).percent(), 100, "nothing to download");
    assert_eq!(progress(1, 3).percent(), 33);
    assert_eq!(progress(5, 3).percent(), 100);
    assert_eq!(progress(u64::MAX, u64::MAX).percent(), 100);
    assert_eq!(progress(0, 10).summary(), "0/0 MB (0%) [Paused]");
}

#[test]
fn the_picture_tab_lists_pictures_by_z_then_id() {
    let mut runner = EventRunner::new();
    for (id, source) in [
        (3, PictureSource::File("Picture/Cloud.png".to_owned())),
        (1, PictureSource::File("Picture/Sky.png".to_owned())),
        (
            2,
            PictureSource::Window {
                file: "SystemFile/WindowBase.png".to_owned(),
                width: 240,
                height: 80,
            },
        ),
    ] {
        show(&mut runner, id, source);
    }
    runner.world.pictures.apply(PictureCommand {
        ids: (3, 3),
        delay: 0,
        action: PictureAction::Effect(PictureEffect::ZOrder(-1)),
    });
    let player = Player::new(0, 0);
    let lines = texts(&picture_lines(&view(&runner, &player)));
    assert!(lines[0].contains("Active Pictures: 3"), "{lines:?}");
    assert!(lines[1].starts_with("ID"), "{lines:?}");
    let ids: Vec<&str> = lines[2..]
        .iter()
        .map(|l| l.split_whitespace().next().unwrap_or(""))
        .collect();
    assert_eq!(ids, ["3", "1", "2"], "z -1 first, then by id");
    assert!(lines[2].contains("File"), "{lines:?}");
    assert!(lines[2].contains("(0, 0)"), "{lines:?}");
    assert!(lines[2].contains("100x100%"), "{lines:?}");
    assert!(lines[2].contains("255"), "{lines:?}");
    assert!(lines[2].contains("TopLeft"), "{lines:?}");
    assert!(lines[2].ends_with("Picture/Cloud.png"), "{lines:?}");
    assert!(lines[4].contains("Window"), "{lines:?}");
    assert!(lines[4].contains("240x80"), "{lines:?}");
}

#[test]
fn a_file_picture_shows_the_size_of_its_loaded_texture() {
    let mut runner = EventRunner::new();
    show(
        &mut runner,
        1,
        PictureSource::File("Picture/Sky.png".to_owned()),
    );
    show(
        &mut runner,
        2,
        PictureSource::File("Picture/Gone.png".to_owned()),
    );
    let sky = Texture::from_rgba(64, 32, vec![Color::rgba(0, 0, 0, 0); 64 * 32]).unwrap();
    let textures = HashMap::from([("Picture/Sky.png".to_owned(), sky)]);
    let player = Player::new(0, 0);
    let mut hud = view(&runner, &player);
    hud.textures = Some(&textures);
    let lines = texts(&picture_lines(&hud));
    assert!(lines[2].contains("64x32"), "{lines:?}");
    assert!(
        !lines[3].contains("64x32"),
        "an unloaded picture has no size: {lines:?}"
    );
}

#[test]
fn the_variable_tab_pages_through_the_tables() {
    let mut runner = EventRunner::new();
    runner.world.variables.globals.insert(3, -5);
    runner.world.variables.globals.insert(25, 42);
    runner
        .world
        .variables
        .strings
        .insert(0, "Wolfarl".to_owned());
    let player = Player::new(0, 0);
    let first = texts(&variable_lines(&view(&runner, &player), 0, 80)).join("\n");
    assert!(first.contains("V[3]=-5"), "{first}");
    assert!(!first.contains("V[25]="), "{first}");
    assert!(first.contains("page 1/500"), "{first}");
    assert!(first.contains("S[0]=\"Wolfarl\""), "{first}");
    assert!(first.contains("C (no common event running)"), "{first}");
    let second = texts(&variable_lines(&view(&runner, &player), 1, 80)).join("\n");
    assert!(second.contains("V[25]=42"), "{second}");
    assert!(!second.contains("V[3]="), "{second}");
}

#[test]
fn the_audio_tab_names_the_playing_tracks_and_levels() {
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let bgm = BgmTrack::from_percents("BGM/Town01.mid".to_owned(), 100, 100);
    let mut hud_view = view(&runner, &player);
    hud_view.audio = AudioStatus {
        bgm: Some(&bgm),
        bgs: None,
        se_voices: 2,
        levels: Some(AudioLevels {
            master: 80,
            bgm: 70,
            se: 60,
        }),
        soundfont: Some("Built-in"),
        telemetry: None,
    };
    let lines = texts(&audio_lines(&hud_view));
    assert!(lines[1].contains("\"BGM/Town01.mid\""), "{lines:?}");
    assert!(lines[2].contains("None"), "{lines:?}");
    assert!(lines[3].contains('2'), "{lines:?}");
    let all = lines.join("\n");
    assert!(all.contains("Master: 80% BGM: 70% SE: 60%"), "{all}");
    assert!(all.contains("SoundFont: Built-in"), "{all}");
    let bare = texts(&audio_lines(&view(&runner, &player))).join("\n");
    assert!(bare.contains("Master: - BGM: - SE: -"), "{bare}");
}

#[test]
fn audio_telemetry_renders_in_engine_and_audio_tabs() {
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let telemetry = AudioTelemetry {
        latency_ms: 12.34,
        buffer_ms: 4.0,
        sample_rate: 48_000,
        burst_frames: 96,
        buffer_frames: 192,
        low_latency: true,
        xruns: 2,
        reopens: 1,
    };
    let mut hud_view = view(&runner, &player);
    // A host without telemetry shows none of it.
    let bare = texts(&engine_lines(&hud_view)).join("\n");
    assert!(!bare.contains("Audio Latency"), "{bare}");
    let bare = texts(&audio_lines(&hud_view)).join("\n");
    assert!(!bare.contains("Stream & Latency"), "{bare}");

    hud_view.audio.telemetry = Some(telemetry);
    let engine = texts(&engine_lines(&hud_view)).join("\n");
    assert!(
        engine.contains("Audio Latency: 12.3 ms (buf 4.0 ms, 48000 Hz, xruns 2, reopens 1)"),
        "{engine}"
    );
    let audio = texts(&audio_lines(&hud_view)).join("\n");
    assert!(audio.contains("Stream & Latency"), "{audio}");
    assert!(
        audio.contains("Audio Delay: 12.3 ms (buffer 4.0 ms)"),
        "{audio}"
    );
    assert!(audio.contains("Performance Mode: LowLatency"), "{audio}");
    assert!(
        audio.contains("Stream Format: 48000 Hz \u{2022} burst 96f \u{2022} buf 192f"),
        "{audio}"
    );
    assert!(
        audio.contains("Stream Health: xruns: 2 \u{2022} reopens: 1"),
        "{audio}"
    );
    // The panel's cards carry the same rows.
    let cards = engine_cards(&hud_view, false);
    assert!(
        cards.iter().any(|row| row.text().contains("Audio Latency")),
        "the Performance card shows the delay"
    );
}

#[test]
fn the_audio_delay_is_colored_by_how_long_it_is() {
    let at = |latency_ms: f32| AudioTelemetry {
        latency_ms,
        ..AudioTelemetry::default()
    };
    assert_eq!(at(10.0).latency_color(), GOOD);
    assert_eq!(at(45.0).latency_color(), GOOD);
    assert_eq!(at(45.1).latency_color(), CAUTION);
    assert_eq!(at(100.0).latency_color(), CAUTION);
    assert_eq!(at(180.0).latency_color(), WARN);
    let standard = AudioTelemetry::default().stream_lines();
    assert!(texts(&standard).join("\n").contains("Standard / Shared"));
}

#[test]
fn the_variable_grid_uses_as_many_columns_as_the_card_holds() {
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let shown = view(&runner, &player);
    let cells_in_a_row = |columns: usize| {
        let lines = texts(&variable_lines(&shown, 0, columns));
        let first = lines.iter().find(|l| l.contains("V[0]=")).expect("a V row");
        first.matches("V[").count()
    };
    assert_eq!(cells_in_a_row(120), 4, "a wide card: the four columns");
    assert_eq!(cells_in_a_row(62), 3, "a phone");
    assert_eq!(cells_in_a_row(30), 1, "a sliver still lists the variables");
    assert_eq!(cells_in_a_row(0), 1);
}

#[test]
fn the_variable_tab_no_longer_carries_the_mixer() {
    let runner = EventRunner::new();
    let player = Player::new(0, 0);
    let lines = texts(&variable_lines(&view(&runner, &player), 0, 80));
    assert!(
        !lines.iter().any(|l| l.contains("Audio Mixer")),
        "{lines:?}"
    );
    assert!(lines[0].starts_with("Variables (page 1/500"), "{lines:?}");
}

#[test]
fn the_events_tab_lists_actors_and_the_parallel_runners() {
    let mut runner = EventRunner::new();
    let event = crate::test_support::test_event(4, 3, 5, Vec::new());
    runner
        .actors
        .push(wolf_core::actor::EventActor::new(&event));
    let player = Player::new(0, 0);
    let (pinned, rows) = event_parts(&view(&runner, &player));
    let pinned = texts(&pinned);
    assert!(pinned[0].contains("Event actors: 1"), "{pinned:?}");
    assert!(pinned[1].contains("Main: Idle"), "{pinned:?}");
    assert!(
        pinned
            .iter()
            .any(|l| l.contains("Parallel Common Events: 0 active"))
    );
    assert!(
        pinned.last().is_some_and(|l| l.starts_with("ID")),
        "{pinned:?}"
    );
    let rows = texts(&rows);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].starts_with('4'), "{rows:?}");
    assert!(rows[0].contains("(3, 5)"), "{rows:?}");
}

#[test]
fn the_snapshot_of_a_closed_panel_is_empty() {
    let (runner, player) = (EventRunner::new(), Player::new(0, 0));
    let snapshot = DiagnosticHud::new().snapshot(&view(&runner, &player), false);
    assert_eq!(snapshot.tab, HudTab::None);
    assert!(snapshot.pinned.is_empty() && snapshot.rows.is_empty());
}

#[test]
fn the_engine_snapshot_carries_the_tones_of_the_console() {
    let (runner, player) = (EventRunner::new(), Player::new(0, 0));
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Engine);
    let snapshot = hud.snapshot(&view(&runner, &player), false);
    // The first card's title, then its first row.
    assert_eq!(snapshot.rows[0].text(), "Performance");
    let first = &snapshot.rows[1];
    assert_eq!(first.cells[0].text, "FPS:");
    assert_eq!(first.cells[0].tone, HudTone::Label);
    assert_eq!(first.cells[1].text, "60.0");
    assert_eq!(first.cells[1].tone, HudTone::Value);
    assert!(
        snapshot
            .rows
            .iter()
            .any(|row| row.text() == "Interpreters" && row.cells[0].tone == HudTone::Title),
        "a heading keeps its tone"
    );
    let indented = snapshot
        .rows
        .iter()
        .find(|row| row.text().trim_start().starts_with("Main:"))
        .expect("the main interpreter's row");
    assert_eq!(indented.indent, 0, "a card keeps its own margin");
    assert_eq!(indented.cells[0].text, "Main:");
}

#[test]
fn the_engine_tab_is_four_cards_with_a_title_a_body_and_a_blank_row_each() {
    let (runner, player) = (EventRunner::new(), Player::new(0, 0));
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Engine);
    let snapshot = hud.snapshot(&view(&runner, &player), false);
    let titles: Vec<String> = snapshot
        .rows
        .iter()
        .filter(|row| row.panel == HudPanel::Top)
        .map(HudRow::text)
        .collect();
    assert_eq!(
        titles,
        [
            "Performance",
            "World & Camera",
            "Interpreters",
            "Diagnostics"
        ]
    );
    // Every card closes with a bottom row and a blank row of no card, and has a body between.
    let mut rows = snapshot.rows.iter().peekable();
    let mut cards = 0;
    while let Some(row) = rows.next() {
        assert_eq!(row.panel, HudPanel::Top, "a card starts with its title");
        let mut body = 0;
        loop {
            let next = rows.next().expect("a card ends in a bottom row");
            match next.panel {
                HudPanel::Middle => body += 1,
                HudPanel::Bottom => {
                    body += 1;
                    break;
                }
                other => panic!("{other:?} inside a card"),
            }
        }
        assert!(body >= 1);
        let blank = rows.next().expect("a blank row after the card");
        assert!(blank.cells.is_empty() && blank.panel == HudPanel::None);
        cards += 1;
    }
    assert_eq!(cards, 4);
}

#[test]
fn the_console_still_lists_the_engine_lines_in_one_run() {
    let (runner, player) = (EventRunner::new(), Player::new(0, 0));
    let lines = engine_lines(&view(&runner, &player));
    let text = texts(&lines);
    let at = |needle: &str| {
        text.iter()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("{needle} is listed"))
    };
    assert_eq!(at("FPS:"), 0);
    assert!(at("FPS:") < at("Map:") && at("Map:") < at("Hero: Tile"));
    assert!(at("Hero: Tile") < at("Interpreters") && at("Interpreters") < at("Main:"));
    assert!(at("Main:") < at("Faults:"));
}

#[test]
fn the_columns_of_a_snapshot_are_its_widest_row() {
    let (mut runner, player) = (EventRunner::new(), Player::new(0, 0));
    show(&mut runner, 7, PictureSource::File("sky.png".to_owned()));
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Pictures);
    let snapshot = hud.snapshot(&view(&runner, &player), false);
    let header = snapshot.pinned.last().expect("the column titles");
    // The eight fixed columns are 59 characters and a gap of 2 follows each of the nine.
    assert_eq!(
        header.columns(),
        59 + 11 + 8 * 2,
        "Source/Text is 11 characters"
    );
    assert_eq!(
        snapshot.columns(),
        snapshot
            .pinned
            .iter()
            .chain(&snapshot.rows)
            .map(HudRow::columns)
            .max()
            .unwrap()
    );
    assert!(snapshot.columns() >= header.columns());
}

#[test]
fn a_sideways_drag_pans_the_rows_within_their_overflow() {
    let mut hud = DiagnosticHud::new();
    assert!(!hud.handle_pan(-30, 10), "closed");
    hud.toggle(HudTab::Pictures);
    assert!(!hud.handle_pan(-4, 10), "a wobble");
    assert!(!hud.handle_pan(30, 10), "already at the left");
    assert!(hud.handle_pan(-30, 10), "finger left: toward the right end");
    assert_eq!(hud.pan(), PAN_STEP);
    for _ in 0..10 {
        hud.handle_pan(-30, 10);
    }
    assert_eq!(hud.pan(), 10, "never past the overflow");
    assert!(!hud.handle_pan(-30, 10));
    assert!(hud.handle_pan(30, 10), "finger right: back");
    assert_eq!(hud.pan(), 10 - PAN_STEP);
    // Another tab starts at the left.
    hud.toggle(HudTab::Variables);
    assert_eq!(hud.pan(), 0);
}

#[test]
fn a_narrow_snapshot_gives_each_pair_a_row() {
    let (runner, player) = (EventRunner::new(), Player::new(0, 0));
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Engine);
    let wide = hud.snapshot(&view(&runner, &player), false);
    let narrow = hud.snapshot(&view(&runner, &player), true);
    assert_eq!(wide.rows[1].cells.len(), 8, "four pairs across");
    assert_eq!(
        narrow.rows[1..5]
            .iter()
            .map(HudRow::text)
            .collect::<Vec<_>>(),
        ["FPS: 60.0", "tick: 120us", "draw: 340us", "Ticks: 14820"]
    );
    let all = |snapshot: &HudSnapshot| -> Vec<String> {
        snapshot
            .rows
            .iter()
            .flat_map(|row| row.cells.iter().map(|cell| cell.text.clone()))
            .collect()
    };
    assert_eq!(all(&wide), all(&narrow), "the same words, in more rows");
}

#[test]
fn the_picture_snapshot_is_a_table_of_cells() {
    let (mut runner, player) = (EventRunner::new(), Player::new(0, 0));
    show(&mut runner, 7, PictureSource::File("sky.png".to_owned()));
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Pictures);
    let snapshot = hud.snapshot(&view(&runner, &player), false);
    let header = snapshot.pinned.last().expect("the column titles");
    assert_eq!(
        header
            .cells
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        [
            "ID",
            "Z",
            "Type",
            "Position",
            "Size",
            "Scale",
            "Alpha",
            "Anchor",
            "Source/Text"
        ]
    );
    assert!(header.cells.iter().all(|cell| cell.tone == HudTone::Title));
    assert_eq!(snapshot.rows.len(), 1);
    let row = &snapshot.rows[0];
    assert_eq!(row.cells[0].text, "7");
    assert_eq!(row.cells[2].text, "File");
    assert_eq!(row.cells[8].text, "sky.png");
    assert_eq!(row.cells[8].width, 0, "the last column takes the rest");
    assert_eq!(snapshot.pinned[0].text(), "Active Pictures: 1");
}

#[test]
fn the_variable_snapshot_has_a_section_for_each_table() {
    let (runner, player) = (EventRunner::new(), Player::new(0, 0));
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Variables);
    let snapshot = hud.snapshot(&view(&runner, &player), false);
    assert_eq!(snapshot.pinned[0].text(), "Variables (page 1/500)");
    let titles: Vec<String> = snapshot
        .rows
        .iter()
        .filter(|row| row.cells.len() == 1 && row.cells[0].tone == HudTone::Label)
        .map(HudRow::text)
        .collect();
    assert_eq!(titles, ["V", "Sys", "S", "C (no common event running)"]);
    // Twenty numbers four across: five rows, each of four fixed-width cells.
    let first = &snapshot.rows[1];
    assert_eq!(first.cells.len(), 4);
    assert_eq!(first.cells[0].text, "V[0]=0");
    assert_eq!(first.cells[0].width, 18);
    let narrow = hud.snapshot(&view(&runner, &player), true);
    assert_eq!(narrow.rows[1].cells.len(), 2, "two across on a narrow card");
    assert_eq!(snapshot.page, 0);
    assert_eq!(snapshot.pages, VARIABLE_PAGES);
}

#[test]
fn the_event_snapshot_lists_the_actors_under_their_column_titles() {
    let (runner, player) = (EventRunner::new(), Player::new(0, 0));
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Events);
    let snapshot = hud.snapshot(&view(&runner, &player), false);
    let header = snapshot.pinned.last().expect("the column titles");
    assert_eq!(header.cells[0].text, "ID");
    assert_eq!(header.cells.len(), 6);
    assert_eq!(snapshot.rows.len(), runner.actors.len());
}

#[test]
fn an_external_panel_keeps_the_press_for_its_renderer() {
    let mut hud = DiagnosticHud::new();
    assert!(!hud.handle_click(5, 5, 100, 100), "closed: the game's");
    hud.toggle(HudTab::Engine);
    hud.set_external(true);
    assert!(hud.handle_click(5, 6, 100, 200), "open: taken");
    assert!(hud.is_open(), "the layout of the console did not close it");
    assert_eq!(
        hud.take_press(),
        Some(HudPress {
            x: 5,
            y: 6,
            width: 100,
            height: 200
        })
    );
    assert_eq!(hud.take_press(), None, "taken once");
    hud.set_external(false);
    assert!(hud.handle_click(0, 0, 640, 480));
    assert_eq!(hud.take_press(), None, "the console took it itself");
}

#[test]
fn the_copy_of_a_closed_panel_is_nothing() {
    let (runner, player) = (EventRunner::new(), Player::new(0, 0));
    assert_eq!(
        DiagnosticHud::new().export_text(&view(&runner, &player)),
        None
    );
}

#[test]
fn the_copy_of_the_variable_tab_is_every_variable_that_is_set_and_not_one_page() {
    let (mut runner, player) = (EventRunner::new(), Player::new(0, 0));
    let scope = EventScope {
        map_id: 0,
        event_id: 0,
    };
    runner.world.variables.set_int(scope, 2_000_007, 42);
    runner.world.variables.set_int(scope, 2_000_000 + 9_990, -3);
    runner.world.variables.set_int(scope, 9_000_001, 5);
    runner
        .world
        .variables
        .set_string(3_002_999, "line one\nline two");
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Variables);
    let text = hud.export_text(&view(&runner, &player)).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    // The engine's own system variables are set too; the ones this test wrote are all there,
    // and a zero is not.
    for wanted in [
        "V[7]=42",
        "V[9990]=-3",
        "Sys[1]=5",
        "S[2999]=\"line one\\nline two\"",
    ] {
        assert!(lines.contains(&wanted), "{wanted} missing: {text}");
    }
    assert!(!lines.contains(&"V[0]=0"));
}

#[test]
fn the_copy_of_a_table_tab_lines_up_its_columns() {
    let (mut runner, player) = (EventRunner::new(), Player::new(0, 0));
    show(
        &mut runner,
        1,
        PictureSource::File("\u{65e5}\u{672c}.png".to_owned()),
    );
    let mut hud = DiagnosticHud::new();
    hud.toggle(HudTab::Pictures);
    let text = hud.export_text(&view(&runner, &player)).unwrap();
    assert!(text.contains("Active Pictures: 1"), "{text}");
    assert!(
        text.contains("\u{65e5}\u{672c}.png"),
        "Japanese text stays text: {text}"
    );
    let title = text.lines().find(|line| line.starts_with("ID")).unwrap();
    let row = text.lines().find(|line| line.starts_with('1')).unwrap();
    let column = |line: &str| line.find("Size").or_else(|| line.find("0x0"));
    assert!(column(title).is_some() || column(row).is_some(), "{text}");
}

#[test]
fn the_report_holds_every_tab_and_the_faults() {
    let (runner, player) = (EventRunner::new(), Player::new(0, 0));
    let faults = ["map 3 event 4: missing picture".to_owned()];
    let mut report_view = view(&runner, &player);
    report_view.fault_count = 1;
    report_view.recent_faults = &faults;
    let report = DiagnosticHud::report_text(&report_view);
    for heading in [
        "## Engine",
        "## Pictures",
        "## Audio",
        "## Events",
        "## Variables",
        "## Faults (1)",
    ] {
        assert!(report.contains(heading), "{heading} missing: {report}");
    }
    assert!(report.ends_with("map 3 event 4: missing picture\n"));
    assert!(!report.contains("## Warnings"), "{report}");
}

#[test]
fn the_report_lists_warnings_when_there_are_any() {
    let (runner, player) = (EventRunner::new(), Player::new(0, 0));
    let warnings = ["map 3: sprite \"a.png\" not found".to_owned()];
    let mut report_view = view(&runner, &player);
    report_view.warning_count = 1;
    report_view.recent_warnings = &warnings;
    let report = DiagnosticHud::report_text(&report_view);
    assert!(
        report.contains("## Warnings (1)\nmap 3: sprite \"a.png\" not found\n"),
        "{report}"
    );
    assert!(report.ends_with("## Faults (0)\n"), "{report}");
}

#[test]
fn a_wide_character_takes_two_columns_of_the_panel() {
    assert_eq!(display_columns("ab"), 2);
    assert_eq!(display_columns("\u{65e5}\u{672c}a"), 5);
}

#[test]
fn the_report_adds_compat_picture_details_self_variables_and_the_trace() {
    let mut runner = EventRunner::new();
    show(&mut runner, 3, PictureSource::File("a.png".to_owned()));
    runner.world.pictures.apply(PictureCommand {
        ids: (3, 3),
        delay: 0,
        action: PictureAction::Effect(PictureEffect::Flash {
            color: [200, 100, 100],
            duration: 30,
        }),
    });
    let event = crate::test_support::test_event(4, 3, 5, Vec::new());
    runner
        .actors
        .push(wolf_core::actor::EventActor::new(&event));
    let scope = EventScope {
        map_id: runner.map_id,
        event_id: 4,
    };
    assert!(runner.world.variables.set_int(scope, 1_100_002, 17));
    let cself = runner.world.common_selves.get_mut(9);
    cself.set_int(42, 5);
    cself.set_string(6, "hi");
    let player = Player::new(0, 0);
    let info = wolf_core::SystemInfo {
        footer_byte: 0xC4,
        ..wolf_core::SystemInfo::default()
    };
    let trace = ["t=1 cmd ev=4 p=0 ce=- ip=0 op=121 args=[]".to_owned()];
    let mut report_view = view(&runner, &player);
    report_view.system = Some(&info);
    report_view.recent_trace = &trace;
    let report = DiagnosticHud::report_text(&report_view);
    for needle in [
        "## Compat & Call Stack\n",
        "footer_byte=0xC4",
        "CompatProfile: ",
        "Main call stack (0 frames):",
        "## Picture Details\n",
        "P3 z=",
        "blend=normal",
        "effects=[tint=",
        "Self[2]=17 (map event 4)",
        "## Recent Trace (1)\nt=1 cmd ev=4 p=0 ce=- ip=0 op=121 args=[]\n",
    ] {
        assert!(report.contains(needle), "{needle} missing: {report}");
    }
    let selves = super::report::common_selves_of(&runner, &[9]);
    assert_eq!(
        selves,
        "C[6]=\"hi\" (common event 9)\nC[42]=5 (common event 9)\n"
    );
}
