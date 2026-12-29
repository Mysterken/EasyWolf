//! The settings the overlay edits: their kinds, slider specs and choice cycles, and how
//! each one reads, adjusts, resets and labels itself.

use std::borrow::Cow;
use wolf_text::tr;

use super::*;

/// How a row is edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Toggle,
    Choice,
    Slider,
    /// Runs an action when activated and has no value of its own.
    Button,
}

/// One editable row of the modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setting {
    DpadStyle,
    PadLayout,
    ButtonLayout,
    PadOpacity,
    PadScale,
    LeftHanded,
    Haptics,
    /// The keyboard key bound to Confirm (system variable 52).
    KeyConfirm,
    /// The keyboard key bound to Cancel (system variable 53).
    KeyCancel,
    /// The keyboard key bound to Sub (system variable 54).
    KeySub,
    /// Which face button of a gamepad confirms: the bottom one (A), or the right one (B) when
    /// confirm and cancel are swapped.
    GamepadConfirm,
    TapAssist,
    TapToWalk,
    /// When a tap walk runs.
    TapDash,
    TapToInteract,
    /// A tap on a script screen probes a copy of the game for the item under the finger.
    ProbeTaps,
    /// A tap in the margins around the game advances a shown message.
    MarginTaps,
    LongPress,
    /// How far a finger drags for one swipe press, in millimetres.
    SwipeStep,
    TwoFingerCancel,
    /// The quick bar island.
    QuickBar,
    ScaleMode,
    TextureFilter,
    ExtendMap,
    DiagnosticHud,
    HudCorner,
    MasterVolume,
    BgmVolume,
    SeVolume,
    /// The engine's own interface sounds on or off; a game's sound effects are not affected.
    UiSounds,
    SoundFont,
    DeveloperOptions,
    NoClip,
    FastForward,
    ShowCollision,
    ShowEventIds,
    /// Whether the app checks for a newer release by itself. Only the Slint modal shows it as a
    /// row, in the About section.
    AutoCheckUpdates,
    /// The size of the interface: Small, Medium or Large ([`wolf_host::settings::UiSize`]). Only
    /// the Slint modal shows it as a row, on the Display tab.
    UiSize,
    /// Dark, light or the system's. Only the Slint modal draws it, on the Display tab.
    ThemeMode,
    /// The language of the menus. Only the Slint modal draws it, on the System tab.
    MenuLanguage,
    /// Fast-forward without a key held. Only the Slint modal shows it, on the System tab of a
    /// game.
    FastForwardLatch,
    /// Closes the modal and opens the developer diagnostic panel.
    DiagnosticPanel,
}

/// The stepped range of a slider, in whole units (hundredths for the fractional settings).
#[derive(Debug, Clone, Copy)]
pub(super) struct SliderSpec {
    pub(super) min: u16,
    pub(super) step: u16,
    pub(super) steps: u16,
}

impl SliderSpec {
    /// The value at step `index`, clamped to the range.
    pub(super) fn unit(self, index: u16) -> u16 {
        self.min
            .saturating_add(self.step.saturating_mul(index.min(self.steps)))
    }
}

