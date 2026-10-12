//! The common events commands 210 and 300 call, by ID or by name.

use std::collections::HashMap;
use std::rc::Rc;

use wolf_parsers::{CommonEvent, EventCommand};

use crate::variables::COMMON_SELF_COUNT;

/// Numeric arguments a common event takes (into `C[0..5]`).
pub const MAX_NUMBER_ARGS: usize = 5;
/// String arguments a common event takes (into `C[5..10]`).
pub const MAX_STRING_ARGS: usize = 5;

/// What the interpreter needs of one common event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommonEventDef {
    pub id: u32,
    pub name: String,
    /// Shared so a call does not copy the list.
    pub commands: Rc<Vec<EventCommand>>,
    /// Values of `C[0..5]` for numeric arguments the caller leaves out.
    pub default_numbers: [i32; MAX_NUMBER_ARGS],
    /// The common self variable returned to the caller, if any.
    pub return_index: Option<usize>,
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
            commands: Rc::new(event.commands.clone()),
            default_numbers,
            return_index,
        }
    }
}

/// Every common event, by ID and by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommonEvents {
    by_id: HashMap<u32, Rc<CommonEventDef>>,
    by_name: HashMap<String, u32>,
}

impl CommonEvents {
    pub fn new(events: &[CommonEvent]) -> Self {
        let mut table = Self::default();
        for event in events {
            let def = Rc::new(CommonEventDef::from(event));
            // The first of several events sharing a name wins.
            table.by_name.entry(def.name.clone()).or_insert(def.id);
            table.by_id.insert(def.id, def);
        }
        table
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    pub fn get(&self, id: u32) -> Option<&Rc<CommonEventDef>> {
        self.by_id.get(&id)
    }

    pub fn by_name(&self, name: &str) -> Option<&Rc<CommonEventDef>> {
        self.get(*self.by_name.get(name)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_common_event;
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
            Some(54)
        );
        assert_eq!(table.get(60).map(|e| e.return_index), Some(None));
        assert!(table.get(1).is_none() && table.by_name("nope").is_none());
        assert_eq!(table.get(17).unwrap().default_numbers, [0, 1, 2, 3, 4]);
        assert!(CommonEvents::default().is_empty());
    }
}
