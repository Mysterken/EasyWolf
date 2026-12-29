//! What the progress bar of a running job says, on every front end that has one.

use wolf_text::tr;
use wolf_host::import::Progress;

use super::ImportShown;

impl ImportShown {
    /// The bar of work titled `title` that has counted nothing yet.
    #[must_use]
    pub fn starting(title: String) -> Self {
        Self {
            title,
            fraction: 0.0,
            status: progress_text(&Progress::default()),
            indeterminate: true,
        }
    }

    /// Takes how far the work is; true when what the bar shows changed.
    pub fn follow(&mut self, progress: &Progress) -> bool {
        let fraction = progress_fraction(progress);
        let status = progress_text(progress);
        // Nothing is counted yet (the game is being read or prepared): the bar sweeps.
        let indeterminate = progress.files_total == 0 && progress.bytes_total == 0;
        let changed = (self.fraction - fraction).abs() > f32::EPSILON
            || self.status != status
            || self.indeterminate != indeterminate;
        if changed {
            self.fraction = fraction;
            self.status = status;
            self.indeterminate = indeterminate;
        }
        changed
    }
}

/// What the first moments say before the files are counted, then the bytes and the files done,
/// with the percentage the bar shows: "48.2 MB / 112.0 MB • 142 / 320 files (43%)", or
/// "142 / 320 files (44%)" while no bytes are counted (a removal).
fn progress_text(progress: &Progress) -> String {
    if progress.files_total == 0 {
        return tr::library_reading_the_game_s_files().to_owned();
    }
    let percent = (progress_fraction(progress) * 100.0).round();
    let files = tr::library_files_progress(progress.files_done, progress.files_total);
    if progress.bytes_total == 0 {
        return format!("{files} ({percent:.0}%)");
    }
    let bytes = format!(
        "{} / {}",
        megabytes(progress.bytes_done),
        megabytes(progress.bytes_total),
    );
    if progress.files_total > 1 {
        format!("{bytes} \u{2022} {files} ({percent:.0}%)")
    } else {
        format!("{bytes} ({percent:.0}%)")
    }
}

/// "48.2 MB".
#[allow(clippy::cast_precision_loss)]
fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

/// How far the copy is, from 0 to 1. A game of many files blends the bytes (65%) with the files
/// (35%), so neither one large archive nor hundreds of small files, each costing a round trip to
/// the system, pegs the bar near the end early. Otherwise by bytes, else by files.
#[allow(clippy::cast_precision_loss)]
fn progress_fraction(progress: &Progress) -> f32 {
    let bytes = (progress.bytes_total > 0)
        .then(|| (progress.bytes_done as f32 / progress.bytes_total as f32).clamp(0.0, 1.0));
    let files = (progress.files_total > 0)
        .then(|| (progress.files_done as f32 / progress.files_total as f32).clamp(0.0, 1.0));
    match (bytes, files) {
        (Some(bytes), Some(files)) if progress.files_total > 4 => 0.65 * bytes + 0.35 * files,
        (Some(bytes), _) => bytes,
        (None, Some(files)) => files,
        (None, None) => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn the_progress_text_and_fraction_follow_bytes_then_files() {
        assert_eq!(
            progress_text(&Progress::default()),
            "Reading the game's files..."
        );
        let progress = Progress {
            files_done: 12,
            files_total: 340,
            bytes_done: 54_000_000,
            bytes_total: 800_000_001,
        };
        assert_eq!(
            progress_text(&progress),
            "54.0 MB / 800.0 MB \u{2022} 12 / 340 files (6%)"
        );
        // 65% of the bytes (0.0675) and 35% of the files (12 / 340).
        assert!((progress_fraction(&progress) - 0.0562).abs() < 1e-3);
        let archive = Progress {
            files_done: 1,
            files_total: 801,
            bytes_done: 100_000_000,
            bytes_total: 100_004_000,
        };
        assert!(
            progress_fraction(&archive) < 0.67,
            "one large archive does not peg the bar of a game of 801 files"
        );
        let one = Progress {
            files_done: 0,
            files_total: 1,
            bytes_done: 1_000_000,
            bytes_total: 4_000_000,
        };
        assert_eq!(progress_text(&one), "1.0 MB / 4.0 MB (25%)");
        let by_files = Progress {
            files_done: 1,
            files_total: 4,
            ..Progress::default()
        };
        assert!((progress_fraction(&by_files) - 0.25).abs() < 1e-6);
        assert_eq!(progress_text(&by_files), "1 / 4 files (25%)");
        assert_eq!(progress_fraction(&Progress::default()), 0.0);
    }
}
