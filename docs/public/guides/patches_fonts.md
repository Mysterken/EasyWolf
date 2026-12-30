# Font Overrides, CJK Fallbacks & Glyph Metrics

Override game fonts via overlay patches, fix missing Japanese or symbol glyphs, and test WOLF RPG text escape codes.

<div class="interactive-typography-sandbox" id="typo-sandbox">
  <div class="sandbox-header">Interactive WOLF RPG Typography Simulator</div>
  <div class="sandbox-body">
    <div class="sandbox-input-col">
      <label for="typo-input">Enter WOLF RPG Tagged Text:</label>
      <textarea id="typo-input" rows="4">\c[4]Hero:\c[0] We found \c[2]500 Gold\c[0] in the chest!
\f[18]\E\r[勝利,しょうり]!\N\f[14] All party attributes increased.</textarea>
      <div class="sandbox-hint">Supported codes: <code>\c[0..7]</code> (colors), <code>\f[size]</code> (font size), <code>\E</code> / <code>\N</code> / <code>\wE[n]</code> (text border), <code>\r[base,ruby]</code> (furigana), newline</div>
    </div>
    <div class="sandbox-preview-col">
      <label>Live WOLF Textbox Preview:</label>
      <div class="wolf-textbox-sim" id="typo-output"></div>
    </div>
  </div>
</div>

## Recipe: Supplying Custom Fonts via Overlay Patches

You can bundle replacement or translation fonts without modifying original game archives by placing `.ttf`, `.otf`, or `.ttc` files into your patch directory.

### Step 1: Place Font Files in Recognized Folders
EasyWolf scans the game root (and enabled Android patch layers) descending up to 4 folders deep. Place your font file in one of these directories inside your game folder (or inside `Data/Font/` in an Android patch ZIP):

```text
MyGame/
├── Game.exe
├── fonts/
│   └── CustomFont.ttf    # Discovered automatically by FontLibrary
└── Data/
    └── BasicData/
        └── Game.dat      # (Optional) Points Slot 0/1/2/3 to "CustomFont"
```

Recognized font directories include:
- `fonts/` and `Font/`
- `Data/Font/` and `Data/fonts/`
- `System/`
- Game root (`""`)

### Step 2: Match the Game's Family Name (Zero-Config Override)
If your replacement font shares the family name requested in `Game.dat` (for example, `Meiryo`, `Yu Gothic`, `MS Gothic`, or `Segoe UI`), EasyWolf automatically prioritizes the file from your patch layer over any host system font. You do not need to edit `Game.dat`.

> [!NOTE]
> **Which names find a font.** A family name finds any font. A font shipped with the game is also found by its *full name* (for example `JK Gothic M Medium`, the full name of the family `JK Gothic M`), or by either name followed by `.ttf`, `.otf` or `.ttc`. An installed font is found by its family name or its full name (the full name picks that exact face, such as `Georgia Bold Italic`), but not by a file name. A PostScript name finds nothing. A name that finds no face is drawn in a stand-in when the host has it: **MS Gothic** before Ver 3.00, **Yu Gothic UI** from Ver 3.00.

