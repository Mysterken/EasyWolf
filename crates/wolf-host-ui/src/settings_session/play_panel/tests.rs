use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::rc::Rc;

use pretty_assertions::assert_eq;
use wolf_host::AssetLoader;
use wolf_host::settings::PlayerSettings;
use wolf_render::overlay::HudStats;

use super::*;
use crate::settings_overlay::SettingsTab;
use crate::slint_overlay::{ModalSpot, SettingsPresentation};

#[derive(Debug, Default, Clone)]
struct Files(Rc<RefCell<BTreeMap<String, Vec<u8>>>>);

impl MomentFiles for Files {
    fn names(&self) -> Vec<String> {
        self.0.borrow().keys().cloned().collect()
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        self.0.borrow().get(name).cloned()
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.0.borrow_mut().insert(name.to_owned(), bytes.to_vec());
        Ok(())
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        self.0.borrow_mut().remove(name);
        Ok(())
    }
}

const WINDOW: (u32, u32) = (960, 540);

fn frame(session: &mut SettingsSession, host: &mut EngineHost) {
    session.sync_host(host, false);
    session.compose(WINDOW.0, WINDOW.1, &HudStats::default());
}

fn setup() -> (SettingsSession, EngineHost, Files) {
    let mut session = SettingsSession::new(PlayerSettings::default());
    let files = Files::default();
    session.set_moment_files(Some(Box::new(files.clone())));
    session.set_moment_time(1_700_000_000_000, 0);
    let mut host = EngineHost::new(AssetLoader::load_from(None));
    for _ in 0..5 {
        session.sync_host(&mut host, false);
        host.step();
    }
    (session, host, files)
}

#[test]
fn the_pad_saves_goes_back_and_removes() {
    let (mut session, mut host, files) = setup();
    assert!(session.open_panel(PlayPanelKind::SaveAnywhere));
    assert!(session.freezes_game());
    frame(&mut session, &mut host);
    // To the button, and press it.
    session.nav(SettingsNav::Down);
    session.nav(SettingsNav::Confirm);
    frame(&mut session, &mut host);
    // The front end composes until the moment is encoded and written.
    while session.is_animating() {
        session.compose_with_host(WINDOW.0, WINDOW.1, &HudStats::default(), Some(&host));
        std::thread::yield_now();
    }
    assert_eq!(files.names().len(), 1);

    // "Continue here" on the first row: the game goes back and the panel closes.
    session.nav(SettingsNav::Down);
    session.nav(SettingsNav::Confirm);
    frame(&mut session, &mut host);
    assert_eq!(session.panel(), None);
    assert!(!session.freezes_game());
    assert_eq!(files.names().len(), 2, "the game left is kept");

    // Removing asks first.
    assert!(session.open_panel(PlayPanelKind::SaveAnywhere));
    frame(&mut session, &mut host);
    session.nav(SettingsNav::Down);
    session.nav(SettingsNav::Down);
    session.nav(SettingsNav::Right);
    session.nav(SettingsNav::Confirm);
    frame(&mut session, &mut host);
    assert_eq!(files.names().len(), 2);
    session.nav(SettingsNav::Right);
    session.nav(SettingsNav::Confirm);
    frame(&mut session, &mut host);
    assert_eq!(files.names().len(), 1);
    session.nav(SettingsNav::Back);
    assert_eq!(session.panel(), None);
}

#[test]
fn save_anywhere_needs_somewhere_to_keep_and_messages_do_not() {
    let mut session = SettingsSession::new(PlayerSettings::default());
    assert!(!session.open_panel(PlayPanelKind::SaveAnywhere));
    assert!(session.open_panel(PlayPanelKind::Messages));
}

#[test]
fn play_time_and_day_are_told_in_words() {
    assert_eq!(played(59_000), "0 min played");
    assert_eq!(played(3 * 3_600_000 + 12 * 60_000), "3 h 12 min played");
    let now = 1_700_000_000_000; // 2023-11-14 22:13 UTC
    assert_eq!(when(now - 3_600_000, (now, 0)), "Today 21:13");
    assert_eq!(when(now - 86_400_000, (now, 0)), "Yesterday 22:13");
    assert_eq!(when(now - 3 * 86_400_000, (now, 0)), "2023-11-11 22:13");
}

