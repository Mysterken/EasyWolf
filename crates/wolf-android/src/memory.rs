// crates/wolf-android/src/memory.rs
//! How much memory the engine may use for decoded pictures on this device.
//!
//! The host keeps every picture a game shows decoded (4 bytes a pixel; `v300_utf8`'s 1379
//! pictures are 2.3 GiB) unless it is given a byte budget
//! ([`wolf_host::EngineHost::set_texture_budget`]). The budget here is a share of the device's RAM
//! (`MemTotal` of `/proc/meminfo`, read in Rust, no JNI): a sixteenth, never under 96 MiB and
//! never over 384 MiB.
//!
//! - The floor holds what a typical scene needs to stay smooth: the pictures on screen are never
//!   dropped, and the measured sets of the reference games are a few MiB at their titles and first
//!   maps (`v300_utf8`: 5 MiB) up to 150 MiB for all of a v2.x Wolf game's pictures.
//! - The share keeps the cache a small part of what Android lets the app have before it kills it
//!   in the background: 4 GiB of RAM gives 256 MiB, 6 GiB gives 384 MiB.
//! - The ceiling stops a large phone from caching what it cannot use: more than 384 MiB of
//!   pictures is the whole of any game measured, and Android counts every byte against the app.

/// A device's RAM is divided by this for the budget.
pub const RAM_SHARE_DIVISOR: u64 = 16;
/// The least budget: 96 MiB.
pub const MIN_BUDGET: usize = 96 * 1024 * 1024;
/// The most budget: 384 MiB.
pub const MAX_BUDGET: usize = 384 * 1024 * 1024;

/// `MemTotal` in bytes from the text of `/proc/meminfo`.
pub fn parse_mem_total(meminfo: &str) -> Option<u64> {
    let line = meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?;
    let kib: u64 = line.split_whitespace().next()?.parse().ok()?;
    kib.checked_mul(1024)
}

/// The device's RAM in bytes, as the kernel reports it; `None` where `/proc/meminfo` is not
/// readable.
pub fn mem_total() -> Option<u64> {
    parse_mem_total(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

/// The picture budget for a device with `mem_total` bytes of RAM; the floor when the RAM is
/// unknown (the device may be small).
pub fn texture_budget_for(mem_total: Option<u64>) -> usize {
    let share = mem_total.map_or(0, |total| total / RAM_SHARE_DIVISOR);
    usize::try_from(share)
        .unwrap_or(usize::MAX)
        .clamp(MIN_BUDGET, MAX_BUDGET)
}

/// The picture budget of this device.
pub fn texture_budget() -> usize {
    texture_budget_for(mem_total())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const GIB: u64 = 1024 * 1024 * 1024;
    const MIB: usize = 1024 * 1024;

    #[test]
    fn mem_total_is_read_from_the_meminfo_text() {
        let meminfo = "MemTotal:       11669884 kB\nMemFree:         228832 kB\n";
        assert_eq!(parse_mem_total(meminfo), Some(11_669_884 * 1024));
        assert_eq!(parse_mem_total("MemFree: 1 kB\n"), None);
        assert_eq!(parse_mem_total("MemTotal: lots kB\n"), None);
        assert_eq!(parse_mem_total(""), None);
    }

    #[test]
    fn the_budget_is_a_sixteenth_of_the_ram_between_the_floor_and_the_ceiling() {
        assert_eq!(texture_budget_for(Some(4 * GIB)), 256 * MIB);
        assert_eq!(texture_budget_for(Some(5 * GIB)), 320 * MIB);
        assert_eq!(texture_budget_for(Some(6 * GIB)), 384 * MIB);
        assert_eq!(texture_budget_for(Some(16 * GIB)), 384 * MIB);
        assert_eq!(texture_budget_for(Some(GIB)), 96 * MIB);
        assert_eq!(texture_budget_for(Some(0)), 96 * MIB);
    }

    #[test]
    fn an_unknown_ram_gets_the_floor() {
        assert_eq!(texture_budget_for(None), MIN_BUDGET);
    }

    #[test]
    fn this_device_has_a_budget_within_the_limits() {
        let budget = texture_budget();
        assert!((MIN_BUDGET..=MAX_BUDGET).contains(&budget));
    }
}