> [!IMPORTANT]
> **Supported & Refused Formats:**
> - **Supported:** TrueType (`.ttf`), OpenType (`.otf`), and TrueType Collections (`.ttc`).
> - **Decoded in RAM only:** Keyless wrapped fonts (`*.ttf.wolfx`, `*.otf.wolfx`, `*.ttc.wolfx`) are decoded strictly in volatile memory (never extracted to disk) after validating an SFNT/TTC header, or fall back to an open-source font if invalid or if `wolf-parsers` was built without the [`default-framing`](../tutorials/building_from_source.md#parser-feature-default-framing) feature. Any *other* `.wolfx` file is not a font exception: it halts playback (see [Pro Protection and `.wolfx` Files](packaging_assets.md#3-pro-protection-and-wolfx-files)).
> - **Refused:** Legacy Windows bitmap fonts (`*.fnt`) are intentionally rejected by magic header verification.

## Recipe: Resolving Missing CJK, Latin, and Symbol Glyphs

When playing on non-Windows platforms (Linux, Android, macOS), games requesting Windows typefaces automatically resolve missing glyphs through prioritized fallback chains.

### Resolving Missing Japanese / CJK Text
If a game displays fallback bitmap glyphs instead of scalable text:
- **On Linux:** Install standard Japanese CJK fonts:
  ```bash
  sudo apt install fonts-noto-cjk fonts-ipafont fonts-takao
  ```
- **On WSL:** EasyWolf automatically mounts and indexes Windows fonts from `/mnt/c/Windows/Fonts` (`YuGothR.ttc`, `meiryo.ttc`, `msgothic.ttc`).
- **On Android:** EasyWolf automatically queries `/system/fonts` and `/product/fonts` for `NotoSansCJK-Regular.ttc`.
- **In an Overlay Patch:** Drop any Japanese font (e.g. `NotoSansJP-Regular.ttf`) into your patch's `fonts/` folder.

### Latin & Western Metric Compatibility
When a game uses Windows sans-serifs (`Segoe UI`, `Arial`, `Tahoma`, `Verdana`, `Calibri`), EasyWolf selects metric-compatible substitutes (`Liberation Sans`, `Arimo`, `Noto Sans`, `Roboto`) to preserve original Japanese message window line breaks and avoid text overflow.

On Linux, macOS and the web player, a game that asks for `Segoe UI` where none is installed is drawn with Selawik, which has Segoe UI's metrics and ships with EasyWolf as `EasyWolf UI`. Characters it lacks, such as Greek, Cyrillic and Japanese, come from the substitute above. Only the regular weight of Selawik stands in, so bold and italic requests keep the usual substitute.

## Recipe: Testing & Calibrating Translation Typography

To verify that translated dialogue fits within the message window without overflowing or causing unintended line breaks, you can calibrate text using three methods:

1. **In-Game Diagnostic HUD:** Press `F1` during dialogue in `wolf-desktop` to inspect live typography metrics and wrapping bounds.

2. **Interactive Typography Sandbox:** Use the simulator above to preview standard WOLF escape codes (`\c[n]`, `\f[n]`, `\E`/`\wE[n]`, `\r[base,ruby]`).

3. **Headless Engine CLI (for developers):** Run the headless typography verifier from a source checkout:
   ```bash
   cargo run -p wolf-tools --bin inspect_typography -- "Hero: We found 500 Gold!" 14
   ```

### Formatting Tags & International Characters

- **Line Height & Font Size:** Use `\space[pixels]` inside dialogue commands to adjust line spacing, `\f[size]` to change font size, and `\E` / `\N` / `\wE[width]` to control text outlines.

- **European Diacritics (`á, é, í, ó, ú, ñ, ¿, ¡, ç, è, ê, ü`):** WOLF RPG 2.x games default to Shift-JIS (`CP932`). Translators working with WOLF 2.x must keep characters within CP932 or switch the project mode byte in `Game.dat` to UTF-8 (`0x55`). WOLF 3.x games support UTF-8 natively.

## Technical Reference: Font Slots & Resolution Machinery

### `Game.dat` Font Slots

The project header (`Game.dat`) specifies **four font family slots**:

| Slot | Role | Default Weight / Resolution | Behavior when Unspecified or Missing |
| :--- | :--- | :--- | :--- |
| **Slot 0** | **Primary Font** | Weight `500` (Medium/Semibold) from System Variable 125 (`lfWeight = Thick * 100`) | A name that finds no face takes `MS Gothic` then `Yu Gothic UI` before Ver 3.34, the reverse from Ver 3.34, where the host has them; an unnamed primary font takes `MS UI Gothic`, then `Meiryo UI`, then `MS Gothic`; a host without these falls back to system Japanese sans-serifs (`Meiryo`, `Yu Gothic`, `MS Gothic`), then Linux/Android sans-serifs |
| **Slot 1** | **Sub-Font 1** | Derived from family name (e.g. `Black` → 900, `Bold` → 700, `Semibold` → 600) | If empty or missing, falls back to **Slot 0 (Primary Font)** |
| **Slot 2** | **Sub-Font 2** | Derived from family name | If empty or missing, falls back to **Slot 0 (Primary Font)** |
| **Slot 3** | **Sub-Font 3** | Derived from family name | If empty or missing, falls back to **Slot 0 (Primary Font)** |

### Changing Fonts While the Game Runs

Games built for Ver 3.693 and later can replace these fonts from events by writing a family name to a system string. Earlier builds ignore the write.

| System string | Font replaced |
| :--- | :--- |
| `9900062` | Primary font (slot 0) |
| `9900063` to `9900065` | Sub-fonts 1 to 3 |
| `9900067` | Default UI font, which the key input box uses |

Writing an empty string restores the font from `Game.dat`. Saved states keep the replacement.

### Family Normalization & Japanese Aliases
Japanese font names stored in `Game.dat` often use full-width characters or vertical writing prefixes. EasyWolf normalizes these automatically:
- Trims leading `@` or full-width `＠` (used by Windows GDI for vertical text layout).
- Canonicalizes Japanese family aliases:
  - `MS ゴシック` / `MS Pゴシック` → `MS Gothic` / `MS PGothic`
  - `MS 明朝` / `MS P明朝` → `MS Mincho` / `MS PMincho`
  - `メイリオ` → `Meiryo`
  - `游ゴシック` / `游明朝` → `Yu Gothic` / `Yu Mincho`
  - `ヒラギノ角ゴ` → `Hiragino Sans`

### Half-Width Latin in Stand-In Fonts
`MS Gothic`, `MS Mincho` and the two BIZ UD families draw every Latin letter half a character wide, and games place text by that width, some of them one letter at a time. Where the host has none of the one a game asks for (Android, Linux, macOS), EasyWolf draws printable ASCII with the stand-in font's own half-width letters (its OpenType `hwid` feature, which the Noto CJK fonts have). A stand-in without them keeps its proportional letters.

### Secondary Glyph Fallback Chains
1. **Japanese Fallback Chain (`JAPANESE_FALLBACKS`):**
   `Meiryo UI` → `MS UI Gothic` → `MS PGothic` → `Meiryo` → `MS Gothic` → `Yu Gothic` → `Noto Sans CJK JP` → `IPAexGothic` → `VL Gothic`
2. **Arabic Fallback Chain (`ARABIC_FALLBACKS`):**
   `Noto Naskh Arabic` → `Noto Sans Arabic` → `Arial` → `Segoe UI` → `Tahoma`
3. **Symbol Fallback Chain (`SYMBOL_FALLBACKS`):**
   `Segoe UI Symbol` → `DejaVu Sans` → `Noto Sans Symbols 2` → `Segoe UI Emoji` → `Apple Symbols` (e.g. for shop checkmarks `✔` `U+2714`)
4. **Built-in 8×8 Bitmap Font:** Guaranteed fail-safe rendering so text never crashes the engine.

### Text Encoding, Mode Bytes & Mojibake

WOLF RPG data files and string tables store text according to the engine version:

| WOLF RPG Version | Mode Byte | String Encoding | Storage Details |
| :--- | :--- | :--- | :--- |
| **WOLF RPG 2.x** | `0x00` | **Shift-JIS (`CP932`)** | Japanese double-byte encoding; ASCII characters are single-byte |
| **WOLF RPG 3.x+** | `0x55` | **UTF-8** | Variable-width Unicode; full multilingual support |

- `wolf_parsers::text::WolfString` evaluates the file mode byte (`0x00` vs `0x55`).
- Shift-JIS decoding uses `encoding_rs::SHIFT_JIS`, which maps Windows CP932 extensions and gracefully replaces unmapped bytes with `U+FFFD` instead of failing.
- Strips trailing single null terminators (`\0`) automatically.
- Typewriter character progression in message windows (`System Variable 9`) calculates byte lengths dynamically according to the active encoding so pauses and voice blips trigger on true character boundaries.

> [!NOTE]
> For the internal architectural design of `FontLibrary`, GDI parity emulation, and `skrifa` / `zeno` rasterization, see the [wolf-host Architecture Deep Dive](../explanation/internals_host.md#pure-rust-font-discovery-and-typography-fontdb--skrifa).