/// Writes the layer over a flat scene to `path`.
/// Screens of a sample game, 640 x 480 RGB, from the folder `EASYWOLF_PANEL_SCENES` names
/// (`scene0.png` to `scene3.png`); flat bands without one.
fn scene(number: usize) -> Vec<u8> {
    let Ok(folder) = std::env::var("EASYWOLF_PANEL_SCENES") else {
        return (0..SCENE.0 * SCENE.1)
            .flat_map(|at| {
                if at / SCENE.0 < SCENE.1 / 2 {
                    [110, 150, 190]
                } else {
                    [96, 128, 72]
                }
            })
            .collect();
    };
    let file = std::fs::File::open(format!("{folder}/scene{number}.png")).unwrap();
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .unwrap();
    let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut rgb).unwrap();
    assert_eq!((info.width, info.height), SCENE);
    assert_eq!(info.color_type, png::ColorType::Rgb);
    rgb
}

const SCENE: (u32, u32) = (640, 480);

/// The pixel of the game's screen behind window pixel `(x, y)`: the screen fitted into the
/// window, at the top of an upright one.
fn behind(scene: &[u8], size: (u32, u32), x: u32, y: u32) -> [u8; 3] {
    let scale =
        (f64::from(size.0) / f64::from(SCENE.0)).min(f64::from(size.1) / f64::from(SCENE.1));
    let left = (f64::from(size.0) - f64::from(SCENE.0) * scale) / 2.0;
    let top = if size.1 > size.0 {
        0.0
    } else {
        (f64::from(size.1) - f64::from(SCENE.1) * scale) / 2.0
    };
    let (u, v) = ((f64::from(x) - left) / scale, (f64::from(y) - top) / scale);
    if u < 0.0 || v < 0.0 || u >= f64::from(SCENE.0) || v >= f64::from(SCENE.1) {
        return [0, 0, 0];
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let at = (v as usize * SCENE.0 as usize + u as usize) * 3;
    [scene[at], scene[at + 1], scene[at + 2]]
}

/// A moment's picture of scene `number`.
fn thumbnail(number: usize) -> Vec<u8> {
    let full = scene(number);
    let pixels: Vec<u8> = (0..192 * 144)
        .flat_map(|at| {
            let (x, y) = ((at % 192) * 640 / 192, (at / 192) * 480 / 144);
            let from = (y * 640 + x) as usize * 3;
            [full[from], full[from + 1], full[from + 2]]
        })
        .collect();
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 192, 144);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&pixels)
        .unwrap();
    bytes
}

fn picture(session: &mut SettingsSession, host: &mut EngineHost, size: (u32, u32), path: &str) {
    session.sync_host(host, false);
    session.compose(size.0, size.1, &HudStats::default());
    session.sync_host(host, false);
    // The list lays out on one frame and scrolls to its newest entry on the next.
    session.compose(size.0, size.1, &HudStats::default());
    let layer = session.compose(size.0, size.1, &HudStats::default());
    let game = scene(0);
    let mut rgb = Vec::new();
    for (at, pixel) in layer.pixels().iter().enumerate() {
        let at = u32::try_from(at).unwrap_or(0);
        let under = behind(&game, size, at % size.0, at / size.0);
        let alpha = u16::from(pixel.a);
        for (channel, back) in [pixel.r, pixel.g, pixel.b].into_iter().zip(under) {
            let over = u16::from(channel) + u16::from(back) * (255 - alpha) / 255;
            rgb.push(u8::try_from(over).unwrap_or(u8::MAX));
        }
    }
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(file, size.0, size.1);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&rgb)
        .unwrap();
}