/// A whole number of at most `u16::MAX` as the float it names exactly.
pub(super) fn exact(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

/// The element after (or before) `current` in `all`, wrapping around.
pub(super) fn cycle<T: Copy + PartialEq>(current: T, all: &[T], forward: bool) -> T {
    let len = all.len();
    if len == 0 {
        return current;
    }
    let position = all.iter().position(|value| *value == current).unwrap_or(0);
    let next = if forward {
        (position + 1) % len
    } else {
        (position + len - 1) % len
    };
    all.get(next).copied().unwrap_or(current)
}

/// The soundfont files the player can pick: plain file names only.
pub(super) fn usable(soundfonts: &[String]) -> impl Iterator<Item = &String> {
    soundfonts.iter().filter(|name| is_plain_file_name(name))
}

/// The soundfont after (or before) `current`: the built-in one, then each file, wrapping around. A
/// file that is no longer listed counts as sitting before the built-in one going forward and
/// after the last file going back.
pub(super) fn cycle_soundfont(
    current: &SoundFontChoice,
    soundfonts: &[String],
    forward: bool,
) -> SoundFontChoice {
    let total = usable(soundfonts).count() + 1;
    let position = match current {
        SoundFontChoice::Builtin => Some(0),
        SoundFontChoice::File(name) => usable(soundfonts)
            .position(|file| file == name)
            .map(|index| index + 1),
    };
    let next = match (position, forward) {
        (Some(at), true) => (at + 1) % total,
        (Some(at), false) => (at + total - 1) % total,
        (None, true) => 0,
        (None, false) => total - 1,
    };
    match next.checked_sub(1) {
        None => SoundFontChoice::Builtin,
        Some(index) => usable(soundfonts)
            .nth(index)
            .map_or(SoundFontChoice::Builtin, |name| {
                SoundFontChoice::File(name.clone())
            }),
    }
}

/// The keys a Confirm / Cancel / Sub row cycles through, as `100 + DIK_*` codes: Z, X, C, A, S,
/// D, Q, W, E, R, F, V, Space, Enter, Left Shift, Left Ctrl and Esc.
pub(crate) const KEY_CHOICES: [u32; 17] = [
    144, 145, 146, 130, 131, 132, 116, 117, 118, 119, 133, 147, 157, 128, 142, 129, 101,
];

/// The name of the key bound as `code` (`100 + DIK_*`); `""` for a code naming no key.
pub(crate) fn key_name(code: u32) -> &'static str {
    u8::try_from(code.saturating_sub(100)).map_or("", wolf_core::dik_name)
}

/// The key after (or before) `current` in [`KEY_CHOICES`], wrapping around. A binding the list
/// does not hold (a game rebound it) goes to the first key forward and the last one back.
pub(super) fn cycle_key_choice(current: u32, forward: bool) -> u32 {
    let last = KEY_CHOICES.len().saturating_sub(1);
    let next = match (KEY_CHOICES.iter().position(|key| *key == current), forward) {
        (Some(at), true) if at >= last => 0,
        (Some(at), true) => at.saturating_add(1),
        (Some(0), false) | (None, false) => last,
        (Some(at), false) => at.saturating_sub(1),
        (None, true) => 0,
    };
    KEY_CHOICES.get(next).copied().unwrap_or(current)
}

/// `text` cut to `CHOICE_CHARS` glyphs, with `..` where it was cut.
pub(super) fn fit_choice(text: &str) -> String {
    if text.chars().count() <= CHOICE_CHARS {
        return text.to_owned();
    }
    let kept: String = text.chars().take(CHOICE_CHARS - 2).collect();
    format!("{kept}..")
}

/// The control types in the order the Control Type row steps through them.
const DPAD_STYLES: [DpadStyle; 5] = [
    DpadStyle::Automatic,
    DpadStyle::Cross4Way,
    DpadStyle::Octagon8Way,
    DpadStyle::Joystick,
    DpadStyle::DynamicJoystick,
];

