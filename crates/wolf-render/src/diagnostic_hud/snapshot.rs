//! The HUD as data (`HudSnapshot`): its panels, rows and cells, for the Slint overlay and
//! the tests.

use super::*;

/// How a cell of the panel reads: the color of its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudTone {
    /// What a figure is called.
    Label,
    /// The figure.
    Value,
    /// A heading.
    Title,
    /// Something wrong.
    Warn,
}

impl HudTone {
    pub(super) fn of(color: Color) -> Self {
        if color == TITLE {
            Self::Title
        } else if color == LABEL {
            Self::Label
        } else if color == WARN {
            Self::Warn
        } else {
            Self::Value
        }
    }
}

/// One run of text of a [`HudRow`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudCell {
    /// The text of the run.
    pub text: String,
    /// How the run is colored.
    pub tone: HudTone,
    /// The room it keeps in a table, in characters; 0 is as wide as its text.
    pub width: u32,
}

impl HudCell {
    pub(super) fn new(tone: HudTone, text: impl Into<String>, width: u32) -> Self {
        Self {
            text: text.into(),
            tone,
            width,
        }
    }
}

/// Where a row stands in a card of the panel, which the renderer backs with a rounded tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HudPanel {
    /// The row is on the panel itself.
    #[default]
    None,
    /// The first row of a card: its title.
    Top,
    /// A row inside a card.
    Middle,
    /// The last row of a card.
    Bottom,
}

/// One line of the panel: cells side by side. No cell is a blank line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HudRow {
    /// How far in the row starts, in spaces.
    pub indent: u32,
    /// The row's runs of text, left to right.
    pub cells: Vec<HudCell>,
    /// The card the row belongs to.
    pub panel: HudPanel,
}

impl HudRow {
    /// The text of the row, the cells a space apart.
    pub fn text(&self) -> String {
        let cells: Vec<&str> = self.cells.iter().map(|cell| cell.text.as_str()).collect();
        format!("{}{}", " ".repeat(self.indent as usize), cells.join(" "))
    }

    /// How many characters the row is wide, a cell as wide as its room or its text and the gap
    /// of 8 pixels between cells counted as 2 characters of the panel's 7-pixel ones.
    pub fn columns(&self) -> u32 {
        let cells: usize = self
            .cells
            .iter()
            .map(|cell| {
                if cell.width > 0 {
                    cell.width as usize
                } else {
                    display_columns(&cell.text)
                }
            })
            .sum();
        let gaps = self.cells.len().saturating_sub(1) * 2;
        u32::try_from(cells + gaps).map_or(u32::MAX, |width| width.saturating_add(self.indent))
    }

    /// The row as a line of text: its indent, then each cell padded to the room it keeps.
    pub(super) fn plain_text(&self) -> String {
        let mut line = " ".repeat(self.indent as usize);
        for (at, cell) in self.cells.iter().enumerate() {
            if at > 0 {
                line.push(' ');
            }
            line.push_str(&cell.text);
            let room = cell.width as usize;
            for _ in cell.text.chars().count()..room {
                line.push(' ');
            }
        }
        line
    }

    pub(super) fn of_line(line: &Line) -> Self {
        let indent = line.first().map_or(0, |span| {
            span.text.chars().take_while(|c| *c == ' ').count()
        });
        let cells = line
            .iter()
            .filter_map(|span| {
                let text = span.text.trim();
                (!text.is_empty()).then(|| HudCell::new(HudTone::of(span.color), text, 0))
            })
            .collect();
        Self {
            indent: u32::try_from(indent).unwrap_or(0),
            cells,
            panel: HudPanel::None,
        }
    }

    pub(super) fn table(columns: &[(&str, u32)], cells: &[String], tone: HudTone) -> Self {
        Self {
            indent: 0,
            cells: cells
                .iter()
                .zip(columns)
                .map(|(text, (_, width))| HudCell::new(tone, text.as_str(), *width))
                .collect(),
            panel: HudPanel::None,
        }
    }
}

/// How many 7-pixel characters `text` takes on the panel: a kana, a kanji or a full-width form
/// is drawn about twice as wide as a Latin letter.
pub(super) fn display_columns(text: &str) -> usize {
    text.chars()
        .map(|c| if u32::from(c) >= 0x2E80 { 2 } else { 1 })
        .sum()
}

