# Implementing & Debugging VM Opcodes

Learn how to implement, test, and debug event commands within the `wolf-core` Event Virtual Machine.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#the-event-vm-execution-cycle">The Event VM Execution Cycle</a></li>
    <li><a href="#opcode-dispatch-table">Opcode Dispatch Table</a></li>
    <li><a href="#step-by-step-implementation-workflow">Step-by-Step Implementation Workflow</a></li>
    <li><a href="#debugging-a-misbehaving-opcode">Debugging a Misbehaving Opcode</a></li>
    <li><a href="#saturating-arithmetic-and-flags">Saturating Arithmetic and Flags</a></li>
  </ul>
</details>

> [!NOTE]
> **What is an Opcode & Why Does It Matter?**
> In WOLF RPG Editor, games are not scripted in a general-purpose language like Lua or Python. Instead, all events (dialogues, branching choices, combat math, inventory menus, picture effects) are compiled into sequential bytecode instructions (`EventCommand`). Each command is identified by a numeric **Opcode** (Command ID / `cid`), such as `101` (Message), `121` (Variable Math), `150` (Picture), or `210` (Common Event).
>
> The EasyWolf Event VM (`wolf-core::interpreter`) executes these opcodes at a deterministic 60 UPS rate. Implementing missing opcodes and matching edge-case execution rules is the primary way contributors achieve commercial game compatibility. For deep virtual machine mechanics, see [Event Execution Model](../explanation/semantics_events.md).

