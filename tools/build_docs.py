#!/usr/bin/env python3
"""Build and assemble the complete EasyWolf documentation portal.

Subsystems assembled into docs/public/book/:
1. mdBook documentation (Manual, Guides, Reference, Architecture)
2. Web Player (wasm32 WebAssembly build + assets + global navigation)
3. Rustdoc API Reference Hub (custom dark theme + visual hub index)
4. Code Coverage Dashboard (cargo-llvm-cov report + metrics theme)
"""

import argparse
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT_DIR = Path(__file__).resolve().parent.parent
DOCS_DIR = ROOT_DIR / "docs" / "public"
BOOK_DIR = DOCS_DIR / "book"
THEME_DIR = DOCS_DIR / "theme"
TOOLS_DIR = ROOT_DIR / "tools"
WOLF_WEB_DIR = ROOT_DIR / "crates" / "wolf-web"


DEFAULT_REPO = "Mysterken/EasyWolf"
DEFAULT_REPO_URL = f"https://github.com/{DEFAULT_REPO}"
DEFAULT_PAGES_URL = "https://mysterken.github.io/EasyWolf"
DEFAULT_BASE_PATH = "/EasyWolf"


def get_site_config(env: dict[str, str] | None = None) -> tuple[str, str, str, str]:
    """Return (repo_slug, repo_url, pages_url, base_path) from EASYWOLF_* or GITHUB_REPOSITORY."""
    source = env if env is not None else os.environ
    repo_slug = (source.get("EASYWOLF_REPO") or source.get("GITHUB_REPOSITORY") or DEFAULT_REPO).strip()
    if "/" not in repo_slug:
        repo_slug = DEFAULT_REPO
    owner, repo_name = repo_slug.split("/", 1)

    repo_url = f"https://github.com/{repo_slug}"
    default_pages = f"https://{owner.lower()}.github.io/{repo_name}"
    pages_url = (source.get("EASYWOLF_PAGES_URL") or default_pages).rstrip("/")
    base_path = (source.get("EASYWOLF_BASE_PATH") or f"/{repo_name}").rstrip("/")
    if not base_path.startswith("/"):
        base_path = f"/{base_path}"
    return repo_slug, repo_url, pages_url, base_path


def rewrite_portal_urls(book_dir: Path, env: dict[str, str] | None = None):
    """Rewrite default repository/Pages URLs in built portal text assets when overridden."""
    _, repo_url, pages_url, base_path = get_site_config(env)
    if (
        repo_url == DEFAULT_REPO_URL
        and pages_url == DEFAULT_PAGES_URL
        and base_path == DEFAULT_BASE_PATH
    ):
        return

    text_exts = {".html", ".md", ".txt", ".js", ".css", ".json", ".svg", ".webmanifest"}
    for path in book_dir.rglob("*"):
        if not path.is_file() or path.suffix.lower() not in text_exts:
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except UnicodeDecodeError:
            continue
        updated = (
            text.replace(DEFAULT_REPO_URL, repo_url)
            .replace(DEFAULT_PAGES_URL, pages_url)
            .replace(f"{DEFAULT_BASE_PATH}/", f"{base_path}/")
        )
        if updated != text:
            path.write_text(updated, encoding="utf-8")


def get_build_env():
    env = os.environ.copy()
    cargo_bin = Path.home() / ".cargo" / "bin"
    local_bin = Path.home() / ".local" / "bin"
    existing_path = env.get("PATH", "")
    env["PATH"] = os.pathsep.join([str(cargo_bin), str(local_bin), existing_path])
    return env


def alias_readme_pages(docs_dir: Path, book_dir: Path):
    """Give each directory's README page its README.html name as well.

    mdBook writes `dir/README.md` as `dir/index.html` but turns a link to it
    into `dir/README.html`.
    """
    for readme in docs_dir.rglob("README.md"):
        directory = book_dir / readme.parent.relative_to(docs_dir)
        if book_dir in readme.parents or not (directory / "index.html").exists():
            continue
        shutil.copy2(directory / "index.html", directory / "README.html")


