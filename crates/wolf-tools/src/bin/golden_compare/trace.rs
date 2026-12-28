//! Diagnostic printing of the running game: map state, pictures, text and movement routes.

use wolf_host::EngineHost;
use wolf_tools::golden_support::frame_image;

/// One `--trace-map` line: the hero and the camera `since` ticks after the arrival.
pub(crate) fn trace_map_state(host: &EngineHost, since: u64, note: &str) {
    use wolf_core::map_info::character_field::{SCREEN_X, SCREEN_Y};
    let scroll = &host.events.world.screen_scroll;
    let info = &host.events.world.map_info;
    let screen = |field| info.character_field(&info.hero, field).unwrap_or(0);
    println!(
        "  trace map {} +{since}: hero tile ({}, {}) half {:?} {:?} screen ({}, {}), camera {:?}, scroll offset {:?} locked {} moving {}, \
         walk column {} step {}/{} stepping {}, busy {}, forced route {} {note}",
        host.events.map_id,
        host.player.tile_x,
        host.player.tile_y,
        host.player.position(),
        host.player.facing,
        screen(SCREEN_X),
        screen(SCREEN_Y),
        host.events.world.map_info.camera,
        scroll.offset(),
        scroll.is_locked(),
        scroll.is_moving(),
        host.player.animation_column(),
        host.player.step_progress,
        host.player.step_duration,
        host.player.is_moving,
        host.events.is_busy(),
        host.events.hero.has_forced_route(),
    );
}

/// Diagnostics for a frame that differs from the native one, read from the environment so no option
/// reaches the scored runs: `GOLDEN_HIDE_PICTURES=ID,ID` drops those pictures and `GOLDEN_HIDE_EVENTS=ID,ID`
/// makes those map events transparent before the checkpoint is drawn; `GOLDEN_PROBE_PX=X,Y` lists, for that
/// pixel of the frame, the camera, the tile and its layers, the map events standing on it and the pictures.
pub(crate) fn diagnostic_hides_and_probe(host: &mut EngineHost, name: &str) {
    let ids = |var: &str| -> Vec<i64> {
        std::env::var(var)
            .ok()
            .map(|text| {
                text.split(',')
                    .filter_map(|id| id.trim().parse().ok())
                    .collect()
            })
            .unwrap_or_default()
    };
    let hidden_pictures = ids("GOLDEN_HIDE_PICTURES");
    if !hidden_pictures.is_empty() {
        let kept: Vec<_> = host
            .events
            .world
            .pictures
            .restorable()
            .into_iter()
            .filter(|picture| !hidden_pictures.contains(&i64::from(picture.id)))
            .collect();
        host.events.world.pictures.replace(kept);
    }
    let hidden_events = ids("GOLDEN_HIDE_EVENTS");
    for actor in &mut host.events.actors {
        if actor
            .event_id
            .is_some_and(|id| hidden_events.contains(&i64::from(id)))
        {
            actor.opacity = 0;
        }
    }
    // `GOLDEN_PROBE_EVENT=ID,ID` prints those map events' pages: trigger, conditions, graphic and commands.
    for id in ids("GOLDEN_PROBE_EVENT") {
        let Some(event) = host
            .map
            .events
            .iter()
            .find(|event| i64::from(event.id) == id)
        else {
            continue;
        };
        println!(
            "  probe at {name}: map {} event {} at tile ({}, {}), {} page(s)",
            host.events.map_id,
            event.id,
            event.x,
            event.y,
            event.pages.len()
        );
        println!(
            "    self variables {:?}",
            host.events
                .world
                .variables
                .self_vars
                .get(&(host.events.map_id, event.id))
        );
        for (index, page) in event.pages.iter().enumerate() {
            println!(
                "    page {index}: trigger {} conditions ops {:?} vars {:?} values {:?} graphic {:?}",
                page.trigger_type,
                page.condition_operators,
                page.condition_variables,
                page.condition_values,
                page.graphic_name.as_str()
            );
            for command in &page.commands {
                println!(
                    "      {}{} {:?} {:?}",
                    "  ".repeat(usize::from(command.branch_depth)),
                    command.command_type,
                    command.int_args,
                    command
                        .str_args
                        .iter()
                        .map(|text| text.as_str())
                        .collect::<Vec<_>>()
                );
            }
        }
    }
    let Some(pixel) = std::env::var("GOLDEN_PROBE_PX").ok().and_then(|text| {
        let (x, y) = text.split_once(',')?;
        Some((x.trim().parse::<i32>().ok()?, y.trim().parse::<i32>().ok()?))
    }) else {
        return;
    };
    let tile = i32::try_from(host.tile_size()).unwrap_or(32);
    #[allow(clippy::cast_possible_truncation)]
    let (cam_x, cam_y) = (host.camera().x as i32, host.camera().y as i32);
    // The frame may be drawn larger than the game's resolution (the UI scale).
    let scale = i32::try_from(host.presentation().width / host.camera().viewport_width.max(1))
        .unwrap_or(1)
        .max(1);
    let (world_x, world_y) = (pixel.0 / scale + cam_x, pixel.1 / scale + cam_y);
    let (tx, ty) = (world_x.div_euclid(tile), world_y.div_euclid(tile));
    println!(
        "  probe at {name}: pixel {pixel:?} at scale {scale}, camera ({cam_x}, {cam_y}), tile size {tile}, world pixel ({world_x}, {world_y}) = tile ({tx}, {ty})"
    );
    let map = &host.map;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (x, y) = (tx + dx, ty + dy);
            let (Ok(ux), Ok(uy)) = (u32::try_from(x), u32::try_from(y)) else {
                continue;
            };
            if ux >= map.width || uy >= map.height {
                continue;
            }
            let layers: Vec<String> = (0..map.layer_count)
                .map(|layer| {
                    let index = (layer * map.height + uy) * map.width + ux;
                    map.tiles
                        .get(index as usize)
                        .map_or("-".to_owned(), |id| id.to_string())
                })
                .collect();
            println!("    tile ({x}, {y}) layers {layers:?}");
        }
    }
    for actor in &host.events.actors {
        let position = actor.position();
        let graphic = actor
            .event_id
            .and_then(|id| host.map.events.iter().find(|event| event.id == id))
            .zip(actor.page)
            .and_then(|(event, page)| event.pages.get(page))
            .map(|page| (page.graphic_name.as_str().to_owned(), page.graphic_tile_id));
        println!(
            "    event {:?} half {:?} page {:?} sprite {:?} graphic {:?} opacity {}",
            actor.event_id, position, actor.page, actor.sprite, graphic, actor.opacity
        );
    }
    for (id, picture) in host.events.world.pictures.iter() {
        println!(
            "    picture {id}: {:?} z {}",
            picture.source.file(),
            picture.z_order
        );
    }
}

