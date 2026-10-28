#!/usr/bin/env python3
# tools/test_range_server.py
# Tests of the range-capable file server (tools/range_server.py): the Range forms it
# answers with 206, the whole-file answers, the 416, and the CORS headers a page
# on another origin needs. Each test serves a temporary folder on a free local port.
#
#   python3 -m unittest tools/test_range_server.py        (or `just test-tools`)
import functools
import http.client
import pathlib
import sys
import tempfile
import threading
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import range_server  # noqa: E402

BODY = bytes(range(256)) * 4  # 1024 bytes, each offset distinguishable


class RangeServerTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        root = pathlib.Path(self.dir.name)
        (root / "game.zip").write_bytes(BODY)
        (root / "empty.bin").write_bytes(b"")
        class Quiet(range_server.RangeHTTPRequestHandler):
            def log_message(self, *args):
                pass

        handler = functools.partial(Quiet, directory=self.dir.name)
        self.server = range_server.make_server("127.0.0.1", 0, handler)
        self.port = self.server.server_address[1]
        threading.Thread(
            target=self.server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True
        ).start()

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        self.dir.cleanup()

    def request(self, method="GET", path="/game.zip", **headers):
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        connection.request(method, path, headers=headers)
        response = connection.getresponse()
        body = response.read()
        connection.close()
        return response, body

    def test_a_closed_range_is_partial_content(self):
        response, body = self.request(Range="bytes=10-19")
        self.assertEqual(response.status, 206)
        self.assertEqual(body, BODY[10:20])
        self.assertEqual(response.getheader("Content-Range"), "bytes 10-19/1024")
        self.assertEqual(response.getheader("Content-Length"), "10")
        self.assertEqual(response.getheader("Accept-Ranges"), "bytes")

    def test_an_open_ended_range_runs_to_the_end(self):
        response, body = self.request(Range="bytes=1000-")
        self.assertEqual(response.status, 206)
        self.assertEqual(body, BODY[1000:])
        self.assertEqual(response.getheader("Content-Range"), "bytes 1000-1023/1024")

    def test_a_suffix_range_is_the_last_bytes(self):
        response, body = self.request(Range="bytes=-100")
        self.assertEqual(response.status, 206)
        self.assertEqual(body, BODY[-100:])
        self.assertEqual(response.getheader("Content-Range"), "bytes 924-1023/1024")

    def test_a_range_past_the_end_is_clamped(self):
        response, body = self.request(Range="bytes=1020-5000")
        self.assertEqual(response.status, 206)
        self.assertEqual(body, BODY[1020:])
        self.assertEqual(response.getheader("Content-Range"), "bytes 1020-1023/1024")

    def test_a_suffix_longer_than_the_file_is_the_whole_file_as_a_range(self):
        response, body = self.request(Range="bytes=-5000")
        self.assertEqual(response.status, 206)
        self.assertEqual(body, BODY)

    def test_a_range_starting_past_the_end_is_not_satisfiable(self):
        response, _ = self.request(Range="bytes=1024-")
        self.assertEqual(response.status, 416)
        self.assertEqual(response.getheader("Content-Range"), "bytes */1024")

    def test_a_backwards_range_is_not_satisfiable(self):
        response, _ = self.request(Range="bytes=20-10")
        self.assertEqual(response.status, 416)

    def test_no_range_is_the_whole_file_and_says_ranges_are_accepted(self):
        response, body = self.request()
        self.assertEqual(response.status, 200)
        self.assertEqual(body, BODY)
        self.assertEqual(response.getheader("Accept-Ranges"), "bytes")
        self.assertEqual(response.getheader("Content-Length"), "1024")

    def test_ranges_the_server_does_not_read_are_ignored(self):
        for value in ("bytes=0-1,5-6", "items=0-1", "bytes=a-b", "bytes="):
            with self.subTest(value=value):
                response, body = self.request(Range=value)
                self.assertEqual(response.status, 200)
                self.assertEqual(body, BODY)

    def test_head_answers_with_the_headers_of_the_range_and_no_body(self):
        response, body = self.request("HEAD", Range="bytes=0-9")
        self.assertEqual(response.status, 206)
        self.assertEqual(response.getheader("Content-Length"), "10")
        self.assertEqual(body, b"")
        response, body = self.request("HEAD")
        self.assertEqual(response.getheader("Content-Length"), "1024")
        self.assertEqual(body, b"")

    def test_cors_lets_a_page_on_another_origin_read_the_range(self):
        response, _ = self.request(Range="bytes=0-9", Origin="http://127.0.0.1:9")
        self.assertEqual(response.getheader("Access-Control-Allow-Origin"), "*")
        exposed = response.getheader("Access-Control-Expose-Headers")
        for name in ("Content-Range", "Content-Length", "Accept-Ranges"):
            self.assertIn(name, exposed)

    def test_a_preflight_allows_the_range_header(self):
        response, _ = self.request("OPTIONS", **{
            "Origin": "http://127.0.0.1:9",
            "Access-Control-Request-Method": "GET",
            "Access-Control-Request-Headers": "range",
        })
        self.assertIn(response.status, (200, 204))
        self.assertEqual(response.getheader("Access-Control-Allow-Origin"), "*")
        self.assertIn("Range", response.getheader("Access-Control-Allow-Headers"))

    def test_a_missing_file_is_404(self):
        response, _ = self.request(path="/nope.zip", Range="bytes=0-9")
        self.assertEqual(response.status, 404)

    def test_an_empty_file_has_no_satisfiable_range(self):
        response, _ = self.request(path="/empty.bin", Range="bytes=0-0")
        self.assertEqual(response.status, 416)


class ParseRangeTest(unittest.TestCase):
    def test_the_forms(self):
        parse = range_server.parse_range
        self.assertEqual(parse("bytes=0-9", 100), (0, 9))
        self.assertEqual(parse("bytes=90-", 100), (90, 99))
        self.assertEqual(parse("bytes=-10", 100), (90, 99))
        self.assertEqual(parse("bytes=50-500", 100), (50, 99))
        self.assertIsNone(parse(None, 100))
        self.assertIsNone(parse("bytes=1-2,4-5", 100))
        self.assertIsNone(parse("bytes=-", 100))
        with self.assertRaises(range_server.Unsatisfiable):
            parse("bytes=100-", 100)
        with self.assertRaises(range_server.Unsatisfiable):
            parse("bytes=-0", 100)


if __name__ == "__main__":
    unittest.main()
