//! How far this computer's local time is from UTC, for the dates of saves. The system is asked
//! about the moment in question, so summer time is that of the date and not of today.

/// How far local time is from UTC at `unix` (seconds since 1970), in seconds east; 0 where the
/// system cannot say.
pub(crate) fn local_utc_offset(unix: i64) -> i32 {
    system::offset(unix).unwrap_or(0)
}

/// [`local_utc_offset`] of the present.
pub(crate) fn local_utc_offset_now() -> i32 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        });
    local_utc_offset(now)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod system {
    /// The offset `localtime_r` gives for `unix`, in the zone of `TZ` or the computer's.
    #[allow(unsafe_code)]
    pub(super) fn offset(unix: i64) -> Option<i32> {
        let time = libc::time_t::try_from(unix).ok()?;
        // SAFETY: `tm` is plain data, for which all zeros is a value.
        let mut local: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: both pointers are to live values of the types the call takes, and it keeps
        // neither.
        let filled = unsafe { !libc::localtime_r(&raw const time, &raw mut local).is_null() };
        if !filled {
            return None;
        }
        i32::try_from(local.tm_gmtoff).ok()
    }
}

#[cfg(target_os = "windows")]
mod system {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{
        DYNAMIC_TIME_ZONE_INFORMATION, FileTimeToSystemTime, SystemTimeToFileTime,
        SystemTimeToTzSpecificLocalTimeEx,
    };

    /// Seconds from 1601, where Windows counts from, to 1970.
    const EPOCH: i64 = 11_644_473_600;
    /// `FILETIME` counts in 100 nanoseconds.
    const TICKS: i64 = 10_000_000;

    pub(super) fn offset(unix: i64) -> Option<i32> {
        offset_in(None, unix)
    }

    /// The offset at `unix` in `zone`, or in the computer's zone, by that year's rules.
    #[allow(unsafe_code)]
    pub(super) fn offset_in(
        zone: Option<&DYNAMIC_TIME_ZONE_INFORMATION>,
        unix: i64,
    ) -> Option<i32> {
        let ticks = unix.checked_add(EPOCH)?.checked_mul(TICKS)?;
        let time = u64::try_from(ticks).ok()?.to_le_bytes();
        let (low, high) = time.split_at(4);
        let time = FILETIME {
            dwLowDateTime: u32::from_le_bytes(low.try_into().ok()?),
            dwHighDateTime: u32::from_le_bytes(high.try_into().ok()?),
        };
        let mut utc = SYSTEMTIME::default();
        let mut local = SYSTEMTIME::default();
        let mut local_time = FILETIME::default();
        let zone = zone.map_or(std::ptr::null(), std::ptr::from_ref);
        // SAFETY: every pointer is to a live value of the type the call takes (the zone may be
        // null, for the computer's own), and none is kept.
        let converted = unsafe {
            FileTimeToSystemTime(&raw const time, &raw mut utc) != 0
                && SystemTimeToTzSpecificLocalTimeEx(zone, &raw const utc, &raw mut local) != 0
                && SystemTimeToFileTime(&raw const local, &raw mut local_time) != 0
        };
        if !converted {
            return None;
        }
        let local_ticks =
            u64::from(local_time.dwHighDateTime) << 32 | u64::from(local_time.dwLowDateTime);
        i32::try_from((i64::try_from(local_ticks).ok()? - ticks) / TICKS).ok()
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
mod system {
    pub(super) fn offset(_: i64) -> Option<i32> {
        None
    }
}

#[cfg(all(
    test,
    any(target_os = "windows", target_os = "linux", target_os = "macos")
))]
mod tests {
    use pretty_assertions::assert_eq;

    const HOUR: i32 = 3600;
    /// Noon UTC of 15 January and 15 July, in 2026 and 1965.
    const WINTER: i64 = 1_768_478_400;
    const SUMMER: i64 = 1_784_116_800;
    const WINTER_1965: i64 = -156_340_800;
    /// 2026-03-29 01:00 UTC, when summer time begins in the European Union.
    const SPRING_FORWARD: i64 = 1_774_746_000;

