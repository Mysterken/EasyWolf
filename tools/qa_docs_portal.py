#!/usr/bin/env python3
"""Live Playwright desktop and mobile QA suite for docs/public/book/."""

from __future__ import annotations

import argparse
import functools
import http.server
import os
import shutil
import socketserver
import subprocess
import sys
import threading
import urllib.request
from pathlib import Path
from typing import Any

ROOT_DIR = Path(__file__).resolve().parent.parent
BOOK_DIR = ROOT_DIR / "docs" / "public" / "book"
BASE_MOUNT = "/EasyWolf"

CORE_PAGES = [
    "index.html",
    "architecture.html",
    "codebase_internals.html",
    "formats.html",
    "benchmarks.html",
    "api/index.html",
    "reference/formats_saves.html",
    "reference/cli_tools.html",
    "reference/diagnostics_hud.html",
    "reference/llms.html",
    "guides/packaging_and_compression.html",
    "guides/troubleshooting.html",
    "guides/troubleshooting_typography.html",
    "guides/troubleshooting_audio.html",
    "guides/troubleshooting_archives.html",
    "guides/contrib_regression.html",
    "tutorials/quickstart_android.html",
    "tutorials/quickstart_desktop.html",
    "tutorials/building_from_source.html",
]

VIEWPORTS = [
    ("desktop", 1280, 800, False),
    ("mobile", 390, 844, True),
]

THEMES = ["navy", "light"]


class PortalRequestHandler(http.server.SimpleHTTPRequestHandler):
    """Serve docs/public/book mounted at /EasyWolf/ just like GitHub Pages."""

    def translate_path(self, path: str) -> str:
        clean = path.split("?", 1)[0].split("#", 1)[0]
        if clean in ("/", "/EasyWolf"):
            clean = "/"
        elif clean.startswith(BASE_MOUNT + "/"):
            clean = clean[len(BASE_MOUNT) :]
        else:
            return str(Path("/nonexistent-easywolf-route"))
        return super().translate_path(clean)

    def log_message(self, format: str, *args: object) -> None:
        return


class ReusableTCPServer(socketserver.ThreadingMixIn, socketserver.TCPServer):
    allow_reuse_address = True
    daemon_threads = True

    def handle_error(self, request: Any, client_address: Any) -> None:
        _, exc, _ = sys.exc_info()
        if isinstance(exc, (BrokenPipeError, ConnectionResetError)):
            return
        super().handle_error(request, client_address)


