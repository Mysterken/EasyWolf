# AI & LLM Documentation

EasyWolf publishes machine-readable Markdown endpoints alongside the HTML manual so coding agents, RAG pipelines, and LLM assistants can read the project documentation cleanly without HTML navigation clutter.

## Primary Endpoints

| Resource | URL | Purpose |
| :--- | :--- | :--- |
| **`llms.txt`** | [`https://mysterken.github.io/EasyWolf/llms.txt`](https://mysterken.github.io/EasyWolf/llms.txt) | Structured [`llmstxt.org`](https://llmstxt.org/) index of every guide, crate README, topic bundle, and binary schema |
| **`llms-full.txt`** | [`https://mysterken.github.io/EasyWolf/llms-full.txt`](https://mysterken.github.io/EasyWolf/llms-full.txt) | Single-file concatenated Markdown bundle of the entire public documentation and crate READMEs |
| **Raw Markdown Pages** | `https://mysterken.github.io/EasyWolf/<path>.md` | Clean Markdown mirror of any manual page (advertised via `<link rel="alternate" type="text/markdown">`) |
| **Crate READMEs** | `https://mysterken.github.io/EasyWolf/crates/<crate>.md` | Per-crate overview and usage examples for all 11 workspace crates |
| **Kaitai Struct Schemas** | `https://mysterken.github.io/EasyWolf/schemas/*.ksy` | Machine-readable binary layout schemas for `.dat`, `.mps`, `.project`, and `.sav` files |
| **Rustdoc API Portal** | [`https://mysterken.github.io/EasyWolf/api/`](https://mysterken.github.io/EasyWolf/api/) | Cross-referenced public Rust API documentation across all workspace crates |

## Topic-Scoped Bundles

When a full documentation dump exceeds context limits, fetch only the bundle relevant to your task:

| Bundle | Endpoint | Scope |
| :--- | :--- | :--- |
| **Architecture & Semantics** | [`llms-architecture.txt`](https://mysterken.github.io/EasyWolf/llms-architecture.txt) | Pipeline boundaries, internals, fixed-tick VM semantics, and benchmarks |
| **Binary Formats & Reference** | [`llms-formats.txt`](https://mysterken.github.io/EasyWolf/llms-formats.txt) | Binary container specs, `.dat`/`.mps`/`.sav` references, CLI reference, and HUD |
| **Tutorials & Guides** | [`llms-guides.txt`](https://mysterken.github.io/EasyWolf/llms-guides.txt) | Quickstarts, packaging, overlay patches, typography/audio guides, and contributor workflows |
| **Workspace Crates** | [`llms-crates.txt`](https://mysterken.github.io/EasyWolf/llms-crates.txt) | All 11 crate `README.md` overviews and code examples |

## Context7, Repomix & Local Coding Agents

* **Context7:** The repository root ships [`context7.json`](https://github.com/Mysterken/EasyWolf/blob/master/context7.json), pre-configuring Context7 to index `docs/public/` and `crates/*/README.md` while excluding build outputs and internal traces.

* **Repomix:** Run `npx repomix` using root [`repomix.config.json`](https://github.com/Mysterken/EasyWolf/blob/master/repomix.config.json) to pack clean source, docs, and `.ksy` schemas into `repomix-output.xml` while excluding `target/`, local fixture folders, generated books, and binary assets.

* **Workspace Agent Rules:** Contributors using AI coding assistants in a fresh clone should read [`CONTRIBUTING.md`](https://github.com/Mysterken/EasyWolf/blob/master/CONTRIBUTING.md), [`.github/copilot-instructions.md`](https://github.com/Mysterken/EasyWolf/blob/master/.github/copilot-instructions.md), `justfile`, and `tools/lint_boundaries.py`.

* **Local Verification:** Run `EASYWOLF_FIXTURES=/nonexistent just check` to validate formatting, Clippy, Rustdoc links, boundary lints, Python tool tests, unit tests, and WebAssembly compilation without requiring proprietary game fixtures.
