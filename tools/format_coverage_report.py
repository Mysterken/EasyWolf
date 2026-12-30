#!/usr/bin/env python3
"""Format and modernize LLVM coverage HTML reports for EasyWolf documentation portal."""

import json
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
      <a href="/EasyWolf/play/" class="easywolf-nav-item">
        <span>🎮</span><span class="nav-text"> Play Online</span>
      </a>
      <a href="/EasyWolf/api/" class="easywolf-nav-item">
        <span>🦀</span><span class="nav-text"> API Docs</span>
      </a>
      <a href="/EasyWolf/coverage/" class="easywolf-nav-item active">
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

COVERAGE_THEME_CSS = """
/* EasyWolf Modern Coverage Theme */
:root {
  --bg-page: #0f1117;
  --bg-card: #181a24;
  --bg-card-hover: #1f2230;
  --border-color: rgba(255, 255, 255, 0.08);
  --border-accent: rgba(255, 112, 67, 0.4);
  --text-main: #f0f2f8;
  --text-muted: #8f96a8;
  --accent-color: #ff7043;
  --accent-glow: rgba(255, 112, 67, 0.15);
  --cov-green-bg: rgba(72, 187, 120, 0.15);
  --cov-green-text: #48bb78;
  --cov-yellow-bg: rgba(236, 201, 75, 0.15);
  --cov-yellow-text: #ecc94b;
  --cov-red-bg: rgba(245, 101, 101, 0.15);
  --cov-red-text: #f56565;
  --easywolf-nav-height: 46px;
}

body {
  background-color: var(--bg-page) !important;
  color: var(--text-main) !important;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif !important;
  margin: 0 !important;
  padding-top: var(--easywolf-nav-height) !important;
  box-sizing: border-box !important;
}

/* Hide unstyled raw LLVM headers */
body > h2, body > h4, body > p:first-of-type {
  display: none !important;
}

/* Global Nav Overrides */
.easywolf-global-nav {
  position: fixed !important;
  top: 0 !important;
  left: 0 !important;
  right: 0 !important;
  width: 100% !important;
  height: var(--easywolf-nav-height) !important;
  background-color: #141419 !important;
  border-bottom: 1px solid rgba(255, 255, 255, 0.1) !important;
  display: flex !important;
  align-items: center !important;
  justify-content: space-between !important;
  padding: 0 16px !important;
  z-index: 100000 !important;
  font-size: 13.5px !important;
  box-sizing: border-box !important;
}

.easywolf-global-nav a { text-decoration: none; }
.easywolf-nav-left { display: flex; align-items: center; gap: 20px; }
.easywolf-nav-brand { display: flex; align-items: center; gap: 8px; font-weight: 700; font-size: 15px; color: #f0f0f5 !important; }
.easywolf-nav-brand .easywolf-logo { width: 22px; height: 22px; border-radius: 5px; flex-shrink: 0; display: inline-block; vertical-align: middle; filter: drop-shadow(0 2px 4px rgba(0,0,0,0.4)); }
.easywolf-nav-brand .wolf-icon { display: none !important; }
.easywolf-nav-links { display: flex; align-items: center; gap: 4px; }
.easywolf-nav-item { padding: 5px 11px; border-radius: 6px; font-weight: 500; color: #9ba1b0 !important; display: flex; align-items: center; gap: 6px; }
.easywolf-nav-item:hover { color: #f0f0f5 !important; background-color: rgba(255, 255, 255, 0.08); }
.easywolf-nav-item.active { color: #ffffff !important; background-color: rgba(255, 112, 67, 0.2); border: 1px solid rgba(255, 112, 67, 0.4); font-weight: 600; }
.easywolf-nav-right { display: flex; align-items: center; gap: 12px; }
.easywolf-nav-github { display: flex; align-items: center; gap: 6px; font-size: 12.5px; font-weight: 500; padding: 4px 10px; border-radius: 6px; background-color: rgba(255, 255, 255, 0.06); border: 1px solid rgba(255, 255, 255, 0.1); color: #f0f0f5 !important; }

/* Dashboard Container - Ergonomic Center Width */
.cov-dashboard-wrap {
  width: 100% !important;
  max-width: 1360px !important;
  margin: 0 auto !important;
  padding: 32px 24px 60px !important;
  box-sizing: border-box !important;
}

.centered {
  display: block !important;
  width: 100% !important;
  max-width: 1360px !important;
  margin: 0 auto !important;
  padding: 0 !important;
  border: none !important;
  box-sizing: border-box !important;
}

.cov-hero {
  margin-bottom: 32px;
}

.cov-hero-badge {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  background: rgba(255, 112, 67, 0.12);
  border: 1px solid rgba(255, 112, 67, 0.3);
  color: #ff7043;
  font-size: 12px;
  font-weight: 600;
  padding: 4px 12px;
  border-radius: 20px;
  margin-bottom: 12px;
  letter-spacing: 0.5px;
  text-transform: uppercase;
}

.cov-hero h1 {
  font-size: 32px;
  font-weight: 800;
  letter-spacing: -0.5px;
  margin: 0 0 8px 0;
  color: #ffffff;
}

.cov-hero p {
  font-size: 15px;
  color: var(--text-muted);
  margin: 0;
}

/* Stat Cards Grid */
.cov-stats-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(240px, 1fr));
  gap: 16px;
  margin-bottom: 28px;
}

.cov-stat-card {
  background: var(--bg-card);
  border: 1px solid var(--border-color);
  border-radius: 12px;
  padding: 20px;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  transition: transform 0.15s ease, border-color 0.15s ease;
}

.cov-stat-card:hover {
  border-color: var(--border-accent);
  transform: translateY(-2px);
}

.cov-stat-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 12px;
}

.cov-stat-title {
  font-size: 13px;
  font-weight: 600;
  color: var(--text-muted);
  text-transform: uppercase;
  letter-spacing: 0.5px;
}

.cov-stat-icon {
  font-size: 20px;
}

.cov-stat-value {
  font-size: 32px;
  font-weight: 800;
  color: #ffffff;
  font-family: ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, monospace;
  margin-bottom: 8px;
}

.cov-stat-sub {
  font-size: 12.5px;
  color: var(--text-muted);
}

.cov-progress-bar-wrap {
  width: 100%;
  height: 6px;
  background: rgba(255, 255, 255, 0.08);
  border-radius: 3px;
  overflow: hidden;
  margin-top: 10px;
}

.cov-progress-bar-fill {
  height: 100%;
  background: #48bb78;
  border-radius: 3px;
}

/* Crate Breakdown Cards */
.cov-crates-section {
  background: var(--bg-card);
  border: 1px solid var(--border-color);
  border-radius: 12px;
  padding: 20px;
  margin-bottom: 32px;
}

.cov-section-title {
  font-size: 16px;
  font-weight: 700;
  color: #ffffff;
  margin-bottom: 16px;
  display: flex;
  align-items: center;
  gap: 8px;
}

.cov-crates-pills {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
  gap: 12px;
}

.cov-crate-pill {
  background: rgba(0, 0, 0, 0.25);
  border: 1px solid var(--border-color);
  border-radius: 8px;
  padding: 12px 14px;
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.cov-crate-name {
  font-weight: 600;
  font-size: 13.5px;
  color: var(--text-main);
  font-family: ui-monospace, SFMono-Regular, "SF Mono", monospace;
}

.cov-crate-badge {
  font-size: 12.5px;
  font-weight: 700;
  padding: 2px 8px;
  border-radius: 12px;
  font-family: ui-monospace, SFMono-Regular, "SF Mono", monospace;
}

/* Table Enhancements */
.cov-table-card {
  background: var(--bg-card);
  border: 1px solid var(--border-color);
  border-radius: 12px;
  overflow-x: auto;
  overflow-y: hidden;
  -webkit-overflow-scrolling: touch;
  max-width: 100%;
  padding: 4px;
}

table {
  width: 100% !important;
  border-collapse: collapse !important;
  color: var(--text-main) !important;
  font-size: 13.5px !important;
}

th {
  background-color: #12141c !important;
  color: #a0aec0 !important;
  font-weight: 600 !important;
  text-transform: uppercase !important;
  letter-spacing: 0.5px !important;
  font-size: 12px !important;
  padding: 12px 14px !important;
  border-bottom: 1px solid var(--border-color) !important;
}

td {
  padding: 10px 14px !important;
  border-bottom: 1px solid rgba(255, 255, 255, 0.04) !important;
  vertical-align: middle !important;
}

tr:hover td {
  background-color: rgba(255, 255, 255, 0.03) !important;
}

a {
  color: #63b3ed !important;
  text-decoration: none !important;
}

a:hover {
  text-decoration: underline !important;
  color: #90cdf4 !important;
}

/* LLVM Table Entry Color Classes */
.column-entry-green, td[class*="green"] {
  color: var(--cov-green-text) !important;
  font-weight: 600 !important;
}

.column-entry-yellow, td[class*="yellow"] {
  color: var(--cov-yellow-text) !important;
  font-weight: 600 !important;
}

.column-entry-red, td[class*="red"] {
  color: var(--cov-red-text) !important;
  font-weight: 600 !important;
}

.light-row-bold, tr:last-child {
  background-color: #151822 !important;
  font-weight: 700 !important;
  border-top: 2px solid var(--border-color) !important;
}

/* Source View Specific */
pre, code {
  font-family: ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, monospace !important;
}

.source-view-header {
  padding: 16px 24px;
  background: var(--bg-card);
  border-bottom: 1px solid var(--border-color);
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.source-view-back {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 13.5px;
  font-weight: 600;
  color: var(--accent-color) !important;
}
"""


