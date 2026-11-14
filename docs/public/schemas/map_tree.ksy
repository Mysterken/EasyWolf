meta:
  id: map_tree
  title: WOLF RPG map tree (MapTree.dat)
  file-extension: dat
  license: MIT OR Apache-2.0
  endian: le
  ks-version: '0.10'
doc: |
  `Data/BasicData/MapTree.dat`: the editor's map hierarchy, the tree of maps
  shown in the map list. The player uses it to find the parent of a map.

  The file is a flat list of nodes. Each node names its parent by the index of
  another node in the same list, or by `-1` for a root, so a tree is rebuilt by
  one pass over `nodes`.

  Files from games that use the editor's Pro protection start with a non-zero
  byte instead of the ten zeros. They do not match this schema and are not
  covered by it.
seq:
  - id: header_prefix
    contents: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    doc: Ten NUL bytes.
  - id: header_byte
    contents: [0x90]
  - id: node_count
    type: u4
  - id: nodes
    type: map_tree_node
    repeat: expr
    repeat-expr: node_count
  - id: footer_byte
    contents: [0xbc]
types:
  map_tree_node:
    seq:
      - id: parent_index
        type: s4
        doc: |
          Index in `nodes` of the parent node, or `-1` for a root node.
      - id: map_id
        type: u4
        doc: |
          Map ID. The map's data is `Data/MapData/<name>.mps`; the name is
          stored in the map file itself.
    instances:
      is_root:
        value: parent_index == -1
