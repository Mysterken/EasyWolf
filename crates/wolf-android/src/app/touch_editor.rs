//! The live touch layout editor's state: the layout being edited, what is selected and dragged,
//! the picker that is up, and the changes the toolbar and the inspector make.
//!
//! It knows no window and no game: [`TouchEditor`] is given the screen's size, the finger's
//! positions and the presses of the chrome ([`EditorEvent`]), and answers with the layout and with
//! what the chrome shows ([`TouchEditor::chrome`]). The app ([`super::editor_run`]) pauses the game,
//! routes the fingers and writes the result to the game's `controls.toml`.
//!
//! Both orientations are held in memory for the whole session: rotating the device switches the
//! list that is edited and loses nothing, until Save or Cancel.

use std::path::PathBuf;
use wolf_text::tr;

use wolf_host::custom_controls::{
    AnchorCorner, ButtonBehavior, ButtonShape, ControlTarget, CustomControlsProfile,
    MAX_BUTTON_LABEL_CHARS, MAX_CONTROLS_PER_LAYOUT, OrientationLayout, SCALE_RANGE,
    TargetCategory, TouchControlKind, TouchControlSpec, TouchPreset, UserPreset, list_user_presets,
    save_user_preset,
};
use wolf_host_ui::{
    EditorChrome, EditorEvent, EditorInspector, EditorPicture, EditorPopup, EditorSelection,
    PRESET_ARROW, PopupKind, PresetCard, PresetDot,
};

use crate::input::{
    Circle, CustomPad, HudLayout, PadItem, PadMode, PadOptions, TouchControl, nearest_corner,
    offsets_for, place,
};

/// How far a size step moves the scale.
const SIZE_STEP: f32 = 0.1;
/// The opacity steps: `Auto`, then 10% to 100%.
const OPACITY_STEPS: i32 = 10;
/// How much wider than the control the selection outline is.
const OUTLINE_REACH: f64 = 1.12;
/// What the player asked the editor to do with the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    /// The editor goes on.
    Stay,
    /// Save the layout and resume the game.
    Save,
    /// Throw the edits away and resume the game.
    Cancel,
}

/// A control the "+ Add" picker can make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NewControl {
    Dpad,
    Button(ControlTarget),
}

/// What a chip of the picker that is up does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PopupAction {
    Add(NewControl),
    Bind(ControlTarget),
    Builtin(TouchPreset),
    User(usize),
    SavePreset,
}

/// The finger that drives the canvas, and what it holds.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Drag {
    finger: u64,
    start: (f64, f64),
    /// What it took hold of: a control, with the finger's distance from its middle.
    grab: Option<(u32, (f64, f64))>,
    /// It has gone past a tap's wander.
    moved: bool,
}

/// See the [module](self).
pub(super) struct TouchEditor {
    layout: OrientationLayout,
    /// What the pad is without a custom layout, under the preset in force.
    baseline: OrientationLayout,
    /// The layout differs from the game's own (Save keeps it; else the override is cleared).
    custom: bool,
    /// The preset in force; a layout the player edited keeps the one it began from.
    preset: TouchPreset,
    /// Which buttons the game wants.
    mode: PadMode,
    walk_by_tap_locked_off: bool,
    /// The paused game, for the preset pictures.
    picture: Option<EditorPicture>,
    options: PadOptions,
    screen: (u32, u32),
    snap: bool,
    snap_step: f64,
    selected: Option<u32>,
    drag: Option<Drag>,
    popup: Option<PopupKind>,
    /// The tab of a picker of keys whose chips are listed, and what is typed to narrow them.
    popup_tab: usize,
    popup_query: String,
    /// The player tapped the picker's box: it takes the on-screen keyboard.
    typing: bool,
    /// A field was tapped and the on-screen keyboard is to be asked for, shown or not.
    keyboard_asked: bool,
    label_editing: bool,
    inspector_top: bool,
    notice: Option<String>,
    game_keys: Vec<ControlTarget>,
    presets: Vec<UserPreset>,
    preset_dir: Option<PathBuf>,
}

/// The start of a session of the editor.
pub(super) struct EditorSetup {
    /// The layout the player saved before; `None` for the game's own.
    pub stored: Option<OrientationLayout>,
    /// The pad as it is now.
    pub options: PadOptions,
    /// Which buttons the game wants.
    pub mode: PadMode,
    /// The window's size.
    pub screen: (u32, u32),
    /// The keys the controls scan found in the game.
    pub game_keys: Vec<ControlTarget>,
    /// Where the player's presets are kept; `None` where nothing can be.
    pub preset_dir: Option<PathBuf>,
    /// The preset the player chose before.
    pub preset: TouchPreset,
    /// The game's pack keeps walking by tapping off.
    pub walk_by_tap_locked_off: bool,
}

