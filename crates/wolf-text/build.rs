//! Writes the functions of the `tr` module from the English table.

#[allow(dead_code)]
#[path = "src/table.rs"]
mod table;

fn main() {
    println!("cargo:rerun-if-changed=lang/en.toml");
    println!("cargo:rerun-if-changed=src/table.rs");
    let source = std::fs::read_to_string("lang/en.toml").expect("the English table");
    let english = table::Table::parse(&source).expect("the English table reads");
    let out = std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR");
    std::fs::write(
        std::path::Path::new(&out).join("tr.rs"),
        english.rust_functions(),
    )
    .expect("writes tr.rs");
}