<div class="opcode-explorer" id="opcode-explorer">
  <div style="font-weight: 700; font-size: 15px; margin-bottom: 12px;">🔍 Interactive Opcode Explorer & Category Filter</div>
  <div class="opcode-search-bar">
    <input type="text" id="opcode-search" class="opcode-search-input" placeholder="Search by name, ID (e.g. 101, 121, 150, 210), or keyword...">
    <div class="opcode-filter-pills">
      <button type="button" class="opcode-pill active" data-cat="all">All</button>
      <button type="button" class="opcode-pill" data-cat="flow">Control Flow</button>
      <button type="button" class="opcode-pill" data-cat="vars">Variables</button>
      <button type="button" class="opcode-pill" data-cat="hero">Hero / Move</button>
      <button type="button" class="opcode-pill" data-cat="picture">Pictures</button>
      <button type="button" class="opcode-pill" data-cat="audio">Audio / MIDI</button>
      <button type="button" class="opcode-pill" data-cat="db">Database</button>
    </div>
  </div>
  <div class="opcode-table-wrap">
    <table class="opcode-table" style="width: 100%; border-collapse: collapse; font-size: 13px;">
      <thead>
        <tr style="border-bottom: 2px solid var(--theme-popup-border, rgba(255,255,255,0.2)); text-align: left;">
          <th style="padding: 8px;">CID</th>
          <th style="padding: 8px;">Opcode Name</th>
          <th style="padding: 8px;">Category</th>
          <th style="padding: 8px;">Description & Signature</th>
        </tr>
      </thead>
      <tbody>
        <tr data-category="flow" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">101</td>
          <td style="padding: 8px;">Show Text / Message</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">flow</span></td>
          <td style="padding: 8px;">Displays dialogue text with typography escape codes (<code>@c[n]</code>, <code>@s[n]</code>) in textbox.</td>
        </tr>
        <tr data-category="flow" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">102</td>
          <td style="padding: 8px;">Show Choices</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">flow</span></td>
          <td style="padding: 8px;">Prompts player with 2 to 10 branching options, storing choice index in target variable.</td>
        </tr>
        <tr data-category="flow" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">111</td>
          <td style="padding: 8px;">Variable Condition</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">flow</span></td>
          <td style="padding: 8px;">Conditional branch evaluating variable comparisons (==, &gt;=, &lt;=, &gt;, &lt;, !=, bitwise AND).</td>
        </tr>
        <tr data-category="flow" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">112</td>
          <td style="padding: 8px;">String Condition</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">flow</span></td>
          <td style="padding: 8px;">Conditional branch evaluating string equality, substring matching, or regex patterns.</td>
        </tr>
        <tr data-category="vars" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">121</td>
          <td style="padding: 8px;">Variable Operation</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">vars</span></td>
          <td style="padding: 8px;">Performs arithmetic (+, -, *, /, %, &amp;) clamped to ±2,000,000,000. Division by 0 divides by 1 ($X / 0 = X$).</td>
        </tr>
        <tr data-category="vars" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">122</td>
          <td style="padding: 8px;">String Operation</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">vars</span></td>
          <td style="padding: 8px;">Concatenates, slices, or reformats text stored in string registers (<code>S[0..99999]</code>).</td>
        </tr>
        <tr data-category="hero" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">130</td>
          <td style="padding: 8px;">Teleport / Map Transition</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">hero</span></td>
          <td style="padding: 8px;">Transfers party to target map ID, coordinate $(X, Y)$, with fade-out/in transition.</td>
        </tr>
        <tr data-category="audio" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">140</td>
          <td style="padding: 8px;">Sound / Audio Operation</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">audio</span></td>
          <td style="padding: 8px;">Controls playback of BGM (MIDI, OGG, MP3, WAV), BGS, and SE sound effects with loop points.</td>
        </tr>
        <tr data-category="picture" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">150</td>
          <td style="padding: 8px;">Picture Operation</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">picture</span></td>
          <td style="padding: 8px;">Controls 7-layer picture stack: Show, Move, Erase across slot IDs from $<-400{,}000$ to $>100{,}000$.</td>
        </tr>
        <tr data-category="hero" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">201</td>
          <td style="padding: 8px;">Move Route Setup</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">hero</span></td>
          <td style="padding: 8px;">Queues step sequence with half-tile walking physics (4 ticks/half-step) and wall collision checks.</td>
        </tr>
        <tr data-category="hero" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">202</td>
          <td style="padding: 8px;">Wait for Move Routes</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">hero</span></td>
          <td style="padding: 8px;">Blocks script execution until designated target actors complete their pending movement routes.</td>
        </tr>
        <tr data-category="flow" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">210</td>
          <td style="padding: 8px;">Call Common Event</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">flow</span></td>
          <td style="padding: 8px;">Calls reusable common event by ID, passing arguments onto execution call stack (depth limit 64).</td>
        </tr>
        <tr data-category="db" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">250</td>
          <td style="padding: 8px;">Database Operation</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">db</span></td>
          <td style="padding: 8px;">Reads or writes field values in System, User, or Changeable databases. Division by 0 leaves values unchanged.</td>
        </tr>
        <tr data-category="db" style="border-bottom: 1px solid var(--theme-popup-border, rgba(255,255,255,0.08));">
          <td style="padding: 8px; font-weight: bold; color: #ff7043;">255</td>
          <td style="padding: 8px;">Database Query</td>
          <td style="padding: 8px;"><span class="doc-meta-item" style="font-size: 11px;">db</span></td>
          <td style="padding: 8px;">Advanced database querying: row count, field count, item name lookups, and dynamic type resolution.</td>
        </tr>
      </tbody>
    </table>
  </div>
</div>

> [!IMPORTANT]
> **Saturating Arithmetic & Division Invariants:** In Command 121, all variable addition, subtraction, and multiplication clamps strictly to $[-2{,}000{,}000{,}000, +2{,}000{,}000{,}000]$. Division by zero divides by 1 ($X / 0 = X / 1 = X$), leaving the dividend unchanged; $X \bmod 0 = 0$. In Command 250, division by zero leaves the destination register unmodified.

## The Event VM Execution Cycle

Event commands in WOLF RPG Editor are 32-bit integers stored with variable argument arrays:
- **`cid` (Command ID):** The high-level command category (e.g., `101` for Show Message, `121` for Variable Operation, `150` for Picture Display, `210` for Common Event Call).
- **Arguments (`args`):** Integer arguments specifying target variables, coordinates, transitions, or sub-options.
- **String Arguments (`string_args`):** Accompanying text strings (dialogue, file paths, variable names).

## Opcode Dispatch Table

Opcodes are dispatched inside `crates/wolf-core/src/interpreter/mod.rs`.
Each opcode handler receives:
- Mutable reference to `EventWorld` (variables, switches, party, map actors).
- Execution scope (current event page, stack pointer, return address).
- Command arguments slice.