def start_portal_server(book_dir: Path) -> tuple[ReusableTCPServer, int]:
    handler = functools.partial(PortalRequestHandler, directory=str(book_dir))
    server = ReusableTCPServer(("127.0.0.1", 0), handler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, port


def find_browser_executable() -> str | None:
    cache_root = Path.home() / ".cache" / "ms-playwright"
    if cache_root.exists():
        candidates = sorted(cache_root.glob("chromium-*/chrome-linux*/chrome"), reverse=True)
        for cand in candidates:
            if cand.is_file() and os.access(cand, os.X_OK):
                return str(cand)
    for sys_bin in ("/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser"):
        if Path(sys_bin).exists():
            return sys_bin
    return None


def wait_for_mermaid(page: Any) -> None:
    has_mermaid = page.evaluate("() => document.querySelectorAll('.mermaid, code.language-mermaid').length > 0")
    if not has_mermaid:
        return
    try:
        page.wait_for_function(
            """() => {
                const blocks = Array.from(document.querySelectorAll('.mermaid'));
                if (!blocks.length) return true;
                return blocks.every(el => !!el.querySelector('svg') || /Syntax error/i.test(el.textContent || ''));
            }""",
            timeout=10000,
        )
    except Exception:
        pass


def check_page_layout(page: Any, route: str, viewport_name: str, theme: str, errors: list[str]) -> None:
    wait_for_mermaid(page)
    page.wait_for_timeout(120)

    metrics = page.evaluate(
        """() => {
            const overflow = document.documentElement.scrollWidth - window.innerWidth;
            const svgs = Array.from(document.querySelectorAll('.mermaid svg'));
            const mermaidIssues = [];

            if (document.querySelectorAll('.mermaid').length > 0 && svgs.length === 0) {
                mermaidIssues.push('mermaid block present but no <svg> rendered');
            }

            svgs.forEach((svg, idx) => {
                const r = svg.getBoundingClientRect();
                if (r.width < 20 || r.height < 20) {
                    mermaidIssues.push(`svg[${idx}] degenerate size ${Math.round(r.width)}x${Math.round(r.height)}`);
                }
                if (/Syntax error/i.test(svg.textContent || '')) {
                    mermaidIssues.push(`svg[${idx}] contains Mermaid Syntax error`);
                }

                const nodes = Array.from(svg.querySelectorAll('.node')).map(n => ({
                    id: n.id || n.textContent.trim().slice(0, 24),
                    box: n.getBoundingClientRect()
                }));

                svg.querySelectorAll('.cluster').forEach(cl => {
                    const label = cl.querySelector('.cluster-label');
                    const rect = cl.querySelector('rect');
                    if (!label || !rect) return;
                    const lb = label.getBoundingClientRect();
                    const cb = rect.getBoundingClientRect();
                    if (lb.width < 2 || lb.height < 2) return;

                    nodes.forEach(n => {
                        const nb = n.box;
                        const insideCluster = (
                            nb.left >= cb.left - 4 && nb.right <= cb.right + 4 &&
                            nb.top >= cb.top - 4 && nb.bottom <= cb.bottom + 4
                        );
                        if (!insideCluster) return;
                        const overlapX = lb.left < nb.right - 2 && lb.right > nb.left + 2;
                        const overlapY = lb.top < nb.bottom - 2 && lb.bottom > nb.top + 2;
                        if (overlapX && overlapY) {
                            mermaidIssues.push(
                                `cluster label "${label.textContent.trim()}" overlaps node "${n.id}" ` +
                                `(label bottom=${Math.round(lb.bottom)}, node top=${Math.round(nb.top)})`
                            );
                        }
                    });
                });
            });

            return {
                overflow,
                scrollWidth: document.documentElement.scrollWidth,
                innerWidth: window.innerWidth,
                mermaidIssues,
                clusterCount: svgs.reduce((acc, s) => acc + s.querySelectorAll('.cluster').length, 0),
            };
        }"""
    )

    if metrics["overflow"] > 1:
        errors.append(
            f"[{viewport_name}/{theme}] {route}: horizontal overflow {metrics['scrollWidth']}px > {metrics['innerWidth']}px"
        )
    for issue in metrics["mermaidIssues"]:
        errors.append(f"[{viewport_name}/{theme}] {route}: Mermaid {issue}")


def verify_interactive_features(page: Any, base_url: str, theme: str, errors: list[str]) -> None:
    # 1. api/index.html: verify all 11 crates render and return HTTP 200
    page.goto(f"{base_url}/api/index.html", wait_until="domcontentloaded")
    wait_for_mermaid(page)
    crate_hrefs = page.evaluate(
        "() => Array.from(document.querySelectorAll('.crate-card a[href]')).map(a => new URL(a.getAttribute('href'), window.location.href).href)"
    )
    if len(crate_hrefs) < 11:
        errors.append(f"[interactive/{theme}] api/index.html expected >= 11 .crate-card items, got {len(crate_hrefs)}")
    for href in crate_hrefs:
        try:
            with urllib.request.urlopen(href, timeout=5) as resp:
                if resp.status >= 400:
                    errors.append(f"[interactive/{theme}] API crate link {href} returned HTTP {resp.status}")
        except Exception as exc:
            errors.append(f"[interactive/{theme}] API crate link {href} failed: {exc}")

    # 2. codebase_internals.html: 11 crates in #crate-matrix-widget and UI & Tooling filter works
    page.goto(f"{base_url}/codebase_internals.html", wait_until="domcontentloaded")
    page.wait_for_timeout(100)
    crate_count = page.locator("#crate-matrix-widget .crate-interactive-card").count()
    if crate_count != 11:
        errors.append(f"[interactive/{theme}] #crate-matrix-widget expected 11 crates, got {crate_count}")
    page.locator("#crate-matrix-widget .crate-pill-btn", has_text="UI & Tooling").click()
    visible_tooling = page.evaluate(
        "() => Array.from(document.querySelectorAll('#crate-matrix-widget .crate-interactive-card')).filter(el => getComputedStyle(el).display !== 'none').length"
    )
    if visible_tooling != 4:
        errors.append(f"[interactive/{theme}] #crate-matrix-widget UI & Tooling filter expected 4 cards, got {visible_tooling}")

    # 3. formats.html: #format-filter-bar filters rows
    page.goto(f"{base_url}/formats.html", wait_until="domcontentloaded")
    page.locator('#format-filter-bar button[data-filter="sav"]').click()
    sav_rows = page.evaluate(
        "() => Array.from(document.querySelectorAll('.format-summary-table tbody tr')).filter(tr => tr.style.display !== 'none').length"
    )
    if sav_rows != 1:
        errors.append(f"[interactive/{theme}] #format-filter-bar sav filter expected 1 row, got {sav_rows}")

    # 4. diagnostics_hud.html: floating tooltip stays within viewport and doesn't clip
    page.goto(f"{base_url}/reference/diagnostics_hud.html", wait_until="domcontentloaded")
    page.wait_for_timeout(100)
    tip_target = page.locator("#diagnostics-hud-simulator .hud-tooltip").first
    tip_target.scroll_into_view_if_needed()
    tip_target.hover()
    page.wait_for_timeout(80)
    tip_box = page.evaluate(
        """() => {
            const tip = document.querySelector('.hud-floating-tooltip');
            if (!tip) return null;
            const cs = getComputedStyle(tip);
            const r = tip.getBoundingClientRect();
            return {
                display: cs.display,
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
                vw: window.innerWidth,
                vh: window.innerHeight,
                textLen: (tip.textContent || '').trim().length
            };
        }"""
    )
    if not tip_box or tip_box["display"] == "none" or tip_box["textLen"] == 0:
        errors.append(f"[interactive/{theme}] HUD floating tooltip did not appear on hover")
    elif (
        tip_box["left"] < 0
        or tip_box["top"] < 0
        or tip_box["right"] > tip_box["vw"] + 1
        or tip_box["bottom"] > tip_box["vh"] + 1
    ):
        errors.append(f"[interactive/{theme}] HUD floating tooltip escaped viewport: {tip_box}")

    # 5. Troubleshooting badges present on all 4 pages
    for tpage in (
        "guides/troubleshooting.html",
        "guides/troubleshooting_typography.html",
        "guides/troubleshooting_audio.html",
        "guides/troubleshooting_archives.html",
    ):
        page.goto(f"{base_url}/{tpage}", wait_until="domcontentloaded")
        badge_count = page.locator(".trouble-entry .trouble-badge").count()
        if badge_count < 3:
            errors.append(f"[interactive/{theme}] {tpage} expected >= 3 .trouble-badge pills, got {badge_count}")

    # 6. Unified Command Builders across all 4 pages
    page.goto(f"{base_url}/guides/packaging_and_compression.html", wait_until="domcontentloaded")
    page.select_option("#pkg-platform", "linux")
    page.select_option("#pkg-arch", "x86")
    warn_hidden = page.locator("#package-command-builder .builder-warning").get_attribute("hidden")
    if warn_hidden is not None:
        errors.append(f"[interactive/{theme}] #package-command-builder did not show linux+x86 warning")
    page.locator('#package-command-builder button[data-action="reset"]').click()
    reset_cmd = page.locator("#package-command-builder .builder-output code").inner_text()
    if "--targets all" not in reset_cmd:
        errors.append(f"[interactive/{theme}] #package-command-builder Reset failed: {reset_cmd!r}")

    page.goto(f"{base_url}/reference/cli_tools.html", wait_until="domcontentloaded")
    page.locator('#cli-command-builder button[data-mode="source"]').click()
    src_cmd = page.locator("#cli-command-builder .builder-output code").inner_text()
    if "tools/package_apk.py" not in src_cmd:
        errors.append(f"[interactive/{theme}] #cli-command-builder Source mode unexpected cmd: {src_cmd!r}")

    page.goto(f"{base_url}/tutorials/building_from_source.html", wait_until="domcontentloaded")
    page.locator('#build-command-builder button[data-mode="web"]').click()
    page.select_option("#bld-web-mode", "web-drop")
    web_game_hidden = page.locator('#build-command-builder [data-field="bld-web-game"]').get_attribute("hidden")
    web_explain = page.locator("#build-command-builder .builder-explain").inner_text().strip()
    if web_game_hidden is None or not web_explain:
        errors.append(
            f"[interactive/{theme}] #build-command-builder web-drop should hide game field and render live explanation"
        )
    page.locator('#build-command-builder button[data-mode="check"]').click()
    chk_cmd = page.locator("#build-command-builder .builder-output code").inner_text()
    if "just check" not in chk_cmd:
        errors.append(f"[interactive/{theme}] #build-command-builder Quality Gates mode unexpected cmd: {chk_cmd!r}")

    page.goto(f"{base_url}/guides/contrib_regression.html", wait_until="domcontentloaded")
    page.select_option("#aud-task", "bench")
    bench_cmd = page.locator("#audit-command-builder .builder-output code").inner_text()
    if "just bench" not in bench_cmd:
        errors.append(f"[interactive/{theme}] #audit-command-builder bench option unexpected cmd: {bench_cmd!r}")

    # 7. SPA nav Manual <-> LLMs active pill switch
    page.goto(f"{base_url}/index.html", wait_until="domcontentloaded")
    page.locator(".easywolf-nav-links a", has_text="LLMs").click()
    page.wait_for_url("**/reference/llms.html", timeout=5000)
    page.wait_for_timeout(100)
    llms_active = page.locator(".easywolf-nav-links a", has_text="LLMs").evaluate("el => el.classList.contains('active')")
    manual_active = page.locator(".easywolf-nav-links a", has_text="Manual").evaluate("el => el.classList.contains('active')")
    if not llms_active or manual_active:
        errors.append(f"[interactive/{theme}] SPA nav Manual->LLMs active state wrong (llms={llms_active}, manual={manual_active})")

    page.locator(".easywolf-nav-links a", has_text="Manual").click()
    page.wait_for_url("**/EasyWolf/", timeout=5000)
    page.wait_for_timeout(100)
    manual_back = page.locator(".easywolf-nav-links a", has_text="Manual").evaluate("el => el.classList.contains('active')")
    llms_off = page.locator(".easywolf-nav-links a", has_text="LLMs").evaluate("el => !el.classList.contains('active')")
    if not manual_back or not llms_off:
        errors.append(f"[interactive/{theme}] SPA nav LLMs->Manual active state wrong")


def run_qa(book_dir: Path) -> int:
    from playwright.sync_api import sync_playwright

    server, port = start_portal_server(book_dir)
    base_url = f"http://127.0.0.1:{port}{BASE_MOUNT}"
    exe = find_browser_executable()
    errors: list[str] = []

    try:
        with sync_playwright() as p:
            launch_kwargs: dict[str, Any] = {"headless": True}
            if exe:
                launch_kwargs["executable_path"] = exe
            browser = p.chromium.launch(**launch_kwargs)
            try:
                for theme in THEMES:
                    for vp_name, width, height, is_mobile in VIEWPORTS:
                        ctx = browser.new_context(
                            viewport={"width": width, "height": height},
                            is_mobile=is_mobile,
                        )
                        ctx.add_init_script(f"localStorage.setItem('mdbook-theme', '{theme}');")
                        page = ctx.new_page()
                        current_route = "<init>"
                        page.on("pageerror", lambda exc, vp=vp_name, th=theme: errors.append(f"[{vp}/{th}] {current_route} pageerror: {exc}"))
                        page.on(
                            "response",
                            lambda r, vp=vp_name, th=theme: (
                                errors.append(f"[{vp}/{th}] {current_route} HTTP {r.status} for {r.url}")
                                if r.status >= 400 and "127.0.0.1" in r.url
                                else None
                            ),
                        )
                        page.on(
                            "console",
                            lambda msg, vp=vp_name, th=theme: (
                                errors.append(f"[{vp}/{th}] {current_route} console.error: {msg.text}")
                                if msg.type == "error" and "Permissions policy violation: unload" not in msg.text
                                else None
                            ),
                        )

                        for route in CORE_PAGES:
                            current_route = route
                            url = f"{base_url}/{route}"
                            resp = page.goto(url, wait_until="domcontentloaded")
                            status = resp.status if resp else 0
                            if status >= 400 or status == 0:
                                errors.append(f"[{vp_name}/{theme}] {route}: HTTP {status}")
                                continue
                            check_page_layout(page, route, vp_name, theme, errors)

                        if vp_name == "desktop":
                            verify_interactive_features(page, base_url, theme, errors)

                        ctx.close()
            finally:
                browser.close()
    finally:
        server.shutdown()
        server.server_close()

    if errors:
        print(f"qa_docs_portal: FAILED ({len(errors)} issue(s))")
        for err in errors:
            print(f"  - {err}")
        return 1

    print(
        f"qa_docs_portal: PASSED ({len(CORE_PAGES)} pages x {len(VIEWPORTS)} viewports x {len(THEMES)} themes + interactive & API checks)"
    )
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Playwright QA check for EasyWolf docs/public/book portal")
    parser.add_argument("--inside-uv", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()

    if not (BOOK_DIR / "index.html").exists():
        print(f"Error: built portal not found at {BOOK_DIR}. Run tools/build_docs.py first.", file=sys.stderr)
        return 1

    try:
        import playwright  # noqa: F401
    except ImportError:
        if args.inside_uv:
            print("Error: playwright package unavailable inside uv environment.", file=sys.stderr)
            return 1
        uv_bin = shutil.which("uv") or str(Path.home() / ".local" / "bin" / "uv")
        cmd = [uv_bin, "run", "--with", "playwright", "python", __file__, "--inside-uv"]
        return subprocess.run(cmd, check=False).returncode

    return run_qa(BOOK_DIR)


if __name__ == "__main__":
    sys.exit(main())
