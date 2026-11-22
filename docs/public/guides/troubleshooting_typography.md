# Troubleshooting: Typography & Text Rendering

Diagnose and resolve missing glyphs, line-wrap issues, and character encoding mojibake.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#mojibake--garbled-japanese-characters">Mojibake (Garbled Japanese Characters)</a></li>
    <li><a href="#missing-cjk-glyphs--blank-boxes">Missing CJK Glyphs & Blank Boxes</a></li>
    <li><a href="#unexpected-textbox-line-wrapping">Unexpected Textbox Line Wrapping</a></li>
    <li><a href="#fontconfig-diagnostic-commands">Fontconfig Diagnostic Commands</a></li>
  </ul>
</details>

<div class="comparison-slider-container">
  <div class="comparison-after">
    <div style="font-size: 20px; font-weight: bold; margin-bottom: 6px;">勇者よ、旅立ちの時が来た！</div>
    <div style="font-size: 13px; opacity: 0.85;">EasyWolf CJK Dynamic Fallback (Clear Noto Sans / MS Gothic metrics)</div>
    <span class="comparison-label">✨ EasyWolf</span>
  </div>
  <div class="comparison-before">
    <div style="font-size: 20px; font-weight: bold; margin-bottom: 6px;">ÅlŠÔ‚±‚ñ‚É‚¿‚Í □□□</div>
    <div style="font-size: 13px; opacity: 0.85;">Encoding Mismatch (Shift-JIS misinterpreted as CP1252 / Missing CJK)</div>
    <span class="comparison-label">❌ Mojibake</span>
  </div>
  <div class="comparison-divider"></div>
</div>
<p style="text-align: center; font-size: 12px; opacity: 0.7; margin-top: -10px;">Drag the center slider to compare corrupted mojibake vs clean EasyWolf typography rendering.</p>

## Mojibake (Garbled Japanese Characters)

### Symptoms
Dialogue text renders as random symbols (`ÅlŠÔ`, `‚±‚ñ‚É‚¿‚Í`) instead of Japanese or translated characters.

### Cause
The game files are encoded in **Shift-JIS** (`CP932`), but the system or editor attempted to read them as UTF-8 or Windows-1252.

### Solution
- EasyWolf automatically detects Shift-JIS vs UTF-8. If text was re-saved in an editor with a wrong encoding without a UTF-8 BOM, restore the original file or convert it cleanly:
  ```bash
  iconv -f SHIFT-JIS -t UTF-8 original.txt > translated.txt
  ```

## Missing CJK Glyphs & Blank Boxes

### Symptoms
Kanji or Kana characters display as empty rectangular boxes (`□`).

### Cause
The host system lacks a CJK font, or fontconfig is unable to locate Japanese glyphs.

### Solution
Install Japanese fonts on your system, or supply a standalone font file:
- **Ubuntu/Debian:** `sudo apt-get install fonts-noto-cjk fonts-takao`
- **Fedora/RHEL:** `sudo dnf install google-noto-sans-cjk-fonts`
- **Arch Linux:** `sudo pacman -S noto-fonts-cjk`
- **macOS:** Built-in `Hiragino Sans` is used automatically. Or install Noto via Homebrew: `brew install --cask font-noto-sans-cjk-jp`
- **Zero-Config File Drop (Any Platform / Android):** Place any standard Japanese `.ttf` or `.otf` file (such as Noto Sans CJK JP) directly in your game directory or `fonts/` folder.

### The window title and the developer panel

The title bar is drawn by your desktop, not by EasyWolf, so a game with a Japanese title shows boxes there until the system has a Japanese font (on WSLg the title bar is drawn by Weston, which only knows the fonts installed in the distribution). Installing one of the packages above fixes it. The developer panel (<kbd>F1</kbd>) draws Japanese file names and strings with the same fonts as the game, so it needs no separate setup: if the game's own text shows, so does the panel.

## Unexpected Textbox Line Wrapping

### Symptoms
English or translated dialogue text wraps prematurely to the next line or overflows the dialogue frame border.

### Cause
Original WOLF RPG Editor dialogue windows are calibrated for fixed Japanese character cells (typically 12px or 16px monospace cells). English and Western alphabets have variable glyph advances, causing word-wrapping algorithms to trigger early, or long words without whitespace to clip outside the presentation window.

### Solution

**For Players & Modders:**
1. **Drop a Condensed Font:** Place a condensed or narrow proportional font (e.g., `LiberationSansNarrow.ttf` or `Arimo.ttf`) renamed to `font.ttf` or the game's font name in the game folder.
2. **In-Game Display Scaling:** Press <kbd>F2</kbd> to open settings, or press <kbd>F4</kbd> to cycle window scaling factor to 2x or 3x for crisper, unclipped rendering.

**For Game Authors & Translators:**
1. **Dialogue Font Tags:** Use the `\f[size]` escape code in event commands to scale dialogue down (e.g., `\f[12]` or `\f[10]`), or use `\font[1]` to select a condensed sub-font:
   ```text
   \f[12]The ancient chest unlocks with a heavy click!\f[14]
   ```
2. **Developer Calibration CLI:** If building from source, developers can measure word advances and ink bounds via:
   ```bash
   cargo run -p wolf-host --example inspect_typography -- "The ancient chest unlocks with a heavy click!" 12
   ```
   The same example renders the four typography calibration cards that `tools/calibrate_typography.py` compares against native captures; `--hinted` draws them with the fonts' TrueType hints run, which the engine itself leaves off (the stem dilation was fitted to unhinted outlines):
   ```bash
   cargo run -p wolf-host --example inspect_typography -- --render-calibration-card A card_a.png --font msgothic.ttc --hinted
   ```

## Fontconfig Diagnostic Commands

Test font resolution and verify which family fontconfig selects on Linux:
```bash
# Verify what maps to the game's requested Windows family
fc-match "MS Gothic"
fc-match "Meiryo"
fc-match "Yu Gothic"

# Verify Noto Sans CJK JP availability
fc-match "Noto Sans CJK JP"
```
