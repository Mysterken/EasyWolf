use super::*;
use pretty_assertions::assert_eq;
use wolf_host::sideload::read_zip_directory;
use wolf_host::sideload::test_support::zip;

fn many_entries(count: usize) -> Vec<u8> {
    let names: Vec<String> = (0..count)
        .map(|n| format!("Data/CharaChip/a-rather-long-character-sheet-name-{n:05}.png"))
        .collect();
    let entries: Vec<(&[u8], &[u8], bool)> = names
        .iter()
        .map(|name| (name.as_bytes(), b"x".as_slice(), false))
        .collect();
    zip(&entries)
}

#[test]
fn the_tail_is_the_last_64_kib() {
    assert_eq!(tail_range(1_000_000), Some((934_464, 999_999)));
    assert_eq!(tail_range(100), Some((0, 99)));
    assert_eq!(tail_range(0), None);
    assert_eq!(range_header(10, 20), "bytes=10-20");
}

#[test]
fn a_small_archive_lists_from_its_tail_alone() {
    let bytes = many_entries(3);
    let total = bytes.len() as u64;
    let (start, _) = tail_range(total).unwrap();
    let plan = plan_directory(&bytes[usize::try_from(start).unwrap()..], total).unwrap();
    assert_eq!(
        plan,
        DirectoryPlan::Listed(
            read_zip_directory(&bytes).unwrap(),
            wolf_host::sideload::locate_zip_directory(&bytes)
                .unwrap()
                .offset
        )
    );
}

#[test]
fn a_directory_longer_than_the_tail_is_fetched_whole() {
    let bytes = many_entries(2000);
    let total = bytes.len() as u64;
    let (start, _) = tail_range(total).unwrap();
    let plan = plan_directory(&bytes[usize::try_from(start).unwrap()..], total).unwrap();
    let DirectoryPlan::Fetch { start, end, count } = plan else {
        panic!("the directory fits in the tail: {plan:?}");
    };
    assert_eq!(count, 2000);
    let directory = &bytes[usize::try_from(start).unwrap()..=usize::try_from(end).unwrap()];
    assert_eq!(
        wolf_host::sideload::parse_zip_directory(directory, count).unwrap(),
        read_zip_directory(&bytes).unwrap()
    );
}

#[test]
fn a_tail_without_an_end_record_is_refused() {
    assert!(plan_directory(&[0; 100], 100).is_err());
}

#[test]
fn tier_one_is_the_core_data_files_the_archive_has() {
    let bytes = zip(&[
        (b"Data/BasicData/Game.dat", b"g", true),
        (b"Data/BasicData/SysDataBase.project", b"p", true),
        (b"Data/BasicData/SysDataBase.dat", b"s", true),
        (b"Data/BasicData/CommonEvent.dat", b"c", true),
        (b"Data/BasicData/TileSetData.dat", b"t", true),
        (b"Data/BasicData/DataBase.project", b"dp", true),
        (b"Data/BasicData/DataBase.dat", b"d", true),
        (b"Data/BasicData/CDataBase.project", b"cp", true),
        (b"Data/BasicData/CDataBase.dat", b"cd", true),
        (b"Data/BasicData/MapTree.dat", b"t", true),
        (b"Data/MapData/Town.mps", b"m", true),
        (b"Data/CharaChip/hero.png", b"h", true),
    ]);
    let index = StreamingIndex::new(read_zip_directory(&bytes).unwrap(), bytes.len() as u64);
    assert_eq!(
        tier1_core_paths(&index, &ContainerRegistry::builtin()),
        [
            "BasicData/Game.dat",
            "BasicData/SysDataBase.project",
            "BasicData/SysDataBase.dat",
            "BasicData/DataBase.project",
            "BasicData/DataBase.dat",
            "BasicData/CDataBase.project",
            "BasicData/CDataBase.dat",
            "BasicData/TileSetData.dat",
            "BasicData/CommonEvent.dat",
        ]
    );
}

fn index_of_files(paths: &[&str]) -> StreamingIndex {
    let mut names = vec!["Data/BasicData/Game.dat".to_owned()];
    names.extend(paths.iter().map(|path| format!("Data/{path}")));
    let entries: Vec<(&[u8], &[u8], bool)> = names
        .iter()
        .map(|name| (name.as_bytes(), b"x".as_slice(), false))
        .collect();
    let bytes = zip(&entries);
    StreamingIndex::new(read_zip_directory(&bytes).unwrap(), bytes.len() as u64)
}

