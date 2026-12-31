//! Operand resolution: the `Scope` an interpreted command reads and writes variables through.

use super::*;
use crate::camera_axes::{AxesSlot, CameraAxes, NO_AXES};

/// The field of a character variable (`9100000..`) holding its graphic file name.
const CHARACTER_GRAPHIC_FIELD: usize = 9;

/// The system strings `10..=15`: the graphic file of the hero (10) and of the followers 1..=5
/// (11..=15), the party slots 0..=5 ([`Party`]).
const PARTY_SYSTEM_STRINGS: std::ops::RangeInclusive<u32> = 10..=15;

/// The [`Party`] slot (0 the leader) system string `n` of [`PARTY_SYSTEM_STRINGS`] stands for.
fn party_slot(n: u32) -> usize {
    usize::try_from(n.saturating_sub(*PARTY_SYSTEM_STRINGS.start())).unwrap_or(usize::MAX)
}

/// `file` without its `..` path steps: the segments (between `/` or `\`) that read `..` are
/// dropped with their separator, so a string written to a party graphic cannot climb out of the
/// graphics folder. (Game.exe strips `..` and `../` from the file it stores, as the brief for
/// this fix gives it; the exact scan is inferred, not confirmed here.)
fn without_parent_steps(file: &str) -> String {
    file.split_inclusive(['/', '\\'])
        .filter(|segment| segment.trim_end_matches(['/', '\\']) != "..")
        .collect()
}

/// Variable access for one frame: references resolve against the store,
/// the map event's self variables, the common self variables (the frame's
/// own, and any common event's by `15_000_000 + 100 * id + n`), and
/// the databases (`1e9` user, `1.1e9` variable, `1.3e9` system cells).
pub(super) struct Scope<'a> {
    pub(super) vars: &'a mut VariableStore,
    pub(super) common_selves: &'a mut CommonSelves,
    /// The common event the frame runs (none for a map event): the owner
    /// of the `1_600_000 + n` references.
    pub(super) current_common_event: Option<u32>,
    pub(super) event: EventScope,
    pub(super) dbs: &'a mut Databases,
    /// The party, whose sprites system strings `10..=15` read and write.
    pub(super) party: &'a mut Party,
    /// Where the writes are reported, if anywhere ([`crate::trace`]).
    pub(super) trace: Option<&'a TraceHandle>,
}

/// `text` as the game's era shows it: before 3.00 `\wE[n]` is no code and shows
/// as its characters ([`CompatProfile::border_width_code`]).
pub(super) fn shown_in_era(text: ExpandedText, compat: CompatProfile) -> ExpandedText {
    if compat.border_width_code {
        text
    } else {
        text.with_border_width_as_text()
    }
}

