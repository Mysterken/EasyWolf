# Package Your Game (No Tools Needed)

Turn any WOLF RPG Editor game into standalone builds for **Windows, Linux, macOS, Android, and the Web** using only the EasyWolf desktop app. You do not need Rust, Python, Java, the Android SDK, or Docker.

Each EasyWolf release ships a blank runtime per platform. The desktop app downloads the runtimes you choose, verifies their SHA-256 checksums, and repacks each one around your game's title, icon (from `Game.exe`), `Data/` folder or `.wolf` archives, and Android signature.

## What You Need

- **Your game:** The folder holding `Data/` (or `.wolf` archives) and usually `Game.exe` and `Game.ini`. A `.zip`, `.7z`, or `.rar` archive of that folder works too, as does the `Data/` folder on its own.

- **The EasyWolf desktop app** for your computer. Any desktop OS can build for all five platforms (for example, a Windows PC can create macOS and Android builds).

- **An internet connection the first time.** Each runtime downloads once and stays cached locally so later runs work offline.

## Step 1: Download EasyWolf

Download the desktop app for your computer from [GitHub Releases](https://github.com/Mysterken/EasyWolf/releases/latest):

| Computer | Download |
| :--- | :--- |
| **Windows (64-bit)** | [`easywolf-windows-x86_64.exe`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-windows-x86_64.exe) (or `wolf-desktop.exe` from `easywolf-windows-x86_64.zip`) |
| **Linux / Steam Deck** | [`easywolf-linux-x86_64.AppImage`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-linux-x86_64.AppImage) |
| **macOS (Universal)** | [`easywolf-macos.dmg`](https://github.com/Mysterken/EasyWolf/releases/latest/download/easywolf-macos.dmg) |

Open the app. It starts on the Console Shelf library window.

## Step 2: Open the Export Sheet

Pick whichever method you prefer:

- **Drag and drop onto the window:** Drop your game folder (or `.zip`, `.7z`, or `.rar`) onto the EasyWolf window. In the **Game Added** card, choose **Package for Platforms...** (**Play Game** launches it instead).

- **From an existing library card:** Open your game's card on the shelf and choose **Export / Package...**.

If you package from an archive, EasyWolf unpacks it to a temporary folder for the run and removes that temporary folder afterward without modifying your archive.

## Step 3: Choose Your Platforms and Package

The **Export / Package** sheet shows your game's icon, file count, total size, and packaging options:

| Setting | What to Enter |
| :--- | :--- |
| **Game Title** | Shown under the app icon and in the window title. Pre-filled from your game's `Game.dat`. |
| **Platforms** | Toggle each target you want: Windows, Linux, macOS, Android, and Web. |
| **Output Folder** | Where the builds are written. Defaults to `EasyWolf-Exports/<your game>` on your Desktop (or beside the game folder if there is no Desktop). |
| **Android Signing Key** | Leave empty to sign with EasyWolf's automatic creator key (see [Keep Your Android Signing Key](#keep-your-android-signing-key)), or enter the path to your own PEM key file. |
| **Include Save Files** | Inside **Distribution Profile**, at the bottom. Off by default, so your own saves do not ship with the game. Turn it on only for a game that ships a save on purpose. |
| **Distribution Profile** | Optionally pick a built-in preset (`full`, `commercial`, `minimal`, `kiosk`) or edit and save an `easywolf.toml` manifest to control branding, visible settings, and default controls. |

Click **Package**. Progress updates for each step (first-time runtime download, then packaging per platform). When finished, click **Open Output Folder** to view your builds.

If one platform fails (for example, due to a temporary network error), the other platforms still finish, and the banner explains what failed so you can fix it and click **Package Again**.

## Step 4: Share Your Builds

| Platform | Output | How Players Run It |
| :--- | :--- | :--- |
| **Windows** | `<your game>/` containing `Game.exe` (with your icon), `Game.ini`, `Data/` (or `.wolf`), and readme files | Zip and share. Players unzip and double-click `Game.exe`. |
| **Linux** | `<your game>-linux/` containing `Game`, `Game.ini`, `Data/`, `icon.png`, and a `.desktop` file | Share as `.tar.gz` or `.zip`. Players run `Game` (or add it to Steam on Steam Deck). |
| **macOS** | `<your game>.app` | Zip and share. Players unzip and open the app. |
| **Android** | `<your game>.apk` | Share the APK. It installs as its own app with your title and icon and launches straight into your game. |
| **Web** | `<your game>-web/` | Upload the folder contents to any static host (itch.io HTML5, GitHub Pages, Netlify). Opening `index.html` streams `game.zip` on demand (host must support HTTP `Range` requests). |

> [!TIP]
> To shrink downloads without losing visual quality, use `--compress lossless` (see [Packaging from the Command Line](#packaging-from-the-command-line) below) to recompress PNG assets losslessly.

## Keep Your Android Signing Key

Android only allows an app **update** to install over an existing version if both APKs are signed with the **same key**. A different key forces players to uninstall the old version first, which deletes their app data.

On your first APK build, EasyWolf generates your **creator key** and reuses it for every future APK:

| System | Creator Key Location |
| :--- | :--- |
| **Windows** | `%LOCALAPPDATA%\easywolf\creator-signing.pem` |
| **Linux / macOS** | `~/.local/share/easywolf/creator-signing.pem` (or `$XDG_DATA_HOME/easywolf/creator-signing.pem`) |

**Back up this file and keep it private.** To build updates from another computer, copy this file into the same location or pass it in **Android Signing Key** (`--android-key`).

Custom keys must be **ECDSA P-256** in PEM format (PKCS#8 or SEC1, optionally followed by a certificate). RSA keys and binary keystores (`.jks`, `.p12`, `.pfx`) are not supported.

## Packaging from the Command Line

You can run the same packager headlessly in scripts or CI (replace `wolf-desktop` with your downloaded binary filename, such as `.\easywolf-windows-x86_64.exe` or `./easywolf-linux-x86_64.AppImage`):

```bash
# Build all five platforms into ./builds
wolf-desktop --pack path/to/MyGame --targets all --out ./builds

# Build only an Android APK directly from a .zip
wolf-desktop --pack MyGame.zip --targets android

# Build Android and Web with lossless PNG compression
wolf-desktop --pack path/to/MyGame --targets android,web --compress lossless

# Sign the Android APK with your own PEM key
wolf-desktop --pack path/to/MyGame --targets android --android-key release.pem

# Open the GUI Export sheet pre-loaded with this game (no --targets)
wolf-desktop --pack path/to/MyGame
```

| Option | Purpose |
| :--- | :--- |
| `--targets LIST` | Comma-separated list of `windows`, `linux`, `macos`, `android`, `web`, or `all`. |
| `--out DIR` | Output directory (defaults to `EasyWolf-Exports/<game>` on your Desktop). |
| `--compress none\|lossless\|balanced\|lossy` | `none` (default) leaves assets untouched; `lossless` recompresses PNGs pixel-identically; `balanced` also remuxes desktop audio if `ffmpeg` is installed; `lossy` reduces non-map/tile pictures to 256 colors. |
| `--arch x86_64\|x86\|arm64` | CPU architecture for Windows and Linux builds (default `x86_64`; `x86` is Windows only). macOS, Android, and Web builds are universal. |
| `--android-key PEM` | Sign the APK with this PEM key instead of the automatic creator key. |
| `--include-saves` | Pack your `.sav` files too, for a game that ships a starter save. Without it, saves are left out and listed. |
| `--config PATH` | Use a specific `easywolf.toml` manifest (otherwise `easywolf.toml` inside the game folder is auto-detected). |
| `--preset full\|commercial\|minimal\|kiosk` | Apply a built-in distribution preset (`commercial` hides dev tools and update checks; `minimal` collapses Settings; `kiosk` disables Settings, Quick Actions, and Dev HUD). |

For all CLI options, see the [CLI Reference](../reference/cli_tools.md). For customizing branding, presets, keybindings, and virtual controls, see [Commercial Configuration (`easywolf.toml`)](../guides/packaging_commercial_config.md). For compression trade-offs, see [Packaging & Compression](../guides/packaging_and_compression.md#automated-release-compression-profiles---compress).

## Packaging Without a Network

Downloaded runtimes stay cached in `%LOCALAPPDATA%\easywolf\templates\` (Windows), `~/.cache/easywolf/templates/` (Linux), or `~/Library/Caches/easywolf/templates/` (macOS).

For an offline machine, download the runtimes you need from [GitHub Releases](https://github.com/Mysterken/EasyWolf/releases/latest) (plus `SHA256SUMS.txt` for checksum verification) into one folder and pass `--template-dir`:

```bash
wolf-desktop --pack path/to/MyGame --targets android,web --template-dir ./easywolf-release
```

Available template filenames: `easywolf-windows-x86_64.exe` (`-x86.exe`, `-arm64.exe`), `easywolf-linux-x86_64` (`-arm64`), `easywolf-macos-universal.zip`, `easywolf-android.apk`, and `easywolf-web.zip`. Pass `--release-tag TAG` to download templates from a specific release instead of the latest one.

`SHA256SUMS.txt` shows that a file arrived intact. To check that it was built by the EasyWolf repository, use the [GitHub CLI](https://cli.github.com/) (releases after 0.1.0):

```bash
gh attestation verify easywolf-release/easywolf-android.apk --repo Mysterken/EasyWolf
```

## Troubleshooting

| Problem | Fix |
| :--- | :--- |
| **Platform fails with a download error** | Check your connection and click **Package Again** (cached runtimes are skipped). Offline, use `--template-dir`. |
| ***"is not a game folder (no Data folder and no .wolf archive in it)"*** | Select the folder containing `Data/` (or `.wolf` files), or `Data/` itself. |
| ***"the output ... would overlap the game's own folder"*** | Pick an output folder outside your game directory. |
| **Android key refused** | Key must be ECDSA P-256 in PEM format (see [Keep Your Android Signing Key](#keep-your-android-signing-key)). |
| **Android says *"conflicts with an existing package"*** | The device already has a build signed with a different key. Uninstall it first or sign with the original key. |
| **Windows warns *"Windows protected your PC"*** | Builds are unsigned. Players click **More info → Run anyway**. |
| **macOS says the app *"can't be opened"* or *"is damaged"*** | Builds are not notarized. Players right-click the app and choose **Open**, or allow it in **System Settings → Privacy & Security**. |

To compile EasyWolf itself or build packages from a source checkout, see [Building from Source](building_from_source.md) and the [Game Packaging Guide](../guides/packaging_and_compression.md#building-packages-from-a-source-checkout).
