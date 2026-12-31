#!/usr/bin/env python3
# Tests that text read from a dropped file shows as text in the docs widgets
# (docs/public/theme/easywolf-widgets.js). The whole script runs under node with a
# stand-in page: a file is handed to the widget's file input and the markup the
# widget writes is read back. Covered: the map viewer's event name in the hover
# label. Not covered: how a browser draws the result.
#
#   python3 -m unittest tools/test_docs_widgets.py        (or `just test-tools`)
import json
import pathlib
import shutil
import struct
import subprocess
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "docs" / "public" / "theme" / "easywolf-widgets.js"
NODE = shutil.which("node")

# Loads the widgets with only the element `rootId` on the page, gives its file
# input a file, moves the pointer over the radar, and prints the markup written.
HARNESS = r"""
const fs = require('fs');
const vm = require('vm');
const input = JSON.parse(fs.readFileSync(0, 'utf8'));

function element() {
  const found = {};
  const listeners = {};
  return {
    listeners,
    style: {}, dataset: {}, innerHTML: '', textContent: '', width: 400, height: 300,
    classList: { add() {}, remove() {}, toggle() {} },
    addEventListener(name, fn) { listeners[name] = fn; },
    querySelector(selector) { return (found[selector] = found[selector] || element()); },
    querySelectorAll() { return []; },
    getBoundingClientRect() { return { left: 0, top: 0, width: 400, height: 300 }; },
    getContext() { return new Proxy({}, { get: () => () => {} }); },
  };
}

const root = element();
const part = role => root.querySelector(`[data-role="${role}"]`);
const bytes = Uint8Array.from(input.bytes);
vm.runInNewContext(fs.readFileSync(input.script, 'utf8'), {
  console, TextDecoder,
  window: {},
  document: {
    readyState: 'complete',
    getElementById: id => (id === input.rootId ? root : null),
    querySelector: () => null,
    querySelectorAll: () => [],
    addEventListener() {},
  },
  alert: message => { throw new Error(message); },
  FileReader: class {
    readAsArrayBuffer() { this.onload({ target: { result: bytes.buffer } }); }
  },
});
part(input.fileInput).listeners.change({ target: { files: [{ name: input.fileName }] } });
if (input.pointer) {
  const [clientX, clientY] = input.pointer;
  part('map-canvas').listeners.mousemove({ clientX, clientY });
}
process.stdout.write(part(input.output).innerHTML);
"""


def map_with_event(event_name):
    """A small uncompressed 20 x 15 map with one event at (10, 7), its middle."""
    name = event_name.encode("ascii")
    data = bytearray(25)
    data[10:15] = b"WOLFM"
    data += struct.pack("<I", 0)  # no map name
    data += struct.pack("<IIII", 0, 20, 15, 1)
    data += b"\x6f" + struct.pack("<III", 12345, 0, len(name)) + name
    data += struct.pack("<ii", 10, 7) + bytes(24)
    return bytes(data)


@unittest.skipUnless(NODE, "node is not installed")
class DocsWidgetTextTest(unittest.TestCase):
    def markup(self, **request):
        request["script"] = str(SCRIPT)
        request["bytes"] = list(request["bytes"])
        run = subprocess.run(
            [NODE, "-e", HARNESS],
            input=json.dumps(request),
            capture_output=True,
            encoding="utf-8",
            timeout=60,
        )
        self.assertEqual(run.returncode, 0, run.stderr)
        return run.stdout

    def test_a_map_event_name_holding_markup_shows_as_text(self):
        html = self.markup(
            bytes=map_with_event("<b>guard</b>"),
            fileName="Map001.mps",
            rootId="map-parser-widget",
            fileInput="map-file-input",
            output="map-hover-info",
            pointer=[210, 150],
        )
        self.assertIn("&lt;b&gt;guard&lt;/b&gt;", html)
        self.assertNotIn("<b>", html)


if __name__ == "__main__":
    unittest.main()
