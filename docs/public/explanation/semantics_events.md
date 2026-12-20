# Event Execution Model & Subroutines

Detailed specification of the Event VM interpreter, 6-phase tick sequence, call stacks, loop contexts, and execution priorities.

## The 6-Phase Tick Execution Order

In `Game.exe` and EasyWolf's `EventRunner::tick`, every 60 Hz tick follows a strict six-phase pipeline:

```mermaid
flowchart TD
    P1["<b>Phase 1: Map Events & Camera Shake</b><br/>Sync actors, advance shake/zoom, run map events & parallel pages"]
    --> P2["<b>Phase 2: Hero Movement</b><br/>Advance hero step progress, hero flash and shake"]
    --> P3["<b>Phase 3: Main Event Execution</b><br/>Run active autorun / triggered event thread"]
    --> P4["<b>Phase 4: Parallel Common Events</b><br/>Execute all active parallel common events in ID order"]
    --> P5["<b>Phase 5: Routes & Input Steering</b><br/>Start Command 201 routes, steer hero, consume window input"]
    --> P6["<b>Phase 6: Pictures & Screen Tones</b><br/>Advance picture transforms, screen tones, flashes & transitions"]
```

1. **Map Events Update:**
   - System variable 13 (`SYSTEM_EVENT_ACTIVE`) is set reflecting interpreter status.
   - System variable 108 (`SYSTEM_FRAME_COMMANDS`) is reset to `0`.
   - Screen scroll (`screen_scroll.tick()`), screen shake, and map zoom timers advance.
   - Map events are visited in sequential map order: each advances its movement step, forced routes, and page move type (which pauses during main event execution or while an active screen transition is holding events), checks triggers against the player, and executes its parallel event page.
2. **Hero Movement:**
   - The hero advances their movement step half (`move_hero`), followed by follower actor updates (`tick_followers`) and hero flash/shake animations.
   - Evaluates tile arrival triggers (Trigger 3: Player Touch) and stationary contact triggers (Trigger 4: Event Touch).
3. **Main Event Thread:**
   - The active foreground thread (`run_main_event`) runs until yielding. If a message box or choice prompt is open, execution pauses without consuming key presses.
4. **Parallel Common Events:**
   - Which common events are active is decided separately from running them: at the start of the tick, and again whenever the main event is idle and about to start the next one. A conditional event whose condition holds becomes active; one whose condition fails loses its run where it stands. An event a running main event switches on therefore starts on the next tick, and one it switches off still runs this tick unless the main event ends.
   - All active parallel common events execute strictly in **ascending Common Event ID order** (`crates/wolf-core/src/common_event.rs`). Each parallel event observes control input with repeat settings and tap-walk virtual directions.
5. **Routes & Input Steering:**
   - Queued move routes assigned via Command 201 begin execution.
   - The hero consumes directional input (`steer_hero`). If a message prompt or choice is active, `steer_hero` returns immediately, isolating map interactions.
   - Choice prompts and dialogue message windows process player input in `answer_prompt` *after* `steer_hero`, closing windows without leaking action presses to background events.
6. **Pictures & Screen Tones:**
   - Picture transformations advance via `Pictures::tick_measured_by`. A picture movement initiated during this tick takes its first step in the same tick.
   - Screen tone shifts, screen flashes, and Command 162 transition countdowns decrement by `frame_step`.

## Interpreter Stack and Call Depth

