# wolf-ui

The compiled [Slint](https://slint.dev) UI of EasyWolf: the settings modal, the developer HUD and the
game launcher (`ui/main.slint` and the files it imports, built by `build.rs` with the Material style and
embedded resources for the software renderer).

The crate holds no logic and depends on no engine crate. `wolf-host` takes the generated types from it
(`crates/wolf-host/src/slint_ui.rs`) and drives them.

It is a crate of its own because the generated Rust is about 11 MB: compiled inside `wolf-host`, every
edit of the host, of `wolf-core` or of `wolf-render` paid for it again (3 GB of RAM in one rustc; 3.5 minutes
against 11 seconds for a rebuild after a `wolf-core` edit). Here it is rebuilt only when a `.slint` file
changes.
