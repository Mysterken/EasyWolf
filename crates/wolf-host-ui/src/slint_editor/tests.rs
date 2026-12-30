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
            cards: Vec::new(),
            picture: None,
            kind: PopupKind::Add,
            title: "Add".to_owned(),
            items: (1..=40).map(|n| format!("P{n}")).collect(),
            tabs: Vec::new(),
            tab: 0,
            query: None,
            typing: false,
        }),
        ..Default::default()
    };
    editor.set_chrome(&chrome);
    editor.compose(1600, 720, 1.0);
    assert!(editor.chrome_at(800.0, 400.0));
}

fn key_picker() -> EditorChrome {
    EditorChrome {
        popup: Some(EditorPopup {
            cards: Vec::new(),
            picture: None,
            kind: PopupKind::Add,
            title: "Add a control".to_owned(),
            items: ["OK", "Back", "Sub"].map(str::to_owned).to_vec(),
            tabs: ["Core", "Common", "A–Z", "Pad"].map(str::to_owned).to_vec(),
            tab: 0,
            query: Some(String::new()),
            typing: false,
        }),
        ..Default::default()
    }
}

/// The window pixel of the point `(x, y)` of the picker sheet, in logical pixels from its corner.
fn on_sheet(editor: &SlintTouchEditor, x: f32, y: f32) -> (i32, i32) {
    let scale = editor.scale();
    let (width, height) = editor.logical();
    let sheet_w = (width - 24.0).clamp(120.0, SHEET_MAX_WIDTH);
    let sheet_h = (height - 24.0).clamp(120.0, SHEET_MAX_HEIGHT);
    #[allow(clippy::cast_possible_truncation)]
    let at = |value: f32| (value * scale).round() as i32;
    (
        at((width - sheet_w) / 2.0 + x),
        at((height - sheet_h) / 2.0 + y),
    )
}

#[test]
fn a_press_on_a_category_tab_comes_back_as_a_tab_event() {
    let mut editor = editor();
    editor.set_chrome(&key_picker());
    editor.compose(1600, 720, 1.0);
    // Four tabs share the sheet's width under the title and the box: the third is "A–Z".
    let tab = (560.0 - 24.0 - 3.0 * 4.0) / 4.0;
    let (x, y) = on_sheet(
        &editor,
        12.0 + 2.0 * (tab + 4.0) + tab / 2.0,
        34.0 + 32.0 + 14.0,
    );
    editor.tap(x, y);
    assert_eq!(editor.take_events(), vec![EditorEvent::Tab(2)]);
}

#[test]
fn the_chips_of_a_picker_of_keys_start_under_its_tabs() {
    let mut editor = editor();
    editor.set_chrome(&key_picker());
    editor.compose(1600, 720, 1.0);
    let (x, y) = on_sheet(&editor, 12.0 + 76.0 / 2.0, 34.0 + 32.0 + 32.0 + 17.0);
    editor.tap(x, y);
    assert_eq!(editor.take_events(), vec![EditorEvent::Pick(0)]);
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

#[test]
fn the_toolbar_starts_under_the_safe_top() {
    let mut editor = editor();
    editor.set_chrome(&EditorChrome::default());
    editor.compose(1600, 720, 1.0);
    let (plain, _, _) = editor.bars();
    editor.set_safe_top(90);
    editor.compose(1600, 720, 1.0);
    let (below, _, _) = editor.bars();
    let inset = 90.0 / editor.scale();
    assert!((below - plain - inset).abs() < 0.5, "{plain} {below}");
    let scale = f64::from(editor.scale());
    assert!(editor.chrome_at(800.0, f64::from(below - 2.0) * scale));
}
