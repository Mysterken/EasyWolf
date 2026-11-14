//! Pictures in the native writer of the sample games (the 3.691 EN sample saves as layout `0x9E`,
//! the 3.736 JA one as `0xA0`): what command 150 shows is in the save the engine writes, ordered
//! by picture ID with the show order in its own word, an erased picture is not written, and a
//! load shows the pictures of the save again. Skipped without the samples
//! (`just setup-samples`).

use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_core::MemorySaves;
use wolf_core::SaveFiles;
use wolf_core::interpreter::OPCODE_PICTURE;
use wolf_core::native_stream::{NativeStream, Picture};
use wolf_core::save::NativeSave;
use wolf_host::{AssetLoader, EngineHost, open_dir_files};

use crate::support;

const SAVE_FILE: &str = "Save/SaveData01.sav";
/// The sample's first map, `SampleMapA`.
const MAP_A: u32 = 1;
/// The header of command 150: erase.
const ERASE: i32 = 2;
/// The picture files the tests show: `(id, file, y, opacity)`.
const FACE_A: (i32, &str, i32, i32) = (1, "Picture/FaceGraphic_Wolfarl.png", 50, 255);
const FACE_B: (i32, &str, i32, i32) = (2, "Picture/FaceGraphic_Yuichi.png", 100, 100);

fn sample_host(data: &std::path::Path, saves: Rc<MemorySaves>) -> EngineHost {
    let mut host = EngineHost::new(AssetLoader::load_from(Some(open_dir_files(data))));
    host.use_system_fonts();
    host.use_high_res_ui();
    host.use_game_step_unit();
    host.set_save_files(saves);
    host
}

/// Command 150 as a game enters it, shown with 0 frames: `[150][11,1]` with the ints
/// `(0,id,0,1,1,1,opacity,200,y,100,0)` and the file.
fn show(host: &mut EngineHost, (id, file, y, opacity): (i32, &str, i32, i32)) {
    let command = support::command_with_strings(
        OPCODE_PICTURE,
        &[0, id, 0, 1, 1, 1, opacity, 200, y, 100, 0],
        &[file],
    );
    support::fire(host, &[command]);
    assert!(
        host.events.world.pictures.get(id).is_some(),
        "picture {id} is not shown"
    );
}

fn erase(host: &mut EngineHost, id: i32) {
    let command = support::command(OPCODE_PICTURE, &[ERASE, id, 0]);
    support::fire(host, &[command]);
    assert!(
        host.events.world.pictures.get(id).is_none(),
        "picture {id} stayed"
    );
}

/// A game of a sample with a slot-1 save to write.
struct Session {
    host: EngineHost,
    saves: Rc<MemorySaves>,
}

impl Session {
    /// A game of `sample` with its hero on `SampleMapA`, which shows no picture; `None` when the
    /// sample is not installed. The title map shows one.
    fn start(sample: &str) -> Option<Self> {
        let data = crate::fixtures::path(&format!("{sample}/Data"))?;
        let saves = Rc::new(MemorySaves::new());
        let mut host = sample_host(&data, saves.clone());
        host.transfer(MAP_A, 15, 23).expect("SampleMapA");
        support::run(&mut host, 10);
        Some(Self { host, saves })
    }

    /// Saves slot 1 with the native writer and returns the stream of the file.
    fn save(&mut self) -> NativeStream {
        support::save_to(&mut self.host, 1);
        support::assert_native_write(&self.host);
        let encoding = self.host.events.world.text_encoding;
        NativeSave::parse(&self.saves.read(SAVE_FILE).expect("the save was written"))
            .expect("a native save")
            .with_encoding(encoding)
            .native_stream()
            .expect("a stream")
    }
}

fn picture(stream: &NativeStream, id: i32) -> &Picture {
    stream
        .pictures
        .iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("no picture {id}"))
}

fn ids(stream: &NativeStream) -> Vec<i32> {
    stream.pictures.iter().map(|p| p.id).collect()
}

fn show_orders(stream: &NativeStream) -> Vec<Option<i32>> {
    stream.pictures.iter().map(Picture::show_order).collect()
}

#[test]
fn pictures_shown_are_in_the_save_with_their_own_rows() {
    for sample in ["sample_ja", "sample_en"] {
        let Some(mut game) = Session::start(sample) else {
            continue;
        };
        assert!(game.save().pictures.is_empty(), "{sample}: none shown yet");
        show(&mut game.host, FACE_A);
        show(&mut game.host, FACE_B);
        let written = game.save();
        assert_eq!(ids(&written), [1, 2], "{sample}");
        let encoding = game.host.events.world.text_encoding;
        for (id, file, y, opacity) in [FACE_A, FACE_B] {
            let saved = picture(&written, id);
            assert_eq!(saved.text.text(encoding), file, "{sample}: picture {id}");
            assert_eq!(saved.position, [200, y, 200, y], "{sample}: picture {id}");
            assert_eq!(saved.opacity, opacity, "{sample}: picture {id}");
        }
    }
}