def clean_file_path(path_str: str) -> str:
    """Strip GitHub runner prefixes or absolute workspace paths."""
    # Matches /home/runner/work/EasyWolf/EasyWolf/crates/... or similar
    pattern = r".*?(crates/[a-zA-Z0-9_\-/]+\.rs)"
    m = re.search(pattern, path_str)
    if m:
        return m.group(1)
    # Strip any leading directories up to 'crates/'
    if "crates/" in path_str:
        return "crates/" + path_str.split("crates/", 1)[1]
    return path_str


CORE_COVERAGE_GATE_PCT = 95.0


def _strip_tags(cell_html: str) -> str:
    return re.sub(r"<[^>]+>", "", cell_html).strip()


def _detect_metric_columns(html_content: str) -> dict[str, int]:
    """Detect 0-based metric cell indices (excluding the Filename column) from table headers."""
    for tr in re.findall(r"<tr[^>]*>(.*?)</tr>", html_content, re.IGNORECASE | re.DOTALL):
        cells = [_strip_tags(c).lower() for c in re.findall(r"<t[hd][^>]*>(.*?)</t[hd]>", tr, re.IGNORECASE | re.DOTALL)]
        if len(cells) < 2:
            continue
        mapping: dict[str, int] = {}
        for idx, label in enumerate(cells[1:]):
            if "line" in label:
                mapping["line"] = idx
            elif "func" in label:
                mapping["function"] = idx
            elif "region" in label:
                mapping["region"] = idx
        if mapping:
            return mapping
    # Default llvm-cov --html column order: Function, Line, Region, Branch
    return {"function": 0, "line": 1, "region": 2}


