//! Behavior anomalies: suspicious runtime patterns that correlate with a semantic divergence
//! from `Game.exe` without being a skipped command (see the opcode interaction audit). The interpreter counts them; the sweep tools read them next to the unsupported
//! commands ([`EventInterpreter::take_anomalies`]).

use std::fmt;

/// What kind of suspicious run a [`BehaviorAnomaly`] counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BehaviorAnomaly {
    /// An implemented command carrying arguments failed an arity or sub-mode check and changed
    /// nothing, or a read the core does not answer was stored as `0`.
    SilentGuardDrop,
    /// A command 124, 201 or 290 named a character that is not there (a map event the map does
    /// not have, a negative ID naming nobody).
    UnresolvedTarget,
    /// A command 250, 252, 255 or 257 named a database type, row or field that is not there
    /// and took its fallback.
    DatabaseLookupMiss,
    /// More than [`TIGHT_POLLING_JUMPS`] backward jumps (loops, label jumps) in one run of the
    /// interpreter, with no wait, message, choice or key wait in between.
    TightPollingLoop,
    /// Command 124 read the mouse-over field of a picture whose box lies wholly outside the
    /// screen while it is visible.
    OffscreenInteractivePicture,
}

impl BehaviorAnomaly {
    /// Every kind, in declaration order.
    pub const ALL: [Self; 5] = [
        Self::SilentGuardDrop,
        Self::UnresolvedTarget,
        Self::DatabaseLookupMiss,
        Self::TightPollingLoop,
        Self::OffscreenInteractivePicture,
    ];

    /// The kind's position in [`Self::ALL`].
    const fn index(self) -> usize {
        match self {
            Self::SilentGuardDrop => 0,
            Self::UnresolvedTarget => 1,
            Self::DatabaseLookupMiss => 2,
            Self::TightPollingLoop => 3,
            Self::OffscreenInteractivePicture => 4,
        }
    }
}

impl fmt::Display for BehaviorAnomaly {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SilentGuardDrop => "SilentGuardDrop",
            Self::UnresolvedTarget => "UnresolvedTarget",
            Self::DatabaseLookupMiss => "DatabaseLookupMiss",
            Self::TightPollingLoop => "TightPollingLoop",
            Self::OffscreenInteractivePicture => "OffscreenInteractivePicture",
        })
    }
}

/// Backward jumps one run of the interpreter may make before it counts as a tight polling loop.
pub const TIGHT_POLLING_JUMPS: u32 = 500;

/// How often each [`BehaviorAnomaly`] happened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AnomalyCounters {
    counts: [u64; BehaviorAnomaly::ALL.len()],
}

impl AnomalyCounters {
    /// Counts one more `anomaly`.
    pub fn record(&mut self, anomaly: BehaviorAnomaly) {
        if let Some(count) = self.counts.get_mut(anomaly.index()) {
            *count = count.saturating_add(1);
        }
    }

    /// How often `anomaly` was counted.
    pub fn get(&self, anomaly: BehaviorAnomaly) -> u64 {
        self.counts.get(anomaly.index()).copied().unwrap_or(0)
    }

    /// The count of every kind.
    pub fn total(&self) -> u64 {
        self.counts.iter().fold(0, |sum, &n| sum.saturating_add(n))
    }

    /// Adds the counts of `other`.
    pub fn merge(&mut self, other: &Self) {
        for (count, &more) in self.counts.iter_mut().zip(&other.counts) {
            *count = count.saturating_add(more);
        }
    }

    /// The kinds counted at least once, with their counts, in declaration order.
    pub fn iter(&self) -> impl Iterator<Item = (BehaviorAnomaly, u64)> + '_ {
        BehaviorAnomaly::ALL
            .into_iter()
            .map(|anomaly| (anomaly, self.get(anomaly)))
            .filter(|&(_, count)| count > 0)
    }
}

crate::savestate::codec::persist_struct!(AnomalyCounters { counts });

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn counters_count_each_kind_apart_and_merge() {
        let mut counters = AnomalyCounters::default();
        assert_eq!(counters.total(), 0);
        counters.record(BehaviorAnomaly::UnresolvedTarget);
        counters.record(BehaviorAnomaly::UnresolvedTarget);
        counters.record(BehaviorAnomaly::TightPollingLoop);
        let mut all = AnomalyCounters::default();
        all.record(BehaviorAnomaly::UnresolvedTarget);
        all.merge(&counters);
        assert_eq!(
            all.iter().collect::<Vec<_>>(),
            [
                (BehaviorAnomaly::UnresolvedTarget, 3),
                (BehaviorAnomaly::TightPollingLoop, 1)
            ]
        );
        assert_eq!(all.get(BehaviorAnomaly::SilentGuardDrop), 0);
        assert_eq!(all.total(), 4);
    }
}
