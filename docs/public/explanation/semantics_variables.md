# Variable Arithmetic & PRNG

Field-level specification of 32-bit saturating integer arithmetic, division behaviors, address spaces, and pseudo-random generation.

## Numeric Reference Address Ranges

In WOLF RPG event bytecode, integer operands represent either literal numbers or references to variable stores, depending on their magnitude. Reference ranges in EasyWolf match `Game.exe` and standard database conventions:

| Range | Address Formula | Description / Scope |
|---|---|---|
| `< 1_000_000` | Literal value | All values below 1,000,000 (and all negative numbers) evaluate as literal constants. |
| `1_000_000`–`1_099_999` | `1_000_000 + 10 * e + n` | Self variable $n \in [0, 9]$ of map event $e$ on the current map. |
| `1_100_000`–`1_100_009` | `1_100_000 + n` | Self variable $n \in [0, 9]$ of the currently running map event. |
| `1_600_000`–`1_600_099` | `1_600_000 + n` | Common self variable $C[n]$ of the running common event ($n \in [0, 99]$; $5..10$ hold strings). |
| `2_000_000`–`2_999_999` | `2_000_000 + n` | Normal integer variable $V[n]$ (`SysDataBase` type 14). |
| `3_000_000`–`3_099_999` | `3_000_000 + n` | String variable $S[n]$ (`SysDataBase` type 4; span: 100,000). |
| `8_000_000`–`8_999_999` | `8_000_000 + x` | Read-only dynamic random number in $[0, x]$ generated on each read. |
| `9_000_000`–`9_099_999` | `9_000_000 + n` | System variable $n$ (span: 100,000; e.g., `9000013` Event Active, `9000036` Hero Shadow Graphic aliasing `9180005`, `9000095` BGM Volume, `9000104`/`105` Camera X/Y, `9000110` PRNG Seed, `9000122` Map Zoom Smooth, `9000123` Next Picture Nearest). |
| `9_100_000`–`9_179_999` | `9_100_000 + 10 * e + f` | Field $f$ of map event $e$ on the current map. Numeric fields `0..=8` are writable (`0..=3` slide the actor at move speed to target tile/half-tile coordinates, `4` height, `5` shadow byte `& 0xFF`, `6` facing `1..=9` normalized by diagonal sprites, `7..=8` pixel offset X/Y); string field `9` changes the sprite sheet. |
| `9_180_000`–`9_180_059` | `9_180_000 + 10 * c + f` | Field $f$ of character $c$ ($c = 0$ hero, $c \in [1, 5]$ followers). On the hero ($c = 0$), fields `0..=3` (tile X/Y and half-tile X/Y) are writable and slide the hero toward the target coordinate at its move speed while keeping system variable `35` (`SYSTEM_HERO_MOVING`) at `1`; fields `4` (height), `5` (shadow byte `& 0xFF`, `255` = none; aliases `Sys[36]` / `9_000_036`), `6` (facing `1..=9`), and `7..=8` (pixel offset X/Y) are also writable. On followers ($c \in [1, 5]$), field `5` (shadow) is writable (`-1` inherits the hero's shadow, `<= -2` hides the shadow, `>= 0` uses the low byte). Writing `Sys[36]` reads back at once through `Sys[36]` and `9_180_005`, but is drawn and read by command `124` field `8` only from the next tick (Game.exe copies `Sys[36]` once a frame). By contrast, writing `9_180_005` or `9_180_015..=9_180_055` updates the character's drawn shadow byte (`value & 0xFF`) immediately for same-tick rendering and `124` field `8` reads, and the next frame's update normalizes `-1` / `<= -2`. |
| `9_190_000`–`9_199_999` | `9_190_000 + f` | Field $f$ of the currently running map event ("this event"); supports the same writable numeric fields `0..=8` and string field `9` as `9_100_000` when running in a map event scope. |
| `9_900_000`–`9_999_999` | `9_900_000 + n` | System string $n$ (span: 100,000). Strings 40–49 hold the option texts of the last Show Choices (102) window, formatting codes such as `\img[..]` kept, and are cleared when the next window opens. String 73 (read) is the name of the current basic data folder, and 76 (read) the operating system's language, `Japanese` or `English`. |
| `15_000_000`–`15_999_999` | `15_000_000 + 100 * y + n` | Common self variable $C[n]$ of specific common event $y \in [0, 9999]$ ($n \in [0, 99]$). |
| `1_000_000_000`–`1_099_999_999` | `1_000_000_000 + r` | Cell of User Database ($10^8$ window): type $r / 10^6$, data $(r \% 10^6) / 100$, field $r \% 100$. |
| `1_100_000_000`–`1_199_999_999` | `1_100_000_000 + r` | Cell of Changeable Database ($10^8$ window): type $r / 10^6$, data $(r \% 10^6) / 100$, field $r \% 100$. |
| `1_300_000_000`–`1_399_999_999` | `1_300_000_000 + r` | Cell of System Database ($10^8$ window): type $r / 10^6$, data $(r \% 10^6) / 100$, field $r \% 100$. |

## Saturating Arithmetic Clamps

Unlike standard x86 C++ which might invoke undefined behavior on integer overflow, WOLF RPG Editor enforces 64-bit intermediate calculations clamped to signed 32-bit bounds:

- **Global Variable Limit:** `VARIABLE_LIMIT = 2_000_000_000` ($\pm 2 \times 10^9$). All addition (`+`), subtraction (`-`), and multiplication (`*`) in Command 121 saturate to $[-2{,}000{,}000{,}000, 2{,}000{,}000{,}000]$.
- **Operation Clamp Flag:** If bit `0x01` (`variable_flags::CLAMP`) is set on the operation header, the result is clamped to `±VARIABLE_CLAMP_LIMIT` ($\pm 999{,}999$).

## Division by Zero and Modulo Rules

WOLF RPG Editor implements defensive arithmetic to prevent hardware traps:

- **Command 121 (Variable Operation):** Division and modulo map a divisor of `0` to `1` (`nonzero(b)` maps `0 -> 1`):
  - **Division by Zero:** $a / 0 = a / 1 = a$. The dividend is returned unchanged.
  - **Modulo by Zero:** $a \bmod 0 = a \bmod 1 = 0$. Evaluates safely to `0`.
- **Command 250 (Database Operation):** If a database operation attempts division or modulo by zero (`op == 4` or `op == 5`), the evaluator yields `None`, aborting the assignment and leaving the target database cell unmodified.
- **Command 250 (`-3` / `DB_NAME` reads):** When a read (`mode == 1`) targets `-3` in `data` and/or `field`, the operand's by-name flag decides whether an index or a name is returned:
  - `data == -3 && field == -3`: reads the resolved `type_index` as a numeric assignment when `type_name` (`0x10000`) is set, or the type name as a string (`=` / `+=`) when clear.
  - `field == -3` (`data != -3`): reads the resolved `data_index` as a numeric assignment when `data_name` (`0x20000`) is set, or the row name (resolved via [Row Names](../reference/formats_database.md#row-names)) as a string when clear.
  - `data == -3` (`field != -3`): reads the resolved `field_index` as a numeric assignment when `field_name` (`0x40000`) is set, or the field name as a string when clear.
  - From Ver 3.40 (`adjusted_version >= 340`), when a by-name `-3` lookup misses (`NameRead::Missing`) and the destination is a numeric variable, `-1` is applied with the command's assignment operator instead of leaving the destination unchanged.
- **Command 250 (`Use Variable[X]`, Form `1`):** When `mode == 0` (write) and `flags & 0x0F == 1`, `value` is dereferenced once as an integer variable reference (`X = scope.get_int(value)`) before reading the target integer or string variable `X` to store into the database cell.
- **Command 250 (writes across types):** A write converts its source to the cell's type. A string source (a string variable or a literal) has its value codes expanded, and a numeric cell takes the number the text starts with (`0` when it starts with none). A numeric source written to a string cell becomes its decimal text. The command's assignment operator then applies as usual.
- **Command 122 (`<<GET_IMAGE_ARGB_X=x/Y=y>>file`):** Answers the alpha, red, green and blue of one pixel (`0..=255`) on four lines. `file` is looked for under `Data/` first. It answers `<<NotFound>>` for a missing or unreadable image (PNG and JPEG are decoded), `<<X_Y_Over>> maxX=w/maxY=h` for a point outside it, and `<<InvalidFileName>>` for an empty or rooted path or one with `..`. The host keeps recently decoded images so that repeated reads are cheap.
- **Command 122 / 112 (text-code markers, string cuts, regex, missing files):** Command 122 (`String Operation`) and Command 112 (`Condition String`) compile recognized inline formatting, color, icon, and alignment codes into `0x01`-prefixed atomic markers while leaving value-expanded file paths and regex patterns plain; `STRING_CUT_FIRST_CHARACTER` consumes an entire marker in one cut so typewriter loops emit icons cleanly. Strings the WOLF RPG runtime compiled itself (game data and its saves) write numbers in fewer digits, with a bias per code; the engine reads those forms too. Command 122 also supports `0x40000` (`strip_markers`, removing formatting/color/icon/alignment markers and ruby readings while keeping ruby base text, line breaks verbatim, and re-escaping `\` back into `\x01\x02\x01`), `0x40300` (cutting the source string up to a delimiter and keeping the remainder in the source variable, or `"<<NotFound>>"` untouched), and both `0x40500` (all matches) / `0x40600` (single-entry capture group 1) regex extraction. Command 122 `Load File` assigns `"<NoFile>"` (`STRING_NO_FILE`) when a requested file cannot be opened.

## Park-Miller MINSTD PRNG

WOLF RPG Editor does **not** use the standard MSVCRT LCG. Instead, `Game.exe` runs a 31-bit Park-Miller "MINSTD" multiplicative congruential generator:

$$X_{n+1} = (X_n \times 16807) \bmod (2^{31} - 1)$$

Key implementation invariants in `SeededRandom`:
- **Modulus:** $2^{31} - 1 = 2{,}147{,}483{,}647$ (`0x7FFF_FFFF`).
- **Multiplier:** $16{,}807$.
- **Rejection Ceiling:** If the stepped state exceeds $2{,}000{,}000{,}000$ (`REJECTED_ABOVE`), it is discarded and stepped again until a value $\le 2{,}000{,}000{,}000$ is produced.
- **Default Seed:** `0x5745_4F4C` (ASCII `"WEOL"`). If a seed of `0` is passed, the engine defaults to `DEFAULT_SEED`.
- **System Variable 110:** Reading system variable 110 inspects the current PRNG state; writing system variable 110 reseeds the generator. Save files record this state and a load puts it back, so reloading one save repeats its rolls. A save with no state (or 0), a return to the title and a restart leave the running generator going.

---

## Next Steps & Related Documentation

- **Interactive Explorer:** Test address ranges in the live [Interactive Variable Address Resolver](internals_core.html#var-resolver-widget).
- **Physical Kinematics:** Read how variables drive coordinates in [Tile Movement &amp; Collision Physics](semantics_physics.md).
- **Database Formats:** Review the binary storage of User/Variable databases in [Database Format Specification](../reference/formats_database.md).
- **Opcode Implementation:** See how Command 121 and 250 are executed in [Implementing VM Opcodes](../guides/contrib_opcodes.md).