def build_mdbook(env):
    print("==> [1/4] Building mdBook documentation...")
    _, repo_url, _, base_path = get_site_config(env)
    mdbook_env = {
        **env,
        "MDBOOK_OUTPUT__HTML__GIT_REPOSITORY_URL": repo_url,
        "MDBOOK_OUTPUT__HTML__EDIT_URL_TEMPLATE": f"{repo_url}/edit/master/docs/public/{{path}}",
        "MDBOOK_OUTPUT__HTML__SITE_URL": f"{base_path}/",
    }
    cmd = ["mdbook", "build", str(DOCS_DIR)]
    subprocess.run(cmd, env=mdbook_env, check=True)


def assemble_web_player(env, rebuild: bool = True):
    target_wasm = ROOT_DIR / "target" / "wasm32-unknown-unknown" / "release" / "wolf_web.wasm"
    play_dir = BOOK_DIR / "play"
    play_pkg = play_dir / "pkg"

    if rebuild:
        print("==> [2/4] Building Web Player (wasm32)...")
        cmd = ["cargo", "build", "--release", "-p", "wolf-web", "--target", "wasm32-unknown-unknown"]
        # Keep the target_features custom section for wasm-bindgen (wasm-opt strips after).
        wasm_env = {**env, "CARGO_PROFILE_RELEASE_STRIP": "false"}
        subprocess.run(cmd, env=wasm_env, check=True)
    else:
        print("==> [2/4] Assembling Web Player...")

    has_bindgen = shutil.which("wasm-bindgen", path=env.get("PATH")) is not None
    if target_wasm.exists() and has_bindgen:
        play_pkg.mkdir(parents=True, exist_ok=True)
        bindgen_cmd = [
            "wasm-bindgen", "--target", "web", "--no-typescript",
            "--remove-name-section", "--remove-producers-section",
            "--out-dir", str(play_pkg), str(target_wasm)
        ]
        subprocess.run(bindgen_cmd, env=env, check=True)

        # Optional wasm-opt if available
        wasm_bg = play_pkg / "wolf_web_bg.wasm"
        if shutil.which("wasm-opt", path=env.get("PATH")) and wasm_bg.exists():
            opt_wasm = play_pkg / "wolf_web_bg.opt.wasm"
            opt_cmd = [
                "wasm-opt", "-O3",
                "--enable-bulk-memory", "--enable-bulk-memory-opt",
                "--enable-nontrapping-float-to-int", "--enable-sign-ext",
                "--enable-mutable-globals", "--enable-multivalue",
                "--enable-reference-types",
                str(wasm_bg), "-o", str(opt_wasm)
            ]
            res = subprocess.run(opt_cmd, env=env)
            if res.returncode == 0 and opt_wasm.exists():
                opt_wasm.replace(wasm_bg)

        # Copy static assets
        for asset in ["index.html", "sw.js", "manifest.webmanifest", "icon-192.png", "icon-512.png"]:
            src = WOLF_WEB_DIR / asset
            if src.exists():
                shutil.copy2(src, play_dir / asset)
        assets_src = WOLF_WEB_DIR / "assets"
        if assets_src.exists():
            shutil.copytree(assets_src, play_dir / "assets", dirs_exist_ok=True)

        # Format player page with global navigation
        format_script = TOOLS_DIR / "format_play_portal.py"
        subprocess.run([sys.executable, str(format_script), str(play_dir / "index.html")], check=True)

        # Build version the page reads (uncached) to load matching pkg files
        # and to notice a newer deployment: a digest of the module, the glue
        # and the page.
        import hashlib
        import json

        digest = hashlib.sha256()
        for part in (wasm_bg, play_pkg / "wolf_web.js", play_dir / "index.html"):
            digest.update(part.read_bytes())
        (play_pkg / "version.json").write_text(
            json.dumps({"version": digest.hexdigest()[:16]}) + "\n", encoding="utf-8"
        )
    elif not (play_dir / "index.html").exists() or (play_dir / "index.html").stat().st_size < 100:
        # If wasm is not available yet and index.html is missing or a raw mdbook stub, provide styled placeholder
        play_dir.mkdir(parents=True, exist_ok=True)
        placeholder = """<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>Live Web Player - EasyWolf</title>
  <link rel="icon" type="image/svg+xml" href="/EasyWolf/favicon.svg">
  <link rel="stylesheet" href="../theme/easywolf-nav.css">
  <style>
    body { background-color: #0f1117; color: #f0f2f8; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; margin: 0; padding-top: 46px; }
    .easywolf-global-nav { position: fixed; top: 0; left: 0; right: 0; height: 46px; background-color: #141419; border-bottom: 1px solid rgba(255,255,255,0.1); display: flex; align-items: center; justify-content: space-between; padding: 0 16px; z-index: 1000; font-size: 13.5px; }
    .easywolf-global-nav a { text-decoration: none; }
    .easywolf-nav-left { display: flex; align-items: center; gap: 20px; }
    .easywolf-nav-brand { display: flex; align-items: center; gap: 8px; font-weight: 700; font-size: 15px; color: #f0f0f5; }
    .easywolf-nav-brand .easywolf-logo { width: 22px; height: 22px; border-radius: 5px; flex-shrink: 0; }
    .easywolf-nav-links { display: flex; align-items: center; gap: 4px; }
    .easywolf-nav-item { padding: 5px 11px; border-radius: 6px; font-weight: 500; color: #9ba1b0; display: flex; align-items: center; gap: 6px; }
    .easywolf-nav-item.active { background: rgba(255,112,67,0.12); color: #ff7043; }
    .easywolf-nav-right a { color: #9ba1b0; display: flex; align-items: center; gap: 6px; }
    .hero-container { max-width: 760px; margin: 80px auto; padding: 48px; background: #181a24; border: 1px solid rgba(255,255,255,0.08); border-radius: 12px; text-align: center; }
    h1 { color: #f0f2f8; font-size: 26px; margin-bottom: 12px; }
    p { color: #8f96a8; font-size: 15px; line-height: 1.6; margin-bottom: 20px; }
    code { background: #101216; color: #ff7043; padding: 4px 10px; border-radius: 6px; font-family: monospace; font-size: 14px; border: 1px solid rgba(255,112,67,0.2); }
  </style>
</head>
<body>
  <header class="easywolf-global-nav">
    <div class="easywolf-nav-left">
      <a href="/EasyWolf/" class="easywolf-nav-brand">
        <svg class="easywolf-logo" width="22" height="22" viewBox="0 0 108 108" fill="none" xmlns="http://www.w3.org/2000/svg" aria-label="EasyWolf Logo"><rect width="108" height="108" rx="24" fill="#101216"/><polygon points="54,38 63,39 76,28 78,49 81,61 71,67 65,76 54,81 43,76 37,67 27,61 30,49 32,28 45,39" fill="#F1F5F9"/><polygon points="35,34 44,42 33,48" fill="#64748B"/><polygon points="73,34 64,42 75,48" fill="#64748B"/><polygon points="30,49 39,53 37,67 27,61" fill="#64748B"/><polygon points="78,49 69,53 71,67 81,61" fill="#64748B"/><polygon points="39,54 48,57 44,61" fill="#F59E0B"/><polygon points="69,54 60,57 64,61" fill="#F59E0B"/><polygon points="49,70 59,70 54,76" fill="#101216"/></svg> EasyWolf
      </a>
      <nav class="easywolf-nav-links">
        <a href="/EasyWolf/" class="easywolf-nav-item"><span>📖</span><span class="nav-text"> Manual</span></a>
        <a href="/EasyWolf/play/" class="easywolf-nav-item active"><span>🎮</span><span class="nav-text"> Play Online</span></a>
        <a href="/EasyWolf/api/" class="easywolf-nav-item"><span>🦀</span><span class="nav-text"> API Docs</span></a>
        <a href="/EasyWolf/coverage/" class="easywolf-nav-item"><span>📊</span><span class="nav-text"> Coverage</span></a>
        <a href="/EasyWolf/reference/llms.html" class="easywolf-nav-item"><span>🤖</span><span class="nav-text"> LLMs</span></a>
      </nav>
    </div>
  </header>
  <div class="hero-container">
    <h1>🎮 Live Web Player</h1>
    <p>The WebAssembly player binary was skipped during this build or has not been compiled yet.</p>
    <p>To compile the Web Player and launch it, run:</p>
    <p><code>just docs</code></p>
  </div>
</body>
</html>
"""
        (play_dir / "index.html").write_text(placeholder, encoding="utf-8")


