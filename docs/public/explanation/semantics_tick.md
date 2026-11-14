# Fixed Simulation Tick (60 UPS Loop)

Detailed mechanics of the 60 updates-per-second simulation loop, accumulator timing, and display synchronization.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#the-60-ups-timing-invariant">The 60 UPS Timing Invariant</a></li>
    <li><a href="#free-running-timer-mode--fixedtimestep">Free-Running Timer Mode (FixedTimestep)</a></li>
    <li><a href="#vsync-locked-mode--vsyncsteps">VSync-Locked Mode (VsyncSteps)</a></li>
    <li><a href="#handling-spiral-of-death-frame-drops">Handling Spiral-of-Death Frame Drops</a></li>
  </ul>
</details>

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
   On displays whose refresh rate is an exact integer multiple $k$ of the game's frame rate (e.g., 120 Hz with $k = 2$, 240 Hz with $k = 4$, or 60 Hz with $k = 1$), `VsyncSteps` locks simulation ticks to presented frames within a 1% tolerance:
   - **Frame-Paced Progression:** Exactly one simulation tick runs every $k$-th presented vblank frame.
   - **Zero Phase Drift:** Because frames are counted rather than timed, presentation and simulation never drift against each other the way two independent free-running clocks do.
   - **Backstop Guard:** If a frame arrives `>= 1.5` tick intervals after the previous tick (indicating compositor frame drops), the owed ticks are executed up to `MAX_CATCH_UP_TICKS`. Conversely, frames that arrive sooner than half an interval after the last tick are discarded as non-vblank presents and do not tick.

2. **Non-Integer or Slower Displays (`VsyncPlan::Fallback`):**
   For non-integer refresh rates (e.g. 144 Hz, 75 Hz, 165 Hz), unclocked windowing surfaces, or displays slower than the target framerate ($k < 1.0$), the engine automatically routes timing to `FixedTimestep` to prevent frame pacing stutter.

## Handling Spiral-of-Death Frame Drops

If the game execution or device workload exceeds real time:
- The simulation loop clamps catch-up steps to `MAX_CATCH_UP_TICKS = 5` ($83.33\text{ ms}$).
- Dropping frames prevents the execution backlog from ballooning and locking up the main thread.
- Audio and input streams remain synchronized without pitch distortion or input starvation.

---

## Next Steps &amp; Related Documentation

- **Event Evaluation:** Learn how instructions are sequenced within each tick in [Event Execution Model &amp; Subroutines](semantics_events.md).
- **Core Architecture:** Inspect the runner state machine in [wolf-core Architecture](internals_core.md).
- **Subsystem Map:** Return to the high-level [Engine Execution Semantics](../engine_semantics.md) overview.
- **Runtime Telemetry:** Monitor frame times and tick pacing with the [Diagnostics HUD &amp; Telemetry](../reference/diagnostics_hud.md).
