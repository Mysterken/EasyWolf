//! Memory ceilings per game and the table that judges a measurement against them.

use std::fmt::Write as _;

const MIB: u64 = 1024 * 1024;

/// The ceilings a game's memory must stay under, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// The most heap bytes live at once (the counting allocator's peak).
    pub heap: u64,
    /// The most resident memory the process reaches (`VmHWM`).
    pub hwm: u64,
}

impl Budget {
    /// Creates a budget from a heap ceiling and a resident ceiling, both in MiB.
    pub const fn mib(heap: u64, hwm: u64) -> Self {
        Self {
            heap: heap * MIB,
            hwm: hwm * MIB,
        }
    }
}

/// A reference game of the reference-games folder and its ceilings.
#[derive(Debug, Clone, Copy)]
pub struct Target {
    /// The folder in the reference-games folder, which holds the game's `Data`.
    pub name: &'static str,
    /// The ceilings the game must stay under.
    pub budget: Budget,
}

/// The games the gate measures, with the ceilings of a 300-tick session (title, menu, first map).
pub const TARGETS: [Target; 3] = [
    Target {
        name: "v300_utf8",
        budget: Budget::mib(200, 220),
    },
    Target {
        name: "v200",
        budget: Budget::mib(140, 150),
    },
    Target {
        name: "wolf_game_v224z_en",
        budget: Budget::mib(150, 160),
    },
];

/// What one session of a game measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measurement {
    /// The most heap bytes live at once.
    pub peak_heap: u64,
    /// The process's resident peak; `None` where the system cannot tell.
    pub hwm: Option<u64>,
    /// The tick the hero reached another map at, if it did within the session.
    pub map_entered_at: Option<u32>,
}

/// What came of trying to measure a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The game was played and its memory read.
    Measured {
        /// The most heap bytes live at once.
        peak_heap: u64,
        /// The most resident memory reached, in bytes; `None` where the system does not report it.
        hwm: Option<u64>,
    },
    /// The game is not in the reference-games folder on this machine.
    Absent,
    /// The session did not finish: why.
    Crashed(String),
}

/// How a game stands against its ceilings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Under both ceilings.
    Pass,
    /// Over: the heap ceiling, the resident one, or both.
    Fail {
        /// The heap ceiling was exceeded.
        heap: bool,
        /// The resident ceiling was exceeded.
        hwm: bool,
    },
    /// Not measured because the game is absent.
    Skipped,
    /// The session crashed.
    Error,
}

/// One line of the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The game's folder name.
    pub name: String,
    /// The ceilings the game was judged against.
    pub budget: Budget,
    /// What the measurement came to.
    pub outcome: Outcome,
}

/// `outcome` against `budget`. A ceiling is inclusive; a resident size the system could not tell
/// is not held against the game.
pub fn judge(budget: &Budget, outcome: &Outcome) -> Verdict {
    match outcome {
        Outcome::Absent => Verdict::Skipped,
        Outcome::Crashed(_) => Verdict::Error,
        Outcome::Measured { peak_heap, hwm } => {
            let heap = *peak_heap > budget.heap;
            let hwm = hwm.is_some_and(|hwm| hwm > budget.hwm);
            if heap || hwm {
                Verdict::Fail { heap, hwm }
            } else {
                Verdict::Pass
            }
        }
    }
}

/// Whether the gate is open: no game is over its ceiling and no session crashed. Games that are
/// not on this machine do not count against it.
pub fn gate_passes(rows: &[Row]) -> bool {
    rows.iter().all(|row| {
        matches!(
            judge(&row.budget, &row.outcome),
            Verdict::Pass | Verdict::Skipped
        )
    })
}

fn mib_cell(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let value = bytes as f64 / MIB as f64;
    format!("{value:.2} MiB")
}

fn optional_mib_cell(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "-".to_owned(), mib_cell)
}

fn status_cell(row: &Row) -> String {
    match (judge(&row.budget, &row.outcome), &row.outcome) {
        (Verdict::Pass, _) => "PASS".to_owned(),
        (Verdict::Fail { heap, hwm }, _) => {
            let over: Vec<&str> = [(heap, "heap"), (hwm, "VmHWM")]
                .into_iter()
                .filter_map(|(is_over, name)| is_over.then_some(name))
                .collect();
            format!("FAIL ({})", over.join(", "))
        }
        (Verdict::Skipped, _) => "SKIP (absent)".to_owned(),
        (Verdict::Error, Outcome::Crashed(why)) => format!("ERROR ({why})"),
        (Verdict::Error, _) => "ERROR".to_owned(),
    }
}

const RESULT_TAG: &str = "AUDIT_RESULT";

/// `AUDIT_RESULT peak_heap=<bytes> hwm=<bytes or -> map_entered_at=<tick or ->`: the one line a
/// session prints for the table's process to read.
pub fn format_result(measurement: &Measurement) -> String {
    let or_dash = |value: Option<String>| value.unwrap_or_else(|| "-".to_owned());
    format!(
        "{RESULT_TAG} peak_heap={} hwm={} map_entered_at={}",
        measurement.peak_heap,
        or_dash(measurement.hwm.map(|hwm| hwm.to_string())),
        or_dash(measurement.map_entered_at.map(|tick| tick.to_string())),
    )
}