def assemble_rustdoc_api(env, rebuild: bool = True):
    api_dir = BOOK_DIR / "api"
    api_dir.mkdir(parents=True, exist_ok=True)
    target_doc = ROOT_DIR / "target" / "doc"
    workspace_crates = {
        "main", "wolf_core", "wolf_desktop", "wolf_host", "wolf_host_ui",
        "wolf_native", "wolf_packer", "wolf_parsers", "wolf_render", "wolf_text", "wolf_tools", "wolf_ui", "wolf_video", "wolf_web"
    }

    if rebuild:
        print("==> [3/4] Building Rustdoc API Reference Hub...")
        rustdoc_header = THEME_DIR / "rustdoc-header.html"
        rustdoc_extra = THEME_DIR / "rustdoc-extra.css"
        doc_env = env.copy()
        doc_env["RUSTDOCFLAGS"] = f"-D warnings --html-before-content {rustdoc_header} --extend-css {rustdoc_extra}"

        # Purge any stale non-workspace crates (e.g. winit) from target/doc
        if target_doc.exists():
            for item in target_doc.iterdir():
                if item.is_dir() and item.name not in ["src", "static.files", "search.index"]:
                    if item.name not in workspace_crates:
                        shutil.rmtree(item, ignore_errors=True)

        cmd = ["cargo", "doc", "--workspace", "--no-deps"]
        subprocess.run(cmd, env=doc_env, check=True)
    else:
        print("==> [3/4] Assembling Rustdoc API...")

    if target_doc.exists() and (target_doc / "wolf_core" / "index.html").exists():
        # Clean out api_dir and copy only workspace documentation
        shutil.rmtree(api_dir, ignore_errors=True)
        api_dir.mkdir(parents=True, exist_ok=True)
        shutil.copytree(target_doc, api_dir, dirs_exist_ok=True)

        # Ensure stale non-workspace directories in api_dir are deleted
        for item in api_dir.iterdir():
            if item.is_dir() and item.name not in ["src", "static.files", "search.index"]:
                if item.name not in workspace_crates and item.name != "wolf_android":
                    shutil.rmtree(item, ignore_errors=True)

        # Sanitize crates.js to only expose workspace crates
        crates_js = api_dir / "crates.js"
        if crates_js.exists():
            crates_list = sorted(list(workspace_crates))
            crates_js.write_text(f'window.ALL_CRATES = {crates_list!r};\n', encoding="utf-8")
    else:
        # Write styled placeholder for wolf_core if target/doc doesn't exist yet
        wolf_core_dir = api_dir / "wolf_core"
        wolf_core_dir.mkdir(parents=True, exist_ok=True)
        placeholder = """<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <title>Rustdoc API Reference - EasyWolf</title>
  <link rel="stylesheet" href="../../theme/easywolf-nav.css">
  <style>
    body { background-color: #0f1117; color: #f0f2f8; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; margin: 0; padding-top: 46px; }
    .hero-container { max-width: 760px; margin: 80px auto; padding: 48px; background: #181a24; border: 1px solid rgba(255,255,255,0.08); border-radius: 12px; text-align: center; }
    h1 { color: #f0f2f8; font-size: 26px; margin-bottom: 12px; }
    p { color: #8f96a8; font-size: 15px; line-height: 1.6; margin-bottom: 20px; }
    code { background: #101216; color: #ff7043; padding: 4px 10px; border-radius: 6px; font-family: monospace; font-size: 14px; border: 1px solid rgba(255,112,67,0.2); }
  </style>
</head>
<body>
  <div class="hero-container">
    <h1>🦀 Rustdoc API Reference</h1>
    <p>Rustdoc API documentation was skipped during this build or has not been compiled yet.</p>
    <p>To compile the full Rustdoc API reference, run:</p>
    <p><code>just docs</code></p>
  </div>
</body>
</html>
"""
        (wolf_core_dir / "index.html").write_text(placeholder, encoding="utf-8")

    # Deploy dedicated Visual API Hub
    api_index = DOCS_DIR / "api-index.html"
    if api_index.exists():
        shutil.copy2(api_index, api_dir / "index.html")

    # Setup wolf_android alias redirecting to main (Android NativeActivity)
    wolf_android_dir = api_dir / "wolf_android"
    wolf_android_dir.mkdir(parents=True, exist_ok=True)
    redirect_html = """<!DOCTYPE html>
<html>
<head>
  <meta http-equiv="refresh" content="0; url=../main/index.html">
  <title>wolf-android API reference</title>
</head>
<body>
  <p>Redirecting to <a href="../main/index.html">main (wolf-android) API reference</a>...</p>
</body>
</html>
"""
    (wolf_android_dir / "index.html").write_text(redirect_html, encoding="utf-8")


