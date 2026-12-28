//! The report as Markdown tables.

use crate::saves::{SaveReport, render_saves};
use crate::{GameReport, Status, format_anomalies};
use std::collections::BTreeMap;
use std::fmt::Write as _;

pub(crate) fn static_cell(report: &GameReport) -> String {
    report
        .static_audit
        .as_ref()
        .map_or_else(|| "-".to_owned(), |s| format!("{} err", s.errors))
}

pub(crate) fn sweep_cell(report: &GameReport) -> String {
    report.sweep.as_ref().map_or_else(
        || "-".to_owned(),
        |s| {
            format!(
                "{}/{} {}",
                s.maps_swept - s.maps_failed.min(s.maps_swept),
                s.maps_swept,
                if s.maps_failed == 0 { "PASS" } else { "FAIL" }
            )
        },
    )
}

pub(crate) fn explore_cell(report: &GameReport) -> String {
    report.explore.as_ref().map_or_else(
        || "-".to_owned(),
        |e| {
            if e.crashed {
                "crashed".to_owned()
            } else {
                let save = if e.native_save_skip.is_some() {
                    ", save fallback"
                } else {
                    ""
                };
                format!(
                    "{} maps, {} msgs, {:.0} FPS{save}",
                    e.maps_visited, e.messages_read, e.fps
                )
            }
        },
    )
}

pub(crate) fn format_cell(report: &GameReport) -> &'static str {
    report.format_label()
}

/// The consolidated table, one row a game.
pub(crate) fn render_table(reports: &[GameReport]) -> String {
    let rows: Vec<[String; 7]> = reports
        .iter()
        .map(|report| {
            [
                report.title.chars().take(28).collect(),
                format_cell(report).to_owned(),
                static_cell(report),
                sweep_cell(report),
                explore_cell(report),
                report.faults().to_string(),
                report.status.label().to_owned(),
            ]
        })
        .collect();
    let header = [
        "Game",
        "Format",
        "Static",
        "Sweep (Maps)",
        "Explore (Maps/Msgs/FPS)",
        "Faults",
        "Status",
    ]
    .map(str::to_owned);
    let mut widths = header.each_ref().map(|cell| cell.chars().count());
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let line = |row: &[String; 7]| {
        row.iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_owned()
    };
    let mut out = line(&header);
    out.push('\n');
    out.push_str(&"-".repeat(widths.iter().sum::<usize>() + 2 * (widths.len() - 1)));
    for row in &rows {
        out.push('\n');
        out.push_str(&line(row));
    }
    out
}

pub(crate) fn escape_cell(text: &str) -> String {
    text.replace('|', "\\|")
}

/// `N game(s): a passed, b failed, ...`; the states nobody is in are left out.
pub(crate) fn render_counts(reports: &[GameReport]) -> String {
    let of = |status| reports.iter().filter(|r| r.status == status).count();
    let mut line = format!(
        "{} game(s): {} passed, {} failed",
        reports.len(),
        of(Status::Pass),
        of(Status::Fail)
    );
    for (status, word) in [
        (Status::Locked, "locked"),
        (Status::Incomplete, "incomplete"),
        (Status::Missing, "missing"),
        (Status::Skip, "skipped"),
    ] {
        if of(status) > 0 {
            let _ = write!(line, ", {} {word}", of(status));
        }
    }
    line
}

/// The GitHub-Flavored Markdown dashboard.
pub(crate) fn render_markdown(reports: &[GameReport], saves: &SaveReport) -> String {
    let mut out = String::from("# Corpus verification\n\n");
    let _ = writeln!(out, "{}.\n", render_counts(reports));
    out.push_str(
        "| Game | Format | Static | Sweep (Maps) | Explore (Maps/Msgs/FPS) | Faults | Status |\n",
    );
    out.push_str("| --- | --- | --- | --- | --- | ---: | --- |\n");
    for report in reports {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} |",
            escape_cell(&report.title),
            format_cell(report),
            static_cell(report),
            sweep_cell(report),
            escape_cell(&explore_cell(report)),
            report.faults(),
            report.status.label(),
        );
    }
    let anomalies: Vec<(&GameReport, BTreeMap<String, u64>)> = reports
        .iter()
        .map(|report| (report, report.anomalies()))
        .filter(|(_, anomalies)| !anomalies.is_empty())
        .collect();
    if !anomalies.is_empty() {
        out.push_str("\n## Behavior anomalies\n\n");
        for (report, counts) in &anomalies {
            let _ = writeln!(
                out,
                "- **{}**: {}",
                escape_cell(&report.title),
                format_anomalies(counts)
            );
        }
    }
    let _ = write!(
        out,
        "
## Saves

{}
",
        render_saves(saves)
    );
    let notable: Vec<&GameReport> = reports
        .iter()
        .filter(|report| !report.reasons.is_empty() || !report.warnings.is_empty())
        .collect();
    if !notable.is_empty() {
        out.push_str("\n## Details\n\n");
        for report in notable {
            let _ = writeln!(
                out,
                "- **{}** ({}):",
                escape_cell(&report.title),
                report.status.label()
            );
            for reason in &report.reasons {
                let _ = writeln!(out, "  - {}", escape_cell(reason));
            }
            for warning in &report.warnings {
                let _ = writeln!(out, "  - warning: {}", escape_cell(warning));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------
