# Security policy

## Reporting a vulnerability

Please report a security problem **privately**, not in a public issue or pull request.

Write to **mysterken.dev@gmail.com** with:

- what the problem is and which part of EASYWolf it affects (a file parser, the save reader, the
  web client, an update or download step, a packaging tool);
- how to reproduce it, ideally with the smallest file or input that shows it;
- the version (Settings > System, or the release tag) and the platform.

Do not attach a game's files; describe the input, or send a file you made yourself.

You will get a reply within a week. EASYWolf is a small project maintained in spare time, so a fix
may take longer; you will be told where it stands, and credited in the release notes if you wish.

## What counts

EASYWolf reads files it does not control (game data, saves, archives dropped on the player), so the
reports that matter most are:

- a crash, hang or out-of-bounds read triggered by a crafted `.dat`, `.mps`, `.project`, save or
  archive (the parsers are safe Rust and reject malformed input; a way to make one panic is a bug
  too);
- a path that makes the player read or write outside the game's folder;
- anything that makes the web client or the Android app run code from a game's files.

Problems in a game itself, or in the original WOLF RPG Editor, are not EASYWolf's to fix.

## Supported versions

Only the latest release and `master` receive fixes.