def build_coverage_dashboard(env, run_cov: bool = True):
    print("==> [4/4] Building Code Coverage Dashboard...")
    coverage_dir = BOOK_DIR / "coverage"
    coverage_dir.mkdir(parents=True, exist_ok=True)
    cov_tmp = BOOK_DIR / "cov-tmp"
    shutil.rmtree(cov_tmp, ignore_errors=True)

    has_llvm_cov = shutil.which("cargo-llvm-cov", path=env.get("PATH")) is not None

    if run_cov and has_llvm_cov:
        # Clean stale .profraw profiles to avoid "functions have mismatched data" warnings
        # without wiping compiled crate artifacts
        subprocess.run(["cargo", "llvm-cov", "clean", "--profraw-only"], env=env, check=False)
        cov_cmd = [
            "cargo", "llvm-cov", "--no-cfg-coverage", "--no-clean",
            "-p", "wolf-core", "-p", "wolf-parsers", "-p", "wolf-render", "-p", "wolf-video", "-p", "wolf-host",
            "--lib", "--tests", "--html",
            "--output-dir", str(cov_tmp), "--no-fail-fast",
            "--", "--skip", "a_real_archive_read_from_a_file_equals_the_archive_read_from_memory"
        ]
        print("    Running cargo llvm-cov test suite...")
        subprocess.run(cov_cmd, env=env, check=False)

    html_source = cov_tmp / "html"
    if html_source.exists():
        shutil.copytree(html_source, coverage_dir, dirs_exist_ok=True)
        shutil.rmtree(cov_tmp, ignore_errors=True)
        format_script = TOOLS_DIR / "format_coverage_report.py"
        subprocess.run([sys.executable, str(format_script), str(coverage_dir)], check=True)
    elif not (coverage_dir / "style.css").exists():
        placeholder = """<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>EasyWolf Code Coverage Dashboard</title>
  <link rel="icon" type="image/svg+xml" href="/EasyWolf/favicon.svg">
  <link rel="stylesheet" href="../theme/easywolf-nav.css">
  <style>
    body { background-color: #0f1117; color: #f0f2f8; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; margin: 0; padding-top: 46px; }
    .easywolf-global-nav { position: fixed; top: 0; left: 0; right: 0; height: 46px; background-color: #141419; border-bottom: 1px solid rgba(255,255,255,0.1); display: flex; align-items: center; justify-content: space-between; padding: 0 16px; z-index: 1000; font-size: 13.5px; }
    .easywolf-global-nav a { text-decoration: none; }
    .easywolf-nav-left { display: flex; align-items: center; gap: 20px; }
    .easywolf-nav-brand { display: flex; align-items: center; gap: 8px; font-weight: 700; font-size: 15px; color: #f0f0f5; }
    .easywolf-nav-brand .easywolf-logo { width: 22px; height: 22px; border-radius: 5px; flex-shrink: 0; }
    .easywolf-nav-links { display: flex; align-items: center; gap: 4px; }
    .easywolf-nav-item { padding: 5px 11px; border-radius: 6px; font-weight: 500; color: #9ba1b0; display: flex; align-items: center; gap: 6px; }
    .easywolf-nav-item.active { background: rgba(255,112,67,0.12); color: #ff7043; }
    .easywolf-nav-right a { color: #9ba1b0; display: flex; align-items: center; gap: 6px; }
    .hero-container { max-width: 760px; margin: 80px auto; padding: 48px; background: #181a24; border: 1px solid rgba(255,255,255,0.08); border-radius: 12px; text-align: center; }
    h1 { color: #f0f2f8; font-size: 26px; margin-bottom: 12px; }
    p { color: #8f96a8; font-size: 15px; line-height: 1.6; margin-bottom: 20px; }
    code { background: #101216; color: #ff7043; padding: 4px 10px; border-radius: 6px; font-family: monospace; font-size: 14px; border: 1px solid rgba(255,112,67,0.2); }
  </style>
</head>
<body>
  <header class="easywolf-global-nav">
    <div class="easywolf-nav-left">
      <a href="/EasyWolf/" class="easywolf-nav-brand">
        <svg class="easywolf-logo" width="22" height="22" viewBox="0 0 108 108" fill="none" xmlns="http://www.w3.org/2000/svg" aria-label="EasyWolf Logo"><rect width="108" height="108" rx="24" fill="#101216"/><polygon points="54,38 63,39 76,28 78,49 81,61 71,67 65,76 54,81 43,76 37,67 27,61 30,49 32,28 45,39" fill="#F1F5F9"/><polygon points="35,34 44,42 33,48" fill="#64748B"/><polygon points="73,34 64,42 75,48" fill="#64748B"/><polygon points="30,49 39,53 37,67 27,61" fill="#64748B"/><polygon points="78,49 69,53 71,67 81,61" fill="#64748B"/><polygon points="39,54 48,57 44,61" fill="#F59E0B"/><polygon points="69,54 60,57 64,61" fill="#F59E0B"/><polygon points="49,70 59,70 54,76" fill="#101216"/></svg> EasyWolf
      </a>
      <nav class="easywolf-nav-links">
        <a href="/EasyWolf/" class="easywolf-nav-item"><span>📖</span><span class="nav-text"> Manual</span></a>
        <a href="/EasyWolf/play/" class="easywolf-nav-item"><span>🎮</span><span class="nav-text"> Play Online</span></a>
        <a href="/EasyWolf/api/" class="easywolf-nav-item"><span>🦀</span><span class="nav-text"> API Docs</span></a>
        <a href="/EasyWolf/coverage/" class="easywolf-nav-item active"><span>📊</span><span class="nav-text"> Coverage</span></a>
        <a href="/EasyWolf/reference/llms.html" class="easywolf-nav-item"><span>🤖</span><span class="nav-text"> LLMs</span></a>
      </nav>
    </div>
  </header>
  <div class="hero-container">
    <h1>📊 Code Coverage Dashboard</h1>
    <p>Coverage metrics are generated during test suite execution with LLVM profiling.</p>
    <p>To compile the full code coverage report fast, run:</p>
    <p><code>just docs-cov</code></p>
    <p style="font-size: 13px; color: #64748b; margin-top: 24px;">(or <code>just docs-cov --serve</code> to build and preview in the browser)</p>
  </div>
</body>
</html>
"""
        (coverage_dir / "index.html").write_text(placeholder, encoding="utf-8")


