//! A one-line message drawn with each sample game's own fonts leaves ink in its text rows.
//!
//! A game that loads its fonts draws its message. A sample that is not installed, or a host without
//! the game's fonts, is skipped.

use std::sync::Arc;

use wolf_core::message::display_lines_with;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};
use wolf_render::{FrameBuffer, InlineImages, MessageOrigin, WindowStyle, render_message};

const SAMPLES: [&str; 2] = ["sample_ja", "sample_en"];

/// Pixels that are not the cleared background in the rows of the screen's lower quarter.
fn ink_in_lower_rows(sample: &str) -> Option<usize> {
    let data_dir = crate::fixtures::path(&format!("{sample}/Data"))?;
    let files = open_dir_files(&data_dir);
    let mut host = EngineHost::new(AssetLoader::load_from(Some(Arc::clone(&files))));
    host.use_system_fonts();
    host.use_high_res_ui();
    if host.fonts.borrow().loaded_slots().is_empty() {
        eprintln!("skipped: {sample}/Data: the host has none of the game's fonts");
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
            skin: host.window_skin(),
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
fn every_sample_draws_its_message_text() {
    for sample in SAMPLES {
        if let Some(ink) = ink_in_lower_rows(sample) {
            assert!(
                ink > 100,
                "{sample}: only {ink} text pixels in the message rows"
            );
        }
    }
}
