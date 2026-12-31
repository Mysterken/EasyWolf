# Fixed Simulation Tick (60 UPS Loop)

Detailed mechanics of the 60 updates-per-second simulation loop, accumulator timing, and display synchronization.

```mermaid
flowchart TD
    START([Begin Frame / VSync]) --> SAMPLE["Sample Monotonic Clock<br/>Instant::now() / requestAnimationFrame timestamp"]
    SAMPLE --> ACCUM["Advance Timestep Scheduler<br/>Advance next_tick deadline; backlog clamped to MAX_CATCH_UP_TICKS = 5"]
    ACCUM --> CHECK{"Ticks Due &gt; 0?"}
    
    CHECK -- "Yes" --> SIM["Execute Fixed Simulation Tick (host.step)<br/>* Sync Actors & Mouse/Hero Variables<br/>* Map Events & Parallel Pages<br/>* Hero Move & Main Event<br/>* Parallel Common Events<br/>* Routes, Steer Hero & Window Presses<br/>* Picture & Screen Tone Ticks"]
    SIM --> DEC[Decrement Due Ticks]
    DEC --> CHECK
    
    CHECK -- "No" --> RENDER["Composite Frame Scene (host.render)<br/>7-Layer Picture Stack & Tilemaps"]
    RENDER --> PRESENT["Present to Display Surface (presenter.present)"]
    PRESENT --> END([Wait for Next Frame / VSync])
```

> [!IMPORTANT]
> **Spiral-of-Death Prevention Invariant:** If simulation time lags behind real time (e.g., sudden background system stalls or CPU spikes), the catch-up backlog is strictly clamped to `MAX_CATCH_UP_TICKS = 5` ($83.33\text{ ms}$). Excess dropped time is abandoned to preserve interactive responsiveness rather than cascading into an unrecoverable freeze.

## The 60 UPS Timing Invariant

WOLF RPG Editor titles are hardcoded around a deterministic 60 Hz tick (`16.666ms` per frame). Variable execution speed or uncapped framerates would cause game physics, animations, move routes, and timers to run abnormally fast or slow. EasyWolf guarantees discrete, reproducible simulation ticks across all supported platforms.

## Free-Running Timer Mode (FixedTimestep & TickClock)

On desktop native targets, `FixedTimestep` schedules discrete ticks against monotonic wall-clock deadlines (`Instant`), independent of the display refresh rate:

```rust
// In wolf-desktop main loop:
pub const MAX_CATCH_UP_TICKS: u32 = 5;

// Advance scheduler by comparing Instant::now() with next_tick deadline
let ticks_due = timestep.advance(Instant::now());
for _ in 0..ticks_due {
    host.step();
}
let scene = host.render();
presenter.present(&host, &overlay);
```

When ticks are owed, the engine runs up to `MAX_CATCH_UP_TICKS` consecutive simulation ticks. If the system stalls for longer than 5 ticks, the backlog is dropped and the deadline resynchronizes to `now`.

On Web/WASM targets, `TickClock` manages frame pacing within the browser's `requestAnimationFrame(ts)` loop:
- Converts fractional millisecond `DOMHighResTimeStamp` values into discrete simulation steps.
- Enforces `TICK_TOLERANCE = 1e-6` floating-point thresholding to prevent floating jitter accumulation.
- Clamps catch-up bursts to `MAX_CATCH_UP_TICKS = 5`.

## VSync-Locked Mode (VsyncSteps & VsyncPlan)

When display refresh timing is accessible, the host evaluates `VsyncPlan`:

1. **Integer Multiples (`VsyncPlan::Exact { k }`):**
   On displays whose refresh rate is an exact integer multiple $k$ of the game's frame rate (e.g., 120 Hz with $k = 2$, 240 Hz with $k = 4$, or 60 Hz with $k = 1$), `VsyncSteps` (`wolf_host::vsync_steps`) locks simulation ticks to presented frames within a 1% tolerance:
   - **Frame-Paced Progression:** Exactly one simulation tick runs every $k$-th presented vblank frame.

   - **Zero Phase Drift:** Because frames are counted rather than timed, presentation and simulation never drift against each other the way two independent free-running clocks do.

   - **Still Pictures:** Counting frames means presenting every refresh, so when nothing has moved for 8 ticks `wolf-desktop` hands the ticks to the timer and presents only a frame that differs from the one shown. The first tick that moves takes them back. Both hand-overs happen right after a tick. On a display with one refresh per tick (60 Hz), any change of the picture keeps the ticks on the display.

   - **Backstop Guard & Watchdog:** If a frame arrives `>= 1.5` tick intervals after the previous tick (indicating compositor frame drops), the owed ticks are executed up to `MAX_CATCH_UP_TICKS`. Under `--tick-source auto` (the desktop default), `wolf_desktop::tick_source::VsyncWatchdog` monitors real present cadence and demotes to the precision timer (`wolf_desktop::options::TimerMode::Precise` with 1 ms spin-wait, or `Mailbox` when offered) if VSync does not block.