PAGES_BASE_URL = "https://mysterken.github.io/EasyWolf"
WORKSPACE_CRATES = (
    "wolf-parsers",
    "wolf-core",
    "wolf-render",
    "wolf-video",
    "wolf-host",
    "wolf-host-ui",
    "wolf-text",
    "wolf-ui",
    "wolf-packer",
    "wolf-native",
    "wolf-desktop",
    "wolf-web",
    "wolf-android",
    "wolf-tools",
)


def parse_summary_sections(summary_path: Path) -> list[tuple[str, list[tuple[str, str]]]]:
    """Parse mdBook SUMMARY.md into [(section_title, [(page_title, rel_md_path)])]."""
    sections: list[tuple[str, list[tuple[str, str]]]] = []
    current_section = "Overview"
    current_items: list[tuple[str, str]] = []
    link_re = re.compile(r"\[([^\]]+)\]\(([^)#\s]+\.md)\)")

    for raw_line in summary_path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if line.startswith("# "):
            heading = line[2:].strip()
            if heading.lower() == "summary":
                continue
            if current_items:
                sections.append((current_section, current_items))
                current_items = []
            current_section = heading
            continue
        match = link_re.search(line)
        if match:
            current_items.append((match.group(1), match.group(2)))

    if current_items:
        sections.append((current_section, current_items))
    return sections