/// The measurement in the first [`format_result`] line of `output`, if there is a well-formed one.
pub fn parse_result(output: &str) -> Option<Measurement> {
    let line = output
        .lines()
        .find_map(|line| line.strip_prefix(RESULT_TAG)?.strip_prefix(' '))?;
    let field = |key: &str| {
        line.split_whitespace()
            .find_map(|part| part.strip_prefix(key)?.strip_prefix('='))
    };
    let optional = |key: &str| -> Option<Option<u64>> {
        match field(key)? {
            "-" => Some(None),
            value => value.parse().ok().map(Some),
        }
    };
    Some(Measurement {
        peak_heap: field("peak_heap")?.parse().ok()?,
        hwm: optional("hwm")?,
        map_entered_at: optional("map_entered_at")?.and_then(|tick| u32::try_from(tick).ok()),
    })
}

/// The summary table: a header, a rule, and a row per game, the figures right-aligned.
pub fn render_table(rows: &[Row]) -> String {
    const HEADER: [&str; 6] = [
        "Target",
        "Peak Heap",
        "Heap Budget",
        "VmHWM",
        "HWM Budget",
        "Status",
    ];
    let cells: Vec<[String; 6]> = rows
        .iter()
        .map(|row| {
            let (heap, hwm) = match &row.outcome {
                Outcome::Measured { peak_heap, hwm } => {
                    (mib_cell(*peak_heap), optional_mib_cell(*hwm))
                }
                _ => ("-".to_owned(), "-".to_owned()),
            };
            [
                row.name.clone(),
                heap,
                mib_cell(row.budget.heap),
                hwm,
                mib_cell(row.budget.hwm),
                status_cell(row),
            ]
        })
        .collect();
    let widths: [usize; 6] = std::array::from_fn(|column| {
        cells
            .iter()
            .map(|row| row[column].chars().count())
            .chain([HEADER[column].len()])
            .max()
            .unwrap_or(0)
    });
    let line = |row: [&str; 6]| {
        let mut out = String::new();
        for (column, cell) in row.into_iter().enumerate() {
            if column > 0 {
                out.push_str("  ");
            }
            let last = column == row.len() - 1;
            // The name and the status are left-aligned, the figures right-aligned.
            if column == 0 || last {
                let _ = write!(out, "{cell:<width$}", width = widths[column]);
            } else {
                let _ = write!(out, "{cell:>width$}", width = widths[column]);
            }
        }
        out.trim_end().to_owned()
    };
    let mut table = line(HEADER);
    table.push('\n');
    let rule: Vec<String> = widths.iter().map(|&width| "-".repeat(width)).collect();
    table.push_str(&line(std::array::from_fn(|c| rule[c].as_str())));
    for row in &cells {
        table.push('\n');
        table.push_str(&line(std::array::from_fn(|c| row[c].as_str())));
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const MIB: u64 = 1024 * 1024;

    fn budget() -> Budget {
        Budget::mib(200, 220)
    }

    fn measured(heap_mib: u64, hwm_mib: Option<u64>) -> Outcome {
        Outcome::Measured {
            peak_heap: heap_mib * MIB,
            hwm: hwm_mib.map(|mib| mib * MIB),
        }
    }

    #[test]
    fn a_game_under_both_ceilings_passes_and_the_ceiling_itself_is_allowed() {
        assert_eq!(judge(&budget(), &measured(120, Some(150))), Verdict::Pass);
        assert_eq!(judge(&budget(), &measured(200, Some(220))), Verdict::Pass);
    }

    #[test]
    fn a_game_over_a_ceiling_fails_and_names_which() {
        let over = |heap, hwm| judge(&budget(), &measured(heap, Some(hwm)));
        assert_eq!(
            over(201, 150),
            Verdict::Fail {
                heap: true,
                hwm: false
            }
        );
        assert_eq!(
            over(120, 221),
            Verdict::Fail {
                heap: false,
                hwm: true
            }
        );
        assert_eq!(
            over(300, 300),
            Verdict::Fail {
                heap: true,
                hwm: true
            }
        );
        // One byte past the ceiling is over.
        let just_over = Outcome::Measured {
            peak_heap: 200 * MIB + 1,
            hwm: None,
        };
        assert_eq!(
            judge(&budget(), &just_over),
            Verdict::Fail {
                heap: true,
                hwm: false
            }
        );
    }

    #[test]
    fn a_process_size_the_system_cannot_tell_is_not_held_against_the_game() {
        assert_eq!(judge(&budget(), &measured(120, None)), Verdict::Pass);
    }

    #[test]
    fn a_missing_game_is_skipped_and_a_failed_run_is_an_error() {
        assert_eq!(judge(&budget(), &Outcome::Absent), Verdict::Skipped);
        assert_eq!(
            judge(&budget(), &Outcome::Crashed("exit status: 101".to_owned())),
            Verdict::Error
        );
    }

    fn row(name: &str, outcome: Outcome) -> Row {
        Row {
            name: name.to_owned(),
            budget: budget(),
            outcome,
        }
    }

    #[test]
    fn the_gate_passes_with_games_skipped_and_fails_on_an_over_or_a_crash() {
        let pass = row("a", measured(1, Some(2)));
        let skipped = row("b", Outcome::Absent);
        assert!(gate_passes(&[pass.clone(), skipped.clone()]));
        assert!(
            gate_passes(std::slice::from_ref(&skipped)),
            "nothing to measure is not a failure"
        );
        assert!(gate_passes(&[]));
        assert!(!gate_passes(&[
            pass.clone(),
            row("c", measured(999, Some(2)))
        ]));
        assert!(!gate_passes(&[
            pass,
            row("d", Outcome::Crashed("x".to_owned()))
        ]));
    }

    #[test]
    fn the_table_lists_figures_budgets_and_verdicts() {
        let rows = [
            row("v300_utf8", measured(123, Some(150))),
            Row {
                name: "v200".to_owned(),
                budget: Budget::mib(140, 150),
                outcome: measured(150, Some(149)),
            },
            row("wolf_game_v224z_en", Outcome::Absent),
            row("broken", Outcome::Crashed("exit status: 101".to_owned())),
        ];
        let table = render_table(&rows);
        let lines: Vec<&str> = table.lines().collect();
        assert_eq!(lines.len(), 2 + rows.len(), "{table}");
        let header: Vec<&str> = lines[0].split_whitespace().collect();
        assert_eq!(
            header,
            [
                "Target", "Peak", "Heap", "Heap", "Budget", "VmHWM", "HWM", "Budget", "Status"
            ]
        );
        assert!(
            lines[1].chars().all(|c| c == '-' || c == ' '),
            "a rule: {table}"
        );
        let cells = |line: &str| -> Vec<String> {
            line.split("  ")
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(
            cells(lines[2]),
            [
                "v300_utf8",
                "123.00 MiB",
                "200.00 MiB",
                "150.00 MiB",
                "220.00 MiB",
                "PASS"
            ]
        );
        assert_eq!(
            cells(lines[3]),
            [
                "v200",
                "150.00 MiB",
                "140.00 MiB",
                "149.00 MiB",
                "150.00 MiB",
                "FAIL (heap)"
            ]
        );
        assert_eq!(
            cells(lines[4]),
            [
                "wolf_game_v224z_en",
                "-",
                "200.00 MiB",
                "-",
                "220.00 MiB",
                "SKIP (absent)"
            ]
        );
        assert_eq!(
            cells(lines[5]),
            [
                "broken",
                "-",
                "200.00 MiB",
                "-",
                "220.00 MiB",
                "ERROR (exit status: 101)"
            ]
        );
    }

    #[test]
    fn a_failure_names_both_ceilings_when_both_are_over() {
        let rows = [row("x", measured(300, Some(300)))];
        assert!(render_table(&rows).contains("FAIL (heap, VmHWM)"));
        let rows = [row("y", measured(100, Some(300)))];
        assert!(render_table(&rows).contains("FAIL (VmHWM)"));
    }

    #[test]
    fn a_measurement_travels_as_one_line_between_the_runs_and_the_table() {
        let line = format_result(&Measurement {
            peak_heap: 123_456_789,
            hwm: Some(987_654_321),
            map_entered_at: Some(212),
        });
        assert_eq!(
            line,
            "AUDIT_RESULT peak_heap=123456789 hwm=987654321 map_entered_at=212"
        );
        assert_eq!(
            parse_result(&format!("noise\n{line}\nmore noise\n")),
            Some(Measurement {
                peak_heap: 123_456_789,
                hwm: Some(987_654_321),
                map_entered_at: Some(212)
            })
        );
        let unknown = format_result(&Measurement {
            peak_heap: 5,
            hwm: None,
            map_entered_at: None,
        });
        assert_eq!(unknown, "AUDIT_RESULT peak_heap=5 hwm=- map_entered_at=-");
        assert_eq!(
            parse_result(&unknown),
            Some(Measurement {
                peak_heap: 5,
                hwm: None,
                map_entered_at: None
            })
        );
        assert_eq!(parse_result("nothing here"), None);
        assert_eq!(
            parse_result("AUDIT_RESULT peak_heap=abc hwm=- map_entered_at=-"),
            None
        );
    }

    #[test]
    fn the_reference_targets_carry_the_agreed_ceilings() {
        let by_name = |name: &str| TARGETS.iter().find(|t| t.name == name).unwrap();
        assert_eq!(by_name("v300_utf8").budget, Budget::mib(200, 220));
        assert_eq!(by_name("v200").budget, Budget::mib(140, 150));
        assert_eq!(by_name("wolf_game_v224z_en").budget, Budget::mib(150, 160));
        assert_eq!(TARGETS.len(), 3);
    }
}
