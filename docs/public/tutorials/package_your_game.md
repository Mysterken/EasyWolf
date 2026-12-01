# Package Your Game (No Tools Needed)

This tutorial turns a WOLF RPG Editor game into standalone builds for **Windows, Linux, macOS, Android and the Web**. You need one download, the EasyWolf desktop app. You don't need Rust, Python, the Android SDK, Java or Docker.

EasyWolf does not compile anything. Each EasyWolf release ships a ready-made runtime per platform (the engine with no game inside). The desktop app downloads the runtimes you choose, checks them against the release's checksums, and repacks each one around your game: the title, the icon from your `Game.exe`, your `Data/` folder or `.wolf` archives, and an Android signature.

<details open class="page-toc">
  <summary>📑 Table of Contents</summary>
  <ul>
    <li><a href="#what-you-need">What You Need</a></li>
    <li><a href="#step-1-download-easywolf">Step 1: Download EasyWolf</a></li>
    <li><a href="#step-2-open-the-export-sheet">Step 2: Open the Export Sheet</a></li>
    <li><a href="#step-3-choose-your-platforms-and-package">Step 3: Choose Your Platforms and Package</a></li>
    <li><a href="#step-4-share-your-builds">Step 4: Share Your Builds</a></li>
    <li><a href="#keep-your-android-signing-key">Keep Your Android Signing Key</a></li>
    <li><a href="#packaging-from-the-command-line">Packaging from the Command Line</a></li>
    <li><a href="#packaging-without-a-network">Packaging Without a Network</a></li>
    <li><a href="#troubleshooting">Troubleshooting</a></li>
  </ul>
</details>

---

## What You Need

- **Your game**: the folder that holds `Data/` (or the `.wolf` archives) and usually `Game.exe` and `Game.ini`. A `.zip`, `.7z` or `.rar` of that folder works too, and so does the `Data/` folder itself.
- **The EasyWolf desktop app** for the computer you are on. Any of the three can build for all five platforms, so a Windows PC can make the macOS and Android builds.
- **An internet connection the first time.** Each runtime is downloaded once and cached. Later packaging runs work offline.

You do **not** need an Android phone to make an APK, or a Mac to make a `.app`.

---

## Step 1: Download EasyWolf

<div class="download-grid">
  <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-windows-x86_64.exe" class="download-btn">
    <div class="download-icon">🪟</div>
    <div class="download-info">
      <span class="download-platform">Windows (64-bit)</span>
      <span class="download-file">easywolf-windows-x86_64.exe</span>
    </div>
    <span class="download-badge">⬇️ Download</span>
  </a>
  <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-linux-x86_64.AppImage" class="download-btn">
    <div class="download-icon">🐧</div>
    <div class="download-info">
      <span class="download-platform">Linux / Steam Deck</span>
      <span class="download-file">easywolf-linux-x86_64.AppImage</span>
    </div>
    <span class="download-badge">⬇️ Download</span>
  </a>
  <a href="https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-macos.dmg" class="download-btn">
    <div class="download-icon">🍎</div>
    <div class="download-info">
      <span class="download-platform">macOS (Universal)</span>
      <span class="download-file">easywolf-macos.dmg</span>
    </div>
    <span class="download-badge">⬇️ Download</span>
  </a>
</div>