def write_markdown_bundle(out_path: Path, title: str, description: str, pages: list[tuple[str, Path]]):
    """Concatenate ordered Markdown pages into a single LLM-friendly bundle file."""
    parts = [f"# {title}", "", description]
    for source_label, md_path in pages:
        content = md_path.read_text(encoding="utf-8").strip()
        parts.append(f"\n\n---\n<!-- Source: {source_label} -->\n\n{content}")
    out_path.write_text("\n".join(parts) + "\n", encoding="utf-8")


def inject_alternate_links(rel_path: str):
    """Advertise raw Markdown and llms.txt alternates in a built mdBook HTML page."""
    html_rel = Path("index.html") if rel_path == "README.md" else Path(rel_path).with_suffix(".html")
    html_path = BOOK_DIR / html_rel
    if not html_path.exists():
        return
    html_text = html_path.read_text(encoding="utf-8")
    if '<link rel="alternate" type="text/markdown"' in html_text or "</head>" not in html_text:
        return
    depth = len(html_rel.parts) - 1
    prefix = "../" * depth
    alt_tags = (
        f'        <link rel="alternate" type="text/markdown" title="Markdown Source" href="{prefix}{rel_path}">\n'
        f'        <link rel="alternate" type="text/plain" title="LLM Documentation Index" href="{prefix}llms.txt">\n'
    )
    html_path.write_text(html_text.replace("</head>", alt_tags + "    </head>", 1), encoding="utf-8")


