//! The keys and pointer buttons a replay holds, and one engine tick under them.

use crate::script::{MouseButton, Step};
use wolf_core::InputSnapshot;
use wolf_host::{EngineHost, EntryKey};

/// Applies a key's held state to the snapshot, as the desktop's input map does.
pub(crate) fn set_key(input: &mut InputSnapshot, key: &str, held: bool) -> Step {
    let dom = match key {
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "z" => "KeyZ",
        "x" => "KeyX",
        "c" => "KeyC",
        "enter" => "Enter",
        "space" => "Space",
        "esc" => "Escape",
        "shift" => "ShiftLeft",
        "ctrl" => "ControlLeft",
        "alt" => "AltLeft",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "a" => "KeyA",
        "s" => "KeyS",
        "d" => "KeyD",
        "q" => "KeyQ",
        "w" => "KeyW",
        "e" => "KeyE",
        "f" => "KeyF",
        other => return Err(format!("unknown key {other:?}")),
    };
    if let Some(dik) = wolf_core::dik_code(dom) {
        input.keys.set(dik, held);
    }
    let field = match key {
        "up" => &mut input.up,
        "down" => &mut input.down,
        "left" => &mut input.left,
        "right" => &mut input.right,
        "z" | "enter" | "space" => &mut input.action,
        "x" | "esc" | "backspace" => &mut input.cancel,
        "c" | "shift" => &mut input.sub,
        // The rest are keyboard keys alone.
        _ => return Ok(()),
    };
    *field = held;
    Ok(())
}

/// The keys the replay holds for the engine: the snapshot of the tick, and the keys the harness
/// has released that the game still sees down, with the ticks left.
///
/// A `key_up` reaches the game `release_latency` ticks late. That is a property of a script's
/// native evidence, not a game rule (the menu repeat and walking share one input function). No
/// script sets it now: the UTF-8 3.x game's load scripts did, to reach a repeat after 16 ticks from a 354 ms
/// hold, but the save they load holds a key repeat of 14 and 8 (system variables 15 and 16), which
/// the hold reaches, and the goldens score the same with 0 and 1. A `tap` keeps its plain hold
/// (see [`Keys::tap_up`]).
#[derive(Default)]
pub(crate) struct Keys {
    pub(crate) input: InputSnapshot,
    pub(crate) releasing: Vec<(String, u32)>,
    pub(crate) release_latency: u32,
}

impl Keys {
    pub(crate) fn new(release_latency: u32) -> Self {
        Self {
            release_latency,
            ..Self::default()
        }
    }

    pub(crate) fn down(&mut self, key: &str) -> Step {
        self.releasing.retain(|(late, _)| late != key);
        set_key(&mut self.input, key, true)
    }

    /// A `key_up`: the game sees the key down for the release latency more ticks.
    pub(crate) fn up(&mut self, key: &str) -> Step {
        if self.release_latency == 0 {
            return set_key(&mut self.input, key, false);
        }
        self.releasing.retain(|(late, _)| late != key);
        self.releasing.push((key.to_owned(), self.release_latency));
        Ok(())
    }

    /// The release that ends a `tap`: seen at once.
    pub(crate) fn tap_up(&mut self, key: &str) -> Step {
        self.releasing.retain(|(late, _)| late != key);
        set_key(&mut self.input, key, false)
    }

    /// Lets go of every key and button, as the desktop player does when an input box opens.
    pub(crate) fn release_all(&mut self) {
        let mouse = &mut self.input.mouse;
        (mouse.left, mouse.right, mouse.middle) = (false, false, false);
        self.input = InputSnapshot {
            mouse: self.input.mouse,
            ..InputSnapshot::default()
        };
        self.releasing.clear();
    }

    /// A `mouse_move`: the movement adds up until the next tick has seen it.
    pub(crate) fn move_to(&mut self, x: i32, y: i32) {
        let mouse = &mut self.input.mouse;
        mouse.dx = mouse.dx.saturating_add(x.saturating_sub(mouse.x));
        mouse.dy = mouse.dy.saturating_add(y.saturating_sub(mouse.y));
        (mouse.x, mouse.y, mouse.inside) = (x, y, true);
    }

    /// A `mouse_down` (`held`) or `mouse_up`.
    pub(crate) fn button(&mut self, button: MouseButton, held: bool) {
        let mouse = &mut self.input.mouse;
        mouse.inside = true;
        *match button {
            MouseButton::Left => &mut mouse.left,
            MouseButton::Right => &mut mouse.right,
            MouseButton::Middle => &mut mouse.middle,
        } = held;
    }

    /// After a tick: the movement it saw is spent and the late releases come due.
    pub(crate) fn tick(&mut self) {
        (self.input.mouse.dx, self.input.mouse.dy) = (0, 0);
        let mut due = Vec::new();
        self.releasing.retain_mut(|(key, left)| {
            *left -= 1;
            if *left == 0 {
                due.push(key.clone());
            }
            *left > 0
        });
        for key in due {
            let _ = set_key(&mut self.input, &key, false);
        }
    }
}

/// The edit a press of `key` makes in the input box. Letters and Space make none: a script holds
/// the game's keys, not the characters a keyboard would send, and the captured runs typed none.
pub(crate) fn box_edit(key: &str) -> Option<EntryKey> {
    match key {
        "enter" => Some(EntryKey::Submit),
        "esc" => Some(EntryKey::Cancel),
        "backspace" => Some(EntryKey::Backspace),
        "left" => Some(EntryKey::Left),
        "right" => Some(EntryKey::Right),
        _ => None,
    }
}

/// A key the script presses: the open input box takes it, else the game holds it.
pub(crate) fn press(host: &mut EngineHost, keys: &mut Keys, key: &str) -> Step {
    if host.text_entry.is_none() {
        return keys.down(key);
    }
    // An unknown name fails here as it does for the game.
    set_key(&mut InputSnapshot::default(), key, true)?;
    if let Some(edit) = box_edit(key) {
        host.text_entry_key(edit);
    }
    Ok(())
}

/// One tick of the engine with the script's held input.
pub(crate) fn step_with_keys(host: &mut EngineHost, keys: &mut Keys) {
    let was_typing = host.text_entry.is_some();
    host.input = keys.input;
    host.step();
    keys.tick();
    if !was_typing && host.text_entry.is_some() {
        keys.release_all();
    }
}
