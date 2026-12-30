use pretty_assertions::assert_eq;
use wolf_core::InputSnapshot;
use wolf_core::picture::{PictureAction, PictureChange, PictureCommand, PictureSource};
use wolf_host::AssetLoader;
use wolf_render::gpu::{GpuRenderer, headless_device};
use wolf_render::{Color, Texture};

use super::*;
use wolf_host_ui::EditorEvent;

const W: u32 = 2400;
const H: u32 = 1080;

/// An app with the editor open over a game, its chrome drawn once.
fn editing() -> MobileApp {
    let mut app = MobileApp::new(EngineHost::new(AssetLoader::load_from(None)), 60);
    app.on_resize(PhysicalSize::new(W, H));
    let state = TouchEditor::new(EditorSetup {
        stored: None,
        options: *app.tracker.options(),
        mode: app.tracker.layout().mode,
        screen: (W, H),
        game_keys: Vec::new(),
        preset_dir: None,
        preset: wolf_host::custom_controls::TouchPreset::Automatic,
        walk_by_tap_locked_off: false,
    });
    app.editor = Some(EditorRun::new(state));
    draw(&mut app);
    app
}

fn draw(app: &mut MobileApp) {
    let run = app.editor.as_mut().unwrap();
    run.compose((W, H), 1.0);
}

fn run(app: &MobileApp) -> &EditorRun {
    app.editor.as_ref().unwrap()
}

fn open_add(app: &mut MobileApp) {
    app.editor.as_mut().unwrap().state.event(EditorEvent::Add);
    draw(app);
}

/// The picker sheet's size in logical pixels, as the chrome lays it out.
fn sheet(app: &MobileApp) -> (f32, f32, f32) {
    let scale = run(app).ui.scale();
    let width = (W as f32 / scale - 24.0).clamp(120.0, 560.0);
    let height = (H as f32 / scale - 24.0).clamp(120.0, 340.0);
    (scale, width, height)
}

/// A tap at `(dx, dy)` logical pixels from the sheet's top left corner.
fn tap_sheet(app: &mut MobileApp, dx: f32, dy: f32) {
    let (scale, width, height) = sheet(app);
    let x = (W as f32 / scale - width) / 2.0 + dx;
    let y = (H as f32 / scale - height) / 2.0 + dy;
    let (x, y) = (f64::from(x * scale), f64::from(y * scale));
    app.editor_touch(1, TouchPhase::Started, x, y);
    app.editor_touch(1, TouchPhase::Ended, x, y);
    if app.editor.is_some() {
        draw(app);
    }
}

fn tap_box(app: &mut MobileApp) {
    tap_sheet(app, 60.0, 46.0);
}

fn press(app: &mut MobileApp, key: &Key) {
    app.editor_key(key, key.to_text(), true);
}

#[test]
fn the_keyboard_waits_for_a_tap_on_the_box() {
    let mut app = editing();
    open_add(&mut app);
    assert_eq!(
        app.keyboard_change(),
        None,
        "opening the picker asks nothing"
    );
    tap_box(&mut app);
    assert_eq!(app.keyboard_change(), Some(true));
    assert_eq!(app.keyboard_change(), None, "asked once per tap");
}

#[test]
fn every_tap_on_the_box_asks_again() {
    // The back gesture hides the keyboard without the app being told.
    let mut app = editing();
    open_add(&mut app);
    tap_box(&mut app);
    assert_eq!(app.keyboard_change(), Some(true));
    tap_box(&mut app);
    assert_eq!(app.keyboard_change(), Some(true));
}

#[test]
fn the_hide_button_and_a_tap_beside_the_box_put_the_keyboard_away() {
    for (dx_from_right, dy) in [(Some(40.0), 46.0), (None, 12.0)] {
        let mut app = editing();
        open_add(&mut app);
        tap_box(&mut app);
        assert_eq!(app.keyboard_change(), Some(true));
        let dx = dx_from_right.map_or(60.0, |from| sheet(&app).1 - from);
        tap_sheet(&mut app, dx, dy);
        assert_eq!(app.keyboard_change(), Some(false));
        assert!(run(&app).state.has_target_picker(), "the picker stays");
    }
}