impl TouchEditor {
    pub(super) fn new(setup: EditorSetup) -> Self {
        let baseline = baseline_layout(&setup.options, setup.mode, setup.screen, setup.preset);
        let custom = setup.stored.is_some();
        let layout = setup.stored.unwrap_or_else(|| baseline.clone());
        let presets = setup
            .preset_dir
            .as_deref()
            .map(list_user_presets)
            .unwrap_or_default();
        Self {
            layout,
            baseline,
            custom,
            preset: setup.preset,
            mode: setup.mode,
            walk_by_tap_locked_off: setup.walk_by_tap_locked_off,
            picture: None,
            options: setup.options,
            screen: setup.screen,
            snap: true,
            snap_step: 16.0,
            selected: None,
            drag: None,
            popup: None,
            popup_tab: 0,
            popup_query: String::new(),
            typing: false,
            keyboard_asked: false,
            label_editing: false,
            inspector_top: false,
            notice: None,
            game_keys: setup.game_keys,
            presets,
            preset_dir: setup.preset_dir,
        }
    }

    /// The layout being edited, both orientations.
    pub(super) fn layout(&self) -> &OrientationLayout {
        &self.layout
    }

    /// What Save keeps: the layout, or `None` (the game's own) when nothing was customized.
    pub(super) fn result(&self) -> Option<OrientationLayout> {
        self.custom.then(|| self.layout.clone().sanitized())
    }

    /// The preset Save keeps with the layout.
    pub(super) fn preset(&self) -> TouchPreset {
        self.preset
    }

    /// Takes the paused game's picture for the preset cards, once.
    pub(super) fn set_picture(&mut self, picture: EditorPicture) {
        self.picture.get_or_insert(picture);
    }

    /// Whether the chooser is up and has no picture yet.
    pub(super) fn wants_picture(&self) -> bool {
        self.picture.is_none() && self.popup == Some(PopupKind::Presets)
    }

    /// The pad's options changed (the player's size, side or style): the controls are placed by
    /// them.
    pub(super) fn set_options(&mut self, options: PadOptions) {
        self.options = options;
    }

    /// Grid cell of the snap, in window pixels.
    pub(super) fn set_snap_step(&mut self, step: f64) {
        self.snap_step = step.max(1.0);
    }

    /// The window turned (or changed size): the other orientation's list is the one edited. Both
    /// lists stay as they are.
    pub(super) fn set_screen(&mut self, screen: (u32, u32)) {
        if screen == self.screen {
            return;
        }
        self.screen = screen;
        self.drag = None;
        self.label_editing = false;
        self.selected = self
            .selected
            .filter(|&id| self.controls().iter().any(|c| c.id == id));
        self.update_inspector_side();
    }

    /// Lets go of the finger on the canvas: its lift will not come.
    pub(super) fn release(&mut self) {
        self.drag = None;
    }

    /// Whether the label takes the keyboard, for a test.
    #[cfg(test)]
    pub(super) fn is_editing_label(&self) -> bool {
        self.label_editing
    }

    /// Whether a picker is up, for a test.
    #[cfg(test)]
    pub(super) fn has_popup(&self) -> bool {
        self.popup.is_some()
    }

    /// The window is taller than wide: the portrait list is the one edited.
    fn is_portrait(&self) -> bool {
        self.screen.1 > self.screen.0
    }

    fn controls(&self) -> &Vec<TouchControlSpec> {
        if self.is_portrait() {
            &self.layout.portrait
        } else {
            &self.layout.landscape
        }
    }

    fn controls_mut(&mut self) -> &mut Vec<TouchControlSpec> {
        if self.is_portrait() {
            &mut self.layout.portrait
        } else {
            &mut self.layout.landscape
        }
    }

    fn spec_mut(&mut self, id: u32) -> Option<&mut TouchControlSpec> {
        self.controls_mut().iter_mut().find(|spec| spec.id == id)
    }

    fn selected_spec_mut(&mut self) -> Option<&mut TouchControlSpec> {
        let id = self.selected?;
        self.spec_mut(id)
    }