/// The pictures of every panel state, on a PC, an upright phone and a phone on its side, from a
/// made-up game. Run with `EASYWOLF_PANEL_PICTURES=<folder>`.
#[test]
#[ignore = "writes pictures"]
fn pictures_of_every_panel_state() {
    let folder = std::env::var("EASYWOLF_PANEL_PICTURES").expect("a folder for the pictures");
    let shapes = [
        ("pc", (1280, 720)),
        ("phone-upright", (1080, 2400)),
        ("phone-sideways", (2400, 1080)),
    ];
    for (shape, size) in shapes {
        let path = |state: &str| format!("{folder}/{state}-{shape}.png");
        let (mut session, mut host, files) = setup();
        session.set_font(wolf_host::FontLibrary::system_ui_font());
        session.set_touch_screen(shape != "pc");
        session.open_panel(PlayPanelKind::Messages);
        picture(&mut session, &mut host, size, &path("history-empty"));
        session.close_panel();
        session.open_panel(PlayPanelKind::Messages);
        picture(&mut session, &mut host, size, &path("history-empty"));
        let sample = sample_history();
        let view = session.panels.view.as_mut().expect("the panel is drawn");
        view.set_history(sample.entries().map(history_row));
        picture(&mut session, &mut host, size, &path("history"));
        session.close_panel();

        session.open_panel(PlayPanelKind::SaveAnywhere);
        picture(&mut session, &mut host, size, &path("save-empty"));
        sample_moments(&mut host, &files);
        session.close_panel();
        session.open_panel(PlayPanelKind::SaveAnywhere);
        picture(&mut session, &mut host, size, &path("save-rows"));
        session.panels.events.push(PanelEvent::Save);
        session.sync_host(&mut host, false);
        session.panels.finish_saving(true);
        retake(&files, 0);
        session.panels.stale = true;
        picture(&mut session, &mut host, size, &path("save-saved"));
        session.panels.events.push(PanelEvent::Remove(0));
        picture(&mut session, &mut host, size, &path("save-remove-question"));
        session.panels.events.push(PanelEvent::Answer(false));
        session.sync_host(&mut host, false);
        session.panels.question = Some(Question::GoBackUnkept(String::new()));
        picture(
            &mut session,
            &mut host,
            size,
            &path("save-go-back-question"),
        );
        session.panels.question = None;
        host.events.world.screen_transition.frozen = true;
        session.panels.notice.clear();
        picture(&mut session, &mut host, size, &path("save-not-now"));
        host.events.world.screen_transition.frozen = false;
        session.close_panel();

        session.set_quick_bar_visible(true);
        let handle = session.quick_bar_layout(size.0, size.1).handle;
        let (x, y) = (
            handle.x + i32::try_from(handle.width / 2).unwrap_or(0),
            handle.y + i32::try_from(handle.height / 2).unwrap_or(0),
        );
        assert!(session.quick_bar_press(1, x, y, size.0, size.1));
        session.quick_bar_release(1);
        picture(&mut session, &mut host, size, &path("quick-strip"));
        session.set_quick_bar_visible(false);
        session.open_tab(SettingsTab::System);
        picture(&mut session, &mut host, size, &path("settings-system"));
    }
}

/// A made-up conversation.
fn sample_history() -> wolf_host::history::MessageHistory {
    use wolf_core::Said;
    let mut history = wolf_host::history::MessageHistory::default();
    for said in [
        Said::Message("Mira\n「The bridge is out. You will have to go round by the mill.」".to_owned()),
        Said::Message("「Take the lantern. It gets dark early in the valley,\n  and the miller keeps no light.」".to_owned()),
        Said::Message("Old Tam\n Sit down a moment.\n I have something to tell you about the well.".to_owned()),
        Said::Choice("Listen".to_owned()),
    ] {
        history.record(said);
    }
    history.push(HistoryEntry::WentBack);
    history.record(Said::Message(
        "The door is shut. It will not move.".to_owned(),
    ));
    history
}

