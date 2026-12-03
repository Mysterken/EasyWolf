# wolf-core

[![Docs](https://img.shields.io/badge/docs-internals--core-informational.svg)](https://mysterken.github.io/EasyWolf/explanation/internals_core.html)
[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_core/)
[![Coverage](https://img.shields.io/endpoint?url=https%3A%2F%2Fmysterken.github.io%2FEasyWolf%2Fcoverage%2Fbadge-wolf-core.json)](https://mysterken.github.io/EasyWolf/coverage/)

> **Deterministic Event VM, game state machine, and physics simulation engine.**

`wolf-core` is the platform-agnostic heart of EasyWolf (`#![forbid(unsafe_code)]`). It encapsulates the WOLF RPG Editor runtime state machine: opcode interpretation, variable evaluation, collision grids, pathfinding, picture transform trees, message/text-code layout, screen transitions, and save state serialization.

The crate contains zero OS dependencies, zero windowing, and zero file I/O. All platform services (audio output, rendering, asset loading) are mediated through pure traits.

---

## Architecture & Subsystems

| Module | Responsibility | Key Structs & Traits |
| :--- | :--- | :--- |
| [`interpreter`](src/interpreter/) | Opcode dispatch, control flow, branching | `EventInterpreter`, `EventWorld`, `InterpreterSignal` |
| [`command_list`](src/command_list.rs) | Shared command lists with their block structure indexed (O(1) branch, case and loop targets) | `CommandList` |
| [`system_info`](src/system_info.rs), [`compat`](src/compat.rs) | Editor/runtime version normalization & compatibility gates | `SystemInfo`, `CompatProfile`, `LineSpacing` |
| [`variables`](src/variables.rs), [`var_table`](src/var_table.rs) | Variable registers (Normal, String, Self, System), indexed tables | `VariableStore`, `VarRef`, `EventScope`, `VarTable` |
| [`collision`](src/collision.rs) | Tile passability, hitboxes, character collision | `CollisionWorld`, `MapCollision`, `Mover` |
| [`find_path`](src/find_path.rs) | Deterministic grid pathfinding & navigation | `run_find_path`, `run_find_path_xy`, `PathTiles`, `Entity`, `FoundPath` |
| [`picture`](src/picture/mod.rs) | Picture transform hierarchy, layering, effects | `Pictures`, `Picture`, `PictureLook`, `BlendMode` |
| [`message`](src/message.rs), [`text_codes`](src/text_codes.rs) | Dialog windows, word wrapping, inline & `0x01` marker codes | `DialogControl`, `ExpandedText`, `TextSpan`, `encode_markers`, `strip_markers` |
| [`database`](src/database.rs) | In-memory game databases (User, Changeable, System), with kept name lookups | `Databases`, `LoadedDatabase`, `DbCell`, `DbKind` |
| [`save`](src/save/mod.rs) | Binary save serialization & round-trip parity | `SaveData`, `SaveFiles`, `NativeSave` |
| [`speech`](src/speech.rs) | Volume, rate and voice-name mappings every synthetic voice shares | `speech_volume`, `speech_rate`, `pick_voice` |
| [`audio`](src/audio.rs) | Abstract audio mixer & sound effect dispatch | `AudioEngine`, `AudioMixer`, `SoundEffect` |
| [`random`](src/random.rs) | Deterministic PRNG matching original runtime | `RandomSource`, `SeededRandom`, `SharedRandom` |
| [`transition`](src/transition.rs), [`fog`](src/fog.rs), [`panorama`](src/panorama.rs) | Scene visual state (wipes, fogs, panoramas) | `ScreenTransition`, `FogLayer`, `MapPanoramaSpec` |

---

## Core Design Invariants

1. **Deterministic 60 UPS Simulation:** Game logic updates run in fixed-timestep ticks (60 updates per second). All calculations are completely decoupled from rendering frame rates.
2. **Exact Arithmetic & Clamp Parity:** Command 121 arithmetic (`+`, `-`, `*`, `/`, `%`) evaluates in 64-bit intermediate precision and saturates to `±2,000,000,000` (or `±999,999` when the clamp flag is set), while bitwise and shift operations preserve 32-bit wrapping semantics.
3. **Rigorous Bounds Safety:** Every variable index, database lookup, map coordinate, and opcode parameter is bounds-checked. Invalid inputs safely clamp or log without panicking.
4. **100% Binary Save Interoperability:** Save serialization produces structures compatible with official `.sav` files in both directions.

---

## Usage Example

```rust
use wolf_core::{EventScope, VariableStore};

let mut vars = VariableStore::new();
let scope = EventScope { map_id: 1, event_id: 1 };
vars.set_int(scope, 2_000_000, 42); // Set normal integer variable V[0] to 42

assert_eq!(vars.get_int(scope, 2_000_000), 42);
```

---

## In-Depth Documentation

* [**Event Virtual Machine & Runtime Internals**](https://mysterken.github.io/EasyWolf/explanation/internals_core.html): Deep dive into opcode execution cycles, event page activation conditions, and parallel processing.
* [**API Documentation (rustdoc)**](https://mysterken.github.io/EasyWolf/api/wolf_core/): Full public API reference.

---

## Testing & Quality Assurance

```bash
# Run VM unit tests and interpreter regression suites
cargo test -p wolf-core

# Run headless static and exploration audits on a game directory
just audit-static path/to/game/Data
just explore path/to/game/Data
```