/// `GOLDEN_WATCH_PICTURE=ID`: prints the tick at which that picture appears or goes, and the event
/// that was running.
pub(crate) fn watch_picture(host: &EngineHost, tick: u64) {
    thread_local! {
        static SEEN: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    }
    watch_actor(host, tick);
    let Some(id) = std::env::var("GOLDEN_WATCH_PICTURE")
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok())
    else {
        return;
    };
    let shown = host.events.world.pictures.get(id).is_some();
    if SEEN.with(|seen| seen.replace(Some(shown))) != Some(shown) {
        println!(
            "  watch picture {id} at script tick {tick}: {} (map {}, scope {:?}, call stack {:?}, busy {})",
            if shown { "shown" } else { "gone" },
            host.events.map_id,
            host.events.interpreter.scope(),
            host.events.interpreter.call_stack(),
            host.events.is_busy()
        );
    }
}

/// `GOLDEN_WATCH_EVENT=ID`: prints the ticks at which that map event's shown page or opacity changes,
/// and the tick the map changes.
pub(crate) fn watch_actor(host: &EngineHost, tick: u64) {
    thread_local! {
        static SEEN: std::cell::RefCell<Option<(u32, Option<usize>, u8)>> = const { std::cell::RefCell::new(None) };
    }
    let Some(id) = std::env::var("GOLDEN_WATCH_EVENT")
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
    else {
        return;
    };
    let state = host
        .events
        .actors
        .iter()
        .find(|actor| actor.event_id == Some(id))
        .map(|actor| (host.events.map_id, actor.page, actor.opacity));
    let Some(state) = state else { return };
    if SEEN.with(|seen| seen.replace(Some(state))) != Some(state) {
        println!(
            "  watch event {id} at script tick {tick}: map {} page {:?} opacity {} (scope {:?}, busy {})",
            state.0,
            state.1,
            state.2,
            host.events.interpreter.scope(),
            host.events.is_busy()
        );
    }
}

/// Ticks one step takes at each move speed 0..=6 (the engine's own table).
pub(crate) const STEP_TICKS: [u32; 7] = [64, 32, 16, 8, 4, 2, 1];

