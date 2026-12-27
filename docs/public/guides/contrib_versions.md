# Multi-Version Compatibility & `CompatProfile`

Understand how WOLF RPG Editor versions differ across `2.0x` through `3.73x`, how version signals flow through `wolf-core`, and how to add version-gated behavior without regressing other eras.

Related guides:
- [Contributor & Debugging Workflows](../contributing_workflow.md): Quality gates, architectural boundaries, and commit rules.
- [Regression & Golden Audits](contrib_regression.md): Headless audits, visual golden comparison, and `just test-eras`.
- [Implementing VM Opcodes](contrib_opcodes.md): Command dispatch inside `wolf-core`.

---

## How WOLF RPG Editor Versions Affect Runtime Behavior

WOLF RPG Editor has evolved across more than a decade of `2.0x`, `2.1x`, `2.2x`, and `3.x` releases. Commercial and freeware titles ship with the editor data format of whichever release authored (or re-saved) them, and EasyWolf must emulate both old and modern quirks accurately without breaking newer games.

Across versions, differences fall into two layers:

1. **Binary container & serialization changes (`wolf-parsers`, `wolf-core::native_stream`):**
   - **`.dat` obfuscation (`v2.0x`):** Older `TileSetData.dat`, `CommonEvent.dat`, `*DataBase.dat`, and `Game.dat` payloads are obfuscated when the header indicator byte is non-zero.
   - **Record framing (`CommonEvent.dat`, `Game.dat`):** Command footers vary across `0x8F..=0x92`, and pre-`v2.10` `Game.dat` files omit explicit width/height words (`words[16..=17]`) and derive screen resolution from `tile_size`.
   - **Native save stream layouts (`StateLayout`):** `Game.exe` saves exist in `Version200` (monolithic `0x7D` system record), `Version224`, and `Version300+` (`0xA0`) layouts.

2. **VM, UI, and physics semantic shifts (`wolf-core::compat::CompatProfile`):**
   - The same opcode sequence or settings value can behave differently depending on the game's era (for example, whether a `0`-frame picture `Erase` keeps queued picture effects across a same-frame `Show`, whether command `240` shifts autotile slot indices, or whether choice windows read command `126` key masks globally vs only inside choices).

> [!WARNING]
> **Never change shared `Latest` defaults from a single-game observation.**
> A behavior that looks wrong in an older title may be an intentional version difference (or a bug fixed in newer `Game.exe` releases). Always compare both the target era and modern `3.691`/`3.736` behavior before changing runtime constants.

## Version Signals in `Game.dat` and `SystemInfo`

[`SystemInfo::from_game_dat`](../explanation/internals_core.md) extracts three independent version signals from `Game.dat` at load time:

| Signal | Where It Comes From | What It Distinguishes |
| :--- | :--- | :--- |
| `adjusted_version` | `Game.dat` `words[15]` (System Variable `114`) | Editor compatibility target (`200`, `224`, `300`, `330`, `369`). A word of `10000` (*"Latest"*) is resolved at load from the header's text-mode byte and `words[18]`, see below. |
| `footer_byte` | Final format marker of `Game.dat` | `0xC2`, `0xC3` or `0xC4`. It is the value the editor wrote when it last saved the file, so it follows the editor that authored the data, not the `Game.exe` that runs it. In the sample data shipped with the official editors, `v2.02a` through `v2.2961` carry `0xC2`, `v3.06` carries `0xC3`, and `v3.396` and later carry `0xC4`; a game saved with a newer editor can carry a higher value than its runtime era suggests. |
| `settings_bytes` & `is_utf8` | Settings byte vector (`len()` and flags such as byte `35`) & text mode byte | Legacy settings defaults (such as pre-`v2.30` zero-volume behavior, tile-relative window/line-spacing/picture-order branch when byte `35 == 0` or absent, and native save magic deduction). |

### How `"Latest"` (`10_000`) Is Resolved

Editors often write `10_000` (*"Latest"*) into `words[15]`. `Game.exe` replaces it at load, and the decision is made by the **header's text-mode byte** (byte 9 of `Game.dat`); `v3.691` ignores the footer, and the engine reads it only to tell data from before `3.30`, whose builds leave a UTF-8 word as it is:

