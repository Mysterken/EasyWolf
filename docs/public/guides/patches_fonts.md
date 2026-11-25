# Font Overrides, CJK Fallbacks & Glyph Metrics

Learn how EasyWolf resolves font families, handles Japanese and Latin fallback chains, registers custom font files, and validates typography metrics.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#recipe--supplying-custom-fonts-via-overlay-patches">Recipe: Supplying Custom Fonts via Overlay Patches</a></li>
    <li><a href="#recipe--resolving-missing-cjk--latin--and-symbol-glyphs">Recipe: Resolving Missing CJK, Latin, and Symbol Glyphs</a></li>
    <li><a href="#recipe--testing--calibrating-translation-typography">Recipe: Testing & Calibrating Translation Typography</a></li>
    <li><a href="#technical-reference--font-slots--resolution-machinery">Technical Reference: Font Slots & Resolution Machinery</a></li>
  </ul>
</details>

<div class="interactive-typography-sandbox" id="typo-sandbox">
  <div class="sandbox-header">🔤 Interactive WOLF RPG Typography Simulator</div>
  <div class="sandbox-body">
    <div class="sandbox-input-col">
      <label for="typo-input">Enter WOLF Tagged Text:</label>
      <textarea id="typo-input" rows="4">@c[3]Hero:@c[0] We found @c[1]500 Gold@c[0] in the chest!
@s[18]@bVictory!@b@s[14] All party attributes increased.</textarea>
      <div class="sandbox-hint">Supported tags: <code>@c[0..7]</code> (colors: 0=White, 1=Blue, 2=Red, 3=Yellow, 4=Green, 5=Purple, 6=Gray, 7=Orange), <code>@s[size]</code>, <code>@b</code> (bold toggle), <code>\n</code> (line break)</div>
    </div>
    <div class="sandbox-preview-col">
      <label>Live WOLF Textbox Preview (Simulated GDI Rasterization):</label>
      <div class="wolf-textbox-sim" id="typo-output"></div>
    </div>
  </div>
</div>

## Recipe: Supplying Custom Fonts via Overlay Patches

You can bundle replacement or translation fonts without modifying original game archives by placing `.ttf`, `.otf`, or `.ttc` files into your patch directory.

### Step 1: Place Font Files in Recognized Folders
The engine's Virtual File System scans the game root and active patch layers (descending up to 4 folders deep). Place your font file in one of the following directories:

```text
GameRoot/
├── patches/
│   └── 01-translation-en/
│       ├── fonts/
│       │   └── CustomFont.ttf    # Discovered automatically by FontLibrary
│       └── BasicData/
│           └── Game.dat          # (Optional) Points Slot 0/1/2/3 to "CustomFont"
└── EasyWolf
```

Recognized font directories include:
- `fonts/` and `Font/`
- `Data/Font/` and `Data/fonts/`
- `System/`
- Game root (`""`)

### Step 2: Match the Game's Family Name (Zero-Config Override)
If your replacement font shares the family name requested in `Game.dat` (for example, `Meiryo`, `Yu Gothic`, `MS Gothic`, or `Segoe UI`), EasyWolf automatically prioritizes the file from your patch layer over any host system font. You do not need to edit `Game.dat`.

> [!NOTE]
> **The name must be a family name, as in Windows GDI.** A font's *full name* (for example `JK Gothic M Medium`, the full name of the family `JK Gothic M`) or its PostScript name does not find it. A `Game.dat` that names such a face is drawn by the game in **MS Gothic** (the face Windows picks for a name it does not know), and so is it here when the host has MS Gothic.

> [!IMPORTANT]
> **Supported & Refused Formats:**
> - **Supported:** TrueType (`.ttf`), OpenType (`.otf`), and TrueType Collections (`.ttc`).
> - **Decoded in RAM only:** Keyless wrapped fonts (`*.ttf.wolfx`, `*.otf.wolfx`, `*.ttc.wolfx`) are decoded strictly in volatile memory (never extracted to disk) after validating an SFNT/TTC header, or fall back to an open-source font if disabled (`--no-default-features`) or invalid. Any *other* `.wolfx` file is not a font exception: it halts playback (see [Pro Protection and `.wolfx` Files](packaging_assets.md#3-pro-protection-and-wolfx-files)).
> - **Refused:** Legacy Windows bitmap fonts (`*.fnt`) are intentionally rejected by magic header verification.

---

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

---

## Recipe: Testing & Calibrating Translation Typography

To verify that translated dialogue fits within the message window without overflowing or causing unintended line breaks, you can calibrate text using three methods:

1. **In-Game Diagnostic HUD:** Launch the game and press <kbd>F1</kbd> to inspect live typography metrics, active font weights, and text wrapping boundaries directly over dialogue scenes.
2. **Interactive Typography Sandbox:** Use the live interactive typography simulator above on this page to test escape codes, font sizes, and line-wrapping interactively in your browser.
3. **Headless Engine CLI (for developers):** If building from source, developers can run the headless typography verifier:
   ```bash
   cargo run -p wolf-host --example inspect_typography -- "Hero: We found 500 Gold!" 14
   ```

### Formatting Tags & International Characters

- **Line Height & Spacing:** Use `\space[pixels]` inside dialogue commands to adjust vertical line clearance, or `@s[size]` / `\f[size]` to scale font sizes for localized text.
- **European Diacritics (`á, é, í, ó, ú, ñ, ¿, ¡, ç, è, ê, ü`):** WOLF RPG 2.x games default to Shift-JIS (`CP932`). Translators working with WOLF 2.x must ensure their translation tools encode European characters within CP932 windows or upgrade the project mode byte in `Game.dat` to UTF-8 (`0x55`). WOLF 3.x games natively support full UTF-8.

---

## Technical Reference: Font Slots & Resolution Machinery

### `Game.dat` Font Slots

The project header (`Game.dat`) specifies **four font family slots**:

| Slot | Role | Default Weight / Resolution | Behavior when Unspecified or Missing |
| :--- | :--- | :--- | :--- |
| **Slot 0** | **Primary Font** | Weight `500` (Medium/Semibold) from System Variable 125 (`lfWeight = Thick * 100`) | A name that is no family probes `Yu Gothic UI` then `MS Gothic` where the host has them; an unnamed primary font, or a host without MS Gothic, falls back to system Japanese sans-serifs (`Meiryo`, `Yu Gothic`, `MS Gothic`), then Linux/Android sans-serifs |
| **Slot 1** | **Sub-Font 1** | Derived from family name (e.g. `Black` → 900, `Bold` → 700, `Semibold` → 600) | If empty or missing, falls back to **Slot 0 (Primary Font)** |
| **Slot 2** | **Sub-Font 2** | Derived from family name | If empty or missing, falls back to **Slot 0 (Primary Font)** |
| **Slot 3** | **Sub-Font 3** | Derived from family name | If empty or missing, falls back to **Slot 0 (Primary Font)** |

### Family Normalization & Japanese Aliases
Japanese font names stored in `Game.dat` often use full-width characters or vertical writing prefixes. EasyWolf normalizes these automatically:
- Trims leading `@` or full-width `＠` (used by Windows GDI for vertical text layout).
- Canonicalizes Japanese family aliases:
  - `MS ゴシック` / `MS Pゴシック` → `MS Gothic` / `MS PGothic`
  - `MS 明朝` / `MS P明朝` → `MS Mincho` / `MS PMincho`
  - `メイリオ` → `Meiryo`
  - `游ゴシック` / `游明朝` → `Yu Gothic` / `Yu Mincho`
  - `ヒラギノ角ゴ` → `Hiragino Sans`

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