    /// A zone with summer time (central Europe): each date has its own season's offset.
    fn assert_central_europe(offset: impl Fn(i64) -> Option<i32>) {
        assert_eq!(offset(WINTER), Some(HOUR));
        assert_eq!(offset(SUMMER), Some(2 * HOUR));
        assert_eq!(offset(WINTER_1965), Some(HOUR), "before 1970");
        assert_eq!(offset(SPRING_FORWARD - 1), Some(HOUR));
        assert_eq!(offset(SPRING_FORWARD), Some(2 * HOUR));
    }

    /// A zone half an hour off the others (India).
    fn assert_india(offset: impl Fn(i64) -> Option<i32>) {
        for at in [WINTER, SUMMER, WINTER_1965] {
            assert_eq!(offset(at), Some(5 * HOUR + HOUR / 2), "at {at}");
        }
    }

    #[cfg(target_os = "windows")]
    mod windows {
        use super::super::system::offset_in;
        use super::*;
        use pretty_assertions::assert_eq;
        use windows_sys::Win32::System::Time::{
            DYNAMIC_TIME_ZONE_INFORMATION, EnumDynamicTimeZoneInformation,
        };

        /// The system's zone of this key name, whatever zone the computer is set to.
        #[allow(unsafe_code)]
        fn zone(key: &str) -> DYNAMIC_TIME_ZONE_INFORMATION {
            for index in 0.. {
                let mut zone = DYNAMIC_TIME_ZONE_INFORMATION::default();
                // SAFETY: the pointer is to a live value of the type the call fills.
                let status = unsafe { EnumDynamicTimeZoneInformation(index, &raw mut zone) };
                assert_eq!(status, 0, "no time zone {key}");
                let end = zone.TimeZoneKeyName.iter().position(|&unit| unit == 0);
                let name = &zone.TimeZoneKeyName[..end.unwrap_or(zone.TimeZoneKeyName.len())];
                if String::from_utf16_lossy(name) == key {
                    return zone;
                }
            }
            unreachable!("the loop ends by returning or by the assertion")
        }

        #[test]
        fn summer_time_is_that_of_the_date_asked_about() {
            let paris = zone("Romance Standard Time");
            assert_central_europe(|at| offset_in(Some(&paris), at));
        }

        #[test]
        fn a_half_hour_zone_keeps_its_half_hour() {
            let india = zone("India Standard Time");
            assert_india(|at| offset_in(Some(&india), at));
        }
    }

    /// `localtime_r` reads the zone from `TZ` once, so each zone is asked about in a process of
    /// its own: this test binary, run again for one test. The zones are POSIX rules, which need
    /// no time zone database.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    mod unix {
        use super::super::system::offset;
        use super::*;

        const IN_ZONE: &str = "EASYWOLF_TEST_IN_ZONE";

        fn in_zone(test: &str, zone: &str, check: impl Fn()) {
            if std::env::var_os(IN_ZONE).is_some() {
                check();
                return;
            }
            let binary = std::env::current_exe().expect("the test binary");
            let name = format!("local_time::tests::unix::{test}");
            let run = std::process::Command::new(binary)
                .args([name.as_str(), "--exact"])
                .env("TZ", zone)
                .env(IN_ZONE, "1")
                .output()
                .expect("the test binary runs");
            let output = String::from_utf8_lossy(&run.stdout);
            assert!(run.status.success(), "{output}");
            assert!(output.contains("1 passed"), "{output}");
        }

        #[test]
        fn summer_time_is_that_of_the_date_asked_about() {
            let europe = "CET-1CEST,M3.5.0,M10.5.0/3";
            in_zone(
                "summer_time_is_that_of_the_date_asked_about",
                europe,
                || {
                    assert_central_europe(offset);
                },
            );
        }

        #[test]
        fn a_half_hour_zone_keeps_its_half_hour() {
            in_zone("a_half_hour_zone_keeps_its_half_hour", "INDIA-5:30", || {
                assert_india(offset);
            });
        }
    }
}