    /// The controls of the list being edited, placed on the window.
    pub(super) fn pad(&self) -> CustomPad {
        CustomPad::for_screen(&self.layout, self.screen, &self.options)
    }

    fn item(&self, id: u32) -> Option<PadItem> {
        self.pad().item(id).cloned()
    }

    // ----- fingers on the canvas -----

    /// A finger lands on the canvas: a control is selected and taken hold of; empty space is a
    /// deselect once the finger lifts without dragging.
    pub(super) fn touch_down(&mut self, finger: u64, x: f64, y: f64) {
        self.notice = None;
        if self.drag.is_some() {
            return;
        }
        self.popup = None;
        let hit = self.pad().topmost_at(x, y).cloned();
        let grab = hit
            .as_ref()
            .map(|item| (item.id, (x - item.circle.x, y - item.circle.y)));
        if let Some(item) = &hit
            && self.selected != Some(item.id)
        {
            self.label_editing = false;
            self.selected = Some(item.id);
            self.update_inspector_side();
        }
        self.drag = Some(Drag {
            finger,
            start: (x, y),
            grab,
            moved: false,
        });
    }

    /// The finger slides: the control it holds follows it once it has left a tap's wander.
    /// True when the layout changed.
    pub(super) fn touch_move(&mut self, finger: u64, x: f64, y: f64) -> bool {
        let Some(mut drag) = self.drag.filter(|drag| drag.finger == finger) else {
            return false;
        };
        let slop = tap_slop(self.screen);
        drag.moved |= (x - drag.start.0).hypot(y - drag.start.1) > slop;
        self.drag = Some(drag);
        let Some((id, (gx, gy))) = drag.grab.filter(|_| drag.moved) else {
            return false;
        };
        self.custom = true;
        self.move_to(id, (x - gx, y - gy));
        true
    }

    /// The finger lifts: a tap on empty space deselects.
    pub(super) fn touch_up(&mut self, finger: u64) {
        let Some(drag) = self.drag.filter(|drag| drag.finger == finger) else {
            return;
        };
        self.drag = None;
        if drag.grab.is_none() && !drag.moved {
            self.selected = None;
            self.label_editing = false;
        }
        self.update_inspector_side();
    }

    /// Puts the middle of control `id` at `centre`, on the grid when snap is on and held inside
    /// the screen; its anchor becomes the nearest corner, so the layout keeps its place when the
    /// window changes shape.
    fn move_to(&mut self, id: u32, centre: (f64, f64)) {
        let centre = if self.snap {
            (
                snapped(centre.0, self.snap_step),
                snapped(centre.1, self.snap_step),
            )
        } else {
            centre
        };
        let (screen, options) = (self.screen, self.options);
        let Some(spec) = self.spec_mut(id) else {
            return;
        };
        let (w, h) = (f64::from(screen.0), f64::from(screen.1));
        spec.anchor = nearest_corner(centre.0, centre.1, w, h);
        (spec.nx, spec.ny) = offsets_for(spec.anchor, screen, centre);
        // The hold inside the screen is the placement's own: read the middle back from it.
        let held = place(spec, screen, &options).circle;
        (spec.nx, spec.ny) = offsets_for(spec.anchor, screen, (held.x, held.y));
    }

    /// The inspector goes where it does not cover the selected control: along the top when the
    /// control is in the lower half.
    fn update_inspector_side(&mut self) {
        let low = self
            .selected
            .and_then(|id| self.item(id))
            .is_some_and(|item| item.circle.y > f64::from(self.screen.1) / 2.0);
        self.inspector_top = low;
    }

    // ----- the chrome's presses -----

    /// A press on the chrome. [`Outcome::Save`] and [`Outcome::Cancel`] end the session.
    pub(super) fn event(&mut self, event: EditorEvent) -> Outcome {
        self.notice = None;
        match event {
            EditorEvent::Save => return Outcome::Save,
            EditorEvent::Cancel => return Outcome::Cancel,
            EditorEvent::Add => self.open_add(),
            EditorEvent::Presets => self.open_presets(),
            EditorEvent::Snap => self.snap = !self.snap,
            EditorEvent::Reset => self.reset_orientation(),
            EditorEvent::Bind => self.open_bind(),
            EditorEvent::Pick(at) => self.pick(at),
            EditorEvent::Tab(at) => self.pick_tab(at),
            EditorEvent::Query => self.start_typing(),
            EditorEvent::Dismiss => self.close_popup(),
            EditorEvent::Mode
            | EditorEvent::Label
            | EditorEvent::Shape
            | EditorEvent::Size(_)
            | EditorEvent::Opacity(_)
            | EditorEvent::Delete => self.edit_selected(event),
        }
        Outcome::Stay
    }

