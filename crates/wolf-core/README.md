# wolf-core

[![Docs](https://img.shields.io/badge/docs-internals--core-informational.svg)](https://mysterken.github.io/EasyWolf/explanation/internals_core.html)
[![API](https://img.shields.io/badge/api-rustdoc-blue.svg)](https://mysterken.github.io/EasyWolf/api/wolf_core/)
[![Coverage](https://img.shields.io/badge/coverage-92.4%25-brightgreen.svg)](https://mysterken.github.io/EasyWolf/coverage/)

> **Deterministic Event VM, game state machine, and physics simulation engine.**

`wolf-core` is the platform-agnostic heart of EasyWolf. It encapsulates the complete WOLF RPG Editor runtime state machine: opcode interpretation, variable evaluation, collision grids, pathfinding, picture transform trees, dialog layout, and save state serialization.

The crate contains zero OS dependencies, zero windowing, and zero file I/O. All platform services (audio output, rendering, asset loading) are mediated through pure traits.

---

## Architecture & Subsystems

| Module | Responsibility | Key Structs & Traits |
| :--- | :--- | :--- |
| [`interpreter/`](src/interpreter/) | Opcode dispatch, control flow, branching | `EventInterpreter`, `EventWorld`, `InterpreterSignal` |
| [`variables`](src/variables.rs) | Variable registers (Integer, String, Self, System) | `VariableStore`, `VarRef`, `EventScope` |
| [`collision`](src/collision.rs) | Tile passability, hitboxes, character collision | `CollisionWorld`, `MapCollision`, `Mover` |
| [`find_path`](src/find_path.rs) | Deterministic grid pathfinding & navigation | `find_path`, `character_path` |
| [`picture`](src/picture.rs) | Picture transform hierarchy, layering, effects | `Pictures`, `Picture`, `PictureLook`, `BlendMode` |
| [`dialog`](src/message.rs) | Dialog text rendering, word wrapping, inline icons | `DialogControl`, `ExpandedText`, `TextSpan` |
| [`database`](src/database.rs) | In-memory game databases (User, Changeable, System) | `Databases`, `DbCell`, `DbKind` |
| [`save`](src/save.rs) | Binary save serialization & round-trip parity | `SaveData`, `SaveFiles`, `NativeSave` |
| [`audio`](src/audio.rs) | Abstract audio mixer & sound effect dispatch | `AudioEngine`, `AudioMixer`, `SoundEffect` |
| [`random`](src/random.rs) | Deterministic PRNG matching original runtime | `RandomSource`, `SeededRandom`, `SharedRandom` |

---

## Core Design Invariants

1. **Deterministic 60 UPS Simulation:** Game logic updates run in fixed-timestep ticks (60 updates per second). All calculations are completely decoupled from rendering frame rates.
2. **Wrapping 32-Bit Arithmetic Parity:** Variable evaluation and pointer arithmetic emulate 32-bit x86 two's-complement overflow and underflow behavior, preventing desyncs with original game logic.
3. **Rigorous Bounds Safety:** Every variable index, database lookup, map coordinate, and opcode parameter is bounds-checked. Invalid inputs safely clamp or log without panicking.
4. **100% Binary Save Interoperability:** Save serialization produces byte-identical structures that load flawlessly in original Windows `Game.exe` and vice-versa.

---

## Usage Example

```rust
use wolf_core::{EventInterpreter, VariableStore, Databases, EventWorld};

// VariableStore manages system, regular, and string variables
let mut vars = VariableStore::new();
vars.set_var(1000000, 42); // Set normal integer variable 0 to 42

assert_eq!(vars.get_var(1000000), 42);
```

---

## In-Depth Documentation

* 📖 [**Event Virtual Machine & Runtime Internals**](https://mysterken.github.io/EasyWolf/explanation/internals_core.html) — Comprehensive deep dive into opcode execution cycles, event page activation conditions, and parallel processing.
* 🦀 [**API Documentation (rustdoc)**](https://mysterken.github.io/EasyWolf/api/wolf_core/) — Full public API reference.

---

## Testing & Quality Assurance

```bash
# Run VM unit tests and interpreter regression suites
cargo test -p wolf-core

# Run headless 600-tick automated playthrough audits
just audit-corpus
```