/// Three moments: two the player made, one of them in a game since changed, and one automatic.
fn sample_moments(host: &mut EngineHost, files: &Files) {
    let now = 1_700_000_000_000;
    let good = host.capture_moment(now).unwrap().encode();
    let moment = moments::parse(&good).unwrap();
    let make = |number: usize, at: u64, played: u64, kind: MomentKind, changed: bool| {
        let mut header = moment.header.clone();
        header.created_ms = at;
        header.play_ms = played;
        if changed {
            header.game.base ^= 1;
        }
        moments::add(
            files,
            at,
            kind,
            &moments::encode(&header, &thumbnail(number), moment.state),
        )
        .unwrap();
    };
    make(
        3,
        now - 2 * 86_400_000,
        41 * 60_000,
        MomentKind::Player,
        true,
    );
    make(
        2,
        now - 86_400_000,
        2 * 3_600_000,
        MomentKind::Player,
        false,
    );
    make(
        1,
        now - 3_600_000,
        3 * 3_600_000 + 12 * 60_000,
        MomentKind::Automatic,
        false,
    );
    make(
        0,
        now - 60_000,
        3 * 3_600_000 + 40 * 60_000,
        MomentKind::Player,
        false,
    );
}

/// Puts scene `number` on the newest moment: the test's engine draws nothing of its own.
fn retake(files: &Files, number: usize) {
    let (name, ..) = moments::list(files).remove(0);
    let bytes = files.read(&name).unwrap();
    let moment = moments::parse(&bytes).unwrap();
    let again = moments::encode(&moment.header, &thumbnail(number), moment.state);
    files.0.borrow_mut().insert(name, again);
}

#[test]
fn a_swipe_down_closes_the_sheet_and_a_short_pull_does_not() {
    const TALL: (u32, u32) = (1080, 2400);
    for (pull, stays) in [(30, true), (700, false)] {
        let (mut session, mut host, _files) = setup();
        assert!(session.open_panel(PlayPanelKind::Messages));
        for _ in 0..2 {
            session.sync_host(&mut host, false);
            session.compose(TALL.0, TALL.1, &HudStats::default());
        }
        // Just under the sheet's top edge: the handle.
        let (x, y) = (500, 710);
        assert!(session.press(x, y, TALL.0, TALL.1));
        for step in 1..=4 {
            session.drag(x, y + pull * step / 4, TALL.0, TALL.1);
            session.compose(TALL.0, TALL.1, &HudStats::default());
        }
        session.release(x, y + pull, TALL.0, TALL.1);
        session.sync_host(&mut host, false);
        assert_eq!(session.panel().is_some(), stays, "pulled {pull}");
    }
}

#[test]
fn a_closed_panel_keeps_no_frame() {
    for panel in [PlayPanelKind::SaveAnywhere, PlayPanelKind::Messages] {
        let (mut session, mut host, _files) = setup();
        assert!(session.open_panel(panel));
        frame(&mut session, &mut host);
        assert!(session.panels.view.is_some());

        // An open panel keeps what it shows.
        session.release_frames();
        assert!(!session.layer().pixels().is_empty());

        // Closed, its window goes with its frame, and a screen that composes no overlay gets
        // the layer back too.
        session.close_panel();
        assert!(session.panels.view.is_none());
        session.release_frames();
        assert!(session.layer().pixels().is_empty());
    }
}

#[test]
fn the_settings_rows_open_the_panels_of_a_running_game() {
    for (spot, panel) in [
        (ModalSpot::SaveAnywhere, PlayPanelKind::SaveAnywhere),
        (ModalSpot::Messages, PlayPanelKind::Messages),
    ] {
        let (mut session, mut host, _files) = setup();
        session.open_tab(SettingsTab::System);
        session.set_presentation(SettingsPresentation::SideDrawer);
        session.sync_host(&mut host, false);
        session.compose(1280, 4800, &HudStats::default());
        let (x, y) = session.modal_spot(1280, 4800, spot).unwrap();
        session.press(x, y, 1280, 4800);
        session.release(x, y, 1280, 4800);
        assert!(!session.is_open(), "the settings make way");
        assert_eq!(session.panel(), Some(panel));
    }
}