    /// Back or Escape: closes the picker, then the label, then the editor itself.
    pub(super) fn back(&mut self) -> Outcome {
        if self.popup.is_some() {
            self.close_popup();
        } else if self.label_editing {
            self.end_label_edit();
        } else {
            return Outcome::Cancel;
        }
        Outcome::Stay
    }

    fn close_popup(&mut self) {
        self.popup = None;
        self.popup_tab = 0;
        self.popup_query.clear();
        self.typing = false;
    }

    /// An inspector press for the selected control.
    fn edit_selected(&mut self, event: EditorEvent) {
        if self.selected.is_none() {
            return;
        }
        match event {
            EditorEvent::Mode => self.toggle_behavior(),
            EditorEvent::Label => {
                self.label_editing = true;
                self.keyboard_asked = true;
            }
            EditorEvent::Shape => self.toggle_shape(),
            EditorEvent::Size(steps) => self.step_size(steps),
            EditorEvent::Opacity(steps) => self.step_opacity(steps),
            EditorEvent::Delete => self.delete_selected(),
            _ => {}
        }
        if event != EditorEvent::Label {
            self.label_editing = false;
        }
    }

    fn toggle_behavior(&mut self) {
        self.custom = true;
        if let Some(TouchControlKind::Button { behavior, .. }) =
            self.selected_spec_mut().map(|spec| &mut spec.kind)
        {
            *behavior = behavior.flipped();
        }
    }

    fn toggle_shape(&mut self) {
        self.custom = true;
        if let Some(TouchControlKind::Button { shape, .. }) =
            self.selected_spec_mut().map(|spec| &mut spec.kind)
        {
            *shape = match shape {
                ButtonShape::Circle => ButtonShape::Pill,
                ButtonShape::Pill => ButtonShape::Circle,
            };
        }
        self.keep_selection_inside();
    }

    fn step_size(&mut self, steps: i32) {
        self.custom = true;
        if let Some(spec) = self.selected_spec_mut() {
            let scale = spec.scale + SIZE_STEP * steps as f32;
            // Tenths, so that repeated steps do not drift.
            spec.scale = ((scale * 10.0).round() / 10.0).clamp(SCALE_RANGE.0, SCALE_RANGE.1);
        }
        self.keep_selection_inside();
    }

    fn step_opacity(&mut self, steps: i32) {
        self.custom = true;
        if let Some(spec) = self.selected_spec_mut() {
            #[allow(clippy::cast_possible_truncation)]
            let now = spec.opacity.map_or(0, |o| (o * 10.0).round() as i32);
            let next = (now + steps).clamp(0, OPACITY_STEPS);
            #[allow(clippy::cast_precision_loss)]
            let value = next as f32 / 10.0;
            spec.opacity = (next > 0).then_some(value);
        }
    }

    fn delete_selected(&mut self) {
        let Some(id) = self.selected.take() else {
            return;
        };
        self.custom = true;
        self.controls_mut().retain(|spec| spec.id != id);
    }

    /// A control that grew (or changed shape) near the edge is held inside the screen again.
    fn keep_selection_inside(&mut self) {
        if let Some(item) = self.selected.and_then(|id| self.item(id)) {
            self.move_to_unsnapped(item.id, (item.circle.x, item.circle.y));
        }
    }

    fn move_to_unsnapped(&mut self, id: u32, centre: (f64, f64)) {
        let snap = std::mem::replace(&mut self.snap, false);
        self.move_to(id, centre);
        self.snap = snap;
    }

    // ----- the label -----

    /// Text for the label (the keyboard's, or the soft keyboard's): printable characters up to the
    /// limit.
    pub(super) fn type_label(&mut self, text: &str) {
        if !self.label_editing {
            return;
        }
        self.custom = true;
        if let Some(TouchControlKind::Button { label, .. }) =
            self.selected_spec_mut().map(|spec| &mut spec.kind)
        {
            for c in text.chars().filter(|c| !c.is_control()) {
                if label.chars().count() < MAX_BUTTON_LABEL_CHARS {
                    label.push(c);
                }
            }
        }
    }