/// The address of the database cell `cell` names.
pub(crate) fn cell_address(cell: DbRef) -> DbAddress<'static> {
    let index = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
    DbAddress {
        type_name: None,
        type_index: index(cell.type_index),
        data_name: None,
        data_index: index(cell.data_index),
        field_name: None,
        field_index: index(cell.field_index),
    }
}
impl Scope<'_> {
    /// The databases, for what reads them besides variable references.
    pub(super) fn databases(&self) -> &Databases {
        self.dbs
    }

    /// The integer `raw` refers to. A database cell reads its number; a
    /// cell that is missing or holds a string reads 0.
    pub(super) fn get_int(&self, raw: i32) -> i32 {
        let reference = VarRef::decode(raw);
        if let Some((kind, cell)) = reference.database() {
            return match self.dbs.get(kind, &cell_address(cell)) {
                Some(DbCell::Int(value)) => value,
                _ => 0,
            };
        }
        match reference {
            VarRef::CommonSelf(n) => self
                .current_common_event
                .map_or(0, |id| self.common_selves.int(id, n)),
            VarRef::OtherCommonSelf { common_event, slot } => {
                self.common_selves.int(common_event, slot)
            }
            _ => self.vars.get_int(self.event, raw),
        }
    }

    /// Stores `value` in the number `raw` refers to; false, changing
    /// nothing, when it is not one (a database cell that is missing or holds
    /// a string included).
    pub(super) fn set_int(&mut self, raw: i32, value: i32) -> bool {
        let Some(trace) = self.trace.filter(|trace| trace.is_on()) else {
            return self.store_int(raw, value);
        };
        let old = self.get_int(raw);
        let stored = self.store_int(raw, value);
        if stored && let Some((space, index)) = self.trace_address(VarRef::decode(raw)) {
            trace.var_write(&VarWriteTrace {
                space,
                index,
                old: TraceValue::Int(old),
                new: TraceValue::Int(self.get_int(raw)),
            });
        }
        stored
    }

    /// The table and entry a reference names, as a trace reports them; none for a reference
    /// that is not confirmed (a literal, a character's field, a system string, a random value).
    fn trace_address(&self, reference: VarRef) -> Option<(TraceSpace, TraceIndex)> {
        let slot = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let owned = |owner: u32, n: usize| TraceIndex::Owned {
            owner,
            slot: slot(n),
        };
        if let Some((kind, cell)) = reference.database() {
            let space = match kind {
                DbKind::User => TraceSpace::UserDb,
                DbKind::Variable => TraceSpace::VariableDb,
                DbKind::System => TraceSpace::SystemDb,
            };
            return Some((
                space,
                TraceIndex::Cell {
                    ty: cell.type_index,
                    data: cell.data_index,
                    field: cell.field_index,
                },
            ));
        }
        Some(match reference {
            VarRef::SelfVar(n) => (TraceSpace::SelfVar, owned(self.event.event_id, n)),
            VarRef::MapEventSelf { event_id, slot } => (TraceSpace::SelfVar, owned(event_id, slot)),
            VarRef::CommonSelf(n) => (TraceSpace::CommonSelf, owned(self.current_common_event?, n)),
            VarRef::OtherCommonSelf { common_event, slot } => {
                (TraceSpace::CommonSelf, owned(common_event, slot))
            }
            VarRef::Normal(n) => (TraceSpace::Common, TraceIndex::Slot(n)),
            VarRef::String(n) => (TraceSpace::Text, TraceIndex::Slot(n)),
            VarRef::System(n) => (TraceSpace::System, TraceIndex::Slot(n)),
            _ => return None,
        })
    }

    fn axes_slot(&self, raw: i32) -> Option<AxesSlot> {
        AxesSlot::of(raw, self.event, self.current_common_event)
    }

    /// How the number `raw` refers to moves with the camera ([`crate::camera_axes`]).
    pub(super) fn camera_axes(&self, raw: i32) -> CameraAxes {
        self.vars.camera_tags.get(self.axes_slot(raw))
    }

    /// Tags the variable `raw` refers to, after [`Self::set_int`] has written it.
    pub(super) fn set_camera_axes(&mut self, raw: i32, axes: CameraAxes) {
        let slot = self.axes_slot(raw);
        self.vars.camera_tags.set(slot, axes);
    }

    fn store_int(&mut self, raw: i32, value: i32) -> bool {
        self.set_camera_axes(raw, NO_AXES);
        let reference = VarRef::decode(raw);
        if log::log_enabled!(target: "wolf_var", log::Level::Debug) {
            log::debug!(target: "wolf_var", "{reference:?} = {} -> {value}", self.get_int(raw));
        }
        if let Some((kind, cell)) = reference.database() {
            return self.dbs.set(kind, &cell_address(cell), DbCell::Int(value));
        }
        match reference {
            VarRef::CommonSelf(n) => match self.current_common_event {
                Some(id) => self.common_selves.get_mut(id).set_int(n, value),
                None => false,
            },
            VarRef::OtherCommonSelf { .. } if reference.is_string_slot() => false,
            VarRef::OtherCommonSelf { common_event, slot } => self
                .common_selves
                .get_mut(common_event)
                .set_int(slot, value),
            _ => self.vars.set_int(self.event, raw, value),
        }
    }

    /// The string `raw` refers to: a string variable, a string slot of
    /// the common self variables, or a database string. A database cell
    /// that is missing reads as the empty string; one holding a number is
    /// no string (`None`).
    pub(super) fn get_string(&self, raw: i32) -> Option<String> {
        let reference = VarRef::decode(raw);
        if let Some((kind, cell)) = reference.database() {
            return match self.dbs.get(kind, &cell_address(cell)) {
                Some(DbCell::Str(text)) => Some(text),
                Some(DbCell::Int(_)) => None,
                None => Some(String::new()),
            };
        }
        match reference {
            VarRef::String(n) => Some(self.vars.string(n).to_owned()),
            VarRef::SystemString(n) if PARTY_SYSTEM_STRINGS.contains(&n) => {
                Some(self.party.sprite(party_slot(n)).to_owned())
            }
            VarRef::SystemString(n) => Some(self.vars.system_string(n).to_owned()),
            VarRef::CommonSelf(n) if COMMON_SELF_STRINGS.contains(&n) => {
                let id = self.current_common_event?;
                Some(
                    self.common_selves
                        .get(id)
                        .map_or("", |c| c.string(n))
                        .to_owned(),
                )
            }
            // A set never written reads as the empty string.
            VarRef::OtherCommonSelf { common_event, slot }
                if COMMON_SELF_STRINGS.contains(&slot) =>
            {
                Some(
                    self.common_selves
                        .get(common_event)
                        .map_or("", |c| c.string(slot))
                        .to_owned(),
                )
            }
            // Field 9 of a character is its graphic file, `""` when it has none; the
            // party's characters show their slot's sprite.
            VarRef::Character {
                character,
                field: CHARACTER_GRAPHIC_FIELD,
            } => Some(self.party.sprite(character).to_owned()),
            VarRef::MapEventCharacter {
                event_id,
                field: CHARACTER_GRAPHIC_FIELD,
            } => self.vars.event_sprites.get(&event_id).cloned(),
            VarRef::ThisEventCharacter {
                field: CHARACTER_GRAPHIC_FIELD,
            } => self.vars.event_sprites.get(&self.event.event_id).cloned(),
            _ => None,
        }
    }

    pub(super) fn set_string(&mut self, raw: i32, value: &str) -> bool {
        let Some(trace) = self.trace.filter(|trace| trace.is_on()) else {
            return self.store_string(raw, value);
        };
        let old = self.get_string(raw);
        let stored = self.store_string(raw, value);
        if stored
            && let Some((space, index)) = self.trace_address(VarRef::decode(raw))
            && let Some(new) = self.get_string(raw)
        {
            trace.var_write(&VarWriteTrace {
                space,
                index,
                old: TraceValue::Text(old.as_deref().unwrap_or("")),
                new: TraceValue::Text(&new),
            });
        }
        stored
    }

    fn store_string(&mut self, raw: i32, value: &str) -> bool {
        let reference = VarRef::decode(raw);
        if let Some((kind, cell)) = reference.database() {
            return self
                .dbs
                .set(kind, &cell_address(cell), DbCell::Str(value.to_owned()));
        }
        match reference {
            // The party's sprites, with the `..` steps stripped from the file.
            VarRef::SystemString(n) if PARTY_SYSTEM_STRINGS.contains(&n) => {
                let position = i32::try_from(party_slot(n).saturating_add(1)).unwrap_or(i32::MAX);
                self.party.set(position, &without_parent_steps(value));
                true
            }
            VarRef::CommonSelf(n) => match self.current_common_event {
                Some(id) => self.common_selves.get_mut(id).set_string(n, value),
                None => false,
            },
            VarRef::OtherCommonSelf { .. } if !reference.is_string_slot() => false,
            VarRef::OtherCommonSelf { common_event, slot } => self
                .common_selves
                .get_mut(common_event)
                .set_string(slot, value),
            // Field 9 of a character is its graphic file: a string written there changes the
            // character's image (the release notes: "image change by the 9100009~ variables").
            VarRef::MapEventCharacter {
                event_id,
                field: CHARACTER_GRAPHIC_FIELD,
            } => {
                self.vars.write_graphic(RouteTarget::Event(event_id), value);
                true
            }
            VarRef::ThisEventCharacter {
                field: CHARACTER_GRAPHIC_FIELD,
            } => {
                if self.event.event_id != NO_MAP_EVENT {
                    self.vars
                        .write_graphic(RouteTarget::Event(self.event.event_id), value);
                }
                true
            }
            VarRef::Character {
                character: 0,
                field: CHARACTER_GRAPHIC_FIELD,
            } => {
                self.vars.write_graphic(RouteTarget::Hero, value);
                true
            }
            _ => self.vars.set_string(raw, value),
        }
    }

    /// `raw` as message text: its face line dropped and its text codes
    /// expanded ([`Self::value`]), a line's alignment kept, as the game's era
    /// shows them ([`shown_in_era`]).
    pub(super) fn text_lines(&self, raw: &str, compat: CompatProfile) -> ExpandedText {
        let body = message_body(raw);
        shown_in_era(
            expand_in_era(
                &body,
                |name, arg| self.value(name, arg),
                compat.ruby_drops_last_byte,
            ),
            compat,
        )
    }

    /// [`Self::text_lines`] as the message window shows
    /// it.
    /// The window's typewriter takes system variable 9 as it opens,
    /// its rubies system variable 23.
    pub(super) fn message(
        &self,
        raw: &str,
        (encoding, frame_step): (WolfEncoding, u32),
        compat: CompatProfile,
    ) -> ShownMessage {
        let typewriter = Typewriter {
            speed: self.vars.system_var(SYSTEM_MESSAGE_SPEED),
            encoding,
            frame_step,
            open_delay: u32::try_from(self.vars.system_var(SYSTEM_MESSAGE_WAIT)).unwrap_or(0),
        };
        let body = self.wrapped_message(raw);
        let lines = expand_in_era(
            &body,
            |name, arg| self.value(name, arg),
            compat.ruby_drops_last_byte,
        );
        let lines = shown_in_era(lines, compat);
        let mut message = ShownMessage::from_expanded(lines, typewriter);
        message.lines.ruby_size = self.ruby_size();
        message.set_inline_default_speed(self.vars.system_var(SYSTEM_PICTURE_TEXT_SPEED));
        message.set_inline_overshoot(compat.inline_speed_overshoot);
        message
    }

    /// The message `raw` as system string 25 holds it, for a game's own message window to
    /// copy: every text code still in it, compiled as Command 122 compiles a string
    /// ([`encode_markers`]).
    pub(super) fn compiled_message(&self, raw: &str) -> String {
        encode_markers(&self.wrapped_message(raw), |name, arg| {
            self.value(name, arg)
        })
    }

    /// Game.exe drops the face line first, then wraps the rest in the message prefix and
    /// suffix (system strings 26 and 27) before it compiles the text codes.
    fn wrapped_message(&self, raw: &str) -> String {
        let body = message_body(raw);
        let prefix = self.vars.system_string(SYSTEM_STRING_MESSAGE_PREFIX);
        let suffix = self.vars.system_string(SYSTEM_STRING_MESSAGE_SUFFIX);
        format!("{prefix}{body}{suffix}")
    }

    /// `raw` with its text codes expanded, as lines (text pictures), its
    /// rubies taking system variable 23.
    pub(super) fn expanded(&self, raw: &str) -> ExpandedText {
        ExpandedText {
            ruby_size: self.ruby_size(),
            ..expand(raw, |name, arg| self.value(name, arg))
        }
    }

    /// [`Self::expanded`] as a text picture of the game's era shows it
    /// ([`shown_in_era`]).
    pub(super) fn picture_text(&self, raw: &str, compat: CompatProfile) -> ExpandedText {
        let text = expand_in_era(
            raw,
            |name, arg| self.value(name, arg),
            compat.ruby_drops_last_byte,
        );
        shown_in_era(
            ExpandedText {
                ruby_size: self.ruby_size(),
                ..text
            },
            compat,
        )
    }

    /// System variable 23 "Ruby Font Size", as a write stores it (negatives as 0).
    pub(super) fn ruby_size(&self) -> i32 {
        self.vars.system_var(SYSTEM_RUBY_FONT_SIZE).max(0)
    }

    /// The XY array codes `\xy[a:x:y]` (array number `a`) and
    /// `\xyN[name:x:y]`: the number at column `x`, row `y`, 0 where nothing
    /// is stored. Without the row, `[a:x]` and `[name:x]` give the whole
    /// column, a row to a line; with the array alone, `[a]` and `[name]`
    /// give the whole matrix ([`crate::xy_array::XyArray::dump`]). `None` for a malformed argument.
    pub(super) fn xy_value(&self, named: bool, arg: &str) -> Option<String> {
        let number = |text: &str| text.trim().parse::<i32>().ok();
        let mut parts = arg.split(':');
        let array = parts.next()?;
        let x = match parts.next() {
            Some(text) => Some(number(text)?),
            None => None,
        };
        let row = match parts.next() {
            Some(text) => Some(number(text)?),
            None => None,
        };
        if parts.next().is_some() {
            return None;
        }
        let target = if named {
            XyTarget::Named(array.to_owned())
        } else {
            XyTarget::Numeric(u32::try_from(number(array)?).ok()?)
        };
        let array = self.dbs.xy_arrays.array(&target);
        Some(match (x, row) {
            (Some(x), Some(y)) => array.map_or(0, |array| array.get(x, y)).to_string(),
            (Some(x), None) => {
                let rows = array.map_or_else(Vec::new, |array| array.column(x));
                let rows: Vec<String> = rows.iter().map(ToString::to_string).collect();
                rows.join("\n")
            }
            (None, _) => array.map_or_else(String::new, |array| array.dump()),
        })
    }

    /// The value of text code `\name[arg]`: `v`, `s`, `sys`, `self`,
    /// `cself`, a database cell `udb` / `cdb` / `sdb` `[type:data:field]` (`[type:data]` is the row's name,
    /// `[type]` the type's), or
    /// an XY array cell (`xy`, `xyN`). `None` for other codes and malformed
    /// arguments.
    pub(super) fn value(&self, name: &str, arg: &str) -> Option<String> {
        let number = |text: &str| text.trim().parse::<i32>().ok();
        if let Some(kind) = match name {
            "udb" => Some(DbKind::User),
            "cdb" => Some(DbKind::Variable),
            "sdb" => Some(DbKind::System),
            _ => None,
        } {
            let parts: Vec<i32> = arg.split(':').map(number).collect::<Option<Vec<i32>>>()?;
            // Game.exe's value code takes one, two or three parts: `[A]` is the name of type A,
            // `[A:B]` the name of row B of type A, `[A:B:C]` the cell (A, B, C).
            let index = |n: i32| usize::try_from(n).ok();
            let &[t, d, f] = parts.as_slice() else {
                return match *parts.as_slice() {
                    [t] => self.dbs.type_name(kind, index(t)?),
                    [t, d] => self.dbs.data_name(kind, index(t)?, index(d)?),
                    _ => None,
                };
            };
            let address = DbAddress {
                type_name: None,
                type_index: t,
                data_name: None,
                data_index: d,
                field_name: None,
                field_index: f,
            };
            return Some(match self.dbs.get(kind, &address)? {
                DbCell::Int(value) => value.to_string(),
                DbCell::Str(text) => text,
            });
        }
        if matches!(name, "xy" | "xyN") {
            return self.xy_value(name == "xyN", arg);
        }
        let n = u32::try_from(number(arg)?).ok()?;
        let index = usize::try_from(n).ok()?;
        // `\v1[n]`..`\v9[n]` read spare variable slot `100_000 * digit + n`.
        if let Some(digit) = name
            .strip_prefix('v')
            .and_then(|d| d.parse::<u32>().ok())
            .filter(|_| name.len() == 2)
        {
            let slot = digit.checked_mul(100_000)?.checked_add(n)?;
            return Some(
                self.vars
                    .globals
                    .get(&slot)
                    .copied()
                    .unwrap_or(0)
                    .to_string(),
            );
        }
        match name {
            "v" => Some(self.vars.globals.get(&n).copied().unwrap_or(0).to_string()),
            "sys" => Some(self.vars.system_var(n).to_string()),
            "sysS" if PARTY_SYSTEM_STRINGS.contains(&n) => {
                Some(self.party.sprite(party_slot(n)).to_owned())
            }
            "sysS" => Some(self.vars.system_string(n).to_owned()),
            "self" => Some(self.vars.self_var(self.event, index).to_string()),
            "s" => Some(self.vars.string(n).to_owned()),
            "cself" => {
                let cself = self
                    .current_common_event
                    .and_then(|id| self.common_selves.get(id));
                Some(if COMMON_SELF_STRINGS.contains(&index) {
                    cself.map_or("", |c| c.string(index)).to_owned()
                } else {
                    cself.map_or(0, |c| c.int(index)).to_string()
                })
            }
            _ => None,
        }
    }
}
