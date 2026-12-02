// crates/wolf-host-ui/src/slint_editor/tests.rs
use super::*;

fn editor() -> SlintTouchEditor {
    let mut editor = SlintTouchEditor::new();
    editor.resize(1600, 720, 1.0);
    editor
}

fn button_chrome() -> EditorChrome {
    EditorChrome {
        snap: true,
        status: "Landscape layout".to_owned(),
        grid_px: Some(32.0),
        selection: Some(EditorSelection {
            x: 800.0,
            y: 300.0,
            width: 120.0,
            height: 120.0,
            radius: 60.0,
        }),
        inspector: Some(EditorInspector {
            dpad: false,
            bind: "Confirm".to_owned(),
            toggle: false,
            label: "OK".to_owned(),
            label_editing: false,
            pill: false,
            size: "1.0x".to_owned(),
            opacity: "Auto".to_owned(),
        }),
        inspector_top: false,
        popup: None,
    }
}

#[test]
fn the_toolbar_is_the_chromes_and_the_canvas_is_not() {
    let mut editor = editor();
    editor.set_chrome(&EditorChrome::default());
    editor.compose(1600, 720, 1.0);
    let scale = f64::from(editor.scale());
    assert!(editor.chrome_at(800.0, 10.0 * scale), "the toolbar");
    assert!(!editor.chrome_at(800.0, 400.0 * scale), "the canvas");
    assert!(
        !editor.chrome_at(800.0, 700.0),
        "no inspector without a selection"
    );
}

#[test]
fn the_inspector_is_the_chromes_along_the_bottom_or_under_the_toolbar() {
    let mut editor = editor();
    let mut chrome = button_chrome();
    editor.set_chrome(&chrome);
    editor.compose(1600, 720, 1.0);
    assert!(editor.chrome_at(800.0, 715.0), "bottom edge, bottom bar");
    assert!(
        !editor.chrome_at(800.0, 200.0 * f64::from(editor.scale())),
        "middle"
    );

    chrome.inspector_top = true;
    editor.set_chrome(&chrome);
    editor.compose(1600, 720, 1.0);
    let (toolbar, inspector_y, height) = editor.bars();
    assert!(inspector_y >= toolbar, "the bar sits under the toolbar");
    let scale = f64::from(editor.scale());
    let inside = f64::from(inspector_y + height / 2.0) * scale;
    assert!(editor.chrome_at(800.0, inside));
    assert!(
        !editor.chrome_at(800.0, 715.0),
        "the bottom is the canvas again"
    );
}

#[test]
fn a_picker_takes_the_whole_window() {
    let mut editor = editor();
    let chrome = EditorChrome {
        popup: Some(EditorPopup {
            kind: PopupKind::Add,
            title: "Add".to_owned(),
            items: (1..=40).map(|n| format!("P{n}")).collect(),
        }),
        ..Default::default()
    };
    editor.set_chrome(&chrome);
    editor.compose(1600, 720, 1.0);
    assert!(editor.chrome_at(800.0, 400.0));
}

#[test]
fn a_press_on_save_comes_back_as_an_event() {
    let mut editor = editor();
    editor.set_chrome(&EditorChrome::default());
    editor.compose(1600, 720, 1.0);
    let scale = editor.scale();
    // The toolbar's buttons share its width: the last one is Save.
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    let x = (1600.0 - 30.0 * scale) as i32;
    #[allow(clippy::cast_possible_truncation)]
    let y = (22.0 * scale) as i32;
    editor.tap(x, y);
    assert_eq!(editor.take_events(), vec![EditorEvent::Save]);
    assert!(editor.take_events().is_empty(), "taken");
}

#[test]
fn the_layer_holds_the_chrome_and_is_clear_over_the_canvas() {
    let mut editor = editor();
    editor.set_chrome(&button_chrome());
    let layer = editor.compose(1600, 720, 1.0);
    assert_eq!(layer.size(), (1600, 720));
    let at = |x: usize, y: usize| layer.pixels()[y * 1600 + x];
    let toolbar = at(5, 5);
    assert!(toolbar.a > 0, "the toolbar is drawn");
    assert_eq!(at(400, 330).a, 0, "the canvas is clear");
}