| Header byte 9 | `adjusted_version` becomes | Typical data |
| :--- | :--- | :--- |
| not `'U'` (not UTF-8) | `229` (`PRE_V230_ADJUSTED_VERSION`) | files a `v2.x` editor wrote |
| `'U'` (UTF-8), footer `0xC2` or `0xC3` | `329` (`PRE_V330_LATEST_VERSION`), or `words[18]` itself when that is `330` or more (editors `3.30` to `3.303`) | data an editor before `3.30` saved, for example the `3.06` sample |
| `'U'` (UTF-8), footer `0xC4` | `max(words[18], 330)`, where `words[18]` is the version of the editor that saved the file, read as a signed 16-bit value (`369` when the file is too short to carry it) | `v3.x` data: a `3.06`-era file reads `330`, by `3.39` reads `339`, by `3.68` reads `368` |

The `329` row is what the older builds do (`v3.06` and the 3.x builds that ship with games saved by an editor before `3.30`): they only normalize non-UTF-8 data, so a UTF-8 word stays *Latest* there and every gate the build knows is open while none of the `3.30` and later ones exists. Which executable a game ships with is not in `Game.dat`; the footer stands for it (`0xC2` is a `2.x` editor, `0xC3` one from `3.00` to `3.303`, `0xC4` one from `3.311`), which is an assumption (a game that ships a newer `Game.exe` than its data behaves like the `0xC4` row). A word below `10_000` is kept as it is. The footer is only validated by `Game.exe` (`0xC2` to `0xC4` load in `v3.691`, `0xC5` does not; older builds accept only `0xC2` and `0xC3`). System variable `115` keeps following the raw word. System variable `114` exists only in `Game.exe` builds from `3.50` (the earlier ones, `3.05` to `3.396`, return `0` for it), so `SystemInfo` reports `0` there when the saving editor (`words[18]`) is before `3.50`; the resolved version still drives every gate.

`SystemInfo::from_game_dat` performs the resolution once on load, so a game saved by an older `v3.x` editor keeps that editor's gates closed (for example data saved by `3.39` has `erase_halts_move_route`, `choice_reads_key_input` and `find_path_defaults_to_map_loop` off) instead of inheriting the newest behavior.

## Using `CompatProfile` for Runtime Gates

Instead of checking raw `adjusted_version` integers inside event, picture, pathfinding, or collision code, EasyWolf centralizes every behavioral gate inside **`CompatProfile`** (`crates/wolf-core/src/compat.rs`).

`SystemInfo::from_game_dat` builds `CompatProfile` once via `CompatProfile::from_adjusted_version(adjusted_version, footer_byte)`:

| `CompatProfile` Flag | Active Condition | Runtime Behavior Controlled |
| :--- | :--- | :--- |
| `erase_halts_move_route` | `adjusted_version >= 369` | Command `173` (*Erase Event*) stops any active forced move route on that event. |
| `erase_resets_effects` | `adjusted_version >= 330` | `0`-frame picture `Erase` clears queued effects immediately instead of letting a same-frame `Show` inherit them. |
| `picture_move_preserves_link` | `adjusted_version >= 325` | Picture `Move` (`150`) preserves `link_to_scroll` and ignores bit `25`. |
| `negative_picture_screen_tone` | `adjusted_version >= 306` | Negative-ID pictures (`id < 0`) take the darkening part of `ScreenTone` (`min(255 + offset, 255)`); below `306`, they are not darkened. Positive offsets are added to them in every version. |
| `picture_pattern_last_cell` | `adjusted_version >= 300` (assumed boundary) | A file picture's cell pattern below `0` or past the last cell shows the last cell; below `300` a negative pattern draws nothing. Pattern `0` draws nothing in every version. |
| `missing_name_reads_minus_one` | `adjusted_version >= 340` | Command `250` `-3` by-name reads write `-1` to numeric destinations when the target name is missing. |
| `erased_picture_reads_minus_one` | `adjusted_version >= 340` | Command `124` Picture reads of a 0-frame-erased slot return `-1` (`IN_USE` always returns `0`); below `340`, retained erased slot fields remain readable. |
| `picture_show_preserves_motion` | `adjusted_version >= 350` | Command `150` `Show` over a non-erasing picture preserves interrupted motion/position for all sources; below `350` (Picture Behavior Ver 1), text pictures or different sources keep the picture and its target, but the transition starts at the given position with opacity `0` and otherwise looks like the target. |
| `picture_at_pixel_reads` | `adjusted_version >= 350` | Command `124` reads the topmost picture at a screen pixel (map-position sub-modes `0x9c` and `0x9d`); below it the destination variable is left unchanged. |
| `variable_bit_operators_and_sqrt` | `adjusted_version >= 350` | Command `121` supports combine operators `7..=9` (`\|`, `^`, `<<`) and assignment `12` (`sqrt`); below `350`, `assign 12` leaves `dest` unchanged and `REAL` combines past `6` evaluate to `0.0`. |
| `string_condition_extended_operators` | `adjusted_version >= 350` | Command `112` supports operators `4..=6` (`!contains`, `ends_with`, `regex`); below `350`, they evaluate `false`. |
| `real_angle_adds_full_turn` | `adjusted_version >= 373` | Command `121` `REAL` (`0x02`) mode `assign 9` (`atan2`) truncates `θ + 3600` before `% 3600`; below `373` (and in integer mode across all eras), it computes `(3600 - trunc(-θ)) % 3600`. |
| `real_results_snap` | `adjusted_version >= 369`, and the game's `Game.exe` is not a `3.x` build below `3.694` | A command `121` `REAL` result within a billionth of the next whole number (away from 0) is that number, so `100000 *= 115 / 100` gives `115000`. |
| `real_results_flip` | the game's `Game.exe` is build `3.694` to `3.739`; without it, `adjusted_version` `369` to `372` | A `REAL` result beyond the 32-bit range changes sign, as those builds compute it. Otherwise it stops at `±2,000,000,000`. |
| `event_edges_wrap_every_side` | the game's `Game.exe` is a `3.x` build below `3.739`; without it, `adjusted_version` `300` to `372` | A map event half a step off an edge also blocks across the map on a side that does not loop: one shifted up on the top row at the bottom, one shifted right on the last column at the left. |
| `info_effect_option` | off only when the game's `Game.exe` is older than `3.739` | Command `124` character reads obey "get the value without effect correction": unchecked, the values count the shake and opacity effects. |
| `passability_footprint` | the game's `Game.exe` is a `3.x` build; without it, `adjusted_version >= 300` | Command `124` "passable (tiles and events)" takes a solid event as two half tiles wide: a read of half tile `x` sees one at `x - 1` or `x`. Otherwise the event's exact position is compared. |
| `passability_feet_row` | `adjusted_version >= 340`, and the game's `Game.exe` is not a `3.x` build below `3.553` | In those reads an event without "1x1 Hitbox" takes its feet row, the half row below its position; otherwise the row at its position. With the hitbox it takes both. |
| `direction_above_fields` | off only when the game's `Game.exe` is older than `3.736` | Command `124` character fields `31` (fixed direction) and `32` (above characters); older builds read `0`. |
| `screen_size_sysvars_enabled` | `adjusted_version >= 222` | System variables `116` / `117` read the screen's width and height; below `222`, they read `0` (while internal layout/hover continues using the real screen size). |
| `string_cut_regex_and_temp_db_enabled` | `adjusted_version >= 350` | Command `122` supports `0x40300` (*Cut Source Up To*), `0x40400` (*Regex Replace*), and `0x40500` (*Regex Extract*), and commands `255` / `257` (*TempDB*) execute; below `350`, they are no-ops. |
| `regex_extract_one_enabled` | `adjusted_version >= 367` | Command `122` supports `0x40600` (*Regex Extract (Single Entry)*); below `367`, it leaves the destination unchanged. |
| `picture_info_max_field` | `20` (`< 226`), `22` (`< 300`), `24` (`< 350`), `35` (`>= 350`) | Highest command `124` picture info field answered (`0..=max_field`); fields above it (up to `35`) read `-1`. |
| `find_path_defaults_to_map_loop` | `adjusted_version >= 373` | `FIND_PATH_DIR` follows the map's wrap-around setting when no explicit loop key is given. |
| `shift_v2_tile_passability_slots` | `adjusted_version < 230` | Command `240` shifts variable tile slots `>= 16` past the expanded autotile block. |
| `choice_margins_enabled` | `adjusted_version >= 230 && footer != 0xC2` | Choice window applies margins (`SysVar 26` / `27`) instead of legacy tile sizing. |
| `choice_reads_key_input` | `adjusted_version >= 363` | Choice window honors command `126` key-disable masks. |
| `basic_keys_follow_key_input` | `footer == 0xC2 \|\| adjusted_version < 230` | Legacy input path zeroes disabled confirm/cancel/sub keys for all readers. |
| `message_showing_is_sampled` | `footer == 0xC2 \|\| adjusted_version < 230` | `SysVar 12` (*Message Showing*) reads the frame-start sample during window updates. |
| `pre_v220_system_variables` | the game's `Game.exe` has file version `1.0` (v2.02a, v2.10; `CompatProfile::with_executable`) | Event commands read system variables `113` and up, and `51`, `69`, `70`, `75`, `76` and `83`, as `-1`: these builds do not have them. Their data reads as 2.29, so only the executable can turn this on; it stays off when the version is unknown. |
| `border_width_code` | `adjusted_version >= 300` | Text codes read `\wE[n]` as the border width. In v2 data the code does not exist: messages, choices and text pictures show its characters, backslash included (`\wE[3]` is six characters). `\E` draws a border in every era. |
| `ay_resets_line_height` | `adjusted_version >= 220` | Text code `\ay[n]` also resets the height recorded for the current line, so a smaller font after it sets the next line break. `\ax`, `\mx` and `\my` never reset it. |
| `moving_grace_window` | `adjusted_version >= 331` | Command `124` character field `17` ("Moving?") adds a 4-frame grace counter after movement deltas on hero, followers, and erased map events (on top of the 2-tick history and pixel-delta checks active in all versions). |
| `inline_speed_overshoot` (`InlineSpeedOvershoot`) | `Game.exe` file version first (`2.x` and `1.0`, or `3.x` below `3.273`: `None`; `3.273` to `3.599`: `DeltaClamp`; `3.600` on: `SavedPosMap`; `CompatProfile::with_executable`), else `adjusted_version` (below `327`, below `360`, from `360`) | What the typewriter of a message or text picture does, at a `\sp[n]`, with what its position had run past the code: nothing (`None`), at most one frame's worth of the speed difference on the draw that changes it (`DeltaClamp`), or all of it (`SavedPosMap`). `3.397` to `3.599` are unverified and take `DeltaClamp`. |