def _classify_topic_bundle(rel_path: str) -> str:
    if rel_path in ("README.md", "architecture.md", "codebase_internals.md", "engine_semantics.md", "benchmarks.md") or rel_path.startswith("explanation/"):
        return "architecture"
    if rel_path in ("formats.md", "schemas/README.md") or rel_path.startswith("reference/"):
        return "formats"
    return "guides"


def assemble_llm_docs():
    """Copy raw Markdown mirrors, add alternate link tags, and emit llms.txt bundles."""
    print("==> [5/5] Generating LLM documentation (llms.txt, topic bundles, raw .md mirrors)...")
    summary_path = DOCS_DIR / "SUMMARY.md"
    if not summary_path.exists():
        return

    BOOK_DIR.mkdir(parents=True, exist_ok=True)
    alias_readme_pages(DOCS_DIR, BOOK_DIR)
    sections = parse_summary_sections(summary_path)
    seen_paths: set[str] = set()
    ordered_pages: list[tuple[str, Path]] = []
    topic_pages: dict[str, list[tuple[str, Path]]] = {
        "architecture": [],
        "formats": [],
        "guides": [],
    }

    _, _, pages_base_url, _ = get_site_config()

    llms_lines = [
        "# EasyWolf",
        "",
        "> Clean-room Rust implementation of the WOLF RPG Editor runtime targeting Desktop, Web/WASM, and Android.",
        "",
        f"Full concatenated Markdown bundle: [{pages_base_url}/llms-full.txt]({pages_base_url}/llms-full.txt)",
        f"Rustdoc API portal: [{pages_base_url}/api/]({pages_base_url}/api/)",
        "",
        "## Bundles",
        f"- [Full Documentation Bundle (all pages + crates)]({pages_base_url}/llms-full.txt)",
        f"- [Architecture & Engine Semantics Bundle]({pages_base_url}/llms-architecture.txt)",
        f"- [Binary Formats & Technical Reference Bundle]({pages_base_url}/llms-formats.txt)",
        f"- [Tutorials & Contributor Guides Bundle]({pages_base_url}/llms-guides.txt)",
        f"- [Workspace Crates README Bundle]({pages_base_url}/llms-crates.txt)",
        "",
    ]

    for section_title, items in sections:
        llms_lines.append(f"## {section_title}")
        for page_title, rel_path in items:
            src_md = DOCS_DIR / rel_path
            if src_md.exists():
                dst_md = BOOK_DIR / rel_path
                dst_md.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(src_md, dst_md)
                inject_alternate_links(rel_path)
                if rel_path not in seen_paths:
                    seen_paths.add(rel_path)
                    ordered_pages.append((rel_path, src_md))
                    topic_pages[_classify_topic_bundle(rel_path)].append((rel_path, src_md))
                llms_lines.append(f"- [{page_title}]({pages_base_url}/{rel_path})")
        llms_lines.append("")

    crates_out = BOOK_DIR / "crates"
    crate_pages: list[tuple[str, Path]] = []
    crate_links: list[str] = []
    for crate_name in WORKSPACE_CRATES:
        crate_readme = ROOT_DIR / "crates" / crate_name / "README.md"
        if crate_readme.exists():
            crates_out.mkdir(parents=True, exist_ok=True)
            shutil.copy2(crate_readme, crates_out / f"{crate_name}.md")
            rel = f"crates/{crate_name}.md"
            ordered_pages.append((rel, crate_readme))
            crate_pages.append((rel, crate_readme))
            crate_links.append(f"- [{crate_name}]({pages_base_url}/{rel})")
    if crate_links:
        llms_lines.extend(["## Crates", *crate_links, ""])

    schemas_dir = DOCS_DIR / "schemas"
    if schemas_dir.exists():
        schema_files = sorted(schemas_dir.glob("*.ksy"))
        if schema_files:
            llms_lines.append("## Kaitai Struct Binary Schemas")
            for ksy in schema_files:
                llms_lines.append(f"- [{ksy.name}]({pages_base_url}/schemas/{ksy.name})")
            llms_lines.append("")

    (BOOK_DIR / "llms.txt").write_text("\n".join(llms_lines), encoding="utf-8")

    write_markdown_bundle(
        BOOK_DIR / "llms-full.txt",
        "EasyWolf — Full Documentation Bundle",
        "Concatenated clean-room documentation, crate READMEs, and technical references.",
        ordered_pages,
    )
    write_markdown_bundle(
        BOOK_DIR / "llms-architecture.txt",
        "EasyWolf — Architecture & Engine Semantics",
        "Core pipeline design, internal subsystem architecture, fixed-tick VM semantics, and benchmarks.",
        topic_pages["architecture"],
    )
    write_markdown_bundle(
        BOOK_DIR / "llms-formats.txt",
        "EasyWolf — Binary Formats & Technical Reference",
        "WOLF RPG file formats, database/map/save specs, CLI flags, diagnostics HUD, and Kaitai schema guide.",
        topic_pages["formats"],
    )
    write_markdown_bundle(
        BOOK_DIR / "llms-guides.txt",
        "EasyWolf — Tutorials, Guides & Workflows",
        "Quickstarts, packaging, patches/overlays, typography/audio guides, and contributor workflows.",
        topic_pages["guides"],
    )
    write_markdown_bundle(
        BOOK_DIR / "llms-crates.txt",
        "EasyWolf — Workspace Crates Reference",
        "Per-crate README overviews, responsibilities, and Rust API usage examples across all 11 crates.",
        crate_pages,
    )


