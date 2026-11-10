#!/usr/bin/env python3
"""Local HTTP server for the EASYWolf documentation portal."""

import argparse
import http.server
import os
import socketserver
import subprocess
import sys
from pathlib import Path

ROOT_DIR = Path(__file__).resolve().parent.parent
DOCS_DIR = ROOT_DIR / "docs" / "public" / "book"


class EasyWolfPortalHandler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=str(DOCS_DIR), **kwargs)

    def translate_path(self, path):
        # Strip query params / hash
        clean_path = path.split("?", 1)[0].split("#", 1)[0]

        if clean_path in ("", "/"):
            return str(DOCS_DIR / "index.html")

        # Map /EasyWolf/... -> docs/public/book/...
        if clean_path.startswith("/EasyWolf/"):
            rel = clean_path[len("/EasyWolf/"):]
            return str(DOCS_DIR / rel)
        elif clean_path == "/EasyWolf":
            return str(DOCS_DIR / "index.html")

        # Fallback for standard paths
        return str(DOCS_DIR / clean_path.lstrip("/"))

    def end_headers(self):
        self.send_header("Cache-Control", "no-cache, no-store, must-revalidate")
        self.send_header("Pragma", "no-cache")
        self.send_header("Expires", "0")
        super().end_headers()

    def do_GET(self):
        clean_path = self.path.split("?", 1)[0].split("#", 1)[0]
        if clean_path == "":
            self.send_response(302)
            self.send_header("Location", "/EasyWolf/")
            self.end_headers()
            return
        super().do_GET()

    def log_message(self, format, *args):
        # Suppress noisy standard asset logging
        pass


class ReusableTCPServer(socketserver.TCPServer):
    allow_reuse_address = True


def serve(port: int = 8080):
    play_wasm = DOCS_DIR / "play" / "pkg" / "wolf_web_bg.wasm"
    api_wolf_core = DOCS_DIR / "api" / "wolf_core" / "all.html"
    if not DOCS_DIR.exists() or not play_wasm.exists() or not api_wolf_core.exists():
        print("Assembling documentation portal assets in docs/public/book/...")
        build_script = ROOT_DIR / "tools" / "build_docs.py"
        subprocess.run([sys.executable, str(build_script), "--fast"], check=True)

    # Find open port
    for p in range(port, port + 20):
        try:
            with ReusableTCPServer(("", p), EasyWolfPortalHandler) as httpd:
                print("=" * 64)
                print("EASYWolf Documentation Portal Local Server")
                print("=" * 64)
                print(f"  Portal Home:    http://localhost:{p}/EasyWolf/")
                print(f"  Manual:         http://localhost:{p}/EasyWolf/")
                print(f"  API Hub:        http://localhost:{p}/EasyWolf/api/")
                print(f"  Rustdoc API:    http://localhost:{p}/EasyWolf/api/wolf_core/index.html")
                print(f"  Coverage:       http://localhost:{p}/EasyWolf/coverage/")
                print(f"  Play Online:    http://localhost:{p}/EasyWolf/play/")
                print("=" * 64)
                print("Serving... Press Ctrl+C to stop.")
                sys.stdout.flush()
                try:
                    httpd.serve_forever()
                except KeyboardInterrupt:
                    print("\nShutting down server.")
                    return
        except OSError as e:
            if "Address already in use" in str(e):
                continue
            raise


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Serve EASYWolf documentation portal locally")
    parser.add_argument("--port", type=int, default=8080, help="Port to listen on (default 8080)")
    args = parser.parse_args()
    try:
        serve(args.port)
    except KeyboardInterrupt:
        print("\nShutting down server.")
        sys.exit(0)