#[test]
fn done_on_an_empty_box_puts_the_keyboard_away_and_picks_nothing() {
    let mut app = editing();
    open_add(&mut app);
    tap_box(&mut app);
    app.keyboard_change();
    let before = run(&app).state.layout().landscape.len();
    press(&mut app, &Key::Named(NamedKey::Backspace));
    press(&mut app, &Key::Character("\n".into()));
    assert_eq!(app.keyboard_change(), Some(false));
    assert!(run(&app).state.has_target_picker());
    assert_eq!(run(&app).state.layout().landscape.len(), before);
}

#[test]
fn what_the_keyboard_types_goes_to_the_box_and_choosing_hides_it() {
    let mut app = editing();
    open_add(&mut app);
    tap_box(&mut app);
    app.keyboard_change();
    press(&mut app, &Key::Character("m".into()));
    assert!(run(&app).state.has_query(), "typed, not picked");
    press(&mut app, &Key::Character("\n".into()));
    assert!(!run(&app).state.has_target_picker());
    assert_eq!(app.keyboard_change(), Some(false));
}

#[test]
fn a_hardware_key_is_picked_while_no_keyboard_is_up() {
    let mut app = editing();
    open_add(&mut app);
    press(&mut app, &Key::Character("m".into()));
    assert!(!run(&app).state.has_target_picker());
    assert_eq!(app.input(), InputSnapshot::default());
}

#[test]
fn closing_the_picker_hides_the_keyboard() {
    let mut app = editing();
    open_add(&mut app);
    tap_box(&mut app);
    app.keyboard_change();
    press(&mut app, &Key::Named(NamedKey::BrowserBack));
    assert!(!run(&app).state.has_target_picker());
    assert_eq!(app.keyboard_change(), Some(false));
}

#[test]
fn every_tap_on_the_label_asks_for_the_keyboard() {
    let mut app = editing();
    let state = &mut app.editor.as_mut().unwrap().state;
    let id = state.layout().landscape[1].id;
    let at = state.pad().item(id).cloned().expect("the control").circle;
    state.touch_down(1, at.x, at.y);
    state.touch_up(1);
    for _ in 0..2 {
        app.editor.as_mut().unwrap().state.event(EditorEvent::Label);
        assert_eq!(app.keyboard_change(), Some(true));
    }
}

/// The phone draws the game on its graphics card and leaves the CPU's frame as it was, so the
/// chooser has to fetch the card's frame for its small pictures of the game.
#[test]
fn the_preset_pictures_show_the_frame_the_graphics_card_drew() {
    let Some((device, queue)) = headless_device() else {
        return;
    };
    let mut app = editing();
    app.host
        .attach_gpu_renderer(GpuRenderer::new(&device, &queue));
    let white = Texture::from_rgba(320, 240, vec![Color::WHITE; 320 * 240]).unwrap();
    app.host
        .picture_textures_mut()
        .insert("Picture/A.png".to_owned(), white);
    app.host.events.world.pictures.apply(PictureCommand {
        ids: (1, 1),
        delay: 0,
        action: PictureAction::Show {
            source: PictureSource::File("Picture/A.png".to_owned()),
            change: PictureChange::default(),
        },
    });
    app.host.render();
    assert!(app.host.gpu_frame().is_some(), "the card drew the frame");

    let outcome = app
        .editor
        .as_mut()
        .unwrap()
        .state
        .event(EditorEvent::Presets);
    app.after_editor(outcome);

    let picture = run(&app)
        .state
        .chrome()
        .popup
        .and_then(|popup| popup.picture)
        .expect("a picture");
    let white = picture.rgba.chunks(4).filter(|p| p[0] > 200).count();
    assert!(
        white * 2 > picture.rgba.len() / 4,
        "{white} of {} pixels are bright",
        picture.rgba.len() / 4
    );
}