/// Prints the commands of the map's events 4 and 5, with each route expanded:
/// the move speed in force at every route command and the frames its step takes.
pub(crate) fn print_map_events(map: &wolf_parsers::WolfMap) {
    println!("  map {} {}x{}", map.name.as_str(), map.width, map.height);
    for event in map.events.iter().filter(|e| e.id == 4 || e.id == 5) {
        println!(
            "  event {} {:?} at ({}, {}), {} page(s)",
            event.id,
            event.name.as_str(),
            event.x,
            event.y,
            event.pages.len()
        );
        for (index, page) in event.pages.iter().enumerate() {
            println!(
                "    page {index}: trigger {}, move type {}, speed {}, route flags {:#x}",
                page.trigger_type,
                page.move_type,
                page.move_speed(),
                page.route_flags
            );
            for command in &page.commands {
                let strings: Vec<_> = command.str_args.iter().map(|s| s.as_str()).collect();
                println!(
                    "      {}{} {:?} {:?}",
                    "  ".repeat(usize::from(command.branch_depth)),
                    command.command_type,
                    command.int_args,
                    strings
                );
                if let Some(route) = &command.route {
                    print_route(route, i32::from(page.move_speed()));
                }
            }
        }
    }
}

/// Lists the pictures `host` shows at the point `name`, with the text of the text pictures.
pub(crate) fn print_pictures(host: &EngineHost, name: &str) {
    println!("  pictures at {name}:");
    for (id, picture) in host.events.world.pictures.iter() {
        let source = match &picture.source {
            wolf_core::picture::PictureSource::File(file) => file.clone(),
            wolf_core::picture::PictureSource::Text(text) => {
                format!("text {:?}", text.plain())
            }
            wolf_core::picture::PictureSource::Window {
                file,
                width,
                height,
            } => {
                format!("window {file} {width}x{height}")
            }
        };
        println!(
            "    {id}: {source} anchor {:?} blend {:?} z {} divisions {:?} pattern {} (shown {}) {:?}",
            picture.anchor,
            picture.blend,
            picture.z_order,
            picture.divisions,
            picture.pattern,
            picture.shown_pattern(),
            picture.look
        );
        if let wolf_core::picture::PictureSource::Text(text) = &picture.source {
            print_text_picture(host, text);
        }
    }
}

/// `--pictures`: a text picture's codes in order, and the face, size, border and shadow the layout
/// gave its first glyph of each line.
pub(crate) fn print_text_picture(host: &EngineHost, text: &wolf_core::text_codes::ExpandedText) {
    let fonts = host.fonts.borrow();
    for line in &text.lines {
        println!("        spans {:?}", line.spans);
    }
    let layout = wolf_render::text_layout::layout_with_images(&fonts, text, |_| None);
    let mut seen = Vec::new();
    for glyph in &layout.glyphs {
        let key = (glyph.font, glyph.size, glyph.style);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let paint = fonts.paint_for(&glyph.style, wolf_render::Color::WHITE);
        println!(
            "        glyph {:?}: slot {} drawn by {:?} size {} border {:?} shadow {:?} at distance {} smooth {} color {}",
            glyph.c,
            glyph.font,
            fonts.drawing_font(glyph.font, glyph.c),
            glyph.size,
            paint.border,
            paint.shadow,
            fonts.shadow_distance(),
            glyph.style.smooth,
            glyph.style.font_color
        );
    }
}

/// `--trace-font`: what decides the weight of the text at a checkpoint. System
/// variable 125 "Font Thickness" (`Thick`) reaches GDI as `lfWeight = Thick * 100`; the engine loads the primary font at
/// the constant `DEFAULT_UI_FONT_WEIGHT` (500) whatever the variable says (from 600 it emboldens
/// a face no heavier than Regular instead), so this prints
/// the face each weight picks, then the codes of the shown message, choices and text pictures.
pub(crate) fn print_font_state(host: &EngineHost, name: &str) {
    let thick = host
        .events
        .world
        .variables
        .system_var(wolf_core::system_info::SYSTEM_FONT_THICKNESS);
    let lf_weight = thick.saturating_mul(100);
    let describe = |weight: i32| {
        u16::try_from(weight)
            .ok()
            .and_then(|weight| host.primary_face_at(weight))
            .map_or_else(
                || "no face".to_owned(),
                |face| format!("{} weight {}", face.family, face.weight),
            )
    };
    let constant = 500;
    println!(
        "  font at {name}: system variable 125 (Thick) {thick}; lfWeight {lf_weight}; primary font {:?}; engine loads (constant {constant}): {}; lfWeight would pick: {}; differ {}",
        host.font_name(0),
        describe(constant),
        describe(lf_weight),
        lf_weight != constant,
    );
    let expand = |raw: &str| wolf_core::text_codes::expand(raw, |_, _| None);
    if let Some(message) = host.events.shown_message() {
        println!("    message codes {:?}", message.text);
        print_text_picture(host, &expand(&message.text));
    }
    if let Some(prompt) = host.events.interpreter.choices() {
        for option in &prompt.options {
            println!("    choice {option:?}");
        }
    }
    for (id, picture) in host.events.world.pictures.iter() {
        if let wolf_core::picture::PictureSource::Text(text) = &picture.source {
            println!("    text picture {id}: {:?}", text.plain());
            print_text_picture(host, text);
        }
    }
}

