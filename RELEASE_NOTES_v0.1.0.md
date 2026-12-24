# EasyWolf 0.1.0

The first public release of EasyWolf.

## What EasyWolf is

EasyWolf plays games made with WOLF RPG Editor on Windows, Linux, macOS,
Android and in a web browser. It is a new program written from scratch, not the
original player, and it is not affiliated with the makers of WOLF RPG Editor.
It contains no games: you need your own copy of the game you want to play.

## Download

| Your system | File |
| :--- | :--- |
| Windows 10 or 11, 64-bit | `easywolf-windows-x86_64.zip` |
| Windows, 32-bit | `easywolf-windows-x86.zip` |
| Windows on ARM | `easywolf-windows-arm64.zip` |
| Linux and Steam Deck | `easywolf-linux-x86_64.AppImage` |
| Linux, 64-bit ARM | `easywolf-linux-arm64.tar.gz` |
| macOS (Apple Silicon and Intel) | `easywolf-macos.dmg` |
| Android 8.0 or newer | `easywolf-android.apk` |
| Web browser, to host it yourself | `easywolf-web.zip` |

The macOS version has not been tested yet. If you try it, reports of problems,
or that it works, are welcome.

You can also play in the browser without downloading anything, on the
[web player page](https://mysterken.github.io/EasyWolf/play/).

## Install and start

- **Windows:** unzip the file and run `wolf-desktop.exe`. The program is not
  code-signed, so Windows may warn you the first time.
- **Linux and Steam Deck:** make the AppImage executable
  (`chmod +x easywolf-linux-x86_64.AppImage`) and run it.
- **macOS:** open the disk image, copy `wolf-desktop` to a folder and run it.
  It is not signed by Apple, so macOS may block it until you allow it in
  System Settings.
- **Android:** open the APK, allow the installation, then tap **Add Game**.
- **Browser:** drag a game `.zip` or game folder onto the page.

On a computer, you can drop a game on the program or pick one from the library
screen. A game can be a folder, or a `.zip`, `.7z` or `.rar` file.

Keys: arrows to move, `Z` or `Enter` to confirm, `X` or `Escape` to cancel,
`Shift` to dash, `F2` for settings. Gamepads work too.

## What works

- Games made with WOLF RPG Editor 2.x and 3.x, from folders, archives and
  `.wolf` packages.
- Pictures, maps, events, text, and sound including MIDI music (a SoundFont is
  built in for games that bring none).
- The original game's `.sav` save files: EasyWolf reads and writes them.
- Touch controls on phones and tablets, controller support, settings, and a
  `Patch/` folder for translations and mods that leaves the game's files alone.

<!-- Comparison figures: update before publishing. -->
We compare EasyWolf with the original player on recorded moments from 72 games.
Of 686 pictures, 307 are identical, 259 differ slightly, 88 are clearly
different and 32 could not be judged.

This does not mean that every game works. Those are short moments, not whole
games.

## Known limits

- **Whole playthroughs are mostly untested.** A game can stop, lock up or
  behave wrongly later on.
- **Keep copies of your saves.** Saving and loading have not been proven over
  long play.
- Text can look a little different: some letters are wider, narrower or bolder
  than in the original, and some older games type ruby (furigana) text where
  the original shows it at once.
- Timing can differ: an event, cutscene or battle can run slightly earlier or
  later than in the original.
- Dice rolls and random effects do not always come out as in the original,
  including after loading a save.
- Games that use the editor's Pro protection are not supported; EasyWolf tells
  you so. A game packed with a passphrase chosen by its creator plays if you
  have the passphrase.
- The comparisons with the original player are run on Windows only. The other
  versions are built from the same code; the macOS version has not been tested
  yet.
- The Linux builds are made on a recent Linux system and may not run on older
  ones.

## Report a problem

Open an issue on the
[GitHub issue page](https://github.com/Mysterken/EasyWolf/issues/new/choose).
Say which game and which EasyWolf version (Settings > System), what you did,
what you saw, and what you expected. Attach the log file if you can
(Settings > System > Export Logs). Please do not upload game files.

## Version numbers

Fix releases are 0.1.1, 0.1.2 and so on, bigger steps are 0.2.0 and up,
and 1.0.0 comes once games play through to the end and saves are reliable.

## Licences

EasyWolf is free software under the MIT or Apache 2.0 licence, at your choice.
The licences of the parts it is built from are in `THIRD-PARTY-NOTICES.txt`.
See [LEGAL.md](https://github.com/Mysterken/EasyWolf/blob/master/LEGAL.md).

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)
