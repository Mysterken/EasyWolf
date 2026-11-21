//! The common events commands 210 and 300 call, by ID or by name, and the
//! triggers that start them on their own.

use std::collections::HashMap;
use std::sync::Arc;

use wolf_parsers::{CommonEvent, CommonEventTrigger};

use crate::command_list::CommandList;
use crate::variables::{
    COMMON_SELF_COUNT, CommonSelves, Comparison, EventScope, VarRef, VariableStore,
};

/// Numeric arguments a common event takes (into `C[0..5]`).
pub const MAX_NUMBER_ARGS: usize = 5;
/// String arguments a common event takes (into `C[5..10]`).
pub const MAX_STRING_ARGS: usize = 5;

/// How a common event starts: the low nibble of its condition flags, named
/// by `Editor.Lang.dll` "Call Only;Autorun;Parallel Process;Parallel Process
/// (Always)".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// Only by command 210 / 300 (and unknown codes).
    CallOnly,
    /// Run as the main event, blocking the player, while the condition holds.
    Autorun,
    /// Run beside the main event each tick while the condition holds.
    Parallel,
    /// Run beside the main event each tick; the condition is not read.
    ParallelAlways,
}

impl From<CommonEventTrigger> for Trigger {
    fn from(trigger: CommonEventTrigger) -> Self {
        match trigger {
            CommonEventTrigger::AutoStart => Self::Autorun,
            CommonEventTrigger::Parallel => Self::Parallel,
            CommonEventTrigger::ParallelAlways => Self::ParallelAlways,
            CommonEventTrigger::CallOnly | CommonEventTrigger::Unknown(_) => Self::CallOnly,
        }
    }
}

/// The start condition of an autorun or parallel common event: `variable`
/// (a reference; `1600000 + n` is the event's own `C[n]`) compared with the
/// literal `value`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartCondition {
    /// Reference to the variable tested; `1600000 + n` names the event's own `C[n]`.
    pub variable: i32,
    /// The high nibble of the condition flags; `None` for codes past 6,
    /// which never hold.
    pub comparison: Option<Comparison>,
    /// The literal compared against.
    pub value: i32,
}

/// What the interpreter needs of one common event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommonEventDef {
    /// The common event's ID (its row in the list).
    pub id: u32,
    /// The common event's name; empty for an unnamed one.
    pub name: String,
    /// Shared so a call does not copy the list.
    pub commands: Arc<CommandList>,
    /// Values of `C[0..5]` for numeric arguments the caller leaves out.
    pub default_numbers: [i32; MAX_NUMBER_ARGS],
    /// The common self variable returned to the caller, if any.
    pub return_index: Option<usize>,
    /// When the event starts by itself, or call-only.
    pub trigger: Trigger,
    /// The start condition tested for autorun and parallel events.
    pub condition: StartCondition,
}

impl CommonEventDef {
    /// True if the event's trigger lets it start now: always for
    /// [`Trigger::ParallelAlways`], never for [`Trigger::CallOnly`], else
    /// when its [`StartCondition`] holds. `scope` resolves map event self
    /// variables; the event's own `C[n]` comes from `selves`.
    pub fn may_start(
        &self,
        vars: &VariableStore,
        selves: &CommonSelves,
        scope: EventScope,
    ) -> bool {
        match self.trigger {
            Trigger::CallOnly => false,
            Trigger::ParallelAlways => true,
            Trigger::Autorun | Trigger::Parallel => {
                let StartCondition {
                    variable,
                    comparison,
                    value,
                } = self.condition;
                let left = match VarRef::decode(variable) {
                    VarRef::CommonSelf(n) => selves.int(self.id, n),
                    VarRef::OtherCommonSelf { common_event, slot } => {
                        selves.int(common_event, slot)
                    }
                    _ => vars.get_int(scope, variable),
                };
                comparison.is_some_and(|op| op.holds(left, value))
            }
        }
    }
}

