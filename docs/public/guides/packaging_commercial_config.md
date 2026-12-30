# Commercial Distribution & Engine Configuration (`easywolf.toml`)

When shipping a WOLF RPG game on Steam, itch.io, Google Play, or the web, you can control how EasyWolf presents and runs your game without compiling a custom engine. Place an optional `easywolf.toml` manifest in your game folder (or generate it from the Export sheet's **Distribution Profile** section).

## Quick Start: GUI or CLI

### Option A: Console Shelf (GUI)
1. Open your game's action menu and choose **Export / Package...** (or drop your game folder onto EasyWolf and choose **Package for Platforms...**).
2. Expand the **Distribution Profile** section to pick a preset (`Full`, `Commercial`, `Minimal`, `Kiosk`), toggle the Settings Menu / Quick Actions / Developer HUD, configure Desktop startup window behavior, and choose your Control Mode / WASD / On-Screen Buttons.
3. Click **Save `easywolf.toml`** to write the manifest into your game folder so you can version-control it and reuse it across future exports.

### Option B: `easywolf.toml` + CLI (`wolf-desktop --pack`)
Create an `easywolf.toml` file beside `Data/` (or `Game.exe`):

```toml
schema = 1
preset = "commercial"
```

When you run `wolf-desktop --pack`, EasyWolf automatically discovers `<game>/easywolf.toml` and bundles it into every target (`easywolf.toml` on Windows/Linux, `Contents/Resources/easywolf.toml` on macOS, `assets/easywolf.toml` in Android APKs, and `easywolf.toml` inside Web `game.zip`).

You can also override the manifest or preset on the command line:

```bash
# Apply a preset without creating easywolf.toml first
wolf-desktop --pack path/to/MyGame --targets all --preset commercial

# Use an explicit manifest file
wolf-desktop --pack path/to/MyGame --targets windows,android --config ./release.toml
```

## Built-in Presets

| Preset | Settings Menu | Quick Actions | Dev HUD (`F3`) | Locked Off by Default | Best For |
| :--- | :---: | :---: | :---: | :--- | :--- |
| **`full`** *(unpackaged default)* | On | On | On | *(none)* | Personal play, testing, launcher shelf |
| **`commercial`** *(manifest default)* | On | Desktop: Off<br>Mobile/Web: On | Off | `developer_options`, `no_clip`, `show_collision`, `show_event_ids`, `hud_mode = "off"`, `auto_check_updates = false` | Steam, itch.io, Google Play releases |
| **`minimal`** | On *(single flat sheet)* | Desktop: Off<br>Mobile/Web: On | Off | Same as `commercial` | Simple games needing only Volume + Scaling/Pad |
| **`kiosk`** | Off | Off | Off | Same as `commercial`, plus `quick_bar = false` | Games with full in-game menus, demos, expos |

Every preset can be fine-tuned with `[ui]`, `[defaults]`, `[locked]`, `[controls]`, and `[platform.<target>.*]` overrides.

## UI Visibility & Auto-Collapsing Settings

Under `[ui]`, you can control which host overlays and rows players see:

```toml
[ui]
settings_menu = true           # false disables Settings everywhere (and Android Back opening it)
quick_bar = true               # false hides the quick bar completely
save_anywhere = false          # true offers "Save anywhere"; on by default in the full preset only
message_history = true         # false hides the message history; off by default in kiosk
dev_hud = false                # false locks hud_mode = "off" and disables F3 / Diagnostic Panel
show_return_to_library = false # false hides "Return to Library"
show_update_check = false      # false hides "Check for Updates" & auto-update toggle
show_soundfont_picker = false  # false hides SoundFont file browser

# Opt-in allowlist: ONLY these unlocked settings appear in the player's Settings menu.
visible_settings = [
  "pad_layout",
  "master_volume",
  "bgm_volume",
  "se_volume",
]

# Alternatively, omit visible_settings to use the preset's list and subtract specific rows:
# hidden_settings = ["extend_map", "ui_scale"]
```

> [!TIP]
> **Auto-Collapsing Single-Page Sheet:** Whenever `visible_settings` (or preset filtering) leaves 1 tab or fewer, or 6 or fewer total settings, EasyWolf hides the tab bar and renders a single-page **Settings** sheet.

## Defaults & Locked Settings

EasyWolf keeps your build manifest (`easywolf.toml`, read-only) separate from the player's saved preferences (`settings.ini`, stored per game in `<config_dir>/easywolf/games/<slug>/settings.ini` on Desktop, internal storage on Android, and `localStorage` on Web).

At runtime, settings resolve in four layers:
`Engine Defaults` → `Pack [defaults]` → `Player settings.ini` → `Pack [locked]`

- **`[defaults]`**: Sets the initial value for new players (and what **Reset to Defaults** restores). Players can still change these in Settings.

- **`[locked]`**: Forces a value at runtime, ignores `settings.ini`, and **automatically hides** that setting from the Settings UI.

### Supported Setting Keys

| Category | Keys |
| :--- | :--- |
| **Controls** | `pad_layout` (`classic`, `off`), `dpad_style` (`automatic`, the default: the round pad, with diagonals when the game moves its hero in eight directions; `cross_4way`, `octagon_8way`, `joystick`, `dynamic_joystick`), `pad_opacity` (`0.10..=1.00`), `pad_scale` (`0.60..=1.50`), `left_handed`, `button_layout` (`standard`, the default, or `confirm_right`: confirm on the right and cancel below; its row shows on Android and in the browser only), `haptics`, `pad_confirm_cancel_swap`, `key_confirm`, `key_cancel`, `key_sub` |
| **Touch** | `tap_assist`, `tap_to_walk`, `tap_to_interact`, `long_press_ms` (`200..=2000`), `two_finger_cancel`, `tap_dash_mode` (`off`, `double_tap`, `auto_far`), `quick_bar`, `probe_taps`, `swipe_step_mm` (`4.0..=16.0`), `margin_taps` |
| **Display & HUD** | `scale_mode` (`aspect_fit`, `integer_scale`, `stretch`), `filter_mode` (`nearest`, `sharp_bilinear`, `linear`, `crt`, `lcd`), `frame_interpolation` (`true`/`false`), `subpixel_scrolling` (`true`/`false`), `camera_smoothing` (`off`, `subtle`, `smooth`), `hud_mode` (`off`, `minimal`, `standard`, `detailed`), `hud_corner` (`top_left`, `top_right`, `bottom_left`, `bottom_right`), `extend_map`, `ui_scale` (`small`, `medium`, `large`), `theme_mode` (`dark`, `light`, `system`), `portrait_position` (`top`, `center`), `vsync_mode` (`auto`, `mailbox`, `adaptive`, `off`) |
| **Audio** | `master_volume` (`0..=100`), `bgm_volume` (`0..=100`), `se_volume` (`0..=100`), `ui_sounds`, `soundfont` (`builtin`, `file:<name>.sf2`) |
| **Developer & System** | `menu_language` (`auto`, `en`, `ja`), `developer_options`, `no_clip`, `fast_forward_speed` (`2..=10`), `show_collision`, `show_event_ids`, `auto_check_updates` |

### Menu Language

EasyWolf's own menus are in English or Japanese. `menu_language` picks which; your game's text is never changed.

- **`auto` (the default):** Japanese on a system (or browser) set to Japanese, English on every other.

- **A fixed language:** lock it and the **Language** row disappears from Settings.

```toml
[locked]
menu_language = "ja"
```

The Japanese text has not been checked by a native speaker yet, and the menus say so under Japanese. A packaged game has no **Send a correction** button.

Notes on Display motion and pacing keys (defaults in parentheses):

- **`frame_interpolation` (`true`):** Renders intermediate visual poses between 60 Hz ticks so high-refresh screens (90–240 Hz) look smooth without altering simulation logic.

- **`subpixel_scrolling` (`true`):** Draws GPU scenes at display resolution with fractional scroll offsets and crisp texel interiors (`sharp_bilinear`-style edge antialiasing) instead of snapping to base game-pixel steps.

- **`camera_smoothing` (`off`):** Optional critically damped spring for camera following: `off` follows 1:1 with the game camera, `subtle` adds a quick ease (`omega = 20`), and `smooth` adds a softer ease (`omega = 12.5`).

- **`filter_mode` (`nearest`):** Global post-scale filter (`sharp_bilinear` keeps texel interiors sharp while smoothing pixel seams).

- **`vsync_mode` (`auto`):** Per-game Settings UI preference (`auto`, `mailbox`, `adaptive`, `off`); CLI `--present-mode` (`auto-vsync`, `fifo`, `fifo-relaxed`, `mailbox`, `immediate`, `auto-no-vsync`) takes precedence at launch when explicitly passed.

## Desktop Startup Window Options

Configure how your game window opens on Windows, Linux, and macOS:

```toml
[platform.desktop.window]
fullscreen = false             # true launches directly into borderless fullscreen
window_scale = 2               # 1 | 2 | 3 | 4 | "auto" (overrides Game.ini / default scale)
resizable = true               # false creates a fixed-size window
allow_fullscreen_toggle = true # false disables Alt+Enter and F4 scale cycling
```

## Controls, Keybindings & On-Screen Buttons

Use `[controls]` (and `[platform.<target>.controls]`) to tailor how your game plays on keyboards and touch screens:

```toml
[controls]
# Intended touch/pointer paradigm: "hybrid" | "gamepad" | "touch_only" | "mouse_direct"
mode = "hybrid"

# Allow W/A/S/D to drive movement alongside Arrow keys & Numpad 2/4/6/8
wasd_movement = true

# Override auto-detected on-screen action buttons (Android & Web):
# "auto" | "two" (Z/X) | "three" (Z/X/C) | "four" (Z/X/C/Y) | "classic" (Z/X/C/Shift)
pad_buttons = "three"

# Explicit Quick Actions key strip (replaces auto-scanned keys; [] hides extra keys).
# `quick_bar` is the key for Quick Actions.
# Values: "ctrl", "sub", "P1".."P15", or key names ("Q", "M", "Tab", "LShift", "1"..)
quick_bar_keys = ["ctrl", "sub", "M"]
quick_bar_fast_forward = false

[controls.labels]
# Rename core actions in the Settings keybind list (max 16 chars):
confirm = "Interact"
cancel = "Menu"
sub = "Dash"
dash = "Run"

[controls.keys]
# Map physical keys on Desktop & Web to core actions or other DirectInput keys:
# Targets: "confirm", "cancel", "sub", "up", "down", "left", "right", or a key name
E = "confirm"
Q = "cancel"
LShift = "sub"
Tab = "M"
```

### Control Mode Behavior
- **`hybrid`**: Virtual pad enabled alongside tap-to-walk, tap-to-interact, and tap-assist.
- **`gamepad`**: Virtual pad enabled; tap-to-walk and tap-to-interact default off.
- **`touch_only`**: Locks virtual pad off (`pad_layout = "off"`) and enables tap-to-walk, tap-to-interact, and tap-assist.
- **`mouse_direct`**: Locks virtual pad off and disables all tap-assist/tap-walk/probe heuristics so touches behave as direct mouse clicks/drags (ideal for visual novels and mouse-driven games using `SysVar 73`).

### Anchor-Relative Touch Layout (`[controls.touch_layout]`)
Fine-tune where the virtual D-pad and action buttons sit on Android and Web without breaking across notched phones or tablets:

```toml
[controls.touch_layout]
# Normalized offsets as a fraction of the screen's shorter side (-0.20..=0.20)
# x > 0 moves inward toward center; y > 0 moves upward away from the bottom edge.
# Automatically mirrored when left_handed = true and clamped inside safe screen bounds.
dpad_offset = [0.02, 0.04]
buttons_offset = [0.02, 0.04]

# Button cluster shape: "diamond" (default) | "arc" | "row"
button_arrangement = "diamond"
```

## Branding, Splash Screen & Creator Links

Customize your game's theme color, title, web SEO/OpenGraph metadata, loading splash, engine attribution, and external links:

```toml
[branding]
accent_color = "#e11d48"           # Hex RGB; themes Settings/QuickBar + Web theme_color (auto WCAG contrast)
window_title = "My Commercial RPG" # Overrides Desktop window title, Web <title>/OG, and APK label
save_folder = "MyCommercialRPG"    # Clean Desktop folder under <config_dir>/easywolf/games/
description = "A dark pixel RPG."  # Web meta description, og:description, twitter:description, JSON-LD
author = "Studio Name"             # Web author & JSON-LD author
package_id = "com.studio.mygame"   # Custom Android package ID (Google Play reverse-domain)
version = "1.0.0"                  # Android versionName & macOS CFBundleShortVersionString
version_code = 1                   # Positive integer Android versionCode & macOS CFBundleVersion
show_engine_credit = true          # false hides the EasyWolf credit card in Settings (defaults false in kiosk)

# Custom loading splash (Web pre-WASM overlay + Android assets/splash.png)
splash_image = "splash.png"        # Relative path inside game root
splash_background = "#08090c"      # Background hex RGB
splash_duration_ms = 1200          # Minimum display time (0..=5000 ms)

# Creator web links shown in Settings -> About/Links (https:// and http:// only, max 8)
[[branding.links]]
label = "Official Website"
url = "https://example.com"

[[branding.links]]
label = "Privacy Policy"
url = "https://example.com/privacy"
```

## Android Permissions, Orientation & Store Metadata

Control which Android permissions and device features are bundled into your APK (patched directly in pure Rust with no Android SDK):

```toml
[platform.android.features]
# Strip android.permission.INTERNET when false (default: false in commercial/minimal/kiosk, true in full)
internet = false
# Strip android.permission.VIBRATE and lock haptics = false when false (default: true)
vibrate = true
# Keep screen awake during play via FLAG_KEEP_SCREEN_ON (default: true)
keep_screen_on = true
# Screen orientation: "sensor_landscape" (default) | "landscape" | "portrait" | "auto"
orientation = "sensor_landscape"
```

## Runtime Focus & Exit Behavior

```toml
[runtime]
# Mute audio when the Desktop window or Web tab loses focus (default: true in commercial+, false in full)
mute_on_unfocus = true
# Pause simulation while unfocused (default: false)
pause_on_unfocus = false
# Guard against accidental window/tab closure while playing (default: false)
confirm_on_exit = false
```

## Embedded Desktop Manifest Hardening (`--embed-config`)

Android APKs (`assets/easywolf.toml`) and Web builds (`game.zip`) already seal your manifest inside the archive. For Windows and Linux builds, pass `--embed-config` (or check **Embed Manifest in Executable** in the Export sheet):

```bash
wolf-desktop --pack path/to/MyGame --targets windows,linux --preset commercial --embed-config
```

- **Windows:** Embeds `easywolf.toml` as a standard PE `RCDATA` resource inside `Game.exe` (compatible with Authenticode code signing) and omits the loose `easywolf.toml`.
- **Linux:** Appends a CRC32-verified footer trailer (`EWCFG1`) to `Game` and omits the loose `easywolf.toml`.
- **macOS:** Keeps `Contents/Resources/easywolf.toml` inside the `.app` bundle to preserve Apple codesigning compatibility.
- **Runtime precedence:** An embedded manifest always takes precedence over any loose `easywolf.toml` placed next to the executable.

## Per-Platform Overrides

Every table (`ui`, `defaults`, `locked`, `controls`, `controls.labels`, `controls.keys`, `controls.touch_layout`) can be specialized under `[platform.desktop.*]`, `[platform.android.*]`, or `[platform.web.*]`:

```toml
[platform.desktop.locked]
pad_layout = "off"
quick_bar = false

[platform.android.ui]
visible_settings = ["pad_layout", "dpad_style", "pad_opacity", "master_volume", "bgm_volume", "se_volume"]

[platform.android.controls]
mode = "hybrid"
pad_buttons = "three"
```

## Complete Examples

### 1. Commercial Desktop + Mobile RPG (Simple Settings Sheet)
```toml
schema = 1
preset = "commercial"

[ui]
visible_settings = ["master_volume", "bgm_volume", "se_volume", "scale_mode", "filter_mode"]

[defaults]
filter_mode = "nearest"

[controls]
wasd_movement = true

[controls.labels]
confirm = "Interact"
cancel = "Menu"

[platform.desktop.window]
window_scale = 2

[platform.android.ui]
visible_settings = ["pad_layout", "dpad_style", "pad_opacity", "master_volume", "bgm_volume", "se_volume"]

[platform.android.controls]
pad_buttons = "three"
quick_bar_keys = ["sub", "M"]
```

### 2. Visual Novel / Point-and-Click (`MouseDirect`)
```toml
schema = 1
preset = "minimal"

[controls]
mode = "mouse_direct"
quick_bar_keys = ["ctrl"]
quick_bar_fast_forward = true

[platform.desktop.window]
fullscreen = true
```

### 3. Expo / Game Jam Kiosk Build
```toml
schema = 1
preset = "kiosk"

[platform.desktop.window]
fullscreen = true
allow_fullscreen_toggle = false
```
