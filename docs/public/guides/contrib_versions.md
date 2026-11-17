# Multi-Version Compatibility & `CompatProfile`

Learn how WOLF RPG Editor versions differ across releases (`2.0x` through `3.73x`), how those era signals flow through `wolf-core`, and how to implement and verify version-gated behavior without regressing other builds.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#how-wolf-rpg-editor-versions-affect-runtime-behavior">How WOLF RPG Editor Versions Affect Runtime Behavior</a></li>
    <li><a href="#version-signals-in-gamedat-and-systeminfo">Version Signals in Game.dat and SystemInfo</a></li>
    <li><a href="#using-compatprofile-for-runtime-gates">Using CompatProfile for Runtime Gates</a></li>
    <li><a href="#step-by-step-adding-a-new-version-gate">Step-by-Step: Adding a New Version Gate</a></li>
    <li><a href="#testing-and-verifying-across-eras">Testing and Verifying Across Eras</a></li>
  </ul>
</details>

Related guides:
- [Contributor & Debugging Workflows](../contributing_workflow.md): Quality gates, architectural boundaries, and commit rules.
- [Regression & Golden Audits](contrib_regression.md): Corpus stress tests, golden comparisons, and `just test-eras`.
- [Implementing VM Opcodes](contrib_opcodes.md): Command dispatch inside `wolf-core`.

---

## How WOLF RPG Editor Versions Affect Runtime Behavior

WOLF RPG Editor has evolved across more than a decade of `2.0x`, `2.1x`, `2.2x`, and `3.x` releases. Commercial and freeware titles ship with the editor data format of whichever release authored (or re-saved) them, and EasyWolf must emulate both old and modern quirks accurately without breaking newer games.

Across versions, differences fall into two layers:

1. **Binary container & serialization changes (`wolf-parsers`, `wolf-core::native_stream`):**
   - **`.dat` obfuscation (`v2.0x`):** Older `TileSetData.dat`, `CommonEvent.dat`, `*DataBase.dat`, and `Game.dat` payloads use a 3-pass LCG stream cipher when the header indicator byte is non-zero.
   - **Record framing (`CommonEvent.dat`, `Game.dat`):** Command footers vary across `0x8F..=0x92`, and pre-`v2.10` `Game.dat` files omit explicit width/height words (`words[16..=17]`) and derive screen resolution from `tile_size`.
   - **Native save stream layouts (`StateLayout`):** `Game.exe` saves exist in `Version200` (monolithic `0x7D` system record), `Version224`, and `Version300+` (`0xA0`) layouts.

2. **VM, UI, and physics semantic shifts (`wolf-core::compat::CompatProfile`):**
   - The same opcode sequence or settings value can behave differently depending on the game's era (for example, whether a `0`-frame picture `Erase` keeps queued picture effects across a same-frame `Show`, whether command `240` shifts autotile slot indices, or whether choice windows read command `126` key masks globally vs only inside choices).

> [!WARNING]
> **Never change shared `Latest` defaults from a single-game observation.**
> A behavior that looks wrong in an older title may be an intentional version difference—or vice versa, a bug fixed globally in modern `Game.exe`. Always compare both the target era and modern `3.691`/`3.736` behavior before changing runtime constants.

---

## Version Signals in `Game.dat` and `SystemInfo`

[`SystemInfo::from_game_dat`](../explanation/internals_core.md) extracts three independent version signals from `Game.dat` at load time:

| Signal | Where It Comes From | What It Distinguishes |
| :--- | :--- | :--- |
| `adjusted_version` | `Game.dat` `words[15]` (System Variable `114`) | Editor compatibility target (`200`, `224`, `300`, `330`, `369`, `10000` for *"Latest"*). |
| `footer_byte` | Final format marker of `Game.dat` | `0xC2` (`v2.0x`), `0xC3` (`v2.1x`), `0xC4` (`v2.20+`). |
| `settings_bytes.len()` & `is_utf8` | Settings byte vector length & text mode byte | Legacy settings defaults (such as pre-`v2.30` zero-volume behavior, line spacing fallbacks, and native save magic deduction). |

### Watch Out for `"Latest"` (`10_000`) in Pre-`0xC4` Games

Older editors sometimes write `10_000` (*"Latest"*) into `words[15]` while still writing a pre-`v2.20` `Game.dat` footer (`0xC2` or `0xC3`). When `footer_byte != 0xC4` and `raw_adjusted_version >= 10_000`, `Game.exe` normalizes `adjusted_version` to `229` (`PRE_V230_ADJUSTED_VERSION`).

`SystemInfo::from_game_dat` performs this normalization once on load so downstream gates treat those builds as pre-`2.30` data rather than bleeding `v3.x` behavior into `v2.1x` games.

---

## Using `CompatProfile` for Runtime Gates