#[test]
fn a_load_shows_the_pictures_of_the_save_again() {
    for sample in ["sample_ja", "sample_en"] {
        let Some(mut game) = Session::start(sample) else {
            continue;
        };
        show(&mut game.host, FACE_A);
        show(&mut game.host, FACE_B);
        game.save();

        let data = crate::fixtures::at(&format!("{sample}/Data"));
        let mut host = sample_host(&data, game.saves.clone());
        host.step();
        support::load_from(&mut host, 1);
        for (id, _, y, opacity) in [FACE_A, FACE_B] {
            let shown =
                host.events.world.pictures.get(id).unwrap_or_else(|| {
                    panic!("{sample}: picture {id} is not shown after the load")
                });
            assert_eq!(
                (shown.look.x, shown.look.y, shown.look.opacity),
                (200, y, opacity),
                "{sample}: picture {id}"
            );
        }
    }
}

#[test]
fn a_save_with_pictures_saved_again_keeps_them() {
    for sample in ["sample_ja", "sample_en"] {
        let Some(mut game) = Session::start(sample) else {
            continue;
        };
        show(&mut game.host, FACE_A);
        show(&mut game.host, FACE_B);
        let source = game.save();
        let written = game.save();
        assert_eq!(source.pictures.len(), 2, "{sample}: the source");
        assert_eq!(written.pictures, source.pictures, "{sample}");
    }
}

#[test]
fn an_erased_picture_is_not_written() {
    for sample in ["sample_ja", "sample_en"] {
        let Some(mut game) = Session::start(sample) else {
            continue;
        };
        show(&mut game.host, FACE_A);
        show(&mut game.host, FACE_B);
        let source = game.save();
        erase(&mut game.host, 1);
        let written = game.save();
        assert_eq!(ids(&written), [2], "{sample}");
        // Picture 2 was shown second; held alone it is the first of the pictures held, and that
        // order is the only word that changes.
        let (kept, was) = (picture(&written, 2), picture(&source, 2));
        assert_eq!(was.show_order(), Some(1), "{sample}");
        assert_eq!(kept.show_order(), Some(0), "{sample}");
        let mut was = was.clone();
        was.set_show_order(0);
        assert_eq!(kept, &was, "{sample}");

        erase(&mut game.host, 2);
        assert!(game.save().pictures.is_empty(), "{sample}");
    }
}

#[test]
fn the_show_order_is_written_and_the_list_is_sorted_by_id() {
    // Pictures 3 and 7 shown in either order: the saved list is sorted by id, and the word of the
    // effect run that follows the show order says which came first.
    let faces = [
        (3, "Picture/FaceGraphic_Yuichi.png", 140, 150),
        (7, "Picture/FaceGraphic_Wolfarl.png", 60, 255),
    ];
    for sample in ["sample_ja", "sample_en"] {
        for (order, expected) in [([3, 7], [Some(0), Some(1)]), ([7, 3], [Some(1), Some(0)])] {
            let Some(mut game) = Session::start(sample) else {
                continue;
            };
            for id in order {
                let face = *faces.iter().find(|face| face.0 == id).expect("a face");
                show(&mut game.host, face);
            }
            let written = game.save();
            assert_eq!(ids(&written), [3, 7], "{sample}: {order:?}");
            assert_eq!(show_orders(&written), expected, "{sample}: {order:?}");
        }
    }
}

#[test]
fn another_picture_has_its_own_rows_and_the_first_pictures_rest() {
    // A picture of an id other than 1 and 2: its rows from the engine are its own, the rest is the
    // record of the first picture, the template.
    for sample in ["sample_ja", "sample_en"] {
        let Some(mut game) = Session::start(sample) else {
            continue;
        };
        show(&mut game.host, FACE_A);
        let first = game.save();
        erase(&mut game.host, 1);
        show(
            &mut game.host,
            (7, "Picture/FaceGraphic_Yuichi.png", 30, 180),
        );
        let written = game.save();
        assert_eq!(ids(&written), [7], "{sample}");
        let (ours, template) = (picture(&written, 7), picture(&first, 1));
        let mut expected = template.clone();
        expected.id = 7;
        expected.position = [200, 30, 200, 30];
        expected.opacity = 180;
        expected.text = ours.text.clone();
        assert_eq!(ours, &expected, "{sample}");
        let encoding = game.host.events.world.text_encoding;
        assert_eq!(
            ours.text.text(encoding),
            "Picture/FaceGraphic_Yuichi.png",
            "{sample}"
        );
    }
}