/// `lines` as rows. With `narrow` a line of several `label value` pairs is a row to a pair: the
/// card of a phone held upright has no room for four of them across.
pub(super) fn rows_of(lines: &[Line], narrow: bool) -> Vec<HudRow> {
    let mut rows = Vec::with_capacity(lines.len());
    for line in lines {
        let row = HudRow::of_line(line);
        if !narrow {
            rows.push(row);
            continue;
        }
        let mut current = HudRow {
            indent: row.indent,
            ..HudRow::default()
        };
        for cell in row.cells {
            let starts_pair = cell.tone == HudTone::Label
                && current
                    .cells
                    .last()
                    .is_some_and(|last| matches!(last.tone, HudTone::Value | HudTone::Warn));
            if starts_pair {
                let next = HudRow {
                    indent: current.indent,
                    ..HudRow::default()
                };
                rows.push(std::mem::replace(&mut current, next));
            }
            current.cells.push(cell);
        }
        rows.push(current);
    }
    rows
}

/// What the open tab of the panel shows, as data for a renderer that lays it out itself.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HudSnapshot {
    /// The tab the snapshot was taken of.
    pub tab: HudTab,
    /// The variable tab's page, from 0.
    pub page: u32,
    /// The pages the variable tab turns through.
    pub pages: u32,
    /// The rows that stay at the top.
    pub pinned: Vec<HudRow>,
    /// The rows that scroll.
    pub rows: Vec<HudRow>,
}

impl HudSnapshot {
    /// The rows as plain text, one line each, a table's columns lined up: what the clipboard gets.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for row in self.pinned.iter().chain(&self.rows) {
            text.push_str(row.plain_text().trim_end());
            text.push('\n');
        }
        text
    }

    /// How many characters the widest row is wide ([`HudRow::columns`]): the width the rows need.
    pub fn columns(&self) -> u32 {
        self.pinned
            .iter()
            .chain(&self.rows)
            .map(HudRow::columns)
            .max()
            .unwrap_or(0)
    }

    pub(super) fn new(tab: HudTab, page: u32) -> Self {
        Self {
            tab,
            page,
            pages: VARIABLE_PAGES,
            pinned: Vec::new(),
            rows: Vec::new(),
        }
    }
}

impl DiagnosticHud {
    /// The open tab as rows (empty while closed). `narrow` puts a pair of a label and its figure
    /// on a row of its own, for a window with little room across.
    pub fn snapshot(&self, view: &HudView<'_>, narrow: bool) -> HudSnapshot {
        Self::snapshot_of(self.tab, self.page, view, narrow)
    }

    /// `tab` (its variable `page`) as rows, whichever tab is open.
    pub(super) fn snapshot_of(
        tab: HudTab,
        page: u32,
        view: &HudView<'_>,
        narrow: bool,
    ) -> HudSnapshot {
        let mut snapshot = HudSnapshot::new(tab, page);
        match tab {
            HudTab::None => {}
            HudTab::Engine => snapshot.rows = engine_cards(view, narrow),
            HudTab::Audio => snapshot.rows = rows_of(&audio_lines(view), narrow),
            HudTab::Pictures => {
                let shown = shown_pictures(view);
                snapshot.pinned = rows_of(
                    &[pairs(&[("Active Pictures:", shown.len().to_string())])],
                    narrow,
                );
                if let Some(memory) = view.perf.memory {
                    snapshot.pinned.extend(rows_of(&[memory.line()], narrow));
                }
                let titles: Vec<String> = PICTURE_COLUMNS
                    .iter()
                    .map(|(title, _)| (*title).to_owned())
                    .collect();
                snapshot
                    .pinned
                    .push(HudRow::table(&PICTURE_COLUMNS, &titles, HudTone::Title));
                snapshot.rows = shown
                    .into_iter()
                    .map(|(id, picture)| {
                        HudRow::table(
                            &PICTURE_COLUMNS,
                            &picture_cells(id, picture, view.textures),
                            HudTone::Value,
                        )
                    })
                    .collect();
            }
            HudTab::Variables => {
                snapshot.pinned = vec![HudRow::of_line(&plain(
                    TITLE,
                    format!("Variables (page {}/{VARIABLE_PAGES})", page + 1),
                ))];
                let across = if narrow { 2 } else { VARIABLE_COLUMNS };
                for section in variable_sections(view, page) {
                    snapshot
                        .rows
                        .push(HudRow::of_line(&plain(LABEL, section.title)));
                    let across = if section.grid { across } else { 1 };
                    snapshot.rows.extend(
                        section
                            .entries
                            .chunks(across)
                            .map(|chunk| variable_row(chunk, section.grid)),
                    );
                }
            }
            HudTab::Events => {
                let (mut pinned, _) = event_parts(view);
                // The legacy console's column titles close the pinned lines; the table has its own.
                pinned.pop();
                snapshot.pinned = rows_of(&pinned, narrow);
                let titles: Vec<String> = ACTOR_COLUMNS
                    .iter()
                    .map(|(title, _)| (*title).to_owned())
                    .collect();
                snapshot
                    .pinned
                    .push(HudRow::table(&ACTOR_COLUMNS, &titles, HudTone::Title));
                snapshot.rows = view
                    .runner
                    .actors
                    .iter()
                    .map(|actor| {
                        HudRow::table(
                            &ACTOR_COLUMNS,
                            &actor_cells(view.runner, actor),
                            HudTone::Value,
                        )
                    })
                    .collect();
            }
        }
        snapshot
    }
}

