#!/usr/bin/env python3
# Tests that text read from a dropped file shows as text in the docs widgets
# (docs/public/theme/easywolf-widgets.js). The whole script runs under node with a
# stand-in page: a file is handed to the widget's file input and the markup the
# widget writes is read back. Covered: the save inspector's title, sound name and
# file name (all its values pass through one loop), and the map viewer's event
# name in the hover label. Not covered: how a browser draws the result.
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


def v2_save(title, sound):
    """A small v2 save: a 20-byte header, then the masked stream."""
    name = title.encode("ascii")
    plain = b"\x19" + struct.pack("<H", len(name)) + name + struct.pack("<H", 0x80)
    plain += sound.encode("ascii") + b"\0" + bytes(8)
    header = bytearray(20)
    keys = (header[0], header[3], header[9]) = (1, 2, 3)
    header[2] = sum(plain) & 0xFF
    body = bytearray(plain)
    for key, stride in zip(keys, (1, 2, 5)):
        state = key
        for i in range(0, len(body), stride):
            state = (state * 0x343FD + 0x269EC3) & 0xFFFFFFFF
            body[i] ^= ((((state >> 16) & 0x7FFF) & 0x000FF000) >> 12) & 0xFF
    return bytes(header + body)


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

    def save_markup(self, data, file_name="Save01.sav"):
        return self.markup(
            bytes=data,
            fileName=file_name,
            rootId="save-parser-widget",
            fileInput="save-file-input",
            output="save-results",
        )

    def test_a_save_title_and_sound_name_holding_markup_show_as_text(self):
        html = self.save_markup(v2_save('<b title="t">A & B</b>', "BGM/<i>song</i>.ogg"))
        self.assertIn("&lt;b title=&quot;t&quot;&gt;A &amp; B&lt;/b&gt;", html)
        self.assertIn("BGM/&lt;i&gt;song&lt;/i&gt;.ogg", html)
        self.assertNotIn("<b title", html)
        self.assertNotIn("<i>", html)

    def test_a_file_name_shown_as_the_title_shows_as_text(self):
        html = self.save_markup(v2_save("", ""), file_name="<b>name</b>.sav")
        self.assertIn("&lt;b&gt;name&lt;/b&gt;.sav", html)
        self.assertNotIn("<b>", html)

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
