// crates/wolf-core/src/command_list.rs
//! A shared, immutable event command list with its block structure indexed.
//!
//! An event page's or common event's commands never change once loaded, and every frame that
//! runs them shares one [`CommandList`] (behind an `Arc`). The interpreter's branch, case and
//! loop jumps all ask one question of the list: from a command at depth `d`, where is the next
//! command at depth `d` or shallower? Game.exe's handlers answer it by walking the list; here it
//! is answered once per command, the first time a frame of the list asks
//! ([`CommandList::block_end`]), and from then on in O(1) by every frame that shares the list.
//! The answers are the walk's own: the index only skips the deeper commands the walk passes over.

use std::fmt;
use std::ops::Deref;
use std::sync::OnceLock;

use wolf_parsers::EventCommand;

/// An event's command list and, built on first use, the index of its blocks.
///
/// It reads as the `[EventCommand]` slice it holds; two lists are equal when their commands
/// are, and print as their commands alone.
#[derive(Clone, Default)]
pub struct CommandList {
    commands: Vec<EventCommand>,
    /// For each command, the index of the first command after it whose depth is not greater
    /// (the list's length when none is). Built once, on the first [`Self::block_end`].
    block_ends: OnceLock<Vec<u32>>,
}

impl CommandList {
    /// The list of `commands`.
    pub const fn new(commands: Vec<EventCommand>) -> Self {
        Self {
            commands,
            block_ends: OnceLock::new(),
        }
    }

    /// The commands.
    pub fn commands(&self) -> &[EventCommand] {
        &self.commands
    }

    /// The index of the first command after `index` whose `branch_depth` is not greater than
    /// `index`'s: the end of the block a command at `index` opens (its body is deeper), or the
    /// next case marker of the branch it belongs to. The list's length when no command
    /// follows at that depth or shallower, or when `index` is past the end.
    pub fn block_end(&self, index: usize) -> usize {
        self.block_ends
            .get_or_init(|| block_ends(&self.commands))
            .get(index)
            .and_then(|&end| usize::try_from(end).ok())
            .unwrap_or(self.commands.len())
    }
}

/// For each command, the first later command whose depth is not greater: one pass from the end
/// with a stack of candidates, so each command is pushed and popped once.
fn block_ends(commands: &[EventCommand]) -> Vec<u32> {
    let len = u32::try_from(commands.len()).unwrap_or(u32::MAX);
    let mut ends = vec![len; commands.len()];
    // Later commands as `(depth, index)`, nearest on top. A candidate deeper than the command
    // looked at is never the answer for it or for anything before it: that command is nearer
    // and no deeper, so it wins wherever the candidate would.
    let mut candidates: Vec<(u8, u32)> = Vec::new();
    for ((end, command), index) in ends.iter_mut().zip(commands).zip(0..u32::MAX).rev() {
        let depth = command.branch_depth;
        while candidates.last().is_some_and(|&(later, _)| later > depth) {
            candidates.pop();
        }
        if let Some(&(_, later)) = candidates.last() {
            *end = later;
        }
        candidates.push((depth, index));
    }
    ends
}

impl Deref for CommandList {
    type Target = [EventCommand];

    fn deref(&self) -> &[EventCommand] {
        &self.commands
    }
}

impl From<Vec<EventCommand>> for CommandList {
    fn from(commands: Vec<EventCommand>) -> Self {
        Self::new(commands)
    }
}

impl From<&[EventCommand]> for CommandList {
    fn from(commands: &[EventCommand]) -> Self {
        Self::new(commands.to_vec())
    }
}

impl PartialEq for CommandList {
    fn eq(&self, other: &Self) -> bool {
        self.commands == other.commands
    }
}

impl Eq for CommandList {}

impl fmt::Debug for CommandList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.commands.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_depths(depths: &[u8]) -> CommandList {
        depths
            .iter()
            .map(|&branch_depth| EventCommand {
                command_type: 0,
                int_args: Vec::new(),
                branch_depth,
                str_args: Vec::new(),
                route: None,
            })
            .collect::<Vec<_>>()
            .into()
    }

    /// The walk the index stands for.
    fn walked(commands: &[EventCommand], index: usize) -> usize {
        let depth = commands.get(index).map_or(0, |c| c.branch_depth);
        commands
            .iter()
            .enumerate()
            .skip(index.saturating_add(1))
            .find(|(_, c)| c.branch_depth <= depth)
            .map_or(commands.len(), |(found, _)| found)
    }

    #[test]
    fn block_ends_are_the_walks_answers() {
        let lists: [&[u8]; 6] = [
            &[],
            &[0],
            &[0, 1, 1, 0, 1, 2, 2, 1, 0],
            // Malformed depths: jumps of more than one, a list that starts deep, ends deep.
            &[2, 0, 3, 1, 1, 4, 0, 2],
            &[5, 4, 3, 2, 1, 0],
            &[0, 1, 2, 3, 4, 5],
        ];
        for depths in lists {
            let list = at_depths(depths);
            for index in 0..=depths.len() + 1 {
                assert_eq!(
                    list.block_end(index),
                    walked(&list, index),
                    "{depths:?} at {index}"
                );
            }
        }
    }

    #[test]
    fn block_ends_match_the_walk_on_generated_lists() {
        // A small xorshift: every depth sequence shape, reproducibly.
        let mut state: u32 = 0x9E37_79B9;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        };
        for _ in 0..500 {
            let len = (next() % 40) as usize;
            let depths: Vec<u8> = (0..len).map(|_| (next() % 6) as u8).collect();
            let list = at_depths(&depths);
            for index in 0..=len {
                assert_eq!(list.block_end(index), walked(&list, index), "{depths:?}");
            }
        }
    }

    #[test]
    fn a_list_equals_and_prints_as_its_commands() {
        let list = at_depths(&[0, 1]);
        let _ = list.block_end(0);
        assert_eq!(list, at_depths(&[0, 1]));
        assert_eq!(format!("{list:?}"), format!("{:?}", list.commands()));
    }
}