fn deps_of(maps: &[u32], sheets: &[&str]) -> SceneDependencies {
    SceneDependencies {
        transfer_map_ids: maps.to_vec(),
        character_sheets: sheets.iter().map(|&sheet| sheet.to_owned()).collect(),
        ..SceneDependencies::default()
    }
}

#[test]
fn the_prefetch_queue_is_what_the_scene_needs_and_is_not_here_yet() {
    let index = index_of_files(&[
        "MapData/SampleMapB.mps",
        "CharaChip/Hero.png",
        "CharaChip/Cat.png",
    ]);
    let vfs = StreamingVfs::new(Some(index.clone()));
    vfs.insert("CharaChip/Hero.png", vec![1]);
    let deps = deps_of(
        &[2],
        &["CharaChip/Hero.png", "CharaChip/Cat.png", "Gone.png"],
    );
    assert_eq!(
        prefetch_queue(&index, &vfs, &deps),
        ["MapData/SampleMapB.mps", "CharaChip/Cat.png"]
    );
    // The queue is claimed: a transfer right after asks for nothing new.
    assert_eq!(prefetch_queue(&index, &vfs, &deps), Vec::<String>::new());
    // A fetch that failed can be asked for again.
    vfs.release("CharaChip/Cat.png");
    assert_eq!(prefetch_queue(&index, &vfs, &deps), ["CharaChip/Cat.png"]);
}

#[test]
fn a_map_that_is_not_fetched_or_does_not_parse_adds_nothing() {
    let index = index_of_files(&["MapData/SampleMapB.mps", "CharaChip/Cat.png"]);
    let vfs = StreamingVfs::new(Some(index.clone()));
    let deps = deps_of(&[2], &[]);
    assert_eq!(
        adjacent_map_dependencies(&index, &vfs, &deps),
        SceneDependencies::default()
    );
    vfs.insert("MapData/SampleMapB.mps", b"not a map".to_vec());
    assert_eq!(
        adjacent_map_dependencies(&index, &vfs, &deps),
        SceneDependencies::default()
    );
}

#[test]
fn a_fetched_neighbour_brings_its_own_files_but_not_its_neighbours() {
    let sample = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.targets/wolf_game/Data/MapData/SampleMapB.mps");
    let Ok(bytes) = std::fs::read(&sample) else {
        eprintln!("skipped: {} not found", sample.display());
        return;
    };
    let index = index_of_files(&["MapData/SampleMapB.mps"]);
    let vfs = StreamingVfs::new(Some(index.clone()));
    vfs.insert("MapData/SampleMapB.mps", bytes);
    let adjacent = adjacent_map_dependencies(&index, &vfs, &deps_of(&[2], &[]));
    assert!(!adjacent.character_sheets.is_empty(), "{adjacent:?}");
    assert!(adjacent.transfer_map_ids.is_empty(), "{adjacent:?}");
}

#[test]
fn a_scene_is_prefetched_when_its_map_is_entered() {
    let mut trigger = PrefetchTrigger::default();
    assert!(trigger.entered(0), "the map the game boots on");
    assert!(!trigger.entered(0), "later frames on it");
    assert!(trigger.entered(3), "a transfer");
    assert!(trigger.entered(0), "and back");
    assert!(!trigger.entered(0));
}

