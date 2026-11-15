# AI & LLM Documentation

EasyWolf publishes machine-readable Markdown endpoints alongside the HTML manual so coding agents, RAG pipelines, and LLM assistants can read the project documentation cleanly without HTML navigation clutter.

## Primary Endpoints

| Resource | URL | Purpose |
| :--- | :--- | :--- |
| **`llms.txt`** | [`https://mysterken.github.io/EasyWolf/llms.txt`](https://mysterken.github.io/EasyWolf/llms.txt) | Structured [`llmstxt.org`](https://llmstxt.org/) index of every guide, crate README, and binary schema |
| **`llms-full.txt`** | [`https://mysterken.github.io/EasyWolf/llms-full.txt`](https://mysterken.github.io/EasyWolf/llms-full.txt) | Single-file concatenated Markdown bundle of the public documentation and crate READMEs |
| **Raw Markdown Pages** | `https://mysterken.github.io/EasyWolf/<path>.md` | Clean Markdown mirror of any manual page (for example, `architecture.md`, `formats.md`) |
| **Crate READMEs** | `https://mysterken.github.io/EasyWolf/crates/<crate>.md` | Per-crate overview and usage examples for all 8 workspace crates |
| **Kaitai Struct Schemas** | `https://mysterken.github.io/EasyWolf/schemas/*.ksy` | Machine-readable binary layout schemas for `.dat`, `.mps`, `.project`, and `.sav` files |
| **Rustdoc API Portal** | [`https://mysterken.github.io/EasyWolf/api/`](https://mysterken.github.io/EasyWolf/api/) | Cross-referenced public Rust API documentation across all 8 workspace crates |

## Context7 & Coding Agent Integration

* **Context7:** The repository root ships [`context7.json`](https://github.com/Mysterken/EasyWolf/blob/master/context7.json), pre-configuring Context7 to index `docs/public/` and `crates/*/README.md` while excluding build outputs and internal traces.
* **Workspace Agent Rules:** Contributors using AI coding assistants in a local clone should read `CONTRIBUTING.md`, `justfile`, and `crates/` boundary checks (`python3 tools/lint_boundaries.py`).
* **Local Verification:** Run `EASYWOLF_FIXTURES=/nonexistent just check` to validate formatting, Clippy, Rustdoc links, boundary lints, Python tool tests, unit tests, and WebAssembly compilation without requiring proprietary game fixtures.