/// What the panel's copy buttons put on the clipboard.
impl DiagnosticHud {
    /// The open tab as plain text, for the clipboard: its rows with their columns lined up. The
    /// variable tab is every variable that is set (not the one page on screen), as a page is 20
    /// numbers of a table that has 10 000. `None` while no tab is open.
    pub fn export_text(&self, view: &HudView<'_>) -> Option<String> {
        (self.tab != HudTab::None).then(|| tab_text(self.tab, view))
    }

    /// Everything a bug report wants from the panel: the engine, pictures, audio, events and the
    /// variables that are set, then the engine's recent faults.
    pub fn report_text(view: &HudView<'_>) -> String {
        let mut text = String::new();
        for tab in [
            HudTab::Engine,
            HudTab::Pictures,
            HudTab::Audio,
            HudTab::Events,
            HudTab::Variables,
        ] {
            text.push_str(&format!("## {}\n", tab.name()));
            text.push_str(&tab_text(tab, view));
            text.push('\n');
            match tab {
                HudTab::Engine => {
                    text.push_str("## Compat & Call Stack\n");
                    text.push_str(&super::report::compat_text(view));
                    text.push('\n');
                }
                HudTab::Pictures => {
                    text.push_str("## Picture Details\n");
                    text.push_str(&super::report::picture_details_text(view));
                    text.push('\n');
                }
                _ => {}
            }
        }
        if view.warning_count > 0 || !view.recent_warnings.is_empty() {
            text.push_str(&format!("## Warnings ({})\n", view.warning_count));
            for warn in view.recent_warnings {
                text.push_str(warn);
                text.push('\n');
            }
        }
        text.push_str(&format!("## Faults ({})\n", view.fault_count));
        for fault in view.recent_faults {
            text.push_str(fault);
            text.push('\n');
        }
        if !view.recent_trace.is_empty() {
            text.push_str(&format!("## Recent Trace ({})\n", view.recent_trace.len()));
            for line in view.recent_trace {
                text.push_str(line);
                text.push('\n');
            }
        }
        text
    }
}

/// The text of one tab (see [`DiagnosticHud::export_text`]).
pub(super) fn tab_text(tab: HudTab, view: &HudView<'_>) -> String {
    match tab {
        HudTab::Variables => variables_text(view),
        _ => DiagnosticHud::snapshot_of(tab, 0, view, false).to_text(),
    }
}

/// Every `V`, `Sys`, `S`, map-event `Self` and running common event `C` variable that is not
/// zero or empty, one per line, whole.
pub(super) fn variables_text(view: &HudView<'_>) -> String {
    let runner = view.runner;
    let mut text = String::from("Variables that are set (V[n], Sys[n], S[n], Self[n], C[n])\n");
    text.push_str(&global_variables_text(runner));
    text.push_str(&super::report::map_self_text(runner));
    text.push_str(&super::report::common_self_text(runner));
    text
}

/// The `V[n]`, `Sys[n]` and `S[n]` lines of [`variables_text`].
fn global_variables_text(runner: &EventRunner) -> String {
    let variables = &runner.world.variables;
    let scope = EventScope {
        map_id: runner.map_id,
        event_id: 0,
    };
    let mut text = String::new();
    for (name, base) in [("V", 2_000_000), ("Sys", 9_000_000)] {
        for n in 0..VARIABLE_PAGES * NUMBERS_PER_PAGE {
            let raw = i32::try_from(n).map_or(i32::MAX, |n| base + n);
            let value = variables.get_int(scope, raw);
            if value != 0 {
                text.push_str(&format!("{name}[{n}]={value}\n"));
            }
        }
    }
    for n in 0..VARIABLE_PAGES * STRINGS_PER_PAGE {
        let value = variables.string(n);
        if !value.is_empty() {
            let flat = value.replace('\n', "\\n");
            text.push_str(&format!("S[{n}]=\"{flat}\"\n"));
        }
    }
    text
}

/// One row of a variable section: `chunk` side by side, in cells of the grid's width when
/// the section is a grid.
fn variable_row(chunk: &[String], grid: bool) -> HudRow {
    let width = if grid { VARIABLE_CELL } else { 0 };
    HudRow {
        indent: 2,
        panel: HudPanel::None,
        cells: chunk
            .iter()
            .map(|entry| {
                HudCell::new(
                    HudTone::Value,
                    entry.as_str(),
                    u32::try_from(width).unwrap_or(0),
                )
            })
            .collect(),
    }
}