2. **Non-Integer or Slower Displays (`VsyncPlan::Fallback`):**
   For non-integer refresh rates (e.g. 144 Hz, 75 Hz, 165 Hz), unclocked windowing surfaces, or displays slower than the target framerate ($k < 1.0$), the engine automatically routes timing to `FixedTimestep` with high-precision timer waking to prevent frame pacing stutter.

### Placing ticks in the refresh cycle (Android)

On Android 13 and later, `wolf_host::phase_lock::PhaseLock` adjusts when `FixedTimestep` wakes for a tick on 80 to 250 Hz screens. The screen takes, at each refresh, the newest picture queued before a deadline. A 60 Hz timer drifts across that deadline, so on a 120.75 Hz screen a picture can stay up for three refreshes and the next one for one.

- **Small moves:** Each wake-up moves by at most half a refresh, so the picture is queued well before a deadline. The tick schedule does not change, and neither does the number of ticks.

- **When it stands aside:** While High-Refresh Interpolation or the smooth camera draws between ticks, the ticks are left alone. They are also left alone when the graphics chip falls behind: if at least 15 of 60 pictures find the one before still being drawn, the lock lets go. It comes back after several calm seconds, and waits longer each time it has had to let go again.

## Sub-Tick Presentation Interpolation & Smooth Camera

While the simulation remains strictly locked at 60 UPS, `EngineHost::render_frame_at(alpha: f32, render_dt: Duration, output_size: Option<(u32, u32)>)` decouples visual presentation so high-refresh displays (90–240 Hz) receive fresh intermediate poses:

- **Sub-Tick Alpha (`alpha` in `0.0..=1.0`):** `FixedTimestep::alpha`, `VsyncSteps::alpha`, and `wolf_web::clock::TickClock::alpha` measure fractional progress between the previous and current simulation tick (`TickSnapshot` in `wolf_host::engine::presentation`).

- **Visual Pose Interpolation (`frame_interpolation`):** Interpolates the immutable tick-boundary `TickSnapshot` fields (`epoch`, `tick`, `camera`, `hero`/`followers`/`events` poses, `panorama_accum`, `fog_offset`, and picture transforms in `PicturePose`) without modifying `wolf-core` simulation state.

- **Optional Smooth Camera (`camera_smoothing`):** Applies a closed-form critically damped second-order spring (`SmoothCamera`: `Off`, `Subtle` at `SUBTLE_OMEGA = 20.0` rad/s, or `Smooth` at `SMOOTH_OMEGA = 12.5` rad/s) to camera following, snapping immediately on map transfers, warp jumps, save loads, and title resets. Frontends poll `EngineHost::has_visual_motion()` to keep redrawing at display refresh while interpolation or the camera spring is still moving, then return to idle sleep once the frame is stationary. Videos, choice lists, the tap ring and screen transitions change only on ticks, so they are drawn once per tick.

- **Pictures placed on characters:** Some games read a character's screen position and show a screen picture there, such as a head that turns or a lantern glow. `wolf-core` follows such positions through variable `=`, `+=` and `-=`, and while the smoothed camera trails the game's camera, the host draws those pictures shifted by the same distance. Pictures at fixed screen positions, such as HUD elements, stay where they are. A position passed through a common event argument or return value, or stored in a database, is not followed.

## Handling Spiral-of-Death Frame Drops

If the game execution or device workload exceeds real time:
- The simulation loop clamps catch-up steps to `MAX_CATCH_UP_TICKS = 5` ($83.33\text{ ms}$).
- Dropping frames prevents the execution backlog from ballooning and locking up the main thread.
- Audio and input streams remain synchronized without pitch distortion or input starvation.

---

## Next Steps & Related Documentation

- **Event Evaluation:** Learn how instructions are sequenced within each tick in [Event Execution Model & Subroutines](semantics_events.md).
- **Core Architecture:** Inspect the runner state machine in [wolf-core Architecture](internals_core.md).
- **Subsystem Map:** Return to the high-level [Engine Execution Semantics](../engine_semantics.md) overview.
- **Runtime Telemetry:** Monitor frame times and tick pacing with the [Diagnostics HUD & Telemetry](../reference/diagnostics_hud.md).