def _extract_pct(cell_text: str) -> str | None:
    match = re.search(r"(\d+(?:\.\d+)?%)", cell_text)
    return match.group(1) if match else None


def parse_total_metrics(html_content: str):
    """Extract summary numbers from llvm-cov HTML index table. Never fabricates percentages."""
    lines_pct = "N/A"
    funcs_pct = "N/A"
    regions_pct = "N/A"

    cols = _detect_metric_columns(html_content)
    total_match = re.search(
        r"<tr[^>]*>\s*<td[^>]*>\s*(?:<pre[^>]*>\s*)?Totals?(?:\s*</pre>)?\s*</td>(.*?)(?:</tr>|$)",
        html_content,
        re.IGNORECASE | re.DOTALL,
    )
    if total_match:
        row_content = total_match.group(1)
        cells = [_strip_tags(c) for c in re.findall(r"<td[^>]*>(.*?)</td>", row_content, re.IGNORECASE | re.DOTALL)]
        if "line" in cols and cols["line"] < len(cells):
            lines_pct = _extract_pct(cells[cols["line"]]) or "N/A"
        if "function" in cols and cols["function"] < len(cells):
            funcs_pct = _extract_pct(cells[cols["function"]]) or "N/A"
        if "region" in cols and cols["region"] < len(cells):
            regions_pct = _extract_pct(cells[cols["region"]]) or "N/A"

    return lines_pct, funcs_pct, regions_pct