*(Other processors, checksums and older versions are on **[GitHub Releases](https://github.com/Mysterken/EasyWolf/releases/latest)**.)*

Start the app. It opens on the Console Shelf, the same window you play games in.

---

## Step 2: Open the Export Sheet

Pick whichever is easier:

- **Drop the game on the window.** Drag the game folder, or its `.zip`, `.7z` or `.rar`, onto the EasyWolf window. In the **Game Added** card, choose **Package for Platforms...** (**Play Game** starts it instead).
- **From the shelf.** If the game is already on your shelf, open its card and choose **Export / Package...** ("Build Windows, Linux, macOS, Android and Web versions").

An archive is unpacked to a temporary folder for the packaging run and deleted afterwards. The archive itself is never changed.

---

## Step 3: Choose Your Platforms and Package

The **Export / Package** sheet shows the game's icon, a summary (for example *"Data folder, 812 files, 143 MB"*) and four settings:

| Setting | What to put there |
| :--- | :--- |
| **Game Title** | The name shown under the app icon and in the window title. It starts as the title stored in your game's `Game.dat`. Change it only if you want a different name. |
| **Platforms** | Turn on each platform you want: Windows, Linux, macOS, Android, Web. |
| **Output Folder** | Where the builds go. By default this is `EasyWolf-Exports/<your game>` on your Desktop, or beside the game folder if there is no Desktop. |
| **Android Signing Key** | Leave it empty. EasyWolf then signs the APK with your automatic creator key (see [Keep Your Android Signing Key](#keep-your-android-signing-key)). To use a key of your own, enter the path of its PEM file here. |

Press **Package**. The sheet shows each step (downloading a runtime the first time, then *"Packaging for Android..."* and so on). When it finishes, the banner lists every build it made, and **Open Output Folder** shows them in your file manager.

If one platform fails (for example its runtime could not be downloaded), the others are still built, and the banner says which one failed and why. Fix the cause and press **Package Again**.

---

## Step 4: Share Your Builds

Each platform gets its own build in the output folder:

| Platform | What you get | How players use it |
| :--- | :--- | :--- |
| **Windows** | A folder named after your game, holding `Game.exe` (with your game's icon), `Game.ini`, `Data/` (or the `.wolf` archives) and your readme files | Zip the folder and share it. Players unzip it and double-click `Game.exe`, just like the original release. |
| **Linux** | A folder named `<your game>-linux`, holding `Game`, `Game.ini`, `Data/`, `icon.png` and a `.desktop` launcher | Share it as a `.tar.gz` or `.zip`. Players run `Game`. On a Steam Deck it can be added to Steam from Desktop Mode. |
| **macOS** | `<your game>.app` | Zip the `.app` and share it. Players unzip it and open it. |
| **Android** | `<your game>.apk` | Share the file. Players open it on their phone and allow installs from that source. It installs as its own app with your title and icon, starts straight into the game, and stays in landscape. |
| **Web** | A folder named `<your game>-web` | Upload the **contents** of the folder to any static host (itch.io as an HTML5 game, GitHub Pages, Netlify...). Opening `index.html` starts the game. The game sits in `game.zip`, which the page streams piece by piece, so the host must allow byte-range requests (most do). |

> [!TIP]
> Want smaller downloads? The command line can recompress your PNG images without changing a pixel (`--compress lossless`). See [Packaging from the Command Line](#packaging-from-the-command-line).

---

## Keep Your Android Signing Key

Android only installs an **update** of an app if it is signed with the **same key** as the version already on the phone. With a different key, players must uninstall the old version first, and uninstalling removes the app's data from the device.

The first time you make an APK, EasyWolf creates your **creator key** and signs every later APK with it, so new versions of your game install over old ones. The key is a single file:

| System | Creator key file |
| :--- | :--- |
| Windows | `%LOCALAPPDATA%\easywolf\creator-signing.pem` |
| Linux, macOS | `~/.local/share/easywolf/creator-signing.pem` (or `$XDG_DATA_HOME/easywolf/creator-signing.pem` when that is set) |

**Back this file up**, and keep it private: anyone who has it can sign apps that Android treats as yours. If you package on another computer, copy the file to the same place there, or name it in the **Android Signing Key** field (`--android-key` on the command line).

A key of your own must be an **ECDSA P-256** key in a PEM file (PKCS#8 or SEC1, optionally followed by its certificate). RSA keys and binary keystores (`.jks`, `.p12`, `.pfx`) are not read. The creator key is in this format, so you can keep using it as your release key.

---

## Packaging from the Command Line

The same packaging runs without opening a window, which is handy for scripts and CI. On Windows, run it from CMD or PowerShell, and the progress appears there.

```bash
# Every platform, into ./builds
wolf-desktop --pack path/to/MyGame --targets all --out ./builds

# Just an Android APK, straight from a .zip
wolf-desktop --pack MyGame.zip --targets android

# Android and Web, with PNGs recompressed losslessly (smaller, pixel-identical)
wolf-desktop --pack path/to/MyGame --targets android,web --compress lossless

# Sign the APK with your own key
wolf-desktop --pack path/to/MyGame --targets android --android-key release.pem

# Open the Export sheet for this game instead (no --targets)
wolf-desktop --pack path/to/MyGame
```

Use the name of the file you downloaded in place of `wolf-desktop` (for example `.\easywolf-windows-x86_64.exe` or `./easywolf-linux-x86_64.AppImage`). The main options:

| Option | Meaning |
| :--- | :--- |
| `--targets LIST` | `windows`, `linux`, `macos`, `android`, `web`, comma-separated, or `all`. |
| `--out DIR` | The output folder (default `EasyWolf-Exports/<game>` on the Desktop). |
| `--compress none\|lossless\|balanced\|lossy` | `none` (default) keeps every file as it is. `lossless` rewrites PNGs smaller without changing a pixel. `balanced` also remuxes the audio of the desktop builds losslessly, if `ffmpeg` is installed. `lossy` also reduces pictures to 256 colors, except map and tile sheets. |
| `--arch x86_64\|x86\|arm64` | The processor of the Windows and Linux builds (default `x86_64`; `x86` is Windows only). macOS, Android and Web builds run everywhere. |
| `--android-key PEM` | Sign the APK with this key instead of the creator key. |
| `--config PATH` | Use this `easywolf.toml` distribution manifest (if omitted, `easywolf.toml` in the game folder is auto-discovered). You can also edit and save `easywolf.toml` directly from the Export sheet's **Distribution Profile** section. |
| `--preset full\|commercial\|minimal\|kiosk` | Choose a built-in distribution preset (`commercial` hides dev tools and update checks; `minimal` collapses Settings into a single sheet; `kiosk` disables Settings, Quick Bar, and Dev HUD). |

Every option, with its environment variable, is in the [CLI reference](../reference/cli_tools.md). To customize presets, visible settings, keybindings, and on-screen buttons for a commercial release, see the [Commercial Configuration (`easywolf.toml`)](../guides/packaging_commercial_config.md) guide. The `--compress` profiles are explained in [Packaging & Compression](../guides/packaging_and_compression.md#automated-release-compression-profiles---compress).

---

## Packaging Without a Network

Runtimes are cached after their first download, in `%LOCALAPPDATA%\easywolf\templates\` (Windows), `~/.cache/easywolf/templates/` (Linux) or `~/Library/Caches/easywolf/templates/` (macOS). Later runs need no network.

On a computer that is always offline, download the runtimes from the [release page](https://github.com/Mysterken/EasyWolf/releases/latest) elsewhere, put them in one folder (with `SHA256SUMS.txt`, if you want them checked), and point EasyWolf at it:

```bash
wolf-desktop --pack path/to/MyGame --targets android,web --template-dir ./easywolf-release
```

The runtime files are `easywolf-windows-x86_64.exe` (or `-x86.exe` / `-arm64.exe`), `easywolf-linux-x86_64` (or `-arm64`), `easywolf-macos-universal.zip`, `easywolf-android.apk` and `easywolf-web.zip`. You only need the ones for the platforms you build. `--release-tag TAG` downloads the runtimes of a specific release instead of the newest one.

---

## Troubleshooting

| Problem | What to do |
| :--- | :--- |
| A platform fails with a download error | Check your connection and press **Package Again**. Runtimes already downloaded are not fetched again. Offline, use `--template-dir`. |
| *"is not a game folder (no Data folder and no .wolf archive in it)"* | You picked the wrong folder. Pick the folder that contains `Data/` (or the `.wolf` files), or `Data/` itself. |
| *"the output ... would overlap the game's own folder"* | Choose an output folder outside your game's folder. |
| The Android key is refused | It must be an ECDSA P-256 key in PEM. See [Keep Your Android Signing Key](#keep-your-android-signing-key). |
| Android says the app *"conflicts with an existing package"* | The phone has a version signed with another key. Uninstall it first, or sign with the original key. |
| Windows warns *"Windows protected your PC"* | The builds are not code-signed. Players choose **More info → Run anyway**. |
| macOS says the app *"can't be opened"* or *"is damaged"* | The builds are not notarized by Apple. Players can right-click the app and choose **Open**, or allow it under **System Settings → Privacy & Security**. |

Building EasyWolf itself from source, or packaging with a development checkout (`just`, `tools/package_*.py`, Docker), is covered in [Building from Source](building_from_source.md) and the [packaging guides](../guides/packaging_and_compression.md#building-packages-from-a-source-checkout).
