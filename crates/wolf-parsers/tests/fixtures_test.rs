use std::path::PathBuf;

use pretty_assertions::assert_eq;
use wolf_parsers::MapTree;

fn fixture(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/blank_project")
        .join(relative)
}

#[test]
fn blank_project_map_tree() {
    let bytes = std::fs::read(fixture("Data/BasicData/MapTree.dat")).expect("read MapTree.dat");
    let tree = MapTree::from_bytes(&bytes).expect("parse MapTree.dat");

    assert_eq!(tree.count, 1);
    assert_eq!(tree.nodes.len(), 1);
    assert_eq!(tree.nodes[0].parent_id, -1);
    assert_eq!(tree.nodes[0].map_id, 0);
}
