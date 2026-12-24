# Legal Notes

EasyWolf is an independent game **player** (runtime engine). It executes games
made with WOLF RPG Editor on Windows, macOS, Linux, Android, and in the browser
so that a game you lawfully own can be played on devices and operating systems
that the original Windows player does not support.

## What EasyWolf Is

- **An independent, clean-room interoperability implementation** written from
  scratch in Rust for portability, cross-platform compatibility, and software
  preservation (developed in accordance with EU Software Directive 2009/24/EC).
- **A player for your own, lawfully obtained copy of a game.** EasyWolf ships
  **no game data, artwork, audio, scripts, or sample assets**, and its default
  test suite (`just check`, and every pull request) uses strictly synthetic
  test data. The optional sample-game tests read the official WOLF RPG Editor
  sample games, which a contributor downloads from the publishers' own release
  URLs by running `just setup-samples`. No build downloads them, and the only
  automated test that does is one CI job of this repository (`Sample-game
  tests`, never run for a pull request), on a temporary GitHub-hosted machine.
  It downloads the three archives from those same URLs and, so as not to
  download them on every run, keeps an encrypted copy of them in the
  repository's build cache for its own reuse, which nobody without the key can
  read. It stores them nowhere else and passes them on to no one. None of their
  files is committed to this repository.
- **Screenshots in the documentation.** `docs/public/images/` holds pictures of
  EasyWolf running the official WOLF RPG Editor sample game (English and
  Japanese), by SmokingWOLF, whose author allows screenshots of the sample game
  in reviews and tutorials without asking. The pictures show some of its
  artwork and text. They are not game files, no release build includes them, and
  no picture of any other game is in the repository.
- **Unaffiliated with SilverSecond.** EasyWolf is not affiliated with, endorsed
  by, or sponsored by SmokingWOLF or SilverSecond. *WOLF RPG Editor* is their
  software and trademark.

## How EasyWolf Handles Game Files

- **Native format compatibility:** EasyWolf reads unpacked game folders,
  standard archive packages (`.zip`, `.7z`, `.rar`), and the editor's `.wolf`
  game packages to run them the way the original Windows player does.
- **It ships no keys or passphrases chosen by a game's creator.** Out of the
  box, EasyWolf supports only standard, uncustomized packages created with the
  editor's default runtime settings. If a creator locked their archive with a
  custom passphrase, EasyWolf can play it only when you supply that passphrase
  locally (`--game-passphrase`, `EASYWOLF_GAME_PASSPHRASE`, Android passphrase
  file, or browser prompt). Your passphrase never leaves your device. You may
  also supply an optional local `keys.toml` alongside it (`--keys-file`,
  `EASYWOLF_KEYS_FILE`, an Android file, or a browser import); it is read only
  on your device, and EasyWolf ships none.
- **Strictly in-memory execution:** Data read from a game package resides only
  in volatile RAM while the game is actively running. EasyWolf never writes
  game assets to disk, browser storage, or persistent caches; it writes only the
  game's standard save files (`Save*.sav`).
- **Zero asset extraction:** EasyWolf has no tool, CLI flag, command, or public
  API that lists, unpacks, dumps, or extracts a game's contents to disk. It
  reads individual resources into memory solely when requested by the running
  game engine. Automated CI tests fail the build if any extraction or dumping
  surface is ever introduced.

## What EasyWolf Refuses to Play

- **Games using WOLF RPG Editor Pro protection (`.wolfx`):** EasyWolf detects
  WOLF RPG Editor Pro protection and immediately halts execution with the
  message: *"This game uses WOLF RPG Editor Pro protection, which EasyWolf does
  not support."* EasyWolf contains no Pro decryption or bypass logic and will
  not support Pro-protected games or archives.
- **Exception for keyless wrapped `.wolfx` font files:** If an otherwise
  unprotected game bundles a keyless wrapped font (`.ttf.wolfx`,
  `.otf.wolfx`, `.ttc.wolfx`), EasyWolf decodes it strictly in volatile memory
  (RAM) for rendering typography in game without extracting or writing font
  files to disk, validates an SFNT/TTC font header, and falls back to an
  open-source font when disabled (`--no-default-features`) or invalid. Any
  keyed `.wolfx` file or any other `.wolfx` asset remains strictly refused.
- **Games opted out by their rights holders** (see below).

## For Rights Holders & Game Developers

If you are the developer or rights holder of a game and do not want official
EasyWolf builds or the web player to run your game, please email
**mysterken.dev@gmail.com** with:
1. The exact title of the game as it appears in `Game.dat` / on its title screen;
2. Brief confirmation that you are the creator or authorized rights holder.

Upon verification, the cryptographic hash (SHA-256) of the game's identifier
will be added to EasyWolf's built-in refusal registry in the next release,
causing the player to halt with the message: *"The developer of this game has
asked that it not be played with EasyWolf."*

All other copyright, trademark, or compliance inquiries (including notices under
EU DSA Art. 16 or 17 U.S.C. § 512) sent to **mysterken.dev@gmail.com** are
reviewed and answered promptly by the maintainer.

## User Responsibility & Disclaimer

Users are solely responsible for ensuring that they have lawfully acquired any
game they run in EasyWolf and that their use complies with applicable local laws.

## Third-Party Material

- **microGM**, the fallback SoundFont used for MIDI playback when a game
  provides none (bundled in the desktop, web and Android builds), was created by
  Bruno Lopez and is licensed under the WTFPL 2.0. Attribution is provided in
  `crates/wolf-web/assets/README.md`.
- **Selawik**, by Microsoft, is the menu font under the SIL Open Font License 1.1
  (`crates/wolf-ui/fonts/OFL.txt`).
- **Misaki Gothic**, the built-in bitmap font, was created by Num Kadoma (Little
  Limit) and is free to use and distribute.
- The licences of the libraries in a release are listed in the
  `THIRD-PARTY-NOTICES.txt` attached to it.

## Licence

EasyWolf's source code and executables are dual-licensed under the MIT Licence
and the Apache Licence 2.0, at your option. See [LICENSE-MIT](LICENSE-MIT) and
[LICENSE-APACHE](LICENSE-APACHE). No license is granted to any third-party
trademarks or game content.