## Step-by-Step Implementation Workflow

When implementing a new opcode or fixing a behavior discrepancy:

1. **Locate the Handler:** Commands are dispatched by one `match` in `EventInterpreter::resume` (`crates/wolf-core/src/interpreter/dispatch.rs`), with helper modules organized by functional area (`opcodes_control.rs`, `opcodes_numeric.rs`, `opcodes_string.rs`, `opcodes_info.rs`, `opcodes_database.rs`, `opcodes_picture.rs`, `opcodes_audio.rs`). A new helper keeps every function under the complexity limits of `just lint-complexity`. See the *wolf-core* section of [Codebase Architecture & Internals](../codebase_internals.md) for module mappings.

2. **Register the Command:** Add an `OPCODE_*` constant and a dispatch arm in `crates/wolf-core/src/interpreter/mod.rs`. A command without a dispatch arm is skipped and reported as unsupported. Also add the constant to `is_known_opcode` in `crates/wolf-host/examples/audit_game_static.rs` (the code behind `just audit-static`); otherwise the static audit reports the new command as unknown.

3. **Add a Headless Unit Test:** Opcode integration tests live in `crates/wolf-core/tests/it/opcode_*.rs` (modules of the `it` test binary), one file per subsystem (`opcode_branches.rs`, `opcode_variables.rs`, `opcode_database.rs`, `opcode_pictures.rs`, `opcode_audio_display.rs`, `opcode_world.rs`). Add a test case verifying basic operation, boundaries, and saturating edge cases:

   ```rust
   mod common;

   use common::*;
   use pretty_assertions::assert_eq;

   /// Runs one 121 command that updates the destination variable and returns its value.
   fn operate(initial: i32, a: i32, b: i32, flags: i32) -> i32 {
       let mut world = EventWorld::default();
       world.variables.set_int(SCOPE, 1_100_000, initial);
       let mut interpreter = EventInterpreter::new();
       interpreter.start(SCOPE, &[command(121, &[1_100_000, a, b, flags])]);
       interpreter.resume(NONE, &mut world);
       world.variables.get_int(SCOPE, 1_100_000)
   }

   #[test]
   fn assignment_sets_the_variable() {
       assert_eq!(operate(10, 3, 0, 0x000), 3, "=");
   }
   ```

   `command(121, &[dest, a, b, flags])` builds the test opcode:
   - `dest` (`1_100_000`): Address of the destination variable.
   - `a` and `b`: The two operands (numbers or variable references).
   - `flags`: Selects the operator and operand modes (`0x000` is assignment `=`).

4. **Run the Test:**
   ```bash
   just t wolf-core -E 'test(opcode_variables::)'
   ```

5. **Verify Architectural Boundaries:**
   Ensure no platform code or decompiler artifacts leaked into core:
   ```bash
   just lint-boundaries
   ```

6. **Record the Behavior:**
   If the command's behavior is new or refines execution rules, update [Engine Execution Semantics](../engine_semantics.md) in the same change.

7. **Run the Quality Gate:**
   ```bash
   just check
   ```

## Debugging a Misbehaving Opcode

1. **Trace VM Execution:** Reproduce the problem in `wolf-desktop` with VM execution tracing enabled:
   ```bash
   EASYWOLF_LOG=vm,var cargo run -p wolf-desktop -- path/to/game
   ```
2. **Narrow the Failing Game & Map:** Check `just audit-corpus` results or run isolated stages:
   ```bash
   just audit-static path/to/game
   just sweep-maps path/to/game
   just explore path/to/game 3 2000
   ```
3. **Write a Failing Regression Test:** Add a targeted test case reproducing the bug, fix the interpreter logic, and verify with `just check`.

## Saturating Arithmetic and Flags

WOLF RPG Editor uses 32-bit signed integers with saturating clamps:
- Addition, subtraction, and multiplication clamp to `[-2,000,000,000, +2,000,000,000]`.
- In Command 121, division by zero divides by 1 (`nonzero(b)` maps 0 to 1), leaving the dividend unchanged ($X / 0 = X$). Modulo by zero evaluates to 0.
- In Command 250 (database operations), division by zero returns `None`, leaving the target register unmodified.
