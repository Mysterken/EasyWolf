# wolf-packer

Repacks a WOLF RPG game onto the released EasyWolf runtimes, in pure safe Rust. A creator needs no
Rust, Python, Android SDK/NDK, `llvm-rc`, `aapt`, `zipalign`, `apksigner` or Docker: the released
`easywolf-windows-*.exe`, `easywolf-linux-*`, `easywolf-macos-universal.zip`, `easywolf-android.apk`
and `easywolf-web.zip` are the templates, and this crate rewrites them around one game.

The crate has no UI, no sockets and no `unsafe` (`unsafe_code = "deny"`). It reads the game folder
and a template, and writes the package. Fetching and caching templates, and the command line, belong
to the front end (`wolf-desktop`).

## Modules

| Module | What it does |
| :--- | :--- |
| `discovery` | Finds the game: `Data/`, `.wolf` archives, `Game.ini` (or the engine's default), optional `easywolf.toml` distribution manifest, `.sf2` SoundFonts, documents, the title of `Data/BasicData/Game.dat` (through `wolf-parsers`), the icon of `Game.exe` (all sizes), with a built-in fallback icon, and the version of `Game.exe` or `GamePro.exe`, which every release records (`easywolf-exe-version.txt`) so the engine numbers v3 saves as the game's build does. A `.wolf` archive is never opened: it travels as the file it is. |
| `sanitize` | What belongs in a release (no `.DS_Store`, `Thumbs.db`, `desktop.ini`, scripts, logs, `.csv`, `.pdb`, `Log.txt`-style leftovers; no `.sav` save unless `include_saves` asks; never EasyWolf's signing key, save backups, earlier copies of saves or settings) and the naming rules shared with `tools/package_desktop.py` and `tools/package_apk.py` (folder name, slug, `com.easywolf.game.<slug>_<hash6>`). |
| `compress` | Pure-Rust asset compression profiles (`none`, `lossless`, `balanced`, `lossy`) that recompress PNGs, optionally quantize non-tile PNGs, or remux `.ogg`/`.wav` via `ffmpeg` when available. |
| `icon` | Resizes and encodes game icons into Windows ICO groups, Linux PNGs, Android mipmaps, Web PWA icons, and macOS `.icns`. |
| `pe_rsrc` | Reads and writes PE32/PE32+ `.rsrc` trees (`RT_ICON`, `RT_GROUP_ICON`, and optional embedded `easywolf.toml` `RCDATA` resources), updates section headers, data directory 2, and the PE checksum. Fails cleanly when header padding has no room for a section header. |
| `axml` | Android binary XML (`RES_XML_TYPE`) parser, serialiser and the manifest patch: new `package`, label of `<application>` and `<activity>` as a `TYPE_STRING`, `screenOrientation` `6` (`sensorLandscape`), no `MANAGE_EXTERNAL_STORAGE`, `<provider android:authorities>` prefix, relative component names written out so they still resolve. UTF-8 and UTF-16 string pools; string indices never move. |
| `zip` | A small ZIP reader and writer: UTF-8 names (`0x0800`), reproducible timestamps, `zipalign`-style padding in the local header's extra field. |
| `sign` | ECDSA P-256 signing key (generated and persisted as PKCS#8 PEM, or read from PEM), the deterministic self-signed certificate (`ecdsa-with-SHA256`), PKCS#7 `CERT.EC`. RustCrypto `p256` + `sha2`, no OpenSSL. |
| `apk` | Template APK to standalone APK: patched manifest, `assets/Data/...`, launcher icons replaced at the template's sizes, stored entries aligned to 4 bytes (`lib/*.so` to 4096), v1 JAR signature (`MANIFEST.MF`, `CERT.SF`, `CERT.EC`) and APK Signature Scheme v2 block (`0x7109871a`, algorithm `0x0201` ECDSA with SHA-256, `APK Sig Block 42`). |
| `web` | `game.zip` of stored entries (HTTP Range streaming), patched `manifest.webmanifest`, regenerated `icon-192.png`/`icon-512.png`, `index.html` with the game's `<title>` and `<meta name="easywolf-autoboot" content="game.zip">`. |
| `desktop` | Windows (`Game.exe` with the game's icon, `Game.ini`, `Data/`, `.wolf`, documents), Linux (`<title>-linux/` with `Game`, `icon.png`, `<slug>.desktop`, and optional CRC32-verified embedded config trailer), and macOS (`<Title>.app/Contents/{MacOS/Game, Info.plist, Resources/...}` with `icon.icns`). |

## Example

```rust,no_run
use std::path::Path;
use wolf_packer::{apk, desktop, discovery::Game, sign::SigningKey};

let game = Game::discover(Path::new("MyGame"))?;
let key = SigningKey::load_or_create(Path::new("creator-signing.pem"))?;

let template_exe = std::fs::read("easywolf-windows-x86_64.exe")?;
desktop::assemble_windows(&game, &template_exe, Path::new("out"))?;
apk::package_apk(&game, Path::new("easywolf-android.apk"), &key, Path::new("out/MyGame.apk"))?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Limits

- ZIP64 is not handled: an archive over 4 GiB or with more than 65 534 entries is refused, not
  written wrong.
- A signing key must be ECDSA P-256, read from PEM (PKCS#8 or SEC1, optionally with its certificate).
  RSA keys are not supported, and `.p12`/`.pfx`/`.jks` keystores are refused with a message asking
  for a PEM export.
- A signed Windows template loses its attribute certificate (the change would invalidate it).
- Strings of the old manifest stay in the string pool after a patch (indices must not move); the
  elements and attributes are what Android reads.

## Tests

The unit tests need no SDK, no network and no game: they build synthetic PE32/PE32+ images, binary
manifests, template APKs, web templates and game folders in memory or in a temporary folder. They
check the packages with independent code: alignment offsets, the v2 content digest recomputed from
the finished file, the v1 digests, the PKCS#7 signature and the PE headers. The APKs were also
checked by hand with `apksigner verify` and `zipalign -c -p 4`.

```sh
cargo test -p wolf-packer
```
