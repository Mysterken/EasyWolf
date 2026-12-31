#!/usr/bin/env python3
# Tests of the local docs server (tools/serve_docs.py): it answers with files of
# the book folder only, listens on this machine only, keeps its redirects on
# itself, and keeps its aliases and port search. Requests go over a raw socket,
# so that no client tidies the path first. Each test serves a temporary folder.
#
#   python3 -m unittest tools/test_serve_docs.py        (or `just test-tools`)
import os
import pathlib
import socket
import sys
import tempfile
import threading
import unittest
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import serve_docs  # noqa: E402

SECRET = b"not part of the book"


class ServeDocsTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.outside = pathlib.Path(temp.name).resolve()
        self.book = self.outside / "book"
        (self.book / "guides").mkdir(parents=True)
        (self.book / "index.html").write_bytes(b"home")
        (self.book / "guides" / "index.html").write_bytes(b"guides")
        (self.book / "guides" / "page.html").write_bytes(b"page")
        (self.outside / "secret.txt").write_bytes(SECRET)
        patch = mock.patch.object(serve_docs, "DOCS_DIR", self.book)
        patch.start()
        self.addCleanup(patch.stop)
        self.server = serve_docs.make_server(0)
        self.port = self.server.server_address[1]
        threading.Thread(
            target=self.server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True
        ).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)

    def get(self, path):
        """(status, headers, body) of `GET path`, sent as written."""
        with socket.create_connection(("127.0.0.1", self.port), timeout=5) as sock:
            sock.sendall(f"GET {path} HTTP/1.0\r\n\r\n".encode("latin-1"))
            data = b"".join(iter(lambda: sock.recv(65536), b""))
        head, _, body = data.partition(b"\r\n\r\n")
        lines = head.decode("latin-1").split("\r\n")
        headers = dict(line.split(": ", 1) for line in lines[1:])
        return int(lines[0].split()[1]), headers, body

    def assert_not_found(self, *paths):
        for path in paths:
            with self.subTest(path=path):
                status, _, body = self.get(path)
                self.assertEqual(status, 404)
                self.assertNotIn(SECRET, body)

    def test_it_listens_on_this_machine_only(self):
        self.assertEqual(self.server.server_address[0], "127.0.0.1")

    def test_a_page_and_the_aliases_are_served(self):
        for path, body in (
            ("/EasyWolf/guides/page.html", b"page"),
            ("/guides/page.html?x=1#y", b"page"),
            ("/EasyWolf/guides/page.md", b"page"),
            ("/EasyWolf/guides/README.html", b"guides"),
            ("/EasyWolf/guides/", b"guides"),
            ("/EasyWolf", b"home"),
        ):
            with self.subTest(path=path):
                status, _, got = self.get(path)
                self.assertEqual((status, got), (200, body))

    def test_a_step_up_is_not_found(self):
        self.assert_not_found(
            "/EasyWolf/../secret.txt",
            "/../secret.txt",
            "/EasyWolf/guides/../../secret.txt",
            "/EasyWolf/..\\secret.txt",
            "/EasyWolf\\..\\secret.txt",
        )

    def test_a_percent_encoded_step_up_is_not_found(self):
        # These names are never decoded; this keeps it from starting unchecked.
        self.assert_not_found(
            "/EasyWolf/%2e%2e/secret.txt",
            "/EasyWolf/..%2fsecret.txt",
            "/EasyWolf/%2e%2e%5csecret.txt",
        )

    def test_a_full_path_is_not_found(self):
        full = (self.outside / "secret.txt").as_posix()
        paths = [f"/EasyWolf/{full}", f"/{full}", f"/EasyWolf//{full}"]
        if os.name == "nt":
            paths.append("/EasyWolf/" + full.replace("/", "\\"))
        self.assert_not_found(*paths)

    def test_a_link_out_of_the_book_is_not_found(self):
        link = self.book / "linked"
        if os.name == "nt":
            import _winapi  # a junction needs no special right, a symlink does

            _winapi.CreateJunction(str(self.outside), str(link))
            self.addCleanup(os.rmdir, link)
        else:
            link.symlink_to(self.outside, target_is_directory=True)
        self.assert_not_found("/EasyWolf/linked/secret.txt", "/EasyWolf/linked/")

    def test_the_redirects_stay_on_this_server(self):
        status, headers, _ = self.get("/")
        self.assertEqual((status, headers["Location"]), (302, "/EasyWolf/"))
        for start in ("/", "//", "/\\", "\\\\"):
            with self.subTest(start=start):
                status, headers, _ = self.get(start + "other.example/guides/guides/")
                self.assertEqual(status, 301)
                self.assertEqual(headers["Location"], "/other.example/guides/")

    def test_a_taken_port_moves_on_to_the_next(self):
        second = serve_docs.make_server(self.port)
        self.addCleanup(second.server_close)
        self.assertNotEqual(second.server_address[1], self.port)


if __name__ == "__main__":
    unittest.main()