impl From<&CommonEvent> for CommonEventDef {
    fn from(event: &CommonEvent) -> Self {
        let mut default_numbers = [0; MAX_NUMBER_ARGS];
        for (slot, value) in default_numbers
            .iter_mut()
            .zip(&event.arg_num_default_values)
        {
            *slot = *value;
        }
        // 0xFFFF_FFFF (and anything past the variables) means no return value.
        let return_index = event
            .return_value
            .as_ref()
            .and_then(|r| usize::try_from(r.cself_index).ok())
            .filter(|&index| index < COMMON_SELF_COUNT);
        Self {
            id: event.id,
            name: event.name.as_str().to_owned(),
            commands: Arc::new(CommandList::from(event.commands.clone())),
            default_numbers,
            return_index,
            trigger: event.trigger_type().into(),
            condition: StartCondition {
                variable: event.condition_variable,
                comparison: Comparison::from_code(i32::from(event.condition_operator())),
                value: event.condition_value,
            },
        }
    }
}

/// Every common event, by ID and by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommonEvents {
    inner: Arc<CommonEventsInner>,
}

/// The tables of [`CommonEvents`], built once: a clone of the table (the
/// event runner is cloned for every probe branch) shares them.
#[derive(Debug, Default, PartialEq, Eq)]
struct CommonEventsInner {
    by_id: HashMap<u32, Arc<CommonEventDef>>,
    by_name: HashMap<String, u32>,
    /// Events with a trigger other than [`Trigger::CallOnly`], by ID.
    triggered: Vec<u32>,
}

impl CommonEvents {
    /// Builds the lookup tables (by ID, by name, and the triggered list) from the parsed `events`.
    pub fn new(events: &[CommonEvent]) -> Self {
        let mut table = CommonEventsInner::default();
        for event in events {
            let def = Arc::new(CommonEventDef::from(event));
            // Game.exe fills its name table with `table[name] = id` over the list, so the
            // highest ID of several events sharing a name wins, and an unnamed event is
            // never entered.
            if !def.name.is_empty() {
                table
                    .by_name
                    .entry(def.name.clone())
                    .and_modify(|id| *id = (*id).max(def.id))
                    .or_insert(def.id);
            }
            if def.trigger != Trigger::CallOnly {
                table.triggered.push(def.id);
            }
            table.by_id.insert(def.id, def);
        }
        table.triggered.sort_unstable();
        table.triggered.dedup();
        Self {
            inner: Arc::new(table),
        }
    }

    /// Returns the number of common events.
    pub fn len(&self) -> usize {
        self.inner.by_id.len()
    }

    /// Returns whether there are no common events.
    pub fn is_empty(&self) -> bool {
        self.inner.by_id.is_empty()
    }

    /// Returns the common event with this `id`, if any.
    pub fn get(&self, id: u32) -> Option<&Arc<CommonEventDef>> {
        self.inner.by_id.get(&id)
    }

    /// Returns the common event named `name` (the highest ID among events sharing it), if any.
    pub fn by_name(&self, name: &str) -> Option<&Arc<CommonEventDef>> {
        self.get(*self.inner.by_name.get(name)?)
    }

    /// The ID of the last event named `name`, unnamed events left out: the same
    /// table as [`Self::by_name`] (Game.exe's special commands and command 300
    /// share it), read without going through the definition.
    pub fn id_by_last_name(&self, name: &str) -> Option<u32> {
        if name.is_empty() {
            return None;
        }
        self.inner.by_name.get(name).copied()
    }

