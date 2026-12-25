#!/usr/bin/env python3
"""Local HTTP server for the EasyWolf documentation portal."""

import argparse
import errno
import http.server
import os
import re
import socketserver
import subprocess
import sys
from pathlib import Path

ROOT_DIR = Path(__file__).resolve().parent.parent
DOCS_DIR = ROOT_DIR / "docs" / "public" / "book"
# This machine only: the portal is for the person building it.
HOST = "127.0.0.1"


def not_served():
    """A path that names nothing (below a file), so the request answers 404."""
    return str(DOCS_DIR / "index.html" / "not-served")


def inside_book(path):
    """Whether `path`, with its links followed, is in the book folder."""
    try:
        return path.resolve().is_relative_to(DOCS_DIR.resolve())
    except (OSError, ValueError, RuntimeError):
        return False


class EasyWolfPortalHandler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=str(DOCS_DIR), **kwargs)

    def parse_request(self):
        parsed = super().parse_request()
        if parsed:
            # A browser reads a `Location` that starts with `//` or `/\\` as
            # another host, and the redirects are built from this path.
            self.path = "/" + self.path.lstrip("/\\")
        return parsed

    def translate_path(self, path):
        # Strip query params / hash
        clean_path = path.split("?", 1)[0].split("#", 1)[0]

        # Normalize duplicated directory segments (e.g. /guides/guides/ -> /guides/)
        clean_path = re.sub(r'/(guides|tutorials|explanation|reference)(?:/\1)+/', r'/\1/', clean_path)

        # Normalize accidental .md requests to .html
        if clean_path.endswith(".md"):
            clean_path = clean_path[:-3] + ".html"

        if clean_path in ("", "/", "/EasyWolf", "/EasyWolf/"):
            clean_path = "/index.html"

        # Map /EasyWolf/... -> docs/public/book/...
        rel = clean_path.removeprefix("/EasyWolf/")

        # Checked by name before the file system is asked: no step up, no drive
        # or stream (`:`), and, joined part by part, no root or network share.
        parts = [part for part in re.split(r"[/\\]", rel) if part not in ("", ".")]
        if any(part == ".." or ":" in part for part in parts):
            return not_served()
        candidate = DOCS_DIR.joinpath(*parts)
        if not inside_book(candidate):
            return not_served()

        # Directory resolution -> index.html (index.htm: the base class's other choice)
        if candidate.is_dir():
            for name in ("index.html", "index.htm"):
                if (candidate / name).exists():
                    candidate = candidate / name
                    break

        # Alias README.html -> index.html in subdirectories (e.g. schemas/README.html)
        if not candidate.exists() and clean_path.endswith("README.html"):
            index_candidate = candidate.parent / "index.html"
            if index_candidate.exists():
                candidate = index_candidate

        # A link below the book may still lead out of it.
        return str(candidate) if inside_book(candidate) else not_served()

    def end_headers(self):
        # Allow caching with immediate revalidation so script updates are picked up instantly
        self.send_header("Cache-Control", "no-cache, must-revalidate")
        self.send_header("Pragma", "no-cache")
        super().end_headers()

    def do_GET(self):
        clean_path = self.path.split("?", 1)[0].split("#", 1)[0]
        if clean_path in ("", "/"):
            self.send_response(302)
            self.send_header("Location", "/EasyWolf/")
            self.end_headers()
            return

        # Redirect duplicated path segments (e.g. /guides/guides/ -> /guides/)
        normalized_path = re.sub(r'/(guides|tutorials|explanation|reference)(?:/\1)+/', r'/\1/', clean_path)
        if normalized_path != clean_path:
            self.send_response(301)
            self.send_header("Location", normalized_path)
            self.end_headers()
            return

        super().do_GET()

    def log_message(self, format, *args):
        # Suppress noisy standard asset logging
        pass


class ReusableTCPServer(socketserver.TCPServer):
    # On Windows this option lets two servers take one port, so the search
    # below would never move on.
    allow_reuse_address = os.name != "nt"


PORT_TAKEN = {errno.EADDRINUSE, getattr(errno, "WSAEADDRINUSE", errno.EADDRINUSE)}


def make_server(port):
    """The portal server on the first free port of the 20 from `port` on."""
    for p in range(port, port + 20):
        try:
            return ReusableTCPServer((HOST, p), EasyWolfPortalHandler)
        except OSError as e:
            if e.errno not in PORT_TAKEN:
                raise
    raise OSError(f"no free port from {port} to {port + 19}")


def serve(port: int = 8080):
    play_wasm = DOCS_DIR / "play" / "pkg" / "wolf_web_bg.wasm"
    api_wolf_core = DOCS_DIR / "api" / "wolf_core" / "all.html"
    if not DOCS_DIR.exists() or not play_wasm.exists() or not api_wolf_core.exists():
        print("Assembling documentation portal assets in docs/public/book/...")
        build_script = ROOT_DIR / "tools" / "build_docs.py"
        subprocess.run([sys.executable, str(build_script), "--fast"], check=True)

    with make_server(port) as httpd:
        p = httpd.server_address[1]
        print("=" * 64)
        print("EasyWolf Documentation Portal Local Server")
        print("=" * 64)
        print(f"  Portal Home:    http://localhost:{p}/EasyWolf/")
        print(f"  Manual:         http://localhost:{p}/EasyWolf/")
        print(f"  API Hub:        http://localhost:{p}/EasyWolf/api/")
        print(f"  Rustdoc API:    http://localhost:{p}/EasyWolf/api/wolf_core/index.html")
        print(f"  Coverage:       http://localhost:{p}/EasyWolf/coverage/")
        print(f"  Play Online:    http://localhost:{p}/EasyWolf/play/")
        print(f"  LLM Index:      http://localhost:{p}/EasyWolf/llms.txt")
        print("=" * 64)
        print("Serving... Press Ctrl+C to stop.")
        sys.stdout.flush()
        try:
            httpd.serve_forever()
        except KeyboardInterrupt:
            print("\nShutting down server.")
            return


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Serve EasyWolf documentation portal locally")
    parser.add_argument("--port", type=int, default=8080, help="Port to listen on (default 8080)")
    args = parser.parse_args()
    try:
        serve(args.port)
    except KeyboardInterrupt:
        print("\nShutting down server.")
        sys.exit(0)
