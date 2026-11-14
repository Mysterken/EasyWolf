//! Dates from Unix time, without a time zone database: the front end says how far its local time
//! is from UTC, and the rest is arithmetic on the proleptic Gregorian calendar. Used for the date
//! stamps of the saves export (file name, marker, ZIP entries) and the saves summary.

/// A date and time of day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Civil {
    /// The year, proleptic Gregorian.
    pub year: i64,
    /// The month, `1..=12`.
    pub month: u32,
    /// The day of the month, from 1.
    pub day: u32,
    /// The hour, `0..=23`.
    pub hour: u32,
    /// The minute, `0..=59`.
    pub minute: u32,
    /// The second, `0..=59`.
    pub second: u32,
}

impl Civil {
    /// The date and time of `unix` seconds since 1970-01-01 00:00:00 UTC, moved by
    /// `utc_offset` seconds (positive east of Greenwich).
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn from_unix(unix: i64, utc_offset: i32) -> Self {
        let local = unix.saturating_add(i64::from(utc_offset));
        let days = local.div_euclid(86_400);
        let seconds = local.rem_euclid(86_400);
        // Howard Hinnant's `civil_from_days`.
        let shifted = days + 719_468;
        let era = shifted.div_euclid(146_097);
        let day_of_era = shifted.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_index = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_index + 2) / 5 + 1;
        let month = if month_index < 10 {
            month_index + 3
        } else {
            month_index - 9
        };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        Self {
            year,
            month: month as u32,
            day: day as u32,
            hour: (seconds / 3600) as u32,
            minute: (seconds % 3600 / 60) as u32,
            second: (seconds % 60) as u32,
        }
    }

    /// `2026-10-31`.
    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `20261031`, for a file name.
    pub fn compact_date(&self) -> String {
        format!("{:04}{:02}{:02}", self.year, self.month, self.day)
    }

    /// `2026-10-31 18:20`.
    pub fn date_and_minute(&self) -> String {
        format!("{} {:02}:{:02}", self.date(), self.hour, self.minute)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn unix_time_is_a_date_and_a_time_of_day() {
        let epoch = Civil::from_unix(0, 0);
        assert_eq!(epoch.date_and_minute(), "1970-01-01 00:00");
        // 2026-10-31 18:20:07 UTC.
        let moment = Civil::from_unix(1_793_470_807, 0);
        assert_eq!(moment.date_and_minute(), "2026-10-31 18:20");
        assert_eq!(moment.second, 7);
        assert_eq!(moment.compact_date(), "20261031");
    }

    #[test]
    fn the_utc_offset_moves_the_day() {
        // 23:30 UTC on 2026-10-31 is the next morning in Tokyo and the afternoon in Honolulu.
        let unix = 1_793_470_807 + 5 * 3600 + 10 * 60;
        assert_eq!(
            Civil::from_unix(unix, 0).date_and_minute(),
            "2026-10-31 23:30"
        );
        assert_eq!(
            Civil::from_unix(unix, 9 * 3600).date_and_minute(),
            "2026-11-01 08:30"
        );
        assert_eq!(
            Civil::from_unix(unix, -10 * 3600).date_and_minute(),
            "2026-10-31 13:30"
        );
    }

    #[test]
    fn leap_days_and_times_before_1970_are_right() {
        // 2024-02-29 12:00:00 UTC.
        assert_eq!(Civil::from_unix(1_709_208_000, 0).date(), "2024-02-29");
        assert_eq!(
            Civil::from_unix(1_709_208_000 + 86_400, 0).date(),
            "2024-03-01"
        );
        // 1969-12-31 23:59:59.
        let before = Civil::from_unix(-1, 0);
        assert_eq!(
            (before.date(), before.hour, before.second),
            ("1969-12-31".into(), 23, 59)
        );
        // 2000-03-01 00:00:00 (after a century leap day).
        assert_eq!(Civil::from_unix(951_868_800, 0).date(), "2000-03-01");
    }
}
