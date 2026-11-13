//! The compiled `.slint` files of the settings modal, the developer HUD and the game launcher.
//! Kept in a crate of its own: the generated Rust is some 11 MB, and compiling it inside
//! `wolf-host` made every edit of the host pay for it (3 GB of RAM in one rustc).

#![allow(
    clippy::all,
    clippy::pedantic,
    missing_docs,
    unsafe_code,
    unused_qualifications
)]

slint::include_modules!();