    /// Backspace in the label.
    pub(super) fn label_backspace(&mut self) {
        if !self.label_editing {
            return;
        }
        self.custom = true;
        if let Some(TouchControlKind::Button { label, .. }) =
            self.selected_spec_mut().map(|spec| &mut spec.kind)
        {
            label.pop();
        }
    }

    /// The label is done: an empty one is the target's own short name.
    pub(super) fn end_label_edit(&mut self) {
        self.label_editing = false;
        if let Some(TouchControlKind::Button { target, label, .. }) =
            self.selected_spec_mut().map(|spec| &mut spec.kind)
        {
            *label = label.trim().to_owned();
            if label.is_empty() {
                *label = target.short_label();
            }
        }
    }

    // ----- the pickers -----

    fn open_add(&mut self) {
        self.open_popup(PopupKind::Add);
    }

    fn open_bind(&mut self) {
        if self.selected_button().is_some() {
            self.open_popup(PopupKind::Bind);
        }
    }

    fn open_presets(&mut self) {
        self.open_popup(PopupKind::Presets);
    }

    fn open_popup(&mut self, kind: PopupKind) {
        self.popup = Some(kind);
        self.popup_tab = 0;
        self.popup_query.clear();
        self.typing = false;
        self.label_editing = false;
    }

    /// The chips of the picker that is up, in the order it shows them.
    fn popup_actions(&self) -> Vec<PopupAction> {
        match self.popup {
            Some(PopupKind::Presets) => self.preset_actions(),
            Some(kind) => self.target_actions(kind),
            None => Vec::new(),
        }
    }

    fn preset_actions(&self) -> Vec<PopupAction> {
        let mut actions: Vec<PopupAction> = TouchPreset::ALL
            .into_iter()
            .map(PopupAction::Builtin)
            .collect();
        actions.extend((0..self.presets.len()).map(PopupAction::User));
        actions.push(PopupAction::SavePreset);
        actions
    }

    fn selected_button(&self) -> Option<ControlTarget> {
        let id = self.selected?;
        match self.controls().iter().find(|spec| spec.id == id)?.kind {
            TouchControlKind::Button { target, .. } => Some(target),
            TouchControlKind::Dpad => None,
        }
    }

    fn pick(&mut self, at: usize) {
        let Some(action) = self.popup_actions().get(at).copied() else {
            return;
        };
        self.close_popup();
        self.run(action);
    }

    fn run(&mut self, action: PopupAction) {
        match action {
            PopupAction::Add(control) => self.add(control),
            PopupAction::Bind(target) => self.bind(target),
            PopupAction::Builtin(preset) => self.apply_builtin(preset),
            PopupAction::User(index) => self.apply_user(index),
            PopupAction::SavePreset => self.save_preset(),
        }
    }

    // ----- adding, binding, presets -----

    fn next_id(&self) -> u32 {
        self.controls()
            .iter()
            .map(|c| c.id)
            .max()
            .map_or(1, |id| id.saturating_add(1))
    }

    /// Adds a control near the middle of the screen and selects it.
    fn add(&mut self, control: NewControl) {
        if let NewControl::Dpad = control
            && let Some(existing) = self
                .controls()
                .iter()
                .find(|c| c.kind == TouchControlKind::Dpad)
        {
            self.selected = Some(existing.id);
            self.notice = Some(tr::messages_the_d_pad_is_already().to_owned());
            self.update_inspector_side();
            return;
        }
        if self.controls().len() >= MAX_CONTROLS_PER_LAYOUT {
            self.notice = Some(tr::messages_the_layout_is_full().to_owned());
            return;
        }
        let kind = match control {
            NewControl::Dpad => TouchControlKind::Dpad,
            NewControl::Button(target) => TouchControlKind::button(target),
        };
        let id = self.next_id();
        // Each new one a little off the last, so that none hides another.
        let count = self.controls().len();
        #[allow(clippy::cast_precision_loss)]
        let (nx, ny) = (
            ((count % 5) as f32 - 2.0) * 0.05,
            ((count % 3) as f32 - 1.0) * 0.07,
        );
        let spec = TouchControlSpec::new(id, kind, AnchorCorner::Center, nx, ny);
        self.controls_mut().push(spec);
        self.custom = true;
        if let Some(item) = self.item(id) {
            self.move_to(id, (item.circle.x, item.circle.y));
        }
        self.selected = Some(id);
        self.update_inspector_side();
    }