> [!TIP]
> **One Source of Truth:** Always read capability booleans from `CompatProfile`. Never compare `adjusted_version` against hardcoded integer literals inside VM opcodes, physics, or rendering modules; keeping every threshold in `crates/wolf-core/src/compat.rs` makes era rules easy to audit in one file.

## Step-by-Step: Adding a New Version Gate

When you find that an older (or newer) WOLF RPG Editor build intentionally behaves differently from `Latest`:

1. **Add one named flag and constant to `crates/wolf-core/src/compat.rs`:**
   Define the version threshold constant, add a clearly documented `bool` field to `CompatProfile`, and derive it inside `CompatProfile::from_adjusted_version`. Keep `CompatProfile::default()` aligned with `CompatProfile::latest()`.

2. **Wire the flag through existing `CompatProfile` plumbing:**
   Consume `compat.<your_flag>` inside the owning subsystem (`event/`, `picture/`, `tile_passability.rs`, `actor/`, etc.). When `EngineHost` boots or transfers data, it pushes `loaded.system_info` compat state atomically into the runner.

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

# 4. Multi-era boot & invariant matrix across the fetched editor builds (2.02a to 3.651, plus 2.24z English) and the two samples
just test-eras

# 5. Rustdoc and documentation portal verification
just doc-check
python3 tools/build_docs.py --fast
```

`just test-eras` runs `crates/wolf-tools/src/bin/check_eras.rs` against locally fetched official editor releases and frozen samples (from `just setup-samples`), verifying `Game.dat` loading, `CompatProfile` / `SystemInfo` classification, boot System Variables, and 120 headless frames with zero skipped opcodes or engine faults.

`cargo run -p wolf-tools --bin check_eras -- --survey <GAMES_DIR>` boots nothing: it reads each game folder's `Game.dat` (a `.wolf` pack in memory only) and prints the footer, text mode, raw words 15 and 18, the `adjusted_version` the footer-only rule gave and the one the header-byte rule gives, plus the `CompatProfile` flags that differ. Use it to see which of your own games a change to the resolution moves.