#[test]
fn an_archive_size_from_the_page_is_a_whole_number_of_bytes() {
    assert_eq!(archive_size(1_234_567.0).unwrap(), 1_234_567);
    for bad in [0.0, -5.0, 1.5, f64::NAN, f64::INFINITY, 1e300] {
        assert!(archive_size(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_waiting_transfer_is_fetched_once_then_resumed() {
    let mut guard = TransferGuard::default();
    assert!(matches!(guard.next(None), GuardAction::Idle));
    let GuardAction::Fetch { map_id, status } = guard.next(Some(7)) else {
        panic!("a new pending transfer starts a fetch");
    };
    assert_eq!(map_id, 7);
    // The fetch is under way: nothing to do, and no second fetch.
    assert!(matches!(guard.next(Some(7)), GuardAction::Idle));
    status.set(TransferFetch::Ready);
    assert!(matches!(guard.next(Some(7)), GuardAction::Resume));
    // The host took it: the guard is ready for the next transfer.
    assert!(matches!(guard.next(None), GuardAction::Idle));
    assert!(matches!(guard.next(Some(7)), GuardAction::Fetch { .. }));
}

#[test]
fn a_failed_fetch_waits_and_is_tried_again_before_the_transfer_is_given_up() {
    let mut guard = TransferGuard::default();
    let GuardAction::Fetch { mut status, .. } = guard.next(Some(3)) else {
        panic!("fetch");
    };
    for retry in 1..=MAX_RETRIES {
        status.set(TransferFetch::Failed);
        for frame in 0..RETRY_AFTER_FRAMES {
            // The guard is asked twice in a frame that ran ticks; only
            // the frames count.
            assert!(
                matches!(guard.next(Some(3)), GuardAction::Idle),
                "retry {retry}, frame {frame}"
            );
            assert!(matches!(guard.next(Some(3)), GuardAction::Idle));
            guard.tick();
        }
        let GuardAction::Fetch {
            map_id,
            status: again,
        } = guard.next(Some(3))
        else {
            panic!("retry {retry} fetches again");
        };
        assert_eq!(map_id, 3);
        assert!(matches!(guard.next(Some(3)), GuardAction::Idle));
        status = again;
    }
    // The fourth fetch failed too: no more tries.
    status.set(TransferFetch::Failed);
    assert!(matches!(guard.next(Some(3)), GuardAction::GiveUp));
    // Until the host drops the transfer, and a new one starts over.
    assert!(matches!(guard.next(Some(3)), GuardAction::GiveUp));
    assert!(matches!(guard.next(None), GuardAction::Idle));
    assert!(matches!(guard.next(Some(3)), GuardAction::Fetch { .. }));
}

#[test]
fn a_retry_that_works_resumes_the_transfer() {
    let mut guard = TransferGuard::default();
    let GuardAction::Fetch { status, .. } = guard.next(Some(3)) else {
        panic!("fetch");
    };
    status.set(TransferFetch::Failed);
    assert!(matches!(guard.next(Some(3)), GuardAction::Idle));
    for _ in 0..RETRY_AFTER_FRAMES {
        guard.tick();
    }
    let GuardAction::Fetch { status, .. } = guard.next(Some(3)) else {
        panic!("retry");
    };
    status.set(TransferFetch::Ready);
    assert!(matches!(guard.next(Some(3)), GuardAction::Resume));
}

#[test]
fn another_target_while_a_fetch_waits_starts_over() {
    let mut guard = TransferGuard::default();
    let GuardAction::Fetch { status, .. } = guard.next(Some(3)) else {
        panic!("fetch");
    };
    status.set(TransferFetch::Failed);
    assert!(matches!(guard.next(Some(3)), GuardAction::Idle));
    let GuardAction::Fetch { map_id, .. } = guard.next(Some(5)) else {
        panic!("fetch the new target");
    };
    assert_eq!(map_id, 5);
    // The old wait does not come due for the new target.
    for _ in 0..RETRY_AFTER_FRAMES * 2 {
        guard.tick();
    }
    assert!(matches!(guard.next(Some(5)), GuardAction::Idle));
}

#[test]
fn neighbouring_ranges_are_one_request() {
    // Three entries a few bytes apart, a fourth 40 KB on, a fifth far on.
    let ranges = [
        (0, 99),
        (110, 199),
        (200, 299),
        (40_000, 40_099),
        (900_000, 900_050),
    ];
    let merged = coalesce_ranges(&ranges);
    let spans: Vec<(u64, u64, usize)> = merged
        .iter()
        .map(|range| (range.start, range.end, range.parts.len()))
        .collect();
    assert_eq!(
        spans,
        [(0, 299, 3), (40_000, 40_099, 1), (900_000, 900_050, 1)]
    );
}

#[test]
fn a_gap_of_exactly_the_limit_still_merges() {
    let end_of_first = 99;
    let at_limit = end_of_first + 1 + COALESCE_GAP;
    let merged = coalesce_ranges(&[(0, end_of_first), (at_limit, at_limit + 9)]);
    assert_eq!(merged.len(), 1);
    let merged = coalesce_ranges(&[(0, end_of_first), (at_limit + 1, at_limit + 10)]);
    assert_eq!(merged.len(), 2);
}

#[test]
fn ranges_are_merged_in_archive_order_and_keep_their_place() {
    let merged = coalesce_ranges(&[(500, 599), (0, 99), (250, 349)]);
    assert_eq!(merged.len(), 1);
    let indices: Vec<usize> = merged[0].parts.iter().map(|part| part.index).collect();
    assert_eq!(indices, [1, 2, 0]);
    assert_eq!((merged[0].start, merged[0].end), (0, 599));
    assert!(coalesce_ranges(&[]).is_empty());
}

#[test]
fn overlapping_and_repeated_ranges_merge_too() {
    let merged = coalesce_ranges(&[(100, 300), (100, 300), (200, 250)]);
    assert_eq!(merged.len(), 1);
    assert_eq!((merged[0].start, merged[0].end), (100, 300));
    assert_eq!(merged[0].parts.len(), 3);
}

#[test]
fn a_run_of_neighbours_is_cut_at_the_size_limit() {
    // Adjacent 1 MiB entries: five of them are more than a merged request may hold.
    let mib = 1024 * 1024;
    let ranges: Vec<(u64, u64)> = (0..5).map(|n| (n * mib, (n + 1) * mib - 1)).collect();
    let merged = coalesce_ranges(&ranges);
    assert!(merged.len() >= 2, "{merged:?}");
    for range in &merged {
        assert!(range.end - range.start < MAX_MERGED_LEN + mib, "{range:?}");
    }
    assert_eq!(merged.iter().map(|m| m.parts.len()).sum::<usize>(), 5);
    // One entry longer than the limit is a request of its own.
    let merged = coalesce_ranges(&[(0, 10 * mib), (10 * mib + 1, 10 * mib + 9)]);
    assert_eq!(merged.len(), 2);
}

#[test]
fn a_merged_fetch_is_cut_apart_into_its_entries() {
    // The archive's bytes 100..=399; entries at 100..=199, 210..=299, 300..=399.
    let archive: Vec<u8> = (0..=255).cycle().take(500).collect();
    let ranges = [(300, 399), (100, 199), (210, 299)];
    let merged = coalesce_ranges(&ranges);
    assert_eq!(merged.len(), 1);
    let fetched = archive[100..=399].to_vec();
    let mut parts = merged[0].parts_of(fetched);
    parts.sort_by_key(|&(index, _)| index);
    for ((index, bytes), (start, end)) in parts.into_iter().zip(ranges) {
        let expected = &archive[usize::try_from(start).unwrap()..=usize::try_from(end).unwrap()];
        assert_eq!(bytes.as_deref(), Some(expected), "range {index}");
    }
}

#[test]
fn a_single_range_is_returned_as_fetched() {
    let merged = coalesce_ranges(&[(10, 12)]);
    assert_eq!(
        merged[0].parts_of(vec![1, 2, 3]),
        [(0, Some(vec![1, 2, 3]))]
    );
}

#[test]
fn a_part_cut_short_by_the_server_keeps_what_came_and_a_missing_one_has_none() {
    // The server clamped the range at the archive's end: 150 of 200 bytes came.
    let merged = coalesce_ranges(&[(0, 99), (100, 199)]);
    let bytes: Vec<u8> = (0..150u8).collect();
    let parts = merged[0].parts_of(bytes.clone());
    assert_eq!(parts[0].1.as_deref(), Some(&bytes[..100]));
    assert_eq!(parts[1].1.as_deref(), Some(&bytes[100..]));
    // Nothing of the second came.
    let parts = merged[0].parts_of(bytes[..100].to_vec());
    assert_eq!(parts[1], (1, None));
}

#[test]
fn the_saturator_waits_for_idle_time_a_good_connection_and_the_player() {
    let step = |cached, connection_ok, in_flight, urgent, idle| {
        saturator_step(cached, 10, connection_ok, in_flight, urgent, idle)
    };
    assert_eq!(step(3, true, false, 0, 12.0), SaturatorStep::Fetch);
    assert_eq!(step(3, true, false, 0, 40.0), SaturatorStep::Fetch);
    // Less than 5 ms of idle time left: yield.
    assert_eq!(step(3, true, false, 0, 4.9), SaturatorStep::Yield);
    assert_eq!(step(3, true, false, 0, 5.0), SaturatorStep::Fetch);
    // A batch of its own, or a fetch the player waits for, has the network.
    assert_eq!(step(3, true, true, 0, 40.0), SaturatorStep::Yield);
    assert_eq!(step(3, true, false, 1, 40.0), SaturatorStep::Yield);
    // A connection to spare nothing on.
    assert_eq!(step(3, false, false, 0, 40.0), SaturatorStep::Pause);
    // Everything stored: nothing more, whatever else.
    assert_eq!(step(10, false, true, 2, 0.0), SaturatorStep::Done);
    assert_eq!(
        saturator_step(0, 0, true, false, 0, 0.0),
        SaturatorStep::Done
    );
}

#[test]
fn a_callback_the_browser_forced_is_owed_a_batch() {
    assert_eq!(usable_idle_ms(0.0, true), IDLE_MIN_MS);
    assert_eq!(usable_idle_ms(30.0, true), 30.0);
    assert_eq!(usable_idle_ms(0.5, false), 0.5);
    assert_eq!(
        saturator_step(1, 10, true, false, 0, usable_idle_ms(0.0, true)),
        SaturatorStep::Fetch
    );
}

#[test]
fn the_budget_starts_at_half_a_megabyte() {
    assert_eq!(ByteBudget::new().bytes(), 512 * 1024);
    assert_eq!(ByteBudget::default(), ByteBudget::new());
}

#[test]
fn a_fast_batch_grows_the_budget_up_to_the_ceiling() {
    let mut budget = ByteBudget::new();
    budget = budget.after_batch(40.0);
    assert_eq!(budget.bytes(), 1024 * 1024);
    budget = budget.after_batch(0.0);
    assert_eq!(budget.bytes(), 1536 * 1024);
    for _ in 0..10 {
        budget = budget.after_batch(199.9);
    }
    assert_eq!(budget.bytes(), BUDGET_CEILING);
    assert_eq!(BUDGET_CEILING, 4 * 1024 * 1024);
}

#[test]
fn a_slow_batch_halves_the_budget_down_to_the_floor() {
    let mut budget = ByteBudget(BUDGET_CEILING);
    budget = budget.after_batch(750.1);
    assert_eq!(budget.bytes(), 2048 * 1024);
    budget = budget.after_batch(5000.0);
    assert_eq!(budget.bytes(), 1024 * 1024);
    budget = budget.after_batch(f64::INFINITY);
    assert_eq!(budget.bytes(), 512 * 1024);
    budget = budget.after_batch(f64::INFINITY);
    assert_eq!(budget.bytes(), BUDGET_FLOOR);
    assert_eq!(budget.after_batch(1000.0).bytes(), BUDGET_FLOOR);
}

#[test]
fn a_batch_between_the_limits_keeps_the_budget() {
    let budget = ByteBudget::new();
    for elapsed in [200.0, 400.0, 750.0] {
        assert_eq!(budget.after_batch(elapsed), budget, "{elapsed} ms");
    }
}

#[test]
fn a_turbo_budget_is_the_ceiling_whatever_the_batches_took() {
    assert_eq!(ByteBudget::turbo().bytes(), BUDGET_CEILING);
    assert_eq!(ByteBudget::turbo().after_batch(0.0), ByteBudget::turbo());
}

#[test]
fn a_saturator_that_has_not_fetched_for_300_ms_is_starved() {
    assert!(!is_starved(1_000.0, 1_000.0));
    assert!(!is_starved(1_300.0, 1_000.0));
    assert!(is_starved(1_300.1, 1_000.0));
}

#[test]
fn a_starved_or_turbo_saturator_counts_on_the_minimum_idle_time() {
    // Frames that leave 3 ms between them never reach `IDLE_MIN_MS`.
    assert_eq!(idle_for_step(3.0, false, false, false), 3.0);
    assert_eq!(idle_for_step(3.0, false, true, false), IDLE_MIN_MS);
    assert_eq!(idle_for_step(3.0, false, false, true), IDLE_MIN_MS);
    // More idle time than the minimum is kept.
    assert_eq!(idle_for_step(30.0, false, true, true), 30.0);
    assert_eq!(idle_for_step(0.0, true, false, false), IDLE_MIN_MS);
    assert_eq!(
        saturator_step(
            1,
            10,
            true,
            false,
            0,
            idle_for_step(3.0, false, true, false)
        ),
        SaturatorStep::Fetch
    );
}

#[test]
fn the_next_batch_follows_at_once_unless_the_player_waits_for_the_network() {
    assert_eq!(continuation_delay_ms(0, false), 16);
    assert_eq!(continuation_delay_ms(0, true), 0);
    assert_eq!(continuation_delay_ms(1, false), BUSY_RECHECK_MS);
    assert_eq!(continuation_delay_ms(2, true), BUSY_RECHECK_MS);
}

#[test]
fn a_budget_batch_of_neighbours_is_one_range_request() {
    // 100 stored files of 10 KiB in the archive's order.
    let names: Vec<String> = (0..100).map(|n| format!("Data/SE/s{n:03}.ogg")).collect();
    let payload = vec![7u8; 10 * 1024];
    let mut entries: Vec<(&[u8], &[u8], bool)> = vec![(b"Data/BasicData/Game.dat", b"game", false)];
    entries.extend(
        names
            .iter()
            .map(|n| (n.as_bytes(), payload.as_slice(), false)),
    );
    let bytes = zip(&entries);
    let index = StreamingIndex::new(read_zip_directory(&bytes).unwrap(), bytes.len() as u64);
    let vfs = StreamingVfs::new(Some(index.clone()));
    let order = index.paths_by_offset();

    let batch = vfs.claim_missing_within(&index, order.iter().copied(), BUDGET_START);
    // Game.dat and 52 files of 10 KiB: the 52nd of them reaches 512 KiB.
    assert_eq!(batch.len(), 53);
    let ranges: Vec<(u64, u64)> = batch
        .iter()
        .map(|path| index.range_for(path).unwrap())
        .collect();
    assert_eq!(coalesce_ranges(&ranges).len(), 1);
    // The next batch carries on where the first stopped.
    let next = vfs.claim_missing_within(&index, order.iter().copied(), BUDGET_START);
    assert_eq!(next.first().map(String::as_str), order.get(53).copied());
}

#[test]
fn data_saver_offline_and_slow_connections_pause_the_saturator() {
    assert!(connection_allows_saturation(true, false, Some("4g")));
    assert!(connection_allows_saturation(true, false, None));
    assert!(!connection_allows_saturation(true, true, Some("4g")));
    assert!(!connection_allows_saturation(false, false, Some("4g")));
    for slow in ["slow-2g", "2g", "3g"] {
        assert!(
            !connection_allows_saturation(true, false, Some(slow)),
            "{slow}"
        );
    }
}

#[test]
fn urgent_fetches_are_counted_until_they_end() {
    let urgent = UrgentFetches::default();
    assert_eq!(urgent.count(), 0);
    let first = urgent.begin();
    let second = urgent.begin();
    assert_eq!(urgent.count(), 2);
    drop(first);
    assert_eq!(urgent.count(), 1);
    drop(second);
    assert_eq!(urgent.count(), 0);
}

#[test]
fn the_stored_size_is_keyed_by_the_archives_url() {
    assert_eq!(
        size_key("https://cdn.example.com/game.zip"),
        "easywolf:size:https://cdn.example.com/game.zip"
    );
    assert_eq!(parse_stored_size("7142197"), Some(7_142_197));
    assert_eq!(parse_stored_size(" 12\n"), Some(12));
    for bad in ["", "0", "-5", "1.5", "lots", "1e3"] {
        assert_eq!(parse_stored_size(bad), None, "{bad:?}");
    }
}

#[test]
fn tier_one_skips_core_files_an_archive_lacks() {
    let bytes = zip(&[
        (b"Data/BasicData/Game.dat", b"g", true),
        (b"Data/MapData/Town.mps", b"m", true),
    ]);
    let index = StreamingIndex::new(read_zip_directory(&bytes).unwrap(), bytes.len() as u64);
    assert_eq!(
        tier1_core_paths(&index, &ContainerRegistry::builtin()),
        ["BasicData/Game.dat"]
    );
}

#[test]
fn what_the_engine_asked_for_is_fetched_once() {
    let index = index_of_files(&["CharaChip/Late.png", "BGM/Late.mid"]);
    let vfs = StreamingVfs::new(Some(index));
    assert_eq!(vfs.read("CharaChip/Late.png"), None);
    assert_eq!(vfs.read("BGM/Late.mid"), None);
    assert_eq!(vfs.read("BGM/Absent.mid"), None);
    let mut queue = demanded_queue(&vfs);
    queue.sort();
    assert_eq!(queue, ["BGM/Late.mid", "CharaChip/Late.png"]);
    // The engine asks again every frame while the files download.
    assert_eq!(vfs.read("CharaChip/Late.png"), None);
    assert_eq!(demanded_queue(&vfs), Vec::<String>::new());
    // A fetch that failed and gave its claim up is tried again.
    vfs.release("CharaChip/Late.png");
    assert_eq!(vfs.read("CharaChip/Late.png"), None);
    assert_eq!(demanded_queue(&vfs), ["CharaChip/Late.png"]);
}

#[test]
fn a_file_fetched_meanwhile_is_not_fetched_again() {
    let index = index_of_files(&["CharaChip/Late.png"]);
    let vfs = StreamingVfs::new(Some(index));
    assert_eq!(vfs.read("CharaChip/Late.png"), None);
    vfs.insert("CharaChip/Late.png", b"png".to_vec());
    assert_eq!(demanded_queue(&vfs), Vec::<String>::new());
}

#[test]
fn looking_ahead_does_not_ask_for_the_next_maps() {
    let index = index_of_files(&["MapData/Map002.mps"]);
    let vfs = StreamingVfs::new(Some(index.clone()));
    let _ = adjacent_map_dependencies(&index, &vfs, &deps_of(&[2], &[]));
    let _ = prefetch_queue(&index, &vfs, &deps_of(&[2], &["CharaChip/Late.png"]));
    assert_eq!(vfs.take_demanded(), Vec::<String>::new());
}

#[test]
fn a_failed_fetch_is_tried_again_after_the_wait_up_to_three_times() {
    let mut backoff = FetchBackoff::default();
    for retry in 1..=MAX_RETRIES {
        assert_eq!(
            backoff.failed("CharaChip/Late.png"),
            Verdict::RetryIn(RETRY_AFTER_FRAMES),
            "failure {retry}"
        );
        // Nothing is released while the wait runs.
        for _ in 0..RETRY_AFTER_FRAMES - 1 {
            assert_eq!(backoff.tick(), Vec::<String>::new());
        }
        assert_eq!(backoff.tick(), ["CharaChip/Late.png"]);
        assert_eq!(backoff.tick(), Vec::<String>::new());
    }
    // The fourth failure is the last: no more tries.
    assert_eq!(backoff.failed("CharaChip/Late.png"), Verdict::GiveUp);
    for _ in 0..RETRY_AFTER_FRAMES * 2 {
        assert_eq!(backoff.tick(), Vec::<String>::new());
    }
}

#[test]
fn each_file_waits_and_counts_on_its_own() {
    let mut backoff = FetchBackoff::default();
    assert_eq!(
        backoff.failed("A.png"),
        Verdict::RetryIn(RETRY_AFTER_FRAMES)
    );
    for _ in 0..10 {
        backoff.tick();
    }
    assert_eq!(
        backoff.failed("B.png"),
        Verdict::RetryIn(RETRY_AFTER_FRAMES)
    );
    let mut released = Vec::new();
    for _ in 0..RETRY_AFTER_FRAMES {
        released.extend(backoff.tick().into_iter().map(|path| (path, 0)));
    }
    assert_eq!(released.len(), 2);
    assert_eq!(released[0].0, "A.png");
    assert_eq!(released[1].0, "B.png");
}

#[test]
fn a_fetch_that_works_forgets_the_failures() {
    let mut backoff = FetchBackoff::default();
    for _ in 0..MAX_RETRIES {
        backoff.failed("A.png");
        for _ in 0..RETRY_AFTER_FRAMES {
            backoff.tick();
        }
    }
    backoff.succeeded("A.png");
    assert_eq!(
        backoff.failed("A.png"),
        Verdict::RetryIn(RETRY_AFTER_FRAMES)
    );
}

#[test]
fn cache_names_carry_the_archive_and_its_size() {
    assert_eq!(
        cache_slug("/games/Sample Game.zip"),
        "games-sample-game-zip"
    );
    assert_eq!(
        cache_slug("https://cdn.example.com/a/b.zip?v=3"),
        "https-cdn-example-com-a-b-zip-v-3"
    );
    assert_eq!(
        cache_name("/game.zip", 7_142_197),
        "easywolf:game-zip.7142197:v1"
    );
}

#[test]
fn a_cache_of_another_size_of_the_same_archive_is_stale() {
    let current = cache_name("/game.zip", 200);
    assert!(is_stale_cache(
        &cache_name("/game.zip", 100),
        "/game.zip",
        &current
    ));
    assert!(!is_stale_cache(&current, "/game.zip", &current));
    // Another archive's cache is not ours to delete, even when its slug
    // starts with ours, nor is a page's own cache.
    assert!(!is_stale_cache(
        &cache_name("/game.zip.bak", 100),
        "/game.zip",
        &current
    ));
    assert!(!is_stale_cache("workbox-precache", "/game.zip", &current));
}

#[test]
fn entries_are_keyed_by_their_encoded_path() {
    assert_eq!(
        entry_key("CharaChip/Hero.png"),
        "https://easywolf.invalid/data/CharaChip/Hero.png"
    );
    // `?` and `#` would cut a URL; spaces and Japanese names are encoded.
    assert_eq!(
        entry_key("Picture/a b#1?.png"),
        "https://easywolf.invalid/data/Picture/a%20b%231%3F.png"
    );
    assert_eq!(
        entry_key("BGM/曲.ogg"),
        "https://easywolf.invalid/data/BGM/%E6%9B%B2.ogg"
    );
    assert_eq!(index_key(5), "https://easywolf.invalid/index/5");
}

#[test]
fn a_stored_index_gives_the_entries_back_without_the_network() {
    let bytes = many_entries(3);
    let total = bytes.len() as u64;
    let (start, _) = tail_range(total).unwrap();
    let tail = &bytes[usize::try_from(start).unwrap()..];
    let expected = read_zip_directory(&bytes).unwrap();
    let (entries, directory_start) = read_index_blob(&index_blob(tail, &[]), total).unwrap();
    assert_eq!(entries, expected);
    assert!(directory_start > 0);
}

#[test]
fn a_stored_index_keeps_a_directory_longer_than_the_tail() {
    let bytes = many_entries(1500);
    let total = bytes.len() as u64;
    let (start, end) = tail_range(total).unwrap();
    let tail = &bytes[usize::try_from(start).unwrap()..];
    let DirectoryPlan::Fetch {
        start: from,
        end: to,
        ..
    } = plan_directory(tail, total).unwrap()
    else {
        panic!("the directory should not fit the tail");
    };
    let _ = end;
    let directory = &bytes[usize::try_from(from).unwrap()..=usize::try_from(to).unwrap()];
    let (entries, directory_start) = read_index_blob(&index_blob(tail, directory), total).unwrap();
    assert_eq!(entries, read_zip_directory(&bytes).unwrap());
    assert_eq!(directory_start, from);
    // Without the directory the blob is not enough.
    assert!(read_index_blob(&index_blob(tail, &[]), total).is_err());
}

#[test]
fn a_stored_index_of_another_archive_or_damaged_is_refused() {
    let bytes = many_entries(3);
    let total = bytes.len() as u64;
    let (start, _) = tail_range(total).unwrap();
    let tail = &bytes[usize::try_from(start).unwrap()..];
    let blob = index_blob(tail, &[]);
    assert!(read_index_blob(&blob, total + 1000).is_err());
    assert!(read_index_blob(&blob[..4], total).is_err());
    assert!(read_index_blob(&[], total).is_err());
    let mut long_tail = blob.clone();
    long_tail[..8].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(read_index_blob(&long_tail, total).is_err());
}

#[test]
fn cached_bytes_are_used_only_when_they_are_the_whole_entry() {
    let bytes = zip(&[(b"Data/BasicData/Game.dat", b"game-bytes", true)]);
    let entries = read_zip_directory(&bytes).unwrap();
    assert!(is_whole(&entries[0], b"game-bytes"));
    assert!(!is_whole(&entries[0], b"game-byte"));
    assert!(!is_whole(&entries[0], b""));
}