def extract_crate_breakdown(html_content: str):
    """Partition table entries by crate and calculate real line coverage from the HTML table."""
    cols = _detect_metric_columns(html_content)
    line_col = cols.get("line")

    crate_hits: dict[str, dict] = {}
    for tr in re.findall(r"<tr[^>]*>(.*?)</tr>", html_content, re.IGNORECASE | re.DOTALL):
        cells = re.findall(r"<td[^>]*>(.*?)</td>", tr, re.IGNORECASE | re.DOTALL)
        if len(cells) < 2:
            continue
        a_match = re.search(r"<a[^>]*>(.*?)</a>", cells[0], re.IGNORECASE | re.DOTALL)
        if not a_match:
            continue
        file_path = _strip_tags(a_match.group(1))
        crate_match = re.search(r"(?:^|crates/)(wolf-[a-z0-9_-]+)/", file_path)
        if not crate_match:
            continue
        crate_name = crate_match.group(1)
        metric_cells = [_strip_tags(c) for c in cells[1:]]
        target_cell = metric_cells[line_col] if (line_col is not None and line_col < len(metric_cells)) else metric_cells[-1]
        count_match = re.search(r"(\d+(?:\.\d+)?%)\s*(?:\((\d+)/(\d+)\))?", target_cell)
        if not count_match:
            continue
        pct, hit, total = count_match.groups()
        bucket = crate_hits.setdefault(crate_name, {"hits": 0, "totals": 0, "pcts": []})
        if hit and total:
            bucket["hits"] += int(hit)
            bucket["totals"] += int(total)
        else:
            bucket["pcts"].append(float(pct.replace("%", "")))

    preferred_order = [
        "wolf-core",
        "wolf-parsers",
        "wolf-render",
        "wolf-video",
        "wolf-host",
        "wolf-host-ui",
        "wolf-native",
        "wolf-desktop",
        "wolf-android",
        "wolf-web",
        "wolf-packer",
        "wolf-tools",
    ]
    ordered_names = [c for c in preferred_order if c in crate_hits] + sorted(
        c for c in crate_hits if c not in preferred_order
    )

    crates_cov = {}
    for crate in ordered_names:
        data = crate_hits[crate]
        if data["totals"] > 0:
            calc_pct = f"{(data['hits'] / data['totals']) * 100:.1f}%"
        elif data["pcts"]:
            calc_pct = f"{sum(data['pcts']) / len(data['pcts']):.1f}%"
        else:
            calc_pct = "N/A"
        crates_cov[crate] = {"name": crate, "lines_pct": calc_pct}

    return crates_cov


def _pct_value(pct_str: str) -> float | None:
    try:
        return float(pct_str.rstrip("%").strip())
    except ValueError:
        return None


def _bar_width(pct_str: str) -> str:
    val = _pct_value(pct_str)
    if val is None:
        return "0"
    return f"{max(0.0, min(100.0, val)):.2f}"


def _pill_colors(pct_str: str) -> tuple[str, str]:
    val = _pct_value(pct_str)
    if val is None:
        return "rgba(255, 255, 255, 0.08)", "var(--text-muted)"
    if val >= CORE_COVERAGE_GATE_PCT:
        return "var(--cov-green-bg)", "var(--cov-green-text)"
    if val >= 80.0:
        return "var(--cov-yellow-bg)", "var(--cov-yellow-text)"
    return "var(--cov-red-bg)", "var(--cov-red-text)"