impl Setting {
    /// The setting's name in the settings file and the manifest
    /// ([`wolf_host::pack_config::setting_keys`]); `None` for the diagnostic panel's button,
    /// which is an action, and the Fast-Forward latch, which no manifest names.
    // lint-complexity: allow(reason = "flat table: one arm per setting")
    pub(crate) fn key(self) -> Option<&'static str> {
        Some(match self {
            Self::DpadStyle => "dpad_style",
            Self::PadLayout => "pad_layout",
            Self::PadOpacity => "pad_opacity",
            Self::PadScale => "pad_scale",
            Self::LeftHanded => "left_handed",
            Self::ButtonLayout => "button_layout",
            Self::Haptics => "haptics",
            Self::KeyConfirm => "key_confirm",
            Self::KeyCancel => "key_cancel",
            Self::KeySub => "key_sub",
            Self::GamepadConfirm => "pad_confirm_cancel_swap",
            Self::TapAssist => "tap_assist",
            Self::TapToWalk => "tap_to_walk",
            Self::TapDash => "tap_dash_mode",
            Self::TapToInteract => "tap_to_interact",
            Self::ProbeTaps => "probe_taps",
            Self::MarginTaps => "margin_taps",
            Self::LongPress => "long_press_ms",
            Self::SwipeStep => "swipe_step_mm",
            Self::TwoFingerCancel => "two_finger_cancel",
            Self::QuickBar => "quick_bar",
            Self::ScaleMode => "scale_mode",
            Self::TextureFilter => "filter_mode",
            Self::ExtendMap => "extend_map",
            Self::DiagnosticHud => "hud_mode",
            Self::HudCorner => "hud_corner",
            Self::MasterVolume => "master_volume",
            Self::BgmVolume => "bgm_volume",
            Self::SeVolume => "se_volume",
            Self::UiSounds => "ui_sounds",
            Self::SoundFont => "soundfont",
            Self::DeveloperOptions => "developer_options",
            Self::NoClip => "no_clip",
            Self::FastForward => "fast_forward_speed",
            Self::ShowCollision => "show_collision",
            Self::ShowEventIds => "show_event_ids",
            Self::AutoCheckUpdates => "auto_check_updates",
            Self::UiSize => "ui_scale",
            Self::ThemeMode => "theme_mode",
            Self::MenuLanguage => "menu_language",
            Self::FastForwardLatch | Self::DiagnosticPanel => return None,
        })
    }

    pub(super) fn kind(self) -> Kind {
        match self {
            Self::LeftHanded
            | Self::Haptics
            | Self::TapAssist
            | Self::TapToWalk
            | Self::TapToInteract
            | Self::ProbeTaps
            | Self::MarginTaps
            | Self::TwoFingerCancel
            | Self::QuickBar
            | Self::ExtendMap
            | Self::DeveloperOptions
            | Self::NoClip
            | Self::ShowCollision
            | Self::ShowEventIds
            | Self::AutoCheckUpdates
            | Self::UiSounds
            | Self::FastForwardLatch => Kind::Toggle,
            Self::DpadStyle
            | Self::PadLayout
            | Self::ButtonLayout
            | Self::ScaleMode
            | Self::TextureFilter
            | Self::DiagnosticHud
            | Self::HudCorner
            | Self::KeyConfirm
            | Self::KeyCancel
            | Self::KeySub
            | Self::GamepadConfirm
            | Self::TapDash
            | Self::UiSize
            | Self::ThemeMode
            | Self::MenuLanguage
            | Self::SoundFont => Kind::Choice,
            Self::PadOpacity
            | Self::PadScale
            | Self::LongPress
            | Self::SwipeStep
            | Self::MasterVolume
            | Self::BgmVolume
            | Self::SeVolume
            | Self::FastForward => Kind::Slider,
            Self::DiagnosticPanel => Kind::Button,
        }
    }

    // lint-complexity: allow(reason = "flat table: one arm per setting")
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::DpadStyle => tr::settings_control_type(),
            Self::PadLayout => tr::settings_virtual_pad_layout(),
            Self::PadOpacity => tr::settings_pad_opacity(),
            Self::PadScale => tr::settings_pad_size(),
            Self::LeftHanded => tr::settings_left_handed(),
            Self::ButtonLayout => tr::settings_button_layout(),
            Self::Haptics => tr::settings_haptics(),
            Self::KeyConfirm => tr::settings_confirm_key(),
            Self::KeyCancel => tr::settings_cancel_key(),
            Self::KeySub => tr::settings_sub_key(),
            Self::GamepadConfirm => tr::settings_confirm_button(),
            Self::TapAssist => tr::settings_tap_assist(),
            Self::TapToWalk => tr::settings_tap_to_walk(),
            Self::TapDash => tr::settings_tap_to_walk_dash(),
            Self::TapToInteract => tr::settings_tap_to_interact(),
            Self::ProbeTaps => tr::settings_menu_tap_probing(),
            Self::MarginTaps => tr::settings_margin_tap_to_advance(),
            Self::LongPress => tr::settings_long_press_duration(),
            Self::SwipeStep => tr::settings_swipe_sensitivity(),
            Self::TwoFingerCancel => tr::settings_two_finger_cancel(),
            Self::QuickBar => tr::settings_quick_actions(),
            Self::ScaleMode => tr::settings_scale_mode(),
            Self::TextureFilter => tr::settings_texture_filter(),
            Self::ExtendMap => tr::settings_extend_map(),
            Self::DiagnosticHud => tr::settings_diagnostic_hud(),
            Self::HudCorner => tr::settings_hud_corner(),
            Self::MasterVolume => tr::settings_master_volume(),
            Self::BgmVolume => tr::settings_bgm_volume(),
            Self::SeVolume => tr::settings_se_volume(),
            Self::UiSounds => tr::settings_ui_sounds(),
            Self::SoundFont => tr::settings_soundfont(),
            Self::DeveloperOptions => tr::settings_developer_mode(),
            Self::NoClip => tr::settings_no_clip_mode(),
            Self::FastForward => tr::settings_fast_forward_speed(),
            Self::ShowCollision => tr::settings_show_collision(),
            Self::ShowEventIds => tr::settings_show_event_ids(),
            Self::AutoCheckUpdates => tr::settings_check_for_updates_automatically(),
            Self::UiSize => tr::settings_ui_size(),
            Self::ThemeMode => tr::settings_theme_mode(),
            Self::MenuLanguage => tr::settings_menu_language(),
            Self::FastForwardLatch => tr::settings_fast_forward_active(),
            Self::DiagnosticPanel => tr::settings_diagnostic_panel(),
        }
    }

    /// The row's label under `policy`: the three key rows take the names the creator gave the
    /// actions (`"Interact Key"` for `confirm = "Interact"`); every other row, and a key row of an
    /// action with no name, keeps [`Self::label`].
    pub(crate) fn label_in(self, policy: &SettingsPolicy) -> Cow<'static, str> {
        let labels = policy.controls().labels();
        let named = match self {
            Self::KeyConfirm => labels.confirm.as_deref(),
            Self::KeyCancel => labels.cancel.as_deref(),
            Self::KeySub => labels.sub.as_deref(),
            _ => None,
        };
        match named {
            Some(name) => Cow::Owned(tr::settings_action_key(name)),
            None => Cow::Borrowed(self.label()),
        }
    }

    /// The flag a toggle row edits.
    pub(crate) fn flag(self, settings: &mut PlayerSettings) -> Option<&mut bool> {
        Some(match self {
            Self::LeftHanded => &mut settings.left_handed,
            Self::Haptics => &mut settings.haptics,
            Self::TapAssist => &mut settings.tap_assist,
            Self::TapToWalk => &mut settings.tap_to_walk,
            Self::TapToInteract => &mut settings.tap_to_interact,
            Self::ProbeTaps => &mut settings.probe_taps,
            Self::MarginTaps => &mut settings.margin_taps,
            Self::TwoFingerCancel => &mut settings.two_finger_cancel,
            Self::QuickBar => &mut settings.quick_bar,
            Self::ExtendMap => &mut settings.extend_map,
            Self::DeveloperOptions => &mut settings.developer_options,
            Self::NoClip => &mut settings.no_clip,
            Self::ShowCollision => &mut settings.show_collision,
            Self::ShowEventIds => &mut settings.show_event_ids,
            Self::AutoCheckUpdates => &mut settings.auto_check_updates,
            Self::UiSounds => &mut settings.ui_sounds,
            Self::FastForwardLatch => &mut settings.fast_forward_latch,
            _ => return None,
        })
    }

    pub(crate) fn flag_value(self, settings: &PlayerSettings) -> bool {
        match self {
            Self::LeftHanded => settings.left_handed,
            Self::Haptics => settings.haptics,
            Self::TapAssist => settings.tap_assist,
            Self::TapToWalk => settings.tap_to_walk,
            Self::TapToInteract => settings.tap_to_interact,
            Self::ProbeTaps => settings.probe_taps,
            Self::MarginTaps => settings.margin_taps,
            Self::TwoFingerCancel => settings.two_finger_cancel,
            Self::QuickBar => settings.quick_bar,
            Self::ExtendMap => settings.extend_map,
            Self::DeveloperOptions => settings.developer_options,
            Self::NoClip => settings.no_clip,
            Self::ShowCollision => settings.show_collision,
            Self::ShowEventIds => settings.show_event_ids,
            Self::AutoCheckUpdates => settings.auto_check_updates,
            Self::UiSounds => settings.ui_sounds,
            Self::FastForwardLatch => settings.fast_forward_latch,
            _ => false,
        }
    }

    pub(super) fn slider(self) -> Option<SliderSpec> {
        let (min, step, steps) = match self {
            Self::PadOpacity => (10, 5, 18),
            Self::PadScale => (60, 10, 9),
            Self::LongPress => (200, 50, 36),
            Self::SwipeStep => (4, 1, 12),
            Self::MasterVolume | Self::BgmVolume | Self::SeVolume => (0, 5, 20),
            Self::FastForward => (2, 1, 8),
            _ => return None,
        };
        Some(SliderSpec { min, step, steps })
    }

    /// The slider's current value in its spec's units.
    pub(crate) fn units(self, settings: &PlayerSettings) -> f32 {
        match self {
            Self::PadOpacity => settings.pad_opacity * 100.0,
            Self::PadScale => settings.pad_scale * 100.0,
            Self::LongPress => exact(settings.long_press_ms),
            Self::SwipeStep => settings.swipe_step_mm,
            Self::MasterVolume => exact(settings.master_volume),
            Self::BgmVolume => exact(settings.bgm_volume),
            Self::SeVolume => exact(settings.se_volume),
            Self::FastForward => exact(settings.fast_forward_speed),
            _ => 0.0,
        }
    }

    /// The step of the slider nearest to its current value; a value from an edited settings file
    /// that sits between steps snaps to the closer one.
    pub(super) fn slider_index(self, settings: &PlayerSettings) -> u16 {
        let Some(spec) = self.slider() else { return 0 };
        let current = self.units(settings);
        let mut best = (0, f32::INFINITY);
        for index in 0..=spec.steps {
            let distance = (f32::from(spec.unit(index)) - current).abs();
            if distance < best.1 {
                best = (index, distance);
            }
        }
        best.0
    }

    /// Sets a slider to the step nearest to `units` (a slider that is not continuous, like the
    /// modal's, lands on the same values the built-in one does).
    pub(crate) fn set_units(self, settings: &mut PlayerSettings, units: f32) {
        let Some(spec) = self.slider() else { return };
        let steps = (units - f32::from(spec.min)) / f32::from(spec.step);
        let steps = steps.round().clamp(0.0, f32::from(spec.steps));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let index = steps as u16; // Rounded and clamped to 0..=steps just above.
        self.set_slider_index(settings, index);
    }

    pub(super) fn set_slider_index(self, settings: &mut PlayerSettings, index: u16) {
        let Some(spec) = self.slider() else { return };
        let units = spec.unit(index);
        let whole = u32::from(units);
        let fraction = f32::from(units) / 100.0;
        match self {
            Self::PadOpacity => settings.pad_opacity = fraction,
            Self::PadScale => settings.pad_scale = fraction,
            Self::LongPress => settings.long_press_ms = whole,
            Self::SwipeStep => settings.swipe_step_mm = f32::from(units),
            Self::MasterVolume => settings.master_volume = whole,
            Self::BgmVolume => settings.bgm_volume = whole,
            Self::SeVolume => settings.se_volume = whole,
            Self::FastForward => settings.fast_forward_speed = whole,
            _ => {}
        }
    }

    /// Left / Right: flips a toggle, moves a slider one step, cycles a choice.
    pub(super) fn adjust(
        self,
        settings: &mut PlayerSettings,
        soundfonts: &[String],
        forward: bool,
    ) {
        if let Some(flag) = self.flag(settings) {
            *flag = !*flag;
        } else if let Some(spec) = self.slider() {
            let index = self.slider_index(settings);
            let moved = if forward {
                index.saturating_add(1).min(spec.steps)
            } else {
                index.saturating_sub(1)
            };
            self.set_slider_index(settings, moved);
        } else {
            self.cycle_choice(settings, soundfonts, forward);
        }
    }

    pub(super) fn cycle_choice(
        self,
        settings: &mut PlayerSettings,
        soundfonts: &[String],
        forward: bool,
    ) {
        match self {
            Self::DpadStyle => {
                settings.dpad_style = cycle(settings.dpad_style, &DPAD_STYLES, forward)
            }
            Self::PadLayout => {
                settings.pad_layout = cycle(
                    settings.pad_layout,
                    &[PadLayout::Classic, PadLayout::Off],
                    forward,
                );
            }
            Self::ButtonLayout => {
                settings.button_layout = cycle(
                    settings.button_layout,
                    &[ButtonLayout::Standard, ButtonLayout::ConfirmRight],
                    forward,
                );
            }
            Self::ScaleMode => {
                settings.scale_mode = cycle(
                    settings.scale_mode,
                    &[
                        ScaleMode::AspectFit,
                        ScaleMode::IntegerScale,
                        ScaleMode::Stretch,
                    ],
                    forward,
                );
            }
            Self::TextureFilter => {
                settings.filter_mode = cycle(
                    settings.filter_mode,
                    &[
                        FilterMode::Nearest,
                        FilterMode::SharpBilinear,
                        FilterMode::Linear,
                        FilterMode::CrtScanlines,
                        FilterMode::LcdGrid,
                    ],
                    forward,
                );
            }
            Self::DiagnosticHud => {
                settings.hud_mode = cycle(
                    settings.hud_mode,
                    &[
                        HudMode::Off,
                        HudMode::Minimal,
                        HudMode::Standard,
                        HudMode::Detailed,
                    ],
                    forward,
                );
            }
            Self::HudCorner => {
                settings.hud_corner = cycle(
                    settings.hud_corner,
                    &[
                        HudCorner::TopLeft,
                        HudCorner::TopRight,
                        HudCorner::BottomLeft,
                        HudCorner::BottomRight,
                    ],
                    forward,
                );
            }
            Self::TapDash => {
                settings.tap_dash_mode = cycle(
                    settings.tap_dash_mode,
                    &[
                        TapDashMode::Off,
                        TapDashMode::DoubleTap,
                        TapDashMode::AutoFar,
                    ],
                    forward,
                );
            }
            Self::UiSize | Self::ThemeMode | Self::MenuLanguage => {
                self.cycle_look(settings, forward)
            }
            Self::SoundFont => {
                settings.soundfont = cycle_soundfont(&settings.soundfont, soundfonts, forward);
            }
            Self::KeyConfirm | Self::KeyCancel | Self::KeySub => {
                self.cycle_key(settings, forward);
            }
            Self::GamepadConfirm => {
                settings.pad_confirm_cancel_swap = !settings.pad_confirm_cancel_swap;
            }
            _ => {}
        }
    }

    /// The interface's size, theme and language, which only the Slint modal draws.
    fn cycle_look(self, settings: &mut PlayerSettings, forward: bool) {
        match self {
            Self::UiSize => {
                settings.ui_scale = cycle(
                    wolf_host::settings::UiSize::from_scale(settings.ui_scale),
                    &wolf_host::settings::UiSize::ALL,
                    forward,
                )
                .scale();
            }
            Self::ThemeMode => {
                settings.theme_mode = cycle(
                    settings.theme_mode,
                    &[ThemeMode::Dark, ThemeMode::Light, ThemeMode::System],
                    forward,
                );
            }
            Self::MenuLanguage => {
                settings.menu_language = cycle(
                    settings.menu_language,
                    &[
                        MenuLanguage::Auto,
                        MenuLanguage::English,
                        MenuLanguage::Japanese,
                    ],
                    forward,
                );
            }
            _ => {}
        }
    }

    /// Binds the next (or previous) of [`KEY_CHOICES`] to this key row. A key one of the other two
    /// rows holds is swapped: that row takes this row's previous key, so the three stay distinct.
    pub(super) fn cycle_key(self, settings: &mut PlayerSettings, forward: bool) {
        self.cycle_key_avoiding(settings, forward, &[]);
    }

    /// [`Self::cycle_key`] passing over the keys in `taken`, which a lock holds on another row:
    /// swapping one away would leave two rows on it once the lock is applied again.
    pub(super) fn cycle_key_avoiding(
        self,
        settings: &mut PlayerSettings,
        forward: bool,
        taken: &[u32],
    ) {
        let Some(previous) = self.key_slot(settings) else {
            return;
        };
        let mut next = previous;
        for _ in KEY_CHOICES {
            next = cycle_key_choice(next, forward);
            if !taken.contains(&next) {
                self.set_key(settings, next);
                return;
            }
        }
    }

    /// The place of a key row among Confirm, Cancel and Sub; `None` for any other row.
    fn key_place(self) -> Option<usize> {
        match self {
            Self::KeyConfirm => Some(0),
            Self::KeyCancel => Some(1),
            Self::KeySub => Some(2),
            _ => None,
        }
    }

    /// The key (`100 + DIK_*`) a key row binds; `None` for any other row.
    fn key_slot(self, settings: &PlayerSettings) -> Option<u32> {
        let slots = [settings.key_confirm, settings.key_cancel, settings.key_sub];
        self.key_place().and_then(|own| slots.get(own).copied())
    }

    /// Binds `next` (`100 + DIK_*`) to this key row. A key one of the other two rows holds is
    /// swapped: that row takes this row's previous key, so the three stay distinct. Any other row
    /// is left alone.
    pub(crate) fn set_key(self, settings: &mut PlayerSettings, next: u32) {
        let mut slots = [settings.key_confirm, settings.key_cancel, settings.key_sub];
        let Some(own) = self.key_place() else {
            return;
        };
        let Some(previous) = slots.get(own).copied() else {
            return;
        };
        for (index, slot) in slots.iter_mut().enumerate() {
            if index == own {
                *slot = next;
            } else if *slot == next {
                *slot = previous;
            }
        }
        [settings.key_confirm, settings.key_cancel, settings.key_sub] = slots;
    }

    /// Puts this setting back to its value in `defaults`.
    // lint-complexity: allow(reason = "flat table: one arm per setting")
    pub(super) fn reset(self, settings: &mut PlayerSettings, defaults: &PlayerSettings) {
        match self {
            Self::DpadStyle => settings.dpad_style = defaults.dpad_style,
            Self::PadLayout => settings.pad_layout = defaults.pad_layout,
            Self::PadOpacity => settings.pad_opacity = defaults.pad_opacity,
            Self::PadScale => settings.pad_scale = defaults.pad_scale,
            Self::LeftHanded => settings.left_handed = defaults.left_handed,
            Self::ButtonLayout => settings.button_layout = defaults.button_layout,
            Self::Haptics => settings.haptics = defaults.haptics,
            Self::KeyConfirm => settings.key_confirm = defaults.key_confirm,
            Self::KeyCancel => settings.key_cancel = defaults.key_cancel,
            Self::KeySub => settings.key_sub = defaults.key_sub,
            Self::GamepadConfirm => {
                settings.pad_confirm_cancel_swap = defaults.pad_confirm_cancel_swap;
            }
            Self::TapAssist => settings.tap_assist = defaults.tap_assist,
            Self::TapToWalk => settings.tap_to_walk = defaults.tap_to_walk,
            Self::TapDash => settings.tap_dash_mode = defaults.tap_dash_mode,
            Self::TapToInteract => settings.tap_to_interact = defaults.tap_to_interact,
            Self::ProbeTaps => settings.probe_taps = defaults.probe_taps,
            Self::MarginTaps => settings.margin_taps = defaults.margin_taps,
            Self::LongPress => settings.long_press_ms = defaults.long_press_ms,
            Self::SwipeStep => settings.swipe_step_mm = defaults.swipe_step_mm,
            Self::TwoFingerCancel => settings.two_finger_cancel = defaults.two_finger_cancel,
            Self::QuickBar => settings.quick_bar = defaults.quick_bar,
            Self::ScaleMode => settings.scale_mode = defaults.scale_mode,
            Self::TextureFilter => settings.filter_mode = defaults.filter_mode,
            Self::ExtendMap => settings.extend_map = defaults.extend_map,
            Self::DiagnosticHud => settings.hud_mode = defaults.hud_mode,
            Self::HudCorner => settings.hud_corner = defaults.hud_corner,
            Self::MasterVolume => settings.master_volume = defaults.master_volume,
            Self::BgmVolume => settings.bgm_volume = defaults.bgm_volume,
            Self::SeVolume => settings.se_volume = defaults.se_volume,
            Self::UiSounds => settings.ui_sounds = defaults.ui_sounds,
            Self::SoundFont => settings.soundfont = defaults.soundfont.clone(),
            Self::DeveloperOptions => settings.developer_options = defaults.developer_options,
            Self::NoClip => settings.no_clip = defaults.no_clip,
            Self::FastForward => settings.fast_forward_speed = defaults.fast_forward_speed,
            Self::ShowCollision => settings.show_collision = defaults.show_collision,
            Self::ShowEventIds => settings.show_event_ids = defaults.show_event_ids,
            Self::AutoCheckUpdates => settings.auto_check_updates = defaults.auto_check_updates,
            Self::UiSize => settings.ui_scale = defaults.ui_scale,
            Self::ThemeMode => settings.theme_mode = defaults.theme_mode,
            Self::MenuLanguage => settings.menu_language = defaults.menu_language,
            Self::FastForwardLatch => settings.fast_forward_latch = defaults.fast_forward_latch,
            // A button holds no setting.
            Self::DiagnosticPanel => {}
        }
    }

    /// The text a choice row shows between its arrows.
    // lint-complexity: allow(reason = "flat table: one arm per setting and value name")
    pub(super) fn choice_text(self, settings: &PlayerSettings) -> String {
        let text = match self {
            Self::DpadStyle => match settings.dpad_style {
                DpadStyle::Automatic => tr::settings_automatic(),
                DpadStyle::Cross4Way => tr::settings_4_way(),
                DpadStyle::Octagon8Way => tr::settings_8_way(),
                DpadStyle::Joystick => tr::settings_joystick(),
                DpadStyle::DynamicJoystick => tr::settings_dynamic_joystick(),
            },
            Self::PadLayout => match settings.pad_layout {
                PadLayout::Classic => tr::settings_classic(),
                PadLayout::Off => tr::settings_off(),
            },
            Self::ButtonLayout => match settings.button_layout {
                ButtonLayout::Standard => tr::settings_standard(),
                ButtonLayout::ConfirmRight => tr::settings_confirm_on_the_right(),
            },
            Self::ScaleMode => match settings.scale_mode {
                ScaleMode::AspectFit => tr::settings_aspect_fit(),
                ScaleMode::IntegerScale => tr::settings_integer_scale(),
                ScaleMode::Stretch => tr::settings_stretch(),
            },
            Self::TextureFilter => match settings.filter_mode {
                FilterMode::Nearest => tr::settings_nearest(),
                FilterMode::SharpBilinear => tr::settings_sharp(),
                FilterMode::Linear => tr::settings_linear(),
                FilterMode::CrtScanlines => tr::settings_crt_caps(),
                FilterMode::LcdGrid => tr::settings_lcd_caps(),
            },
            Self::DiagnosticHud => match settings.hud_mode {
                HudMode::Off => tr::settings_off(),
                HudMode::Minimal => tr::settings_minimal(),
                HudMode::Standard => tr::settings_standard(),
                HudMode::Detailed => tr::settings_detailed(),
            },
            Self::HudCorner => match settings.hud_corner {
                HudCorner::TopLeft => tr::settings_top_left(),
                HudCorner::TopRight => tr::settings_top_right(),
                HudCorner::BottomLeft => tr::settings_bottom_left(),
                HudCorner::BottomRight => tr::settings_bottom_right(),
            },
            Self::TapDash => match settings.tap_dash_mode {
                TapDashMode::Off => tr::settings_off(),
                TapDashMode::DoubleTap => tr::settings_double_tap(),
                TapDashMode::AutoFar => tr::settings_auto_far(),
            },
            Self::SoundFont => match &settings.soundfont {
                SoundFontChoice::Builtin => tr::settings_built_in(),
                SoundFontChoice::File(name) => return fit_choice(name),
            },
            Self::KeyConfirm => key_name(settings.key_confirm),
            Self::KeyCancel => key_name(settings.key_cancel),
            Self::KeySub => key_name(settings.key_sub),
            Self::GamepadConfirm if settings.pad_confirm_cancel_swap => tr::settings_right_b(),
            Self::GamepadConfirm => tr::settings_bottom_a(),
            Self::UiSize => wolf_host::settings::UiSize::from_scale(settings.ui_scale).label(),
            Self::ThemeMode => match settings.theme_mode {
                ThemeMode::Dark => tr::settings_dark(),
                ThemeMode::Light => tr::settings_light(),
                ThemeMode::System => tr::settings_system(),
            },
            Self::MenuLanguage => match settings.menu_language {
                MenuLanguage::Auto => tr::settings_language_automatic(),
                MenuLanguage::English => "English",
                MenuLanguage::Japanese => "\u{65e5}\u{672c}\u{8a9e}",
            },
            _ => "",
        };
        text.to_owned()
    }

    /// The number a slider row prints beside its bar.
    pub(super) fn slider_text(self, settings: &PlayerSettings) -> String {
        let Some(spec) = self.slider() else {
            return String::new();
        };
        let snapped = spec.unit(self.slider_index(settings));
        match self {
            Self::PadOpacity => format!("{snapped}%"),
            Self::PadScale => format!("{}.{:02}x", snapped / 100, snapped % 100),
            Self::LongPress => format!("{}ms", settings.long_press_ms),
            Self::SwipeStep => format!("{snapped}mm"),
            Self::MasterVolume => format!("{}%", settings.master_volume),
            Self::BgmVolume => format!("{}%", settings.bgm_volume),
            Self::SeVolume => format!("{}%", settings.se_volume),
            Self::FastForward => format!("{}x", settings.fast_forward_speed),
            _ => String::new(),
        }
    }
}
