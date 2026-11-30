# Web PWA & Android Distribution

Learn how to package and distribute an EasyWolf game as an installable Progressive Web App (PWA) with HTTP Range streaming, or as a native Android APK with hardware-accelerated graphics and low-latency audio. Both are made by `wolf-desktop --pack` with nothing else installed.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#packaging-an-apk-or-a-web-build">Packaging an APK or a Web Build</a></li>
    <li><a href="#distribution-architecture-by-target">Distribution Architecture by Target</a></li>
    <li><a href="#progressive-web-app-architecture--streaming">Progressive Web App Architecture & Streaming</a></li>
    <li><a href="#android-nativeactivity-runtime-stack">Android NativeActivity Runtime Stack</a></li>
    <li><a href="#touch-ui-customization--settings-ini">Touch UI Customization & settings.ini</a></li>
    <li><a href="#app-store--web-deployment-compliance">App Store & Web Deployment Compliance</a></li>
  </ul>
</details>

---

## Packaging an APK or a Web Build

The simplest way needs only the EasyWolf desktop app on any Windows, Linux or macOS computer. There is no Android SDK, Java, `wasm-bindgen` or Docker to install, and no phone is needed. The step-by-step version is the [Package Your Game](../tutorials/package_your_game.md) tutorial: drop the game on the window, choose **Package for Platforms...**, tick **Android** and/or **Web**, and press **Package**. The same from a terminal:

```bash
wolf-desktop --pack path/to/MyGame --targets android,web --out ./builds
wolf-desktop --pack path/to/MyGame --targets android --android-key release.pem   # your own key
wolf-desktop --pack MyGame.zip --targets android,web --compress lossless         # from an archive, smaller PNGs
```

**What it does:**

- **Android.** It patches the binary `AndroidManifest.xml` of the released `easywolf-android.apk`: package id `com.easywolf.game.<slug>_<hash6>`, the game's title as label, landscape sensor orientation, no `MANAGE_EXTERNAL_STORAGE`. It swaps the launcher icons, adds the game under `assets/Data/` with 4-byte-aligned stored entries, and signs the APK (APK Signature Scheme v1 + v2, ECDSA P-256). The output is `<game>.apk`.
- **Web.** It unpacks `easywolf-web.zip`, writes `game.zip` (stored, for HTTP Range streaming) and sets the `easywolf-autoboot` meta tag, so the `<game>-web/` folder boots the game from any static host (itch.io HTML5, GitHub Pages, Netlify).

