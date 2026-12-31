#!/usr/bin/env python3
"""Format and integrate the Web Player into the EasyWolf documentation portal."""

import argparse
import re
import sys
from pathlib import Path

GLOBAL_NAV_HTML = """
<header class="easywolf-global-nav">
  <div class="easywolf-nav-left">
    <a href="/EasyWolf/" class="easywolf-nav-brand">
      <svg class="easywolf-logo" width="22" height="22" viewBox="0 0 108 108" fill="none" xmlns="http://www.w3.org/2000/svg" aria-label="EasyWolf Logo"><rect width="108" height="108" rx="24" fill="#101216"/><polygon points="54,38 63,39 76,28 78,49 81,61 71,67 65,76 54,81 43,76 37,67 27,61 30,49 32,28 45,39" fill="#F1F5F9"/><polygon points="35,34 44,42 33,48" fill="#64748B"/><polygon points="73,34 64,42 75,48" fill="#64748B"/><polygon points="30,49 39,53 37,67 27,61" fill="#64748B"/><polygon points="78,49 69,53 71,67 81,61" fill="#64748B"/><polygon points="39,54 48,57 44,61" fill="#F59E0B"/><polygon points="69,54 60,57 64,61" fill="#F59E0B"/><polygon points="49,70 59,70 54,76" fill="#101216"/></svg> EasyWolf
    </a>
    <nav class="easywolf-nav-links">
      <a href="/EasyWolf/" class="easywolf-nav-item">
        <span>📖</span><span class="nav-text"> Manual</span>
      </a>
      <a href="/EasyWolf/play/" class="easywolf-nav-item active">
        <span>🎮</span><span class="nav-text"> Play Online</span>
      </a>
      <a href="/EasyWolf/api/" class="easywolf-nav-item">
        <span>🦀</span><span class="nav-text"> API Docs</span>
      </a>
      <a href="/EasyWolf/coverage/" class="easywolf-nav-item">
        <span>📊</span><span class="nav-text"> Coverage</span>
      </a>
      <a href="/EasyWolf/reference/llms.html" class="easywolf-nav-item">
        <span>🤖</span><span class="nav-text"> LLMs</span>
      </a>
    </nav>
  </div>
  <div class="easywolf-nav-right">
    <a href="https://github.com/Mysterken/EasyWolf" target="_blank" rel="noopener" class="easywolf-nav-github">
      <svg height="16" width="16" viewBox="0 0 16 16" fill="currentColor"><path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z"></path></svg>
      <span class="gh-text">GitHub</span>
    </a>
  </div>
</header>
"""

PLAY_NAV_CSS = """
<link rel="stylesheet" href="../theme/easywolf-nav.css">
<style>
  #wolf-canvas {
    height: calc(100vh - 46px) !important;
    height: calc(100dvh - 46px) !important;
    margin-top: 46px !important;
  }
  /* The player lays this over the whole window; its quick bar hangs from the top edge. */
  #wolf-overlay {
    top: 46px !important;
    height: calc(100% - 46px) !important;
  }
  #dropzone {
    top: 46px !important;
    height: calc(100vh - 46px) !important;
  }
  #toast {
    top: 46px !important;
  }
</style>
"""


def format_play_html(html_path: Path):
    """Inject global nav and layout styles into player index.html."""
    if not html_path.exists():
        print(f"Error: {html_path} does not exist", file=sys.stderr)
        return False

    content = html_path.read_text(encoding="utf-8")
    if "easywolf-global-nav" in content:
        return True

    # Inject stylesheet & overrides before </head>
    if "</head>" in content:
        content = content.replace("</head>", PLAY_NAV_CSS + "\n</head>", 1)
    else:
        content = PLAY_NAV_CSS + "\n" + content

    # Inject global nav after <body>
    if "<body" in content:
        content = re.sub(r"(<body[^>]*>)", r"\1\n" + GLOBAL_NAV_HTML, content, count=1)
    else:
        content = GLOBAL_NAV_HTML + "\n" + content

    html_path.write_text(content, encoding="utf-8")
    return True


def main():
    parser = argparse.ArgumentParser(description="Format Web Player HTML with EasyWolf navigation")
    parser.add_argument("path", type=Path, help="Path to play/index.html")
    args = parser.parse_args()

    if format_play_html(args.path):
        print(f"Formatted {args.path} successfully!")
    else:
        sys.exit(1)


if __name__ == "__main__":
    main()
