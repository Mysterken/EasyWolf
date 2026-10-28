#!/usr/bin/env python3
"""
tools/range_server.py

A static file server that answers HTTP Range requests, for trying the web
client's streamed games locally (`wolf_web::stream_game` reads a remote ZIP
archive by byte ranges). Python's own `http.server` ignores `Range` and sends
the whole file with 200, which the client refuses.

    206 Partial Content   for `bytes=a-b`, `bytes=a-` and `bytes=-n`
    416                   when the range starts past the end of the file
    200                   with the whole file, for no Range header or one it
                          does not read (another unit, several ranges)

Every response carries `Accept-Ranges: bytes` and the CORS headers a page on
another origin needs to read the partial answer.

Usage:
    python3 tools/range_server.py [--port 8080] [--bind 127.0.0.1] [--directory DIR]
"""

import argparse
import functools
import http.server
import os
import re
import sys

CHUNK = 64 * 1024
RANGE_RE = re.compile(r"^bytes=(\d*)-(\d*)$")


class Unsatisfiable(Exception):
    """The requested range lies outside the file."""


def parse_range(header, size):
    """The (first, last) byte, both included, that `header` asks of a file of
    `size` bytes; None when the whole file is to be sent (no header, or one
    this server does not read).

    Raises Unsatisfiable for a range outside the file."""
    if header is None:
        return None
    match = RANGE_RE.match(header.strip())
    if match is None:
        return None
    first, last = match.groups()
    if not first and not last:
        return None
    if not first:
        length = int(last)
        if length == 0 or size == 0:
            raise Unsatisfiable
        return max(0, size - length), size - 1
    start = int(first)
    end = int(last) if last else size - 1
    if start >= size or end < start:
        raise Unsatisfiable
    return start, min(end, size - 1)


class RangeHTTPRequestHandler(http.server.SimpleHTTPRequestHandler):
    """SimpleHTTPRequestHandler that serves byte ranges of files."""

    span = None

    def end_headers(self):
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS")
        self.send_header("Access-Control-Allow-Headers", "Range")
        self.send_header(
            "Access-Control-Expose-Headers", "Content-Range, Content-Length, Accept-Ranges"
        )
        super().end_headers()

    def do_OPTIONS(self):
        self.send_response(204)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def send_head(self):
        self.span = None
        path = self.translate_path(self.path)
        if not os.path.isfile(path):
            # Folders (listing, redirect) and missing files: the base class.
            return super().send_head()
        try:
            source = open(path, "rb")
        except OSError:
            self.send_error(404, "File not found")
            return None
        try:
            stat = os.fstat(source.fileno())
            size = stat.st_size
            try:
                self.span = parse_range(self.headers.get("Range"), size)
            except Unsatisfiable:
                self.send_response(416)
                self.send_header("Content-Range", f"bytes */{size}")
                self.send_header("Content-Length", "0")
                self.end_headers()
                source.close()
                return None
            if self.span is None:
                self.send_response(200)
                length = size
            else:
                start, end = self.span
                self.send_response(206)
                self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
                length = end - start + 1
                source.seek(start)
            self.send_header("Content-Type", self.guess_type(path))
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("Content-Length", str(length))
            self.send_header("Last-Modified", self.date_time_string(stat.st_mtime))
            self.end_headers()
            return source
        except BaseException:
            source.close()
            raise

    def copyfile(self, source, outputfile):
        if self.span is None:
            super().copyfile(source, outputfile)
            return
        remaining = self.span[1] - self.span[0] + 1
        try:
            while remaining > 0:
                chunk = source.read(min(CHUNK, remaining))
                if not chunk:
                    break
                outputfile.write(chunk)
                remaining -= len(chunk)
        except ConnectionError:
            # The browser dropped the request (a cancelled prefetch).
            pass


def make_server(bind, port, handler):
    """A threaded server on `bind`:`port` (port 0 picks a free one)."""
    return http.server.ThreadingHTTPServer((bind, port), handler)


def main(argv=None):
    parser = argparse.ArgumentParser(description="Static file server with HTTP Range support.")
    parser.add_argument("--port", type=int, default=8080, help="port to listen on (default 8080)")
    parser.add_argument("--bind", default="127.0.0.1", help="address to bind (default 127.0.0.1)")
    parser.add_argument("--directory", default=".", help="folder to serve (default: the current one)")
    args = parser.parse_args(argv)
    handler = functools.partial(RangeHTTPRequestHandler, directory=args.directory)
    with make_server(args.bind, args.port, handler) as server:
        print(
            f"Serving {os.path.abspath(args.directory)} with Range support on "
            f"http://{args.bind}:{server.server_address[1]}/ (Ctrl+C stops)"
        )
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            print()
    return 0


if __name__ == "__main__":
    sys.exit(main())
