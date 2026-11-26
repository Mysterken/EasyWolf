// crates/wolf-host/examples/scenario_input/mod.rs
//! The input scripts of the headless tools, shared by `run_scenario` and `replay_state`:
//! `input.jsonl` (keys) and `mouse.jsonl` (the pointer), and the per-tick input they make.
//!
//! A key is a logical button (`up`, `down`, `left`, `right`, `action`, `cancel`, `run`, `sub`), a
//! DOM `KeyboardEvent.code` (`ArrowUp`, `KeyZ`, ...; the arrows, `Enter` / `Space`, `Escape` and
//! `ShiftLeft` / `ShiftRight` also press their logical button), `dik:0xNN` (the `DirectInput` key
//! `NN` alone) or `pad:N` (gamepad button `N`, 1 to 16). The bug bundles' `recent_input.jsonl`
//! uses only the logical, `dik:` and `pad:` names, so each line says exactly what changed.

use wolf_core::{InputSnapshot, dik_code};

/// One line of `input.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct InputEvent {
    pub tick: u64,
    #[serde(default)]
    pub down: Vec<String>,
    #[serde(default)]
    pub up: Vec<String>,
}

/// One line of `mouse.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct MouseEvent {
    pub tick: u64,
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    #[serde(default)]
    pub left: bool,
    #[serde(default)]
    pub right: bool,
    #[serde(default)]
    pub middle: bool,
    #[serde(default)]
    pub wheel: i32,
    /// The movement of the line's tick; the distance from the previous line when absent.
    #[serde(default)]
    pub dx: Option<i32>,
    #[serde(default)]
    pub dy: Option<i32>,
    #[serde(default = "inside_default")]
    pub inside: bool,
}

const fn inside_default() -> bool {
    true
}

/// The non-blank lines of a JSONL file, each parsed as `T`, in file order.
pub fn parse_jsonl<T: serde::de::DeserializeOwned>(
    text: &str,
    file: &str,
) -> Result<Vec<T>, String> {
    let mut out = Vec::new();
    for (number, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let item = serde_json::from_str(line)
            .map_err(|why| format!("{file}:{}: {why}", number.saturating_add(1)))?;
        out.push(item);
    }
    Ok(out)
}

