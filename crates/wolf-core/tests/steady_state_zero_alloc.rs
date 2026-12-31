//! A gameplay tick with nothing starting (no transfer, no dialog, no new event) takes no heap
//! allocation once the runner has settled: what a tick needs for its characters, their tiles, the
//! parallel pages and the map snapshot lives in buffers the runner keeps.
//!
//! This binary swaps in a counting global allocator, so it holds only these tests. The count is
//! taken for the test's own thread only (the harness's other threads allocate while it runs).

#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use wolf_core::variables::EventScope;
use wolf_core::{
    CommonEvents, EventRunner, InputSnapshot, MapCollision, MouseState, Player, StepUnit,
};
use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
use wolf_parsers::{
    CommonEvent, CommonEventReturnValue, EventCommand, WolfMap, WolfString, WolfTileSet,
};

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    /// Heap allocations (`alloc`, `alloc_zeroed` and every `realloc`) made while this thread
    /// counts. Per thread, so a test counting on another thread cannot disturb this one.
    static ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
}

fn note_allocation() {
    // `try_with`: the thread-local may be gone while a thread exits.
    let _ = COUNTING.try_with(|counting| {
        if counting.get() {
            let _ = ALLOC_COUNT.try_with(|count| {
                count.set(count.get() + 1);
            });
        }
    });
}

struct Counting;

// SAFETY: every call forwards unchanged to `System`, which upholds the `GlobalAlloc` contract; the
// counter is only bookkeeping and never allocates.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note_allocation();
        // SAFETY: `layout` is the caller's, passed on as it came.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note_allocation();
        // SAFETY: as `alloc`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` and `layout` are the pair the caller got from this allocator.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note_allocation();
        // SAFETY: the arguments are the caller's, passed on as they came.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Heap allocations `work` makes on this thread.
fn allocations_in<R>(work: impl FnOnce() -> R) -> (R, usize) {
    COUNTING.with(|counting| counting.set(true));
    let start = ALLOC_COUNT.with(Cell::get);
    let result = work();
    let allocs = ALLOC_COUNT.with(Cell::get) - start;
    COUNTING.with(|counting| counting.set(false));
    (result, allocs)
}

/// Passability slots of the floor tileset: 32 autotile slots and 32 base tiles, all passable.
const SLOT_COUNT: usize = 64;

/// A 20 x 15 map of floor tiles, on one layer.
fn floor() -> (WolfMap, WolfTileSet) {
    let (width, height) = (20, 15);
    let map = WolfMap {
        is_utf8: true,
        version: 0x67,
        name: WolfString::default(),
        tileset_id: 0,
        width,
        height,
        layer_count: 1,
        tiles: vec![0; (width * height) as usize],
        events: Vec::new(),
        footer_byte: 0x66,
    };
    let tileset = WolfTileSet {
        name: WolfString::new("floor"),
        base_tileset_file: WolfString::default(),
        auto_tile_files: Vec::new(),
        tag_numbers: vec![0; SLOT_COUNT],
        passability_flags: vec![0; SLOT_COUNT],
        past_end_passes: false,
    };
    (map, tileset)
}

#[test]
fn the_counter_sees_an_allocation() {
    let (kept, allocs) = allocations_in(|| std::hint::black_box(vec![0_u8; 64]));
    assert_eq!(kept.len(), 64);
    assert_eq!(allocs, 1);
}

/// Event `id` at tile `(x, y)` with one page of `trigger_type` and `move_type`.
fn event(
    id: u32,
    x: i32,
    y: i32,
    trigger_type: u8,
    move_type: u8,
    commands: Vec<EventCommand>,
) -> WolfMapEvent {
    let page = WolfEventPage {
        graphic_tile_id: -1,
        graphic_name: WolfString::default(),
        direction: 2,
        frame: 1,
        opacity: 255,
        render_mode: 0,
        trigger_type,
        condition_operators: [0x20; 4],
        condition_variables: [0; 4],
        condition_values: [0; 4],
        movement_settings: [3; 3],
        move_type,
        flags: 0x23,
        route_flags: 0,
        route: Vec::new(),
        commands,
        shadow_graphic: 0,
        contact_width: 0,
        contact_height: 0,
        extra_settings: Vec::new(),
    };
    WolfMapEvent {
        id,
        name: WolfString::new("scene"),
        x,
        y,
        pages: vec![page],
    }
}