Instead of checking raw `adjusted_version` integers inside event, picture, pathfinding, or collision code, EasyWolf centralizes every behavioral gate inside **`CompatProfile`** (`crates/wolf-core/src/compat.rs`).

`SystemInfo::from_game_dat` builds `CompatProfile` once via `CompatProfile::from_adjusted_version(adjusted_version, footer_byte)`:

| `CompatProfile` Flag | Active Condition | Runtime Behavior Controlled |
| :--- | :--- | :--- |
| `erase_halts_move_route` | `adjusted_version >= 369` | Command `173` (*Erase Event*) stops any active forced move route on that event. |
| `erase_resets_effects` | `adjusted_version >= 330` | `0`-frame picture `Erase` clears queued effects immediately instead of letting a same-frame `Show` inherit them. |
| `picture_move_preserves_link` | `adjusted_version >= 330` | Picture `Move` (`150`) preserves `link_to_scroll` and ignores bit `25`. |
| `find_path_defaults_to_map_loop` | `adjusted_version >= 373` | `FIND_PATH_DIR` follows the map's wrap-around setting when no explicit loop key is given. |
| `shift_v2_tile_passability_slots` | `adjusted_version < 230` | Command `240` shifts variable tile slots `>= 16` past the expanded autotile block. |
| `choice_margins_enabled` | `adjusted_version >= 230 && footer != 0xC2` | Choice window applies margins (`SysVar 26` / `27`) instead of legacy tile sizing. |
| `choice_reads_key_input` | `adjusted_version >= 363` | Choice window honors command `126` key-disable masks. |
| `basic_keys_follow_key_input` | `footer == 0xC2 \|\| adjusted_version < 230` | Legacy input path zeroes disabled confirm/cancel/sub keys for all readers. |
| `message_showing_is_sampled` | `footer == 0xC2 \|\| adjusted_version < 230` | `SysVar 12` (*Message Showing*) reads the frame-start sample during window updates. |

> [!TIP]
> **One Source of Truth:** Always read capability booleans from `CompatProfile`. Never compare `adjusted_version` against hardcoded integer literals inside VM opcodes, physics, or rendering modules—leaving every threshold in `crates/wolf-core/src/compat.rs` keeps era rules auditable in one file.

---

## Step-by-Step: Adding a New Version Gate

When an upstream trace confirms that an older (or newer) WOLF RPG Editor build intentionally behaves differently from `Latest`:

1. **Add one named flag and constant to `crates/wolf-core/src/compat.rs`:**
   Define the version threshold constant, add a clearly documented `bool` field to `CompatProfile`, and derive it inside `CompatProfile::from_adjusted_version`. Keep `CompatProfile::default()` aligned with `CompatProfile::latest()`.

2. **Wire the flag through existing `CompatProfile` plumbing:**
   Consume `compat.<your_flag>` inside the owning subsystem (`event.rs`, `picture.rs`, `tile_passability.rs`, `actor.rs`, etc.). When `EngineHost` boots or transfers data, it pushes `loaded.system_info` compat state atomically into the runner.

3. **Write paired unit tests for both eras:**
   Use `CompatProfile`'s named presets (`v200()`, `v224()`, `v300()`, `v330()`, `v369()`, `latest()`) to prove **both** that the legacy era triggers the quirk and that `latest()` stays unchanged:

   ```rust
   use wolf_core::CompatProfile;

   #[test]
   fn zero_frame_erase_effect_reset_depends_on_era() {
       let old_era = CompatProfile::v300();
       let modern_era = CompatProfile::latest();

       assert!(!old_era.erase_resets_effects);
       assert!(modern_era.erase_resets_effects);
   }
   ```

4. **Check `native_stream` / `native_patch` if the feature reads or persists System Variables:**
   When a behavior maps to a System Variable rather than an implicit version gate (such as `SysVar 37` for follower spacing), verify both boot initialization in `variables.rs` and `StateLayout` import/export across `Version200`, `Version224`, and `Version300`.

---

## Testing and Verifying Across Eras

Run both the sample tests and the multi-era matrix before submitting version-sensitive changes:

```bash
# 1. Workspace lint, formatting, wasm32 check, and boundary checks
just quick

# 2. Tier 1 synthetic unit & integration suite (includes compat::tests)
just test-changed

# 3. Tier 2 official sample game tests (3.691 EN & 3.736 JA)
just test-samples

# 4. Multi-era boot & invariant matrix across 2.02a, 2.10, 2.2961, 3.06, 3.396, and samples
just test-eras

# 5. Rustdoc and documentation portal verification
just doc-check
python3 tools/build_docs.py --fast
```

`just test-eras` runs `crates/wolf-host/examples/check_eras.rs` against any locally fetched editor releases under `.targets/woditor_versions/` and frozen samples under `.targets/fixtures/`, verifying `Game.dat` loading, `CompatProfile` / `SystemInfo` classification, boot System Variables, and 120 headless frames with zero skipped opcodes or engine faults.
