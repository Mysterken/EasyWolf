//! A one-line message drawn with each reference game's own fonts leaves ink in its text rows.
//!
//! The golden frames of the message checkpoints once showed an empty window; the text was drawn
//! but the frame scored was one after the replay's next tap. This keeps the other half honest: a
//! game that loads its fonts draws its message. A target whose folder is absent (a synthetic CI
//! checkout has no `.targets/`), or a host without the game's fonts, is skipped.

use std::path::PathBuf;
use std::rc::Rc;

use wolf_core::message::display_lines_with;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_render::{FrameBuffer, InlineImages, MessageOrigin, WindowStyle, render_message};

const TARGETS: [(&str, &str); 4] = [
    ("sample", "wolf_game/Data"),
    ("mf", "mad_father/Data"),
    ("v3", "wolf_game_v3/Data"),
    ("mayoroba", "mayoroba/Data"),
];

/// Pixels that are not the cleared background in the rows of the screen's lower quarter.
fn ink_in_lower_rows(target: &str, data: &str) -> Option<usize> {
    let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets")
        .join(data);
    if !data_dir.is_dir() {
        eprintln!("skipped {target}: {} not found", data_dir.display());
        return None;
    }
    let files = open_dir_files(&data_dir);
    let mut host = EngineHost::new(AssetLoader::load_from(Some(Rc::clone(&files))));
    host.use_system_fonts();
    host.use_high_res_ui();
    if host.fonts.borrow().loaded_slots().is_empty() {
        eprintln!("skipped {target}: the host has none of the game's fonts");
        return None;
    }
    host.render();
    let scale = host.presentation().width / host.framebuffer.width.max(1);
    let (width, height) = (host.presentation().width, host.presentation().height);
    host.fonts.borrow_mut().set_base_size(12);
    let fonts = host.fonts.borrow();
    let text = display_lines_with("Hello, this is a message.", |_, _| None);
    let images = InlineImages::new();
    let mut frame = FrameBuffer::new(width, height);
    render_message(
        &mut frame,
        &text,
        (None, MessageOrigin::default()),
        None,
        WindowStyle {
            skin: &host.window_skin,
            images: &images,
            fonts: &fonts,
            scale: scale.max(1),
        },
    );
    let from = height * 3 / 4;
    let bytes = frame.to_rgba_bytes();
    let row = width as usize * 4;
    Some(
        bytes[from as usize * row..]
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[..3].iter().any(|&c| c > 0))
            .count(),
    )
}

#[test]
fn every_reference_game_draws_its_message_text() {
    for (target, data) in TARGETS {
        if let Some(ink) = ink_in_lower_rows(target, data) {
            assert!(
                ink > 100,
                "{target}: only {ink} text pixels in the message rows"
            );
        }
    }
}