    /// The selected button presses `target`; its label follows, unless the player wrote one.
    fn bind(&mut self, target: ControlTarget) {
        self.custom = true;
        if let Some(TouchControlKind::Button {
            target: bound,
            label,
            ..
        }) = self.selected_spec_mut().map(|spec| &mut spec.kind)
        {
            if *label == bound.short_label() {
                *label = target.short_label();
            }
            *bound = target;
        }
    }

    /// Whether the game and its pack allow what `preset` promises.
    fn offers(&self, preset: TouchPreset) -> bool {
        match preset {
            TouchPreset::Automatic | TouchPreset::Simple => true,
            // Pad button 4 stands where Dash would.
            TouchPreset::DashStaysOn => self.mode == PadMode::Classic,
            TouchPreset::TapToWalk => !self.walk_by_tap_locked_off,
        }
    }

    fn apply_builtin(&mut self, preset: TouchPreset) {
        if !self.offers(preset) {
            return;
        }
        self.selected = None;
        self.preset = preset;
        self.baseline = baseline_layout(&self.options, self.mode, self.screen, preset);
        self.layout = self.baseline.clone();
        self.custom = false;
        self.notice = Some(tr::messages_applied(preset.name()));
    }

    fn apply_user(&mut self, index: usize) {
        let Some(preset) = self.presets.get(index) else {
            return;
        };
        self.selected = None;
        let name = preset.name.clone();
        self.preset = preset.profile.preset;
        self.baseline = baseline_layout(&self.options, self.mode, self.screen, self.preset);
        self.custom = preset.profile.touch.is_some();
        self.layout = preset
            .profile
            .touch
            .clone()
            .unwrap_or_else(|| self.baseline.clone());
        self.notice = Some(tr::messages_applied_name(&name));
    }

    /// The four preset cards: each draws where it puts the controls on this window held
    /// sideways, with the player's hand and button layout.
    fn preset_cards(&self) -> Vec<PresetCard> {
        let (short, long) = (
            self.screen.0.min(self.screen.1),
            self.screen.0.max(self.screen.1),
        );
        TouchPreset::ALL
            .into_iter()
            .map(|preset| {
                let enabled = self.offers(preset);
                let note = match preset {
                    _ if enabled => preset.description(),
                    TouchPreset::DashStaysOn => tr::editor_preset_needs_dash(),
                    _ => tr::editor_preset_needs_tap_to_walk(),
                };
                PresetCard {
                    name: preset.name().to_owned(),
                    note: note.to_owned(),
                    chosen: !self.custom && self.preset == preset,
                    enabled,
                    dots: preset_dots(&self.options, self.mode, (long, short), preset),
                }
            })
            .collect()
    }

    /// Keeps the layout as a preset with the next free name, "Custom 1", "Custom 2"...
    fn save_preset(&mut self) {
        let Some(dir) = self.preset_dir.clone() else {
            self.notice = Some(tr::messages_presets_cannot_be_saved_here().to_owned());
            return;
        };
        let name = (1..)
            .map(tr::messages_custom_n)
            .find(|name| !self.presets.iter().any(|p| p.name == *name))
            .unwrap_or_else(|| tr::messages_custom().to_owned());
        let profile = CustomControlsProfile {
            touch: Some(self.layout.clone().sanitized()),
            preset: self.preset,
            ..CustomControlsProfile::new()
        };
        self.notice = Some(match save_user_preset(&dir, &name, &profile) {
            Ok(_) => tr::messages_saved_preset_name(&name),
            Err(error) => {
                log::warn!("The preset was not kept: {error}");
                tr::messages_the_preset_could_not_be().to_owned()
            }
        });
        self.presets = list_user_presets(&dir);
    }

    /// "Reset": the list being edited goes back to the game's own layout. The other orientation
    /// stays as it is.
    fn reset_orientation(&mut self) {
        self.preset = TouchPreset::Automatic;
        self.baseline = baseline_layout(&self.options, self.mode, self.screen, self.preset);
        let fresh = if self.is_portrait() {
            self.baseline.portrait.clone()
        } else {
            self.baseline.landscape.clone()
        };
        *self.controls_mut() = fresh;
        self.selected = None;
        self.label_editing = false;
        self.custom = self.layout != self.baseline;
        self.notice = Some(tr::messages_reset_to_the_default_layout().to_owned());
    }

    // ----- what the chrome shows -----

