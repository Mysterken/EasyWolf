//! Telling a repeated frame changes nothing that is seen: the same game played twice, with and
//! without it, shows the same picture at every frame. The screen of the first host is updated
//! only when its frame generation moves, as a front end does.

use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
use wolf_render::FrameBuffer;

use super::super::super::*;

/// A host with a still picture and two videos among its files.
fn host(detects_repeats: bool) -> EngineHost {
    let mut memory = crate::files::MemoryFiles::new();
    memory.insert("Picture/Dot.png", dot_png());
    memory.insert("Picture/Noise_loop.ogv", crate::video::tests::sample_file());
    memory.insert(
        "Picture/Clip_loop.mp4",
        crate::video::tests::containers::sample_mp4(),
    );
    let mut game = AssetLoader::load_from(None);
    game.files = Some(crate::files::open_memory_files(memory));
    let mut host = EngineHost::new(game);
    host.set_repeated_frames_detected(detects_repeats);
    host
}

fn dot_png() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 90, 255]));
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("a PNG is encoded");
    bytes
}

fn apply(host: &mut EngineHost, id: i32, delay: u32, action: PictureAction) {
    host.events.world.pictures.apply(PictureCommand {
        ids: (id, id),
        delay,
        action,
    });
}

fn show(host: &mut EngineHost, id: i32, file: &str, x: i32, y: i32) {
    apply(
        host,
        id,
        0,
        PictureAction::Show {
            source: PictureSource::File(file.to_owned()),
            change: PictureChange {
                x: Some(x),
                y: Some(y),
                ..PictureChange::default()
            },
        },
    );
}

/// The two hosts and the screen the first one's front end would have.
struct Twice {
    skipping: EngineHost,
    drawing: EngineHost,
    screen: FrameBuffer,
    generation: Option<u64>,
    frames: u32,
    skipped: u32,
}

impl Twice {
    fn new() -> Self {
        Self {
            skipping: host(true),
            drawing: host(false),
            screen: FrameBuffer::new(0, 0),
            generation: None,
            frames: 0,
            skipped: 0,
        }
    }

    fn both(&mut self, what: impl Fn(&mut EngineHost)) {
        what(&mut self.skipping);
        what(&mut self.drawing);
    }

    /// Plays `ticks` ticks and compares every frame shown.
    fn play(&mut self, ticks: u32, scene: &str) {
        for tick in 0..ticks {
            self.both(|host| {
                host.step();
                host.render();
            });
            self.compare(&format!("{scene}, tick {tick}"));
        }
    }

    fn compare(&mut self, at: &str) {
        let generation = self.skipping.frame_generation();
        if self.generation == Some(generation) {
            self.skipped += 1;
        } else {
            self.screen = self.skipping.shown_frame().clone();
            self.generation = Some(generation);
        }
        self.frames += 1;
        let drawn = self.drawing.shown_frame();
        assert!(
            (self.screen.width, self.screen.height) == (drawn.width, drawn.height)
                && self.screen.pixels == drawn.pixels,
            "the screen is stale: {at}"
        );
    }
}

#[test]
fn a_game_looks_the_same_with_repeated_frames_left_out() {
    let mut twice = Twice::new();
    twice.play(20, "an empty screen");

    twice.both(|host| show(host, 1, "Picture/Dot.png", 10, 10));
    twice.play(60, "a still picture");
    let still = twice.skipped;
    assert!(still > 50, "a still scene is left out: {still}");

    // One small thing, in the last corner of the screen.
    let (width, height) = twice.drawing.resolution();
    let corner = (
        i32::try_from(width).expect("small") - 1,
        i32::try_from(height).expect("small") - 1,
    );
    twice.both(|host| show(host, 2, "Picture/Dot.png", corner.0, corner.1));
    twice.play(40, "a dot appears in the corner");

    twice.both(|host| {
        apply(
            host,
            1,
            30,
            PictureAction::Move(PictureChange {
                opacity: Some(0),
                ..PictureChange::default()
            }),
        );
    });
    twice.play(60, "a fade");

    for x in 0..40 {
        twice.both(|host| show(host, 3, "Picture/Dot.png", x, 20));
        twice.play(1, "something moving at every frame");
    }
    twice.play(40, "it stops");

    for (id, file) in [(4, "Picture/Noise_loop.ogv"), (5, "Picture/Clip_loop.mp4")] {
        twice.both(|host| show(host, id, file, 0, 0));
        twice.play(60, file);
        twice.both(|host| apply(host, id, 0, PictureAction::Erase { duration: 0 }));
        twice.play(10, "the video is erased");
    }

    // A change of the frame shown between two renders, then the same picture as before.
    twice.both(|host| host.set_ui_scale(2));
    twice.compare("the UI scale changes without a render");
    twice.play(20, "at the UI scale");
    twice.both(|host| host.set_ui_scale(1));
    twice.play(20, "back at the game's size");

    assert!(twice.skipped > 100, "{} of {}", twice.skipped, twice.frames);
    assert_eq!(
        twice.skipping.events.world.pictures.iter().count(),
        twice.drawing.events.world.pictures.iter().count()
    );
}

/// A frame that comes back after a probe was left out must not count as a repeat of the one
/// shown: A, then many different frames, then A again.
#[test]
fn a_picture_seen_long_ago_is_not_the_one_shown() {
    let mut twice = Twice::new();
    twice.both(|host| show(host, 1, "Picture/Dot.png", 0, 0));
    twice.play(3, "A");
    for x in 1..80 {
        twice.both(|host| show(host, 1, "Picture/Dot.png", x % 7, 0));
        twice.play(1, "moving");
    }
    twice.both(|host| show(host, 1, "Picture/Dot.png", 0, 0));
    twice.play(40, "A again");
}