def parse_args():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--no-wasm", action="store_true", help="Skip building WebAssembly Web Player")
    parser.add_argument("--no-api", action="store_true", help="Skip building Rustdoc API reference")
    parser.add_argument("--no-coverage", action="store_true", help="Skip running code coverage tests")
    parser.add_argument("--coverage", action="store_true", help="Force running cargo-llvm-cov test suite")
    parser.add_argument("--fast", action="store_true", help="Fast build: mdBook and visual hub only, reusing existing binary assets")
    parser.add_argument("--llm-only", action="store_true", help="Only generate llms.txt, topic bundles, and raw Markdown mirrors in docs/public/book/")
    parser.add_argument("--serve", action="store_true", help="Start local documentation server after build")
    parser.add_argument("--port", type=int, default=8080, help="Port to listen on when --serve is passed (default: 8080)")
    return parser.parse_args()


def main():
    args = parse_args()
    if args.llm_only:
        assemble_llm_docs()
        rewrite_portal_urls(BOOK_DIR)
        return

    env = get_build_env()

    # 1. mdBook
    build_mdbook(env)

    # 2. Web Player (rebuild if requested, or assemble from existing target/wasm32 if available)
    rebuild_wasm = not (args.fast or args.no_wasm)
    assemble_web_player(env, rebuild=rebuild_wasm)

    # 3. Rustdoc API Hub (rebuild if requested, or assemble from existing target/doc if available)
    rebuild_api = not (args.fast or args.no_api)
    assemble_rustdoc_api(env, rebuild=rebuild_api)

    # 4. Coverage
    if args.fast or args.no_coverage:
        build_coverage_dashboard(env, run_cov=False)
    else:
        build_coverage_dashboard(env, run_cov=args.coverage)

    # 5. LLM endpoints (llms.txt, llms-full.txt, raw .md mirrors) & custom repo URL rewrites
    assemble_llm_docs()
    rewrite_portal_urls(BOOK_DIR, env)

    print("\nDocumentation portal successfully assembled in docs/public/book/")

    if args.serve:
        serve_script = TOOLS_DIR / "serve_docs.py"
        try:
            subprocess.run([sys.executable, str(serve_script), "--port", str(args.port)])
        except KeyboardInterrupt:
            pass


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        sys.exit(0)