    /// The autorun and parallel events, in ID order.
    pub fn triggered(&self) -> impl Iterator<Item = &Arc<CommonEventDef>> {
        self.inner
            .triggered
            .iter()
            .filter_map(|&id| self.get(id))
            .filter(|def| def.trigger != Trigger::CallOnly)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{test_common_event, triggered_common_event};
    use pretty_assertions::assert_eq;

    #[test]
    fn looks_events_up_by_id_and_name() {
        let events = [
            test_common_event(17, "▲Get Item Quantity", 1, 0, Some(10), vec![]),
            test_common_event(54, "X[Com]Get Item Quantity", 1, 0, Some(10), vec![]),
            test_common_event(60, "X[Com]Get Item Quantity", 0, 0, None, vec![]),
        ];
        let table = CommonEvents::new(&events);
        assert_eq!(table.len(), 3);
        assert_eq!(table.get(17).map(|e| e.return_index), Some(Some(10)));
        assert_eq!(
            table.by_name("X[Com]Get Item Quantity").map(|e| e.id),
            Some(60),
            "the last of two events with a name wins"
        );
        assert_eq!(table.get(60).map(|e| e.return_index), Some(None));
        assert!(table.get(1).is_none() && table.by_name("nope").is_none());
        assert_eq!(table.get(17).unwrap().default_numbers, [0, 1, 2, 3, 4]);
        assert!(CommonEvents::default().is_empty());
    }

    #[test]
    fn id_by_last_name_is_the_highest_id_whatever_the_order() {
        let events = [
            test_common_event(60, "Same", 0, 0, None, vec![]),
            test_common_event(17, "Same", 0, 0, None, vec![]),
            test_common_event(40, "Same", 0, 0, None, vec![]),
            test_common_event(5, "", 0, 0, None, vec![]),
            test_common_event(6, "", 0, 0, None, vec![]),
        ];
        let table = CommonEvents::new(&events);
        assert_eq!(table.id_by_last_name("Same"), Some(60));
        assert_eq!(table.id_by_last_name("Other"), None);
        assert_eq!(table.id_by_last_name(""), None);
    }

    #[test]
    fn a_clone_shares_the_tables() {
        let table = CommonEvents::new(&[test_common_event(1, "A", 0, 0, None, vec![])]);
        let copy = table.clone();
        assert!(Arc::ptr_eq(&table.inner, &copy.inner));
        assert_eq!(table, copy);
    }

    #[test]
    fn a_name_resolves_to_its_last_event_and_unnamed_events_are_not_callable() {
        // Listed out of ID order: the highest ID still wins, not the last listed.
        let events = [
            test_common_event(241, "Draw", 0, 0, None, vec![]),
            test_common_event(94, "Draw", 0, 0, None, vec![]),
            test_common_event(5, "", 0, 0, None, vec![]),
            test_common_event(6, "", 0, 0, None, vec![]),
        ];
        let table = CommonEvents::new(&events);
        assert_eq!(table.by_name("Draw").map(|e| e.id), Some(241));
        assert_eq!(table.id_by_last_name("Draw"), Some(241));
        assert!(
            table.by_name("").is_none(),
            "an empty name is never entered"
        );
        assert!(
            table.by_name("Nobody").is_none(),
            "an unknown name is a no-op"
        );
        assert_eq!(table.len(), 4, "unnamed events stay callable by ID");
        assert!(table.get(5).is_some() && table.get(6).is_some());
    }

    #[test]
    fn triggers_and_start_conditions() {
        // The Sample Game's four: CE 39 (0x22 on its own C[99] == 1), CE 48,
        // 63 and 126 (0x23).
        let events = [
            triggered_common_event(126, 0x23, 2_000_000, 0, vec![]),
            triggered_common_event(39, 0x22, 1_600_099, 1, vec![]),
            triggered_common_event(2, 0x01, 2_000_001, 0, vec![]),
            triggered_common_event(3, 0x74, 2_000_001, 0, vec![]),
            triggered_common_event(4, 0x00, 2_000_001, 0, vec![]),
        ];
        let table = CommonEvents::new(&events);
        let triggers: Vec<_> = table.triggered().map(|e| (e.id, e.trigger)).collect();
        assert_eq!(
            triggers,
            [
                (2, Trigger::Autorun),
                (39, Trigger::Parallel),
                (126, Trigger::ParallelAlways),
            ],
            "ID order; unknown trigger 4 is call-only"
        );

        let scope = EventScope {
            map_id: 1,
            event_id: crate::parallel::NO_MAP_EVENT,
        };
        let mut vars = VariableStore::new();
        let mut selves = CommonSelves::default();
        let may_start = |id: u32, vars: &VariableStore, selves: &CommonSelves| {
            table.get(id).unwrap().may_start(vars, selves, scope)
        };
        assert!(!may_start(39, &vars, &selves));
        selves.get_mut(39).set_int(99, 1);
        assert!(may_start(39, &vars, &selves), "its own C[99]");
        assert!(!may_start(4, &vars, &selves), "call only");
        // 0x01: V[1] > 0.
        assert!(!may_start(2, &vars, &selves));
        vars.set_int(scope, 2_000_001, 1);
        assert!(may_start(2, &vars, &selves));
        // ParallelAlways ignores V[0] == 0.
        vars.set_int(scope, 2_000_000, 9);
        assert!(may_start(126, &vars, &selves));
        assert_eq!(table.get(3).unwrap().condition.comparison, None, "code 7");
    }
}
