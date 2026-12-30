//! Writes the functions of the `tr` module from the English table.

#[allow(dead_code)]
#[path = "src/table.rs"]
mod table;

fn main() {
    println!("cargo:rerun-if-changed=lang/en.toml");
    println!("cargo:rerun-if-changed=src/table.rs");
    println!("cargo:rerun-if-changed=lang/ja.toml");
    let read = |path: &str| {
        let source = std::fs::read_to_string(path).expect("a table");
        table::Table::parse(&source).expect("the table reads")
    };
    let (english, japanese) = (read("lang/en.toml"), read("lang/ja.toml"));
    let out = std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR");
    std::fs::write(
        std::path::Path::new(&out).join("tr.rs"),
        english.rust_functions(&japanese),
    )
    .expect("writes tr.rs");
}