/// `text` (`0x2C` or `44`) as a byte.
fn parse_byte(text: &str) -> Option<u8> {
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u8::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// Holds or releases the raw `dik:` or `pad:` key `name`; `None` when it is neither.
fn apply_raw_key(input: &mut InputSnapshot, name: &str, held: bool) -> Option<Result<(), String>> {
    if let Some(code) = name.strip_prefix("dik:") {
        return Some(match parse_byte(code) {
            Some(code) => {
                input.keys.set(code, held);
                Ok(())
            }
            None => Err(format!("bad DirectInput key {name:?}")),
        });
    }
    let button = name.strip_prefix("pad:")?;
    Some(match button.parse::<u8>() {
        Ok(n @ 1..=16) => {
            let bit = 1u16 << (n - 1);
            if held {
                input.pad_buttons |= bit;
            } else {
                input.pad_buttons &= !bit;
            }
            Ok(())
        }
        _ => Err(format!("bad gamepad button {name:?} (1 to 16)")),
    })
}

/// Holds or releases `name` (a logical button, a DOM key code, or a `dik:` / `pad:` key) in
/// `input`.
pub fn apply_key(input: &mut InputSnapshot, name: &str, held: bool) -> Result<(), String> {
    if let Some(done) = apply_raw_key(input, name, held) {
        return done;
    }
    let logical = match name {
        "up" | "ArrowUp" => Some(&mut input.up),
        "down" | "ArrowDown" => Some(&mut input.down),
        "left" | "ArrowLeft" => Some(&mut input.left),
        "right" | "ArrowRight" => Some(&mut input.right),
        "action" | "Enter" | "Space" => Some(&mut input.action),
        "cancel" | "Escape" => Some(&mut input.cancel),
        "run" | "ShiftLeft" | "ShiftRight" => Some(&mut input.run),
        "sub" => Some(&mut input.sub),
        _ => None,
    };
    let is_logical = logical.is_some();
    if let Some(flag) = logical {
        *flag = held;
    }
    match dik_code(name) {
        Some(code) => input.keys.set(code, held),
        None if is_logical => {}
        None => return Err(format!("unknown key {name:?}")),
    }
    Ok(())
}

/// The input of every tick `0..ticks`: the keys and the pointer as the two scripts leave them.
pub fn build_inputs(
    ticks: u64,
    keys: &[InputEvent],
    mouse: &[MouseEvent],
) -> Result<Vec<InputSnapshot>, String> {
    let mut inputs = Vec::new();
    let mut held = InputSnapshot::default();
    let mut pointer = (0, 0);
    let mut key_events = keys.iter().peekable();
    let mut mouse_events = mouse.iter().peekable();
    for tick in 0..ticks {
        while let Some(event) = key_events.next_if(|event| event.tick <= tick) {
            // The releases of a line come first, so a key in both lists ends up held.
            for key in &event.up {
                apply_key(&mut held, key, false)?;
            }
            for key in &event.down {
                apply_key(&mut held, key, true)?;
            }
        }
        let mut snapshot = held;
        while let Some(event) = mouse_events.next_if(|event| event.tick <= tick) {
            let mouse = &mut snapshot.mouse;
            let own_tick = event.tick == tick;
            // The wheel and the movement count for the line's own tick only.
            mouse.dx = match event.dx {
                Some(dx) if own_tick => dx,
                Some(_) => 0,
                None => event.x.saturating_sub(pointer.0),
            };
            mouse.dy = match event.dy {
                Some(dy) if own_tick => dy,
                Some(_) => 0,
                None => event.y.saturating_sub(pointer.1),
            };
            pointer = (event.x, event.y);
            mouse.x = event.x;
            mouse.y = event.y;
            mouse.left = event.left;
            mouse.right = event.right;
            mouse.middle = event.middle;
            mouse.inside = event.inside;
            mouse.wheel = if own_tick { event.wheel } else { 0 };
            held.mouse = *mouse;
            held.mouse.wheel = 0;
            held.mouse.dx = 0;
            held.mouse.dy = 0;
        }
        // Carry the pointer between lines.
        if snapshot.mouse == InputSnapshot::default().mouse {
            snapshot.mouse = held.mouse;
        }
        inputs.push(snapshot);
    }
    Ok(inputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_keys_and_pad_buttons_press_nothing_else() {
        let keys: Vec<InputEvent> = parse_jsonl(
            "{\"tick\": 0, \"down\": [\"dik:0x1C\", \"pad:3\", \"dik:57\"]}\n\
             {\"tick\": 2, \"up\": [\"dik:0x1C\", \"pad:3\"]}\n",
            "input.jsonl",
        )
        .unwrap();
        let inputs = build_inputs(3, &keys, &[]).unwrap();
        assert!(inputs[0].keys.is_held(0x1C) && inputs[0].keys.is_held(57));
        assert!(!inputs[0].action, "dik:0x1C is the Enter key alone");
        assert_eq!(inputs[1].pad_buttons, 0b100);
        assert!(!inputs[2].keys.is_held(0x1C) && inputs[2].keys.is_held(57));
        assert_eq!(inputs[2].pad_buttons, 0);
        for bad in ["dik:0x100", "dik:zz", "pad:0", "pad:17"] {
            let keys = [InputEvent {
                tick: 0,
                down: vec![bad.to_owned()],
                up: Vec::new(),
            }];
            assert!(build_inputs(1, &keys, &[]).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_given_movement_counts_for_its_own_tick() {
        let mouse: Vec<MouseEvent> = parse_jsonl(
            "{\"tick\": 0, \"x\": 10, \"y\": 5, \"dx\": 2, \"dy\": -1, \"inside\": true}\n",
            "mouse.jsonl",
        )
        .unwrap();
        let inputs = build_inputs(2, &[], &mouse).unwrap();
        assert_eq!((inputs[0].mouse.dx, inputs[0].mouse.dy), (2, -1));
        assert_eq!((inputs[1].mouse.x, inputs[1].mouse.dx), (10, 0));
    }
}