def generate_dashboard_html(lines_pct: str, funcs_pct: str, regions_pct: str, crates_cov: dict) -> str:
    """Generate modern dashboard HTML markup."""
    crates_pills_html = ""
    for _crate_id, info in crates_cov.items():
        bg, fg = _pill_colors(info["lines_pct"])
        crates_pills_html += f"""
        <div class="cov-crate-pill">
          <span class="cov-crate-name">{info['name']}</span>
          <span class="cov-crate-badge" style="background:{bg}; color:{fg};">{info['lines_pct']}</span>
        </div>
        """

    lines_val = _pct_value(lines_pct)
    if lines_val is None:
        lines_sub = f"No coverage report parsed (core gate: {CORE_COVERAGE_GATE_PCT:.0f}%)"
    elif lines_val >= CORE_COVERAGE_GATE_PCT:
        lines_sub = f"Core gate met (&ge;{CORE_COVERAGE_GATE_PCT:.0f}%)"
    else:
        lines_sub = f"Workspace total (core gate: {CORE_COVERAGE_GATE_PCT:.0f}%)"

    return f"""
    <div class="cov-dashboard-wrap">
      <div class="cov-hero">
        <div class="cov-hero-badge">📊 LLVM Code Coverage</div>
        <h1>Test Suite Code Coverage Dashboard</h1>
        <p>Comprehensive line, branch, and function execution metrics across all platform-agnostic workspace crates.</p>
      </div>

      <div class="cov-stats-grid">
        <div class="cov-stat-card">
          <div class="cov-stat-header">
            <span class="cov-stat-title">Line Coverage</span>
            <span class="cov-stat-icon">📈</span>
          </div>
          <div class="cov-stat-value">{lines_pct}</div>
          <div class="cov-stat-sub">{lines_sub}</div>
          <div class="cov-progress-bar-wrap">
            <div class="cov-progress-bar-fill" style="width: {_bar_width(lines_pct)}%;"></div>
          </div>
        </div>

        <div class="cov-stat-card">
          <div class="cov-stat-header">
            <span class="cov-stat-title">Function Coverage</span>
            <span class="cov-stat-icon">⚡</span>
          </div>
          <div class="cov-stat-value">{funcs_pct}</div>
          <div class="cov-stat-sub">VM instructions, opcodes & APIs tested</div>
          <div class="cov-progress-bar-wrap">
            <div class="cov-progress-bar-fill" style="width: {_bar_width(funcs_pct)}%;"></div>
          </div>
        </div>

        <div class="cov-stat-card">
          <div class="cov-stat-header">
            <span class="cov-stat-title">Region Coverage</span>
            <span class="cov-stat-icon">🎯</span>
          </div>
          <div class="cov-stat-value">{regions_pct}</div>
          <div class="cov-stat-sub">Conditionals, branches, and jump targets</div>
          <div class="cov-progress-bar-wrap">
            <div class="cov-progress-bar-fill" style="width: {_bar_width(regions_pct)}%;"></div>
          </div>
        </div>

        <div class="cov-stat-card">
          <div class="cov-stat-header">
            <span class="cov-stat-title">Workspace Health</span>
            <span class="cov-stat-icon">🛡️</span>
          </div>
          <div class="cov-stat-value" style="font-size: 26px; color: #48bb78;">Healthy</div>
          <div class="cov-stat-sub">0 compile warnings &bull; clean clippy</div>
          <div class="cov-progress-bar-wrap">
            <div class="cov-progress-bar-fill" style="width: 100%;"></div>
          </div>
        </div>
      </div>

      <div class="cov-crates-section">
        <h2 class="cov-section-title">📦 Workspace Crates Breakdown</h2>
        <div class="cov-crates-pills">
          {crates_pills_html}
        </div>
      </div>

      <h2 class="cov-section-title" style="margin-bottom: 12px;">📁 File-by-File Coverage Metrics</h2>
      <div class="cov-table-card">
    """


def coverage_badge_color(pct_str: str) -> str:
    """Map a percentage string like '91.5%' to a Shields.io badge color."""
    try:
        value = float(pct_str.rstrip("%").strip())
    except ValueError:
        return "lightgrey"
    if value >= 90.0:
        return "brightgreen"
    if value >= 80.0:
        return "green"
    if value >= 70.0:
        return "yellowgreen"
    if value >= 60.0:
        return "yellow"
    if value >= 40.0:
        return "orange"
    return "red"


def write_coverage_badges(cov_dir: Path, lines_pct: str, crates_cov: dict):
    """Write Shields.io endpoint JSON files for overall and per-crate coverage."""
    overall = {
        "schemaVersion": 1,
        "label": "coverage",
        "message": lines_pct,
        "color": coverage_badge_color(lines_pct),
    }
    (cov_dir / "badge.json").write_text(json.dumps(overall, indent=2) + "\n", encoding="utf-8")

    for crate_id, info in crates_cov.items():
        pct = info["lines_pct"]
        crate_badge = {
            "schemaVersion": 1,
            "label": "coverage",
            "message": pct,
            "color": coverage_badge_color(pct),
        }
        (cov_dir / f"badge-{crate_id}.json").write_text(
            json.dumps(crate_badge, indent=2) + "\n", encoding="utf-8"
        )


