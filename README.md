# gitRUST

**gitRUST** is an independent, free, and open-source native desktop Git client written entirely in Rust using [`egui`](https://github.com/emilk/egui) and [`eframe`](https://github.com/emilk/egui/tree/main/crates/eframe), with [`wgpu`](https://github.com/gfx-rs/wgpu) as its primary graphics backend.

Inspired by the approachable workflow of [GitHub Desktop](https://github.com/desktop/desktop), gitRUST is designed from scratch with its own architecture, visual identity, and security model—delivering a lightweight, responsive, cross-platform Git experience with **Linux (Wayland and X11) as a first-class citizen**, alongside planned compatibility for Windows and macOS.

---

## Current Project Status

> **Current status:** Pre-release (`v0.1.0-alpha.0`, Stage 07 Linux implementation under review; active `v1.0.0` official release preparation on branch `feat/official-release-v1` targeting Linux Tier 1 with preserved Windows/macOS portability).

- **Repositories.** Open, create, or clone repositories over HTTPS or SSH. On startup, gitRUST reopens the last workspace and reuses approval for local Git metadata when the repository identity still matches.
- **Changes and History.** Review staged and unstaged diffs, stage files or selected changes, create and amend commits, and inspect commit history. The branch picker switches local branches and offers context actions on right-click.
- **Remote operations.** Fetch `origin` directly from the toolbar. When the current branch is ahead of its upstream and has no incoming commits, gitRUST shows the pending commit count and a push action. Routine success messages stay out of the workspace. Errors and recovery controls appear in the workspace footer.
- **GitHub.** Sign in through the default browser using the gitRUST OAuth App and return to the original window after authorization. Local Git workflows are available without a linked account. Development builds may require [OAuth App configuration](docs/GITHUB_OAUTH_SETUP.md).
- **Settings.** Choose Light, Dark, or System appearance, English or Brazilian Portuguese, and 100%–200% zoom.

Run `gitrust --diagnostics` to explore the component gallery. See the [official `v1.0.0` release checklist](docs/RELEASE_CHECKLIST.md), [roadmap](docs/ROADMAP.md), and [functional parity audit](docs/audits/FUNCTIONAL_PARITY.md) for current readiness and open gates.

---

## Core Principles

- **100% Native Rust:** No Electron, Tauri, React, TypeScript, JavaScript, HTML, CSS, or WebView components.
- **Linux First-Class:** Native Wayland and X11 support out of the box, with careful handling of integrated and discrete GPUs.
- **Privacy by Default:** Zero telemetry by default and no hidden background network calls.
- **Security First:** Untrusted repositories are treated defensively; shell command interpolation, plaintext credential files, and TLS verification bypasses are strictly prohibited.
- **Maintainability over Haste:** Clear crate boundaries, explicit error handling, reproducible benchmarks, and conservative dependency selection.

---

## Workspace Overview

```text
gitRUST/
├── crates/
│   ├── gitrust-app/        # Native binary (`gitrust`), eframe/wgpu bootstrap, CLI flags
│   ├── gitrust-core/       # Pure-Rust state, metadata, diagnostics, and event model
│   ├── gitrust-ui/         # Native egui shell, design tokens, diff views, and diagnostics
│   ├── gitrust-git/        # Shell-free Git engine: inspection, provisioning, local writes, remotes
│   ├── gitrust-storage/    # Versioned local persistence and OS credential store boundary
│   └── gitrust-providers/  # Native GitHub API and authentication boundary
├── docs/                   # Architecture, roadmap, build, security, performance, and ADRs
├── .github/                # Multi-platform CI workflows and issue templates
├── Cargo.toml              # Workspace manifest, shared dependencies, and strict lints
└── deny.toml               # License and advisory policy for cargo-deny
```

---

## Building and Running

### Prerequisites

- **Rust:** Stable toolchain (`rustc >= 1.97.1` validated MSRV; upstream dependency floor `1.95.0`) with `rustfmt` and `clippy`.
- **Git:** Native system `git >= 2.45.0` (required for `--no-lazy-fetch`, repository operations, real-Git integration tests, and benchmarks).
- **Platform Libraries:**
  - **Linux:** Wayland and/or X11 client libraries, `libxkbcommon`, `fontconfig`, and a Vulkan (recommended) or OpenGL ES driver.
  - **Windows:** Microsoft C++ Build Tools (MSVC) and Windows 10/11 SDK (DirectX 12 or Vulkan).
  - **macOS:** Xcode Command Line Tools (Metal).

Detailed per-distribution package commands are documented in [`docs/BUILD.md`](docs/BUILD.md).

### Quick Start

```bash
# Check formatting, types, lints, and tests
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Build optimized release binary
cargo build --workspace --release

# Launch the release binary on Linux
./target/release/gitrust
```

---

## Documentation Index

- [Design System](docs/DESIGN_SYSTEM.md) — Visual direction, tokens, typography, and component catalog.
- [Branches and History](docs/BRANCHES_AND_HISTORY.md) — Branch operations, the commit graph, commit inspection, and merges.
- [Remote Operations](docs/REMOTE_OPERATIONS.md) — Remotes, upstreams, fetch, pull, push, and branch publication.
- [GitHub Integration](docs/GITHUB_INTEGRATION.md) — Linked accounts and GitHub repository workflows.
- [GitHub Authentication](docs/GITHUB_AUTHENTICATION.md) — Browser sign-in, credential handling, and Device Flow.
- [Changes and Commits](docs/CHANGES_AND_COMMITS.md) — Real diffs, staging, discard, commit creation, amend, and signing.
- [Native UI Architecture](docs/UI_ARCHITECTURE.md) — Shell modules, diagnostic mode, and scalable rendering.
- [Accessibility](docs/ACCESSIBILITY.md) — Keyboard operation, AccessKit, and validation scope.
- [Internationalization](docs/INTERNATIONALIZATION.md) — English and Brazilian Portuguese catalog and fallback.
- [Git Engine](docs/GIT_ENGINE.md) — Subprocess policy, inspection contracts, and trust boundaries.
- [Repository Management](docs/REPOSITORY_MANAGEMENT.md) — Discovery, approval, creation, cloning, and workspace lifecycle.
- [Authentication](docs/AUTHENTICATION.md) — HTTPS/SSH transport authentication boundaries.
- [GitHub App Setup](docs/GITHUB_APP_SETUP.md) & [GitHub OAuth Setup](docs/GITHUB_OAUTH_SETUP.md) — Development sign-in setup guides.
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — System architecture, crate DAG, and Git engine design.
- [`docs/ROADMAP.md`](docs/ROADMAP.md) — Official development stages (`00` through `12`) and `v1.0.0` release plan.
- [`docs/RELEASE_CHECKLIST.md`](docs/RELEASE_CHECKLIST.md) — Mandatory release gates for `v1.0.0` (Linux Tier 1).
- [`docs/audits/`](docs/audits/TRACEABILITY_MATRIX.md) — Historical Foundation & Design System audits plus `v1.0.0` Functional Parity, Performance, Security, and Traceability audits.
- [`docs/BUILD.md`](docs/BUILD.md) — Platform dependencies, compilation guide, and runtime environment variables.
- [`docs/SECURITY_ARCHITECTURE.md`](docs/SECURITY_ARCHITECTURE.md) — Threat model, untrusted repository defenses, and secret policies.
- [`docs/PERFORMANCE.md`](docs/PERFORMANCE.md) — Exploratory resource targets and reproducible benchmark methodology.
- [`docs/adr/README.md`](docs/adr/README.md) — Architecture Decision Records (`ADR-0001` to `ADR-0013`).
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — Contribution guidelines and quality gates.
- [`SECURITY.md`](SECURITY.md) — Vulnerability reporting and disclosure policy.
- [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) — Third-party dependency elections and embedded font attributions.

---

## License

Licensed under the [MIT License](LICENSE).