- **Call Depth & Map Event Scope Invariant:** Subroutine invocations (`Command 210: Call Event`) push stack frames up to a maximum depth of `MAX_CALL_DEPTH = 64` (`crates/wolf-core/src/interpreter/mod.rs`). Calls exceeding this depth are safely **skipped** (no callee frame is pushed, and execution advances in the caller's frame) to guard against stack overflows. Aborting the command list is performed separately by opcode 172 (`OPCODE_ABORT`). When `Command 210` calls a map event (`< 500_000`), the child frame's active `event_id` ("This Event") is bound to the callee's map event ID (and inherited by any Common Event called from within it), restoring the caller's `event_id` on return.
- **Variable Scoping:**
  - **Self Variables (`Self 0–9`):** Scoped exclusively to the specific map event instance.
  - **Common Self Variables (`C[0]–C[99]`):** Scoped per common event definition, shared across calls and parallel instances. Indices `C[5]..=C[9]` hold 5 string arguments (`COMMON_SELF_STRINGS = 5..10`).
  - **Call Arguments (`210` / `300`):** A call writes only the arguments the call site gives: the first `n` numbers (`n` is the low nibble of the header word, at most 5) into `C[0..n]` and the strings into `C[5..]`. The callee's other slots keep whatever they held, and the defaults declared in the editor are **never** applied by a call (`Game.exe` writes the given arguments only). A callee called without arguments therefore sees the values left by its earlier calls or by its own body, and a freshly started common event sees 0. EasyWolf keeps the declared defaults (`CommonEventDef::default_numbers`) as metadata without automatically injecting them on call or startup.
- **Loop Stacks:** Break (`Break Loop`, opcode `171`) and continue statements unwind the interpreter instruction pointer directly to the enclosing loop boundary.

## Blocking vs Non-Blocking Commands

- **Non-Blocking Commands:**
  - Variable arithmetic (121), string operations (122), condition branches (111/112), database accesses (250/252), and picture effects (290) execute synchronously within the current tick without yielding.
  - Command 180 (`Wait`) with a non-positive duration (`<= 0`, i.e. `Wait 0`) continues executing within the current frame (`Game.exe` yields only while the remaining wait count is strictly positive).
  - Command 162 (`Execute Transition`) runs non-blocking unless the `(Wait)` flag (`TRANSITION_WAIT = 0x1_0000`) is explicitly set.
  - Command 123 (`Key Input`) executes non-blocking when polling key states without the wait flag.
  - Command 201 (`Move Route`) runs non-blocking unless configured with `ROUTE_WAIT = 0x01`.
- **Blocking Commands:**
  - Command 180 (`Wait`) with a positive duration (`> 0`): yields execution for the requested duration (`ceil(duration / frame_step)` ticks).
  - Dialogue message boxes (101) and choice prompts (102): yield until the player confirms or makes a selection. A choice whose expanded text is empty is hidden; one made only of codes (an inline `\img[..]`) is shown. When no option is shown the window is skipped and the cancel result is taken.
  - Command 123 with `WAIT_FLAG = 0x80`: yields until a key meeting the filter condition is pressed.
    - Reading the gamepad POV hat (device 5) or the analog stick (device 4) always gives 0, because the engine has no such hardware. A wait on either therefore never ends.
  - Command 202 (`Move Route Wait`): yields until the target character's move route completes.

## Input Pacing and Window Isolation

Window isolation against triggering background map events is enforced through **Phase 5 execution sequencing**:
1. `steer_hero` executes first. If a message or choice prompt is open (`prompt_open`), the runner marks the player busy and returns immediately, bypassing action-key event trigger checks (`mark_action_events`).
2. `EventInterpreter::answer_prompt` runs second, consuming the action press to advance text or confirm choice selections.
3. On the subsequent 60 Hz tick, the input edge detector detects the key in the `held` state (`control.pressed.action == false`), preventing double-activation.
4. For Command 123 wait loops, an internal `consumed_key` mask ensures a held non-directional key cannot satisfy back-to-back key-wait commands.

---

## Next Steps & Related Documentation

- **Variable Registers:** Inspect operand decoding and address ranges in [Variable Arithmetic & PRNG](semantics_variables.md).
- **Physical Kinematics:** Read about grid stepping and collision resolution in [Tile Movement &amp; Collision Physics](semantics_physics.md).
- **VM Implementation:** View bytecode opcode dispatch in [wolf-core Architecture](internals_core.md).
- **Contributor Guide:** Follow the step-by-step tutorial for adding new instructions in [Implementing VM Opcodes](../guides/contrib_opcodes.md).