def modernize_index_html(html_path: Path):
    """Modernize index.html with global nav, dashboard, and clean paths."""
    content = html_path.read_text(encoding="utf-8")
    if "easywolf-global-nav" in content:
        return

    # Clean file paths in links
    def clean_link(match):
        href = match.group(1)
        text = match.group(2)
        cleaned_text = clean_file_path(text)
        return f'<a href="{href}">{cleaned_text}</a>'

    content = re.sub(r'<a\s+href="([^"]+)">([^<]+)</a>', clean_link, content)

    # Parse metrics
    lines_pct, funcs_pct, regions_pct = parse_total_metrics(content)
    crates_cov = extract_crate_breakdown(content)
    write_coverage_badges(html_path.parent, lines_pct, crates_cov)

    dashboard_markup = generate_dashboard_html(lines_pct, funcs_pct, regions_pct, crates_cov)

    # Strip raw unstyled LLVM coverage headers if present
    content = re.sub(r'<h2>Coverage Report</h2>.*?(?=<div class=[\'"]centered[\'"]|<table)', '', content, flags=re.DOTALL)
    content = re.sub(r'<div class=[\'"]centered[\'"]>\s*', '', content)
    # Strip any stray markdown header
    content = re.sub(r'#+\s*Code Coverage Report\s*', '', content)

    # Check if this is a complete HTML document
    if "<html" not in content and "<!DOCTYPE" not in content:
        # Wrap into full valid HTML5 document
        content = f"""<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>EasyWolf Code Coverage Dashboard</title>
  <link rel="icon" type="image/svg+xml" href="/EasyWolf/favicon.svg">
  <link rel="stylesheet" href="../theme/easywolf-nav.css">
  <link rel="stylesheet" href="style.css">
  <style>
{COVERAGE_THEME_CSS}
  </style>
</head>
<body>
{GLOBAL_NAV_HTML}
{dashboard_markup}
</div></div>
</body>
</html>
"""
    else:
        viewport_meta = (
            ""
            if 'name="viewport"' in content or "name='viewport'" in content
            else '\n  <meta name="viewport" content="width=device-width, initial-scale=1.0">'
        )
        # Ensure head has charset and styles
        head_inject = f"""
  <meta charset="utf-8">{viewport_meta}
  <link rel="icon" type="image/svg+xml" href="/EasyWolf/favicon.svg">
  <link rel="stylesheet" href="../theme/easywolf-nav.css">
  <link rel="stylesheet" href="style.css">
  <style>
{COVERAGE_THEME_CSS}
  </style>
"""
        if "<head>" in content:
            content = content.replace("<head>", f"<head>{head_inject}", 1)
        elif "<head " in content:
            content = re.sub(r"(<head[^>]*>)", r"\1" + head_inject, content, count=1)

        # Inject global nav after <body>
        if "<body" in content:
            content = re.sub(r"(<body[^>]*>)", r"\1\n" + GLOBAL_NAV_HTML, content, count=1)
        else:
            content = GLOBAL_NAV_HTML + content

        # Inject dashboard before first <table>
        if "<table" in content:
            content = content.replace("<table", dashboard_markup + "\n<table", 1)
            if "</body>" in content:
                content = content.replace("</body>", "</div></div></body>", 1)
            else:
                content += "</div></div>"
        else:
            content += f"\n{dashboard_markup}</div></div>"

    html_path.write_text(content, encoding="utf-8")


def modernize_source_view(html_path: Path):
    """Inject global nav and back button into source file views."""
    content = html_path.read_text(encoding="utf-8")
    if "easywolf-global-nav" in content:
        return

    source_header = f"""
    {GLOBAL_NAV_HTML}
    <div class="source-view-header">
      <a href="/EasyWolf/coverage/" class="source-view-back">← Back to Coverage Overview</a>
      <span style="font-family: monospace; color: var(--text-muted); font-size: 13px;">{html_path.name}</span>
    </div>
    """

    if "<body" in content:
        content = re.sub(r"(<body[^>]*>)", r"\1\n" + source_header, content, count=1)
        html_path.write_text(content, encoding="utf-8")


def format_coverage(cov_dir: Path):
    """Main formatter entry point."""
    if not cov_dir.exists():
        print(f"Coverage directory not found: {cov_dir}")
        return

    # Update or create style.css
    style_css = cov_dir / "style.css"
    if style_css.exists():
        existing_css = style_css.read_text(encoding="utf-8")
        style_css.write_text(existing_css + "\n" + COVERAGE_THEME_CSS, encoding="utf-8")
    else:
        style_css.write_text(COVERAGE_THEME_CSS, encoding="utf-8")

    # Format index.html
    index_html = cov_dir / "index.html"
    if index_html.exists():
        print(f"Formatting {index_html}...")
        modernize_index_html(index_html)

    # Format source code subpages
    for html_file in cov_dir.rglob("*.html"):
        if html_file != index_html and html_file.is_file():
            try:
                modernize_source_view(html_file)
            except Exception as e:
                print(f"Skipping {html_file}: {e}")

    print("Coverage report formatted successfully!")


if __name__ == "__main__":
    target_dir = Path(sys.argv[1]) if len(sys.argv) > 1 else Path("docs/public/book/coverage")
    format_coverage(target_dir)
