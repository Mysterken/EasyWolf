# Correct or Add a Translation

EasyWolf's menus and messages are in English and Japanese. The Japanese text has not been checked by a native speaker yet, so corrections are welcome, and they do not need any programming.

## Choose the Language

Open **Settings → System → Language** and pick **Automatic**, **English** or **日本語**. Automatic follows the language of your device or browser. The change applies at once and counts for every game.

## Report a Wrong or Odd Text

While the menus are in Japanese, the Language card has a **訂正を送る** (Send a correction) button. It opens the [translation correction form](https://github.com/Mysterken/EasyWolf/issues/new?template=translation.yml) on GitHub. EasyWolf sends nothing by itself, and the link holds nothing about you or your games. You need a GitHub account to post the form.

Say what the text reads now, what it should say and, if you can, where you saw it.

## Change the Text Yourself

The words are in one file per language under [`crates/wolf-text/lang/`](https://github.com/Mysterken/EasyWolf/tree/master/crates/wolf-text/lang): `en.toml` for English and `ja.toml` for Japanese. A line looks like this:

```toml
[library]
add-game = "ゲームを追加"
```

- Change only the words between the quotation marks.

- Keep every word in braces, such as `{count}` or `{title}`. EasyWolf puts a value there, so you may move it but not rename it.

- Keep to the glossary at the top of `ja.toml`: one term for one thing.

- Keep it short. Buttons and tabs have little room, above all on a narrow phone.

The menu font holds only the letters in use. If your change brings in a new Japanese character, the build stops and names it. Make the font again as [the font notes](https://github.com/Mysterken/EasyWolf/blob/master/crates/wolf-ui/fonts/README.md) describe, or say so in your pull request and a maintainer will.

Then open a pull request. The project's tests check that each language has every entry, that the braces match, and that the words in places of a fixed width fit.

## Add a Language

A new language needs a table with every entry of `en.toml`, letters for it in the menu font, and a choice in the Language row. Open an issue first, so that the work can be agreed.