**Signing.** The APK is signed with an automatic creator key, `<data home>/easywolf/creator-signing.pem`, unless `--android-key` names a PEM key. The data home is `%LOCALAPPDATA%` on Windows and `~/.local/share` elsewhere. The key is made on the first export, and later exports reuse it, so a new version installs over the old one. Android refuses an update signed with a different key, so **back up this file** once you have shared an APK. A key of your own must be ECDSA P-256 in PEM (PKCS#8 or SEC1, optionally with its certificate). RSA keys and `.jks` / `.p12` / `.pfx` keystores are refused.

**Options.**

- `GAME` may be a `.zip`, `.7z` or `.rar` archive of the game. It is unpacked to a temporary folder for the run and removed after.
- `--compress none|lossless|balanced|lossy` recompresses the PNGs under `assets/Data/` of the APK and in the `game.zip` of the web build. The audio step of `balanced` applies to the desktop builds only, and `lossy` leaves `MapChip/` and `TileSet/` lossless.
- The Android and Web templates are one file each (`easywolf-android.apk`, `easywolf-web.zip`), so `--arch` (which picks the Windows and Linux runtimes) does not change them.
- The other flags (`--targets`, `--out`, `--template-dir`, `--release-tag`) and the template cache are described in the [desktop guide](packaging_desktop.html#plug-and-play-packaging-wolf-desktop---pack).
- The same options are on the **Export / Package...** sheet of the Console Shelf.

### From a Source Checkout

> [!NOTE]
> For contributors who build the Android and web runtimes themselves. These tools need Rust and Python, plus cargo-apk, the Android SDK and NDK and a JDK for Android, and `wasm-bindgen` for the web (see [Building from Source](../tutorials/building_from_source.md)). `tools/package_apk.py --prebuilt [--template APK_OR_DIR]` skips the build and hands the work to `wolf-desktop --pack`, with no `cargo-apk`, `aapt`, `zipalign` or `apksigner`.

#### Using `just` Recipes
```bash
# Package standalone Android APK for a specific game
just apk GAME=path/to/MyGame/Data COMPRESS=balanced

# Package Android Engine Launcher with device storage browsing (easywolf.apk)
just apk-storage

# Build & stream game locally via WebAssembly PWA and HTTP Range server
just web-stream GAME=path/to/MyGame/Data PORT=8080

# Serve drag-and-drop web player locally
just web-drop PORT=8080
```

#### Using Python CLI Tools
```bash
# Standalone Android APK (extracts icons, generates unique package ID)
python3 tools/package_apk.py --data path/to/MyGame/Data --out-dir dist/android --compress balanced

# Generic Android launcher (restricted scoped storage)
python3 tools/package_apk.py --blank --out-dir dist/android

# Generic Android launcher with All Files Access (com.easywolf.engine)
python3 tools/package_apk.py --blank --storage --out-dir dist/android

# Range-optimized web ZIP archive
python3 tools/zip_game.py path/to/MyGame/Data dist/web/game.zip

# Headless packaging in Docker (zero host dependencies)
python3 tools/docker_pack.py --target web --game path/to/MyGame
python3 tools/docker_pack.py --target android --game path/to/MyGame
```

---

## Distribution Architecture by Target

Select your distribution target below to view its packaging instructions, output artifacts, and platform-specific behaviors:

<div class="platform-tabs" data-sync="mobile-web">
  <div class="tab-buttons">
    <button class="tab-btn active" data-tab="apk-game">🤖 Standalone Android APK</button>
    <button class="tab-btn" data-tab="apk-launcher">📱 Android Engine Launcher</button>
    <button class="tab-btn" data-tab="pwa">🌐 WebAssembly PWA</button>
    <button class="tab-btn" data-tab="docker">🐳 Headless Docker</button>
  </div>
  <div class="tab-content active" data-tab="apk-game">
    <p><strong>Standalone Game APK (<code>wolf-desktop --pack</code> · from source: <code>just apk</code>):</strong></p>
    <pre><code class="language-bash"># Recommended: repack the released APK (no SDK, no phone needed)
wolf-desktop --pack path/to/MyGame --targets android
# From a source checkout:
just apk GAME=path/to/MyGame/Data COMPRESS=balanced
# Or with custom SoundFont and debug flags:
python3 tools/package_apk.py --data path/to/MyGame/Data --soundfont path/to/soundfont.sf2 --out-dir dist/android</code></pre>
    <p><strong>APK Structure &amp; Identity:</strong></p>
    <pre><code class="language-text">&lt;out&gt;/MyGame.apk
├── lib/arm64-v8a/libmain.so   # Native Rust engine (wolf-android)
├── classes.dex                # Android Java activity (SAF file picker, singleTask)
├── assets/Data/               # Packaged game data (read via AAssetManager)
├── assets/soundfont.sf2       # Embedded SoundFont 2 bank (microGM default)
└── res/mipmap-*/              # Adaptive launcher icons extracted across 6 densities</code></pre>
    <p><strong>Technical Highlights:</strong></p>
    <ul>
      <li><strong>Stable Unique Package ID:</strong> Generates <code>com.easywolf.game.&lt;slug&gt;_&lt;hash&gt;</code> (6 hex digits of SHA-256 of name) so multiple games install cleanly side by side.</li>
      <li><strong>Save Version Record:</strong> The APK and the web <code>game.zip</code> carry the version of the game's <code>Game.exe</code> (else <code>GamePro.exe</code>) in <code>easywolf-exe-version.txt</code>, so v3 saves get the number the game's own build writes (<a href="../reference/formats_saves.md#which-version-magic-a-save-gets">details</a>).</li>
      <li><strong>Game Icon:</strong> Takes the icon of <code>Game.exe</code>. <code>--pack</code> replaces the launcher icons at the sizes the released APK has; from source, <code>tools/make_android_icon.py</code> scales crisp adaptive icons across <code>mdpi</code> through <code>xxxhdpi</code>.</li>
      <li><strong>Non-ASCII Japanese Filename Safety:</strong> Asset names keep their UTF-8 spelling. <code>--pack</code> writes the zip itself; from source, AAPT rejects non-ASCII paths, so <code>tools/package_apk.py</code> adds those files after the AAPT step.</li>
      <li><strong>Fixed Sensor Landscape:</strong> Configured with <code>android:screenOrientation="sensorLandscape"</code> and <code>singleTask</code> launch mode.</li>
      <li><strong>Release Signing:</strong> <code>--pack</code> signs every APK it makes (v1 + v2, ECDSA P-256) with your creator key or <code>--android-key</code>. No <code>zipalign</code> or <code>apksigner</code> step is needed, and new versions install over old ones as long as the same key signs them. APKs from <code>just apk</code> are signed with a development debug keystore. To re-sign one of those for distribution:
        <pre><code class="language-bash"># 1. 4-byte page-align uncompressed assets
zipalign -v -p 4 dist/android/MyGame.apk dist/android/MyGame-aligned.apk
# 2. Cryptographically sign with your production release keystore
apksigner sign --ks my-release-key.jks --ks-key-alias my-alias dist/android/MyGame-aligned.apk</code></pre>
      </li>
    </ul>
  </div>
  <div class="tab-content" data-tab="apk-launcher">
    <p><strong>Engine Launcher APK (<code>just apk-storage</code> · <code>tools/package_apk.py --blank</code>):</strong></p>
    <pre><code class="language-bash"># Package the engine app with All Files Access (easywolf.apk)
just apk-storage
# Or package the scoped-storage restricted build (easywolf-restricted.apk):
python3 tools/package_apk.py --blank --out-dir dist/android</code></pre>
    <p><strong>Flavors &amp; Capabilities:</strong></p>
    <ul>
      <li><strong>Storage Flavor (<code>com.easywolf.engine</code>):</strong> Requests <code>MANAGE_EXTERNAL_STORAGE</code> permission on Android 11+ (API 30+), allowing instant detection of <code>.zip</code> and uncompressed game folders located in device <code>Download/</code> or <code>EasyWolf/</code> directories.</li>
      <li><strong>Restricted Scoped Storage (<code>com.easywolf.engine.restricted</code>):</strong> Installs alongside the storage build with zero special file permissions, relying on Android's System Document Picker (SAF) to import games.</li>
      <li><strong>Material 3 Game Shelf:</strong> Features an embedded Slint UI console shelf to browse titles, launch games, manage save backups, and adjust controller mappings.</li>
      <li><strong>Rotation Freedom:</strong> Built with <code>android:screenOrientation="fullSensor"</code> to support phone and tablet rotations seamlessly.</li>
    </ul>
  </div>
  <div class="tab-content" data-tab="pwa">
    <p><strong>WebAssembly PWA (<code>wolf-desktop --pack</code> · from source: <code>crates/wolf-web/build.sh</code>, <code>tools/zip_game.py</code>):</strong></p>
    <pre><code class="language-bash"># Recommended: repack the released web client into &lt;out&gt;/MyGame-web/
wolf-desktop --pack path/to/MyGame --targets web
# From a source checkout:
# 1. Compile WASM player and generate wasm-bindgen bindings
./crates/wolf-web/build.sh path/to/MyGame/Data
# 2. Package game assets into a streaming HTTP Range ZIP
python3 tools/zip_game.py path/to/MyGame/Data dist/web/game.zip
# 3. Test locally with HTTP Range server
python3 tools/range_server.py --directory dist/web --port 8080</code></pre>
    <p><strong>PWA Distribution Bundle (<code>&lt;out&gt;/MyGame-web/</code> from <code>--pack</code>, <code>dist/web/</code> from source):</strong></p>
    <pre><code class="language-text">dist/web/
├── index.html                 # Shell with OpenGraph, Twitter Card & Schema.org tags
├── pkg/
│   ├── wolf_web.js            # wasm-bindgen JavaScript glue
│   └── wolf_web_bg.wasm       # Optimized WebAssembly binary
├── manifest.webmanifest       # PWA manifest (Add to Home Screen)
├── sw.js                      # Offline Service Worker cache
├── game.zip                   # Streaming asset archive (Data/ root)
└── assets/soundfont.sf2       # microGM General MIDI SoundFont</code></pre>
    <p><strong>Browser Capabilities:</strong></p>
    <ul>
      <li><strong>HTTP 206 Partial Content Streaming:</strong> Reads assets on-demand via byte-range requests without downloading the entire game package upfront.</li>
      <li><strong>WebGL2 &amp; Web Audio Synthesis:</strong> Hardware-accelerated canvas presentation and pure-Rust audio decoding (Symphonia Vorbis/MP3 + <code>rustysynth</code> MIDI).</li>
      <li><strong>Offline Installation:</strong> Complies with PWA standards, allowing mobile users to install the game directly onto iOS Safari and Android Chrome home screens.</li>
    </ul>
  </div>
  <div class="tab-content" data-tab="docker">
    <p><strong>Headless Docker Packaging (<code>tools/docker_pack.py</code>):</strong> builds from source inside a container, compiling the engine on its first run. For most uses, <code>wolf-desktop --pack</code> (no Docker at all) is faster.</p>
    <pre><code class="language-bash"># Package Web PWA inside isolated container
python3 tools/docker_pack.py --target web --game path/to/MyGame
# Package Android APK inside container (Android SDK/NDK included in image)
python3 tools/docker_pack.py --target android --game path/to/MyGame
# Package standalone Linux desktop folder
python3 tools/docker_pack.py --target linux --game path/to/MyGame</code></pre>
    <p><strong>Container Highlights:</strong></p>
    <ul>
      <li><strong>Only Docker on the Host:</strong> Does not require local installations of Rust, wasm-bindgen, Java JDK, Android SDK, or NDK toolchains.</li>
      <li><strong>Clean Host Permissions:</strong> Artifacts written to <code>dist/</code> are automatically chowned back to the host user rather than left with root permissions.</li>
      <li><strong>CI/CD Integration:</strong> Ideal for automated GitHub Actions workflows, GitLab CI, or headless deployment servers.</li>
    </ul>
  </div>
</div>

---

## Progressive Web App Architecture & Streaming

EasyWolf's web player combines a lightweight WebAssembly binary with an offline Service Worker and HTTP Range streaming virtual filesystem:

```mermaid
flowchart LR
    Browser["🌐 Web Browser<br/>(PWA Shell & Cache)"] -->|"1. HTTP Range Request"| CDN["📦 Remote game.zip<br/>(CDN / Static Host)"]
    CDN -->|"2. Streamed Chunks"| Engine["⚙️ WebAssembly Engine<br/>(Memory VFS)"]
    Engine -->|"3. Instant Play"| View["🎮 Canvas & Web Audio"]
```

### Web Audio & Pacing Guarantees

- **Browser Audio Autoplay Handling:** Modern browsers mute or suspend Web Audio contexts until the user performs a first tap or click. EasyWolf's web shell intercepts the initial pointer gesture to unlock audio seamlessly.
- **Spiral-of-Death Protection (`MAX_CATCH_UP_TICKS = 5`):** When browser tabs are backgrounded or minimized, animation frames halt while wall-clock time continues. Upon tab refocus, `wolf-web` caps catch-up ticks to 5 (83.3 ms), preventing physics drift or browser freeze.
- **Save Data in IndexedDB:** Web player saves are written into browser `IndexedDB` storage with an automatic JSON export button, protecting save data across browser sessions.

> [!TIP]
> For the complete breakdown of WebAssembly memory budgets, async worker threads, and HTTP Range streaming mechanics, see [wolf-web Architecture & Clever Streaming](../explanation/internals_web.md).

---

## Android NativeActivity Runtime Stack

On Android, EasyWolf operates as a pure native program (`crates/wolf-android`) with zero intermediate Java/JNI overhead during gameplay:

```mermaid
flowchart LR
    Input["📱 Touch and Gamepad"] --> NDK["⚡ NativeActivity Loop<br/>(wolf-android NDK)"]
    NDK --> Core["🎮 Engine Core and VM<br/>(wolf-core)"]
    Core --> Render["🎨 Vulkan / GLES Surface<br/>(wolf-render)"]
    Core --> Audio["🔊 Low-Latency AAudio<br/>(Sub-15ms Output)"]
```

### Low-Latency Audio via AAudio

Rather than routing through Android's legacy OpenSL ES or Java AudioTrack APIs, `wolf-android` communicates directly with Google's low-latency **AAudio NDK API**. This delivers hardware-mixed audio buffers with sub-15ms latency, matching desktop audio responsiveness.

> [!TIP]
> For detailed coverage of Android lifecycle handling (`APP_CMD_INIT_WINDOW`, `APP_CMD_TERM_WINDOW`), AAudio callback scheduling, and NDK input pumping, see [wolf-host Platform Abstraction](../explanation/internals_host.md).

---

## Touch UI Customization & settings.ini

When running on touchscreens, EasyWolf renders an adaptive virtual gamepad with complete customization:

- **Virtual D-Pad Styles:** Switch between classic 4-way cross D-pad or floating dynamic thumbstick (`dpad_style`).
- **Haptic Feedback:** Configurable vibration feedback on button presses and tile drag movement (`haptics = true`).
- **Assisted Touch Actions:**
  - **Single-finger tap:** Move directly to tile or interact with an event.
  - **Double tap on the map:** Walk there holding <kbd>Sub</kbd>, which runs in games with their own dash on that key (**Settings → Touch → Tap-to-Walk Dash**, `tap_dash_mode`: `off`, `double_tap` or `auto_far`).
  - **Tap in a black bar:** Advance a message.
  - **Two-finger vertical drag:** Mouse wheel (up is wheel up).
  - **Two-finger tap:** Open Menu / Cancel (<kbd>X</kbd>).
  - **One-finger drag on the map** (Android, `pad_layout=off`): Steer the hero with an invisible eight-way joystick centred where the finger landed.
  - **Two-finger hold (2 seconds, Android):** Return to launcher library. Dragging fingers do not count.
  - **Three-finger tap (Android):** Cycle Diagnostics HUD (<kbd>F1</kbd>).
  - **Three-finger swipe down:** Open the settings, on Android and in the web player (and on a desktop touch screen).
- **Persistent Storage:** All player preferences, audio volume levels, and pad opacity/scale settings are preserved in `settings.ini`:
  ```ini
  [settings]
  pad_opacity=0.60
  pad_scale=1.10
  haptics=true
  tap_dash_mode=double_tap
  master_volume=100
  bgm_volume=85
  se_volume=100
  theme_mode=system
  ```

---

## App Store & Web Deployment Compliance

EasyWolf packages comply with modern distribution requirements across web servers and mobile app stores:

| Platform / Store | Mandate / Specification | EasyWolf Implementation & Status |
| :--- | :--- | :--- |
| **Google Play / Android** | **64-Bit Native Code** | Compiles pure `arm64-v8a` Rust binaries (`libmain.so`); 32-bit legacy architectures are excluded. |
| **Google Play / Android** | **Target SDK Level** | Targets Android 14+ (`target_sdk_version = 34`). |
| **Android Storage** | **Scoped Storage (SAF)** | Complies with Android 11+ storage mandates; standalone game APKs bundle data in private `assets/`, while launcher builds use the Storage Access Framework. |
| **PWA Standards** | **Installable Web App** | Includes standard `manifest.webmanifest`, 192px/512px maskable icons, and `sw.js` Service Worker for offline execution. |
| **Web Server / CDN** | **HTTP 206 Byte Ranges** | Web hosts (GitHub Pages, Cloudflare Pages, S3, Netlify) must send `Accept-Ranges: bytes` headers to support streaming `game.zip`. |
| **itch.io (HTML5 Game)** | **Zip Bundle Upload** | Zip the contents of the web build folder (`<game>-web/` from `--pack`, `dist/web/` from source) and upload it as an HTML5 game. Note that itch.io static hosting handles HTTP Range requests for `game.zip` inside the sandbox iframe seamlessly. |
