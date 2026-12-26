//! The Gamepad Remapping list of the Controls tab, as the host hands it to the component: the
//! lines, and the presses on their buttons as events.

use std::cell::RefCell;
use std::rc::Rc;

use slint::{Model, ModelRc, SharedString, VecModel};

use super::{SlintEvent, SlintOverlay};
use crate::slint_ui::{GamepadRow, SettingsModal, Spot};

/// Where the three buttons of a line are (Bind, Hold / Toggle, Clear), as the component last
/// reported them.
pub(super) type GamepadSpots = Rc<RefCell<Vec<[Spot; 3]>>>;

/// One line of the remapping list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamepadRemapRow {
    /// The game action or key, in words: `Confirm`, `Key Q`.
    pub target: String,
    /// The controller button bound to it: `X`, `L1`. Empty when none is.
    pub button: String,
    /// A button is bound.
    pub bound: bool,
    /// The binding toggles (else it holds).
    pub toggle: bool,
    /// The line waits for the next controller button.
    pub capturing: bool,
}

/// The `+ Add Key` picker under the list: the category tabs, the one that is open, what was typed
/// in the "Type or press key..." box and the chips of the open tab (or of the query).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamepadPickerView {
    /// The category tabs; none while a query narrows the chips.
    pub tabs: Vec<String>,
    /// The open tab, from 0.
    pub tab: usize,
    /// The text typed so far.
    pub query: String,
    /// The box takes the on-screen keyboard: a button to hide it is beside the box.
    pub typing: bool,
    /// The chips, in order.
    pub items: Vec<String>,
}

/// What the overlay keeps of the list.
pub(super) struct GamepadList {
    model: Rc<VecModel<GamepadRow>>,
    rows: Option<Vec<GamepadRemapRow>>,
    spots: GamepadSpots,
    picker: Option<GamepadPickerView>,
    tabs: Rc<VecModel<SharedString>>,
    items: Rc<VecModel<SharedString>>,
}

impl GamepadList {
    /// Makes the list's model, hands it to `ui` and wires the presses of its buttons to `events`.
    pub(super) fn wire(ui: &SettingsModal, events: &Rc<RefCell<Vec<SlintEvent>>>) -> Self {
        let model = Rc::new(VecModel::default());
        ui.set_gamepad_rows(ModelRc::from(Rc::clone(&model)));
        let press = |make: fn(usize) -> SlintEvent| {
            let events = Rc::clone(events);
            move |at: i32| {
                if let Ok(at) = usize::try_from(at) {
                    events.borrow_mut().push(make(at));
                }
            }
        };
        ui.on_gamepad_bind_clicked(press(SlintEvent::GamepadBind));
        ui.on_gamepad_mode_clicked(press(SlintEvent::GamepadMode));
        ui.on_gamepad_clear_clicked(press(SlintEvent::GamepadClear));
        let reset = Rc::clone(events);
        ui.on_gamepad_reset_clicked(move || reset.borrow_mut().push(SlintEvent::GamepadReset));
        let add = Rc::clone(events);
        ui.on_gamepad_add_key_clicked(move || add.borrow_mut().push(SlintEvent::GamepadAddKey));
        ui.on_gamepad_picker_picked(press(SlintEvent::GamepadPickerPick));
        ui.on_gamepad_picker_tab_clicked(press(SlintEvent::GamepadPickerTab));
        let query = Rc::clone(events);
        ui.on_gamepad_picker_query_clicked(move || {
            query.borrow_mut().push(SlintEvent::GamepadPickerQuery);
        });
        let tabs = Rc::new(VecModel::default());
        ui.set_gamepad_picker_tabs(ModelRc::from(Rc::clone(&tabs)));
        let items = Rc::new(VecModel::default());
        ui.set_gamepad_picker_items(ModelRc::from(Rc::clone(&items)));
        let spots: GamepadSpots = Rc::new(RefCell::new(Vec::new()));
        let placed = Rc::clone(&spots);
        ui.on_gamepad_placed(move |line, button, spot| {
            let (Ok(line), Ok(button)) = (usize::try_from(line), usize::try_from(button)) else {
                return;
            };
            let mut spots = placed.borrow_mut();
            if spots.len() <= line {
                spots.resize_with(line + 1, Default::default);
            }
            if let Some(slot) = spots[line].get_mut(button) {
                *slot = spot;
            }
        });
        Self {
            model,
            rows: None,
            spots,
            picker: None,
            tabs,
            items,
        }
    }

    /// Where button `button` of line `line` is, as the component last reported it.
    pub(super) fn spot(&self, line: usize, button: usize) -> Spot {
        self.spots
            .borrow()
            .get(line)
            .and_then(|buttons| buttons.get(button))
            .cloned()
            .unwrap_or_default()
    }
}

impl SlintOverlay {
    /// Sets up the Gamepad Remapping list of the Controls tab (`None` takes it away): its lines,
    /// the game's own keys first. The modal is left alone when nothing it shows changed.
    pub fn set_gamepad_remap(&mut self, rows: Option<&[GamepadRemapRow]>) {
        if self.gamepad.rows.as_deref() == rows {
            return;
        }
        self.gamepad.rows = rows.map(<[GamepadRemapRow]>::to_vec);
        let lines: Vec<GamepadRow> = rows
            .unwrap_or_default()
            .iter()
            .map(|row| GamepadRow {
                target: row.target.as_str().into(),
                button: row.button.as_str().into(),
                bound: row.bound,
                toggle: row.toggle,
                capturing: row.capturing,
            })
            .collect();
        if lines.len() != self.gamepad.model.row_count() {
            // New lines place their buttons afresh.
            self.gamepad.spots.borrow_mut().clear();
        }
        self.gamepad.model.set_vec(lines);
        self.ui.set_show_gamepad_remap(rows.is_some());
        self.fresh = true;
    }
}

impl SlintOverlay {
    /// Opens the `+ Add Key` picker under the list with `view`, or closes it (`None`). The modal
    /// is left alone when nothing it shows changed.
    pub fn set_gamepad_picker(&mut self, view: Option<&GamepadPickerView>) {
        if self.gamepad.picker.as_ref() == view {
            return;
        }
        self.gamepad.picker = view.cloned();
        let texts = |texts: &[String]| -> Vec<SharedString> {
            texts.iter().map(|text| text.as_str().into()).collect()
        };
        match view {
            Some(view) => {
                self.gamepad.tabs.set_vec(texts(&view.tabs));
                self.gamepad.items.set_vec(texts(&view.items));
                self.ui
                    .set_gamepad_picker_tab(i32::try_from(view.tab).unwrap_or(0));
                self.ui.set_gamepad_picker_query(view.query.as_str().into());
                self.ui.set_gamepad_picker_typing(view.typing);
            }
            None => {
                self.gamepad.tabs.set_vec(Vec::new());
                self.gamepad.items.set_vec(Vec::new());
                self.ui.set_gamepad_picker_query(SharedString::new());
                self.ui.set_gamepad_picker_typing(false);
            }
        }
        self.ui.set_gamepad_picker_open(view.is_some());
        self.fresh = true;
    }
}

impl SlintOverlay {
    /// Offers (or takes away) the Controls tab's "Customize Touch Layout" button.
    pub fn set_touch_editor_available(&mut self, available: bool) {
        if self.ui.get_show_touch_editor() != available {
            self.ui.set_show_touch_editor(available);
            self.fresh = true;
        }
    }
}