/// The top row of each text line in the message rows of a 640 x 480 frame: where a run of rows with
/// a bright pixel (`min(r, g, b) > 200`, x 30..609) starts after three rows without one, from
/// y 335 to 449 (the measure of the native line tops).
pub(crate) fn message_line_tops(frame: &image::RgbaImage) -> Vec<u32> {
    let bright = |y: u32| {
        (30..610u32).any(|x| {
            frame
                .get_pixel_checked(x, y)
                .is_some_and(|p| p.0[..3].iter().min().is_some_and(|&m| m > 200))
        })
    };
    let mut tops = Vec::new();
    let mut quiet = 3;
    for y in 335..frame.height().min(450) {
        if bright(y) {
            if quiet >= 3 {
                tops.push(y);
            }
            quiet = 0;
        } else {
            quiet += 1;
        }
    }
    tops
}

/// One `--trace-message` line: the shown message, the interpreter, and the bright pixels
/// (`min(r, g, b) > 200`) of the frame in the message rows, drawn with and without the pictures
/// drawn after the windows.
pub(crate) fn trace_message_state(host: &mut EngineHost, tick: u64) {
    let before = frame_image(host.presentation())
        .pixels()
        .filter(|p| p.0[..3].iter().min().is_some_and(|&m| m > 200))
        .count();
    println!("  frame before this render ink(all) {before}");
    host.render();
    let first = frame_image(host.presentation())
        .pixels()
        .filter(|p| p.0[..3].iter().min().is_some_and(|&m| m > 200))
        .count();
    println!("  first render ink(all) {first}");
    host.render();
    let frame = frame_image(host.presentation());
    if let Ok(dir) = std::env::var("TRACE_MESSAGE_PNG") {
        let _ = frame.save(format!("{dir}/msg_{tick}.png"));
    }
    // The native measure of the message ink: the bright pixels of x 30..609, y 335..399 of a 640 x 480 frame.
    let ink = (335..400u32)
        .flat_map(|y| (30..610u32).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            frame
                .get_pixel_checked(x, y)
                .is_some_and(|p| p.0[..3].iter().min().is_some_and(|&m| m > 200))
        })
        .count();
    let tops = message_line_tops(&frame);
    let message = match host.events.shown_message() {
        None => "none".to_owned(),
        Some(message) => format!(
            "{:?} reveal {:?} complete {} origin {:?}",
            message.text,
            message.reveal(),
            message.is_complete(),
            (
                host.events
                    .world
                    .variables
                    .system_var(wolf_core::system_info::SYSTEM_MESSAGE_WINDOW_X),
                host.events
                    .world
                    .variables
                    .system_var(wolf_core::system_info::SYSTEM_MESSAGE_WINDOW_Y)
            )
        ),
    };
    println!(
        "  msg tick {tick}: {message}; running {} key-wait {} choices {} busy {}; speed (system variable 9) {}; line spacing (158) {}; ink {ink}; line tops {tops:?}",
        host.events.interpreter.is_running(),
        host.events.interpreter.is_waiting_for_key(),
        host.events.interpreter.choices().is_some(),
        host.events.is_busy(),
        host.events.world.variables.system_var(9),
        host.events.world.variables.system_var(158),
    );
}

/// Prints a move route's commands, each move with the ticks a step takes at the speed the
/// route has set by then (from `speed`, the page's).
pub(crate) fn print_route(route: &wolf_parsers::command::MovementRoute, mut speed: i32) {
    println!("        route flags {:#x}:", route.flags);
    for step in &route.commands {
        let note = match step.id {
            29 => {
                speed = step.args.first().copied().unwrap_or(0);
                String::new()
            }
            0..=7 => {
                let level = usize::try_from(speed.clamp(0, 6)).unwrap_or(0);
                format!(" (speed {speed}: {} ticks per step)", STEP_TICKS[level])
            }
            _ => String::new(),
        };
        println!("          {} {:?}{note}", step.id, step.args);
    }
}