    /// What the chrome shows now.
    pub(super) fn chrome(&self) -> EditorChrome {
        let status = self.notice.clone().unwrap_or_else(|| {
            if self.is_portrait() {
                tr::messages_portrait_layout()
            } else {
                tr::messages_landscape_layout()
            }
            .to_owned()
        });
        let selected = self.selected.and_then(|id| {
            let spec = self.controls().iter().find(|spec| spec.id == id)?;
            Some((spec.clone(), self.item(id)?))
        });
        EditorChrome {
            snap: self.snap,
            status,
            grid_px: self.snap.then_some(narrow(self.snap_step)),
            selection: selected.as_ref().map(|(_, item)| selection_of(item)),
            inspector: selected.as_ref().map(|(spec, _)| self.inspector_of(spec)),
            inspector_top: self.inspector_top,
            popup: self.popup_view(),
        }
    }

    fn inspector_of(&self, spec: &TouchControlSpec) -> EditorInspector {
        let opacity = spec.opacity.map_or_else(
            || tr::messages_auto().to_owned(),
            |o| format!("{}%", (o * 100.0).round()),
        );
        let size = format!("{:.1}x", spec.scale);
        match &spec.kind {
            TouchControlKind::Dpad => EditorInspector {
                dpad: true,
                bind: String::new(),
                toggle: false,
                label: String::new(),
                label_editing: false,
                pill: false,
                size,
                opacity,
            },
            TouchControlKind::Button {
                target,
                behavior,
                label,
                shape,
            } => EditorInspector {
                dpad: false,
                bind: target.display_name(),
                toggle: *behavior == ButtonBehavior::Toggle,
                label: label.clone(),
                label_editing: self.label_editing,
                pill: *shape == ButtonShape::Pill,
                size,
                opacity,
            },
        }
    }

    fn popup_view(&self) -> Option<EditorPopup> {
        let kind = self.popup?;
        let title = match kind {
            PopupKind::Add => tr::messages_add_a_control(),
            PopupKind::Presets => tr::messages_presets(),
            PopupKind::Bind => tr::messages_bind_to(),
        };
        let items = self
            .popup_actions()
            .iter()
            .map(|action| self.chip_text(*action))
            .collect();
        let (tabs, tab) = self.tab_view();
        let presets = kind == PopupKind::Presets;
        Some(EditorPopup {
            cards: if presets {
                self.preset_cards()
            } else {
                Vec::new()
            },
            picture: self.picture.clone().filter(|_| presets),
            kind,
            title: title.to_owned(),
            items,
            tabs,
            tab,
            query: self.has_target_picker().then(|| self.popup_query.clone()),
            typing: self.typing,
        })
    }

    fn chip_text(&self, action: PopupAction) -> String {
        match action {
            PopupAction::Add(NewControl::Dpad) => "D-Pad".to_owned(),
            PopupAction::Add(NewControl::Button(target)) | PopupAction::Bind(target) => {
                target.short_label()
            }
            PopupAction::Builtin(preset) => preset.name().to_owned(),
            PopupAction::User(index) => self
                .presets
                .get(index)
                .map_or_else(String::new, |preset| preset.name.clone()),
            PopupAction::SavePreset => tr::editor_save_layout_as_preset().to_owned(),
        }
    }
}

/// `value` on the nearest line of a grid of `step`.
fn snapped(value: f64, step: f64) -> f64 {
    (value / step).round() * step
}

#[allow(clippy::cast_possible_truncation)]
fn narrow(value: f64) -> f32 {
    value as f32
}

/// How far a finger may wander and still tap, in pixels.
fn tap_slop(screen: (u32, u32)) -> f64 {
    (f64::from(screen.0.min(screen.1)) * 0.015).max(6.0)
}

/// The outline of an item: its body, a little larger.
fn selection_of(item: &PadItem) -> EditorSelection {
    let (left, top, right, bottom) = item.bounds(OUTLINE_REACH);
    EditorSelection {
        x: narrow(left),
        y: narrow(top),
        width: narrow(right - left),
        height: narrow(bottom - top),
        radius: narrow(item.circle.radius * OUTLINE_REACH),
    }
}

/// The buttons `preset` shows of a game that wants those of `mode`.
pub(super) fn preset_mode(preset: TouchPreset, mode: PadMode) -> PadMode {
    match preset {
        TouchPreset::Simple | TouchPreset::TapToWalk => PadMode::Two,
        TouchPreset::Automatic | TouchPreset::DashStaysOn => mode,
    }
}