/// V[3] += 5 (command 121), the shape `vm_telemetry` uses.
fn add_to_variable() -> EventCommand {
    EventCommand {
        command_type: 121,
        int_args: vec![2_000_003, 5, 0, 0x100],
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

/// Ticks `runner` 60 times to settle, then returns the allocations of 60 more.
fn steady_allocations(
    runner: &mut EventRunner,
    player: &mut Player,
    input: &mut impl FnMut(u32) -> InputSnapshot,
    events: &[WolfMapEvent],
    collision: &MapCollision<'_>,
) -> usize {
    let mut tick = 0;
    for _ in 0..60 {
        runner.tick(player, &input(tick), events, collision);
        tick += 1;
    }
    let ((), allocs) = allocations_in(|| {
        for _ in 0..60 {
            runner.tick(player, &input(tick), events, collision);
            tick += 1;
        }
    });
    allocs
}

/// A common event running in parallel all the time (trigger 3) that adds to V[3] and ends, so it
/// starts again every tick.
fn parallel_common_event() -> CommonEvent {
    CommonEvent {
        id: 1,
        condition_flags: 3,
        condition_variable: 0,
        condition_value: 0,
        arg_num_count: 0,
        arg_str_count: 0,
        name: WolfString::new("Always"),
        commands: vec![add_to_variable()],
        description: WolfString::default(),
        memo: WolfString::default(),
        arg_names: Vec::new(),
        spec_modes: Vec::new(),
        manual_option_strings: Vec::new(),
        manual_option_values: Vec::new(),
        arg_num_default_values: vec![0, 1, 2, 3, 4],
        color: 0,
        cself_names: Vec::new(),
        return_var_name: WolfString::default(),
        return_value: Some(CommonEventReturnValue {
            label: WolfString::default(),
            cself_index: u32::MAX,
        }),
    }
}

/// The scene of every test: a wandering NPC, a parallel map event doing arithmetic, a confirm-key
/// NPC, and a parallel common event, on a floor map, with the hero walking right
/// against the map's edge while the pointer moves, a key is held and the confirm key is tapped.
fn assert_steady_ticks_allocate_nothing(step_unit: StepUnit) {
    let (map, tileset) = floor();
    let collision = MapCollision::new(&map, &tileset);
    let events = vec![
        event(1, 3, 3, 0, 2, Vec::new()),
        event(2, 8, 2, 2, 0, vec![add_to_variable()]),
        event(3, 12, 9, 0, 0, Vec::new()),
    ];

    let mut runner = EventRunner::new();
    runner.step_unit = step_unit;
    runner.hero_full_hitbox = true;
    runner.world.common_events = CommonEvents::new(&[parallel_common_event()]);
    runner.reset_actors(&events);
    let mut player = Player::new(5, 5);
    let mut input = |tick: u32| InputSnapshot {
        right: true,
        run: true,
        action: tick % 7 < 2,
        mouse: MouseState {
            x: i32::try_from(tick % 320).unwrap(),
            y: i32::try_from(tick % 240).unwrap(),
            ..MouseState::NONE
        },
        ..InputSnapshot::default()
    };

    let allocs = steady_allocations(&mut runner, &mut player, &mut input, &events, &collision);

    // The scene did run: the hero walked and both parallel processes did their arithmetic.
    let counted = |event_id| {
        let scope = EventScope {
            map_id: runner.map_id,
            event_id,
        };
        runner.world.variables.get_int(scope, 2_000_003)
    };
    // Both parallel processes added 5 to V[3] on each of the 120 ticks.
    assert_eq!(counted(2), 5 * 2 * 120);
    assert_eq!(counted(wolf_core::NO_MAP_EVENT), 5 * 2 * 120);
    assert!(player.tile_x > 5, "the hero walked");

    assert_eq!(
        allocs, 0,
        "Steady-state gameplay tick must perform 0 heap allocations, got {allocs}"
    );
}

#[test]
fn steady_state_tick_makes_no_heap_allocation() {
    assert_steady_ticks_allocate_nothing(StepUnit::Whole);
}

#[test]
fn steady_state_tick_makes_no_heap_allocation_in_half_tile_steps() {
    assert_steady_ticks_allocate_nothing(StepUnit::Half);
}