/// The controls of `preset` on a `screen` sized window, as fractions of it.
fn preset_dots(
    options: &PadOptions,
    mode: PadMode,
    screen: (u32, u32),
    preset: TouchPreset,
) -> Vec<PresetDot> {
    let layout =
        HudLayout::with_options(screen.0, screen.1, options).with_mode(preset_mode(preset, mode));
    #[allow(clippy::cast_possible_truncation)]
    let dot = |circle: Circle, text: &str| PresetDot {
        x: (circle.x / f64::from(screen.0)) as f32,
        y: (circle.y / f64::from(screen.1)) as f32,
        radius: (circle.radius / f64::from(screen.0)) as f32,
        text: text.to_owned(),
        pad: false,
        filled: false,
        tap: false,
    };
    let mut out = Vec::new();
    if preset != TouchPreset::TapToWalk && options.shows_dpad() {
        out.push(PresetDot {
            pad: true,
            ..dot(layout.dpad, "")
        });
    }
    if preset == TouchPreset::TapToWalk {
        out.push(PresetDot {
            x: 0.5,
            y: 0.5,
            radius: 0.035,
            tap: true,
            ..PresetDot::default()
        });
    }
    let fourth = if mode == PadMode::Four {
        "Y"
    } else {
        PRESET_ARROW
    };
    for (control, text) in [
        (TouchControl::Confirm, "Z"),
        (TouchControl::Cancel, "X"),
        (TouchControl::Sub, "C"),
        (TouchControl::Dash, fourth),
    ] {
        if let Some(circle) = layout.button(control) {
            out.push(PresetDot {
                filled: control == TouchControl::Dash && preset == TouchPreset::DashStaysOn,
                ..dot(circle, text)
            });
        }
    }
    out
}

/// The pad as it stands without a custom layout, as the editor's starting point: the D-pad, and
/// the buttons `mode` shows, where the standard layout puts them for `options`, for a window held
/// either way. The portrait list is made for the window's short side across, the landscape one for
/// its long side.
pub(super) fn baseline_layout(
    options: &PadOptions,
    mode: PadMode,
    screen: (u32, u32),
    preset: TouchPreset,
) -> OrientationLayout {
    let (short, long) = (screen.0.min(screen.1), screen.0.max(screen.1));
    OrientationLayout {
        portrait: baseline_controls(options, mode, (short, long), preset),
        landscape: baseline_controls(options, mode, (long, short), preset),
    }
}

fn baseline_controls(
    options: &PadOptions,
    mode: PadMode,
    screen: (u32, u32),
    preset: TouchPreset,
) -> Vec<TouchControlSpec> {
    let layout =
        HudLayout::with_options(screen.0, screen.1, options).with_mode(preset_mode(preset, mode));
    let (w, h) = (f64::from(screen.0), f64::from(screen.1));
    let spec = |id: u32, kind: TouchControlKind, x: f64, y: f64| {
        let anchor = nearest_corner(x, y, w, h);
        let (nx, ny) = offsets_for(anchor, screen, (x, y));
        TouchControlSpec::new(id, kind, anchor, nx, ny)
    };
    let mut out = Vec::new();
    if preset != TouchPreset::TapToWalk {
        out.push(spec(
            1,
            TouchControlKind::Dpad,
            layout.dpad.x,
            layout.dpad.y,
        ));
    }
    // Pad button 4 takes the place of Dash when the game reads it.
    let fourth = if mode == PadMode::Four {
        ControlTarget::Pad(4)
    } else {
        ControlTarget::Dash
    };
    let buttons = [
        (TouchControl::Confirm, ControlTarget::Confirm),
        (TouchControl::Cancel, ControlTarget::Cancel),
        (TouchControl::Sub, ControlTarget::Sub),
        (TouchControl::Dash, fourth),
    ];
    for (control, target) in buttons {
        if let Some(circle) = layout.button(control) {
            let id = u32::try_from(out.len() + 1).unwrap_or(u32::MAX);
            let mut placed = spec(id, TouchControlKind::button(target), circle.x, circle.y);
            if let TouchControlKind::Button { behavior, .. } = &mut placed.kind
                && target == ControlTarget::Dash
                && preset == TouchPreset::DashStaysOn
            {
                *behavior = ButtonBehavior::Toggle;
            }
            out.push(placed);
        }
    }
    out
}

mod picker;
#[cfg(test)]
mod tests;
