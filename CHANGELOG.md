# Changelog

All notable changes to **gitRUST** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- **Pre-`v1.0.0` Release Readiness Audit (`Wave 0`, `2026-12-02` baseline at `2532a04`):**
  - Integrated comprehensive English audit baselines under `docs/audits/`: `FUNCTIONAL_PARITY.md` (128 items against GitHub Desktop `3.7.2-beta1` read-only reference), `PERFORMANCE_AUDIT.md` (Tier A/B/C methodology + live comparative Linux measurements + `PERF-01`..`PERF-11`), `SECURITY_AUDIT.md` (`SEC-01`..`SEC-17` including live `cargo-deny` check), and `TRACEABILITY_MATRIX.md` (`P0-01`..`P0-20`, `P1-01`..`P1-24`).
  - Added `docs/RELEASE_CHECKLIST.md` establishing `v1.0.0` Linux Tier 1 official release gates while keeping `Cargo.toml` at `0.1.0-alpha.0` until Stage D verification completes.
- **Stages 01–07.1 (Pre-release `v0.1.0-alpha.0` milestones integrated on `main`):**
  - **Stage 01 — Design System:** Original graphite/copper theme (Light/Dark/System), embedded Adobe Source Sans 3 & Source Code Pro typography, WCAG AA contrast tests, EN/PT-BR i18n, Wayland IME loop workaround, virtualized lists and diff foundations.
  - **Stage 02 — Git Engine:** Typed, shell-free Git CLI engine (`git >= 2.45.0`), untrusted-repository config allowlist, bounded worker pool, exclusive `common_dir` write reservations, cancellation, and engine benchmarks.
  - **Stage 03 — Repository Management:** Discovery, persisted approval records, atomic no-clobber init/clone, versioned binary persistence, and `notify` filesystem watcher.
  - **Stage 04 — Changes and Commits:** Staged/unstaged/untracked inspection, Unified/Split virtualized diffs, file/hunk/line staging, two-phase discard review, commit creation, amend, manual co-author trailers, and explicit GPG/SSH signing.
  - **Stage 05 — Branches and History:** Branch creation/switching/renaming/safe deletion, anchored topological history with lane graph, commit inspector, merge/squash workflows, and stash push/list.
  - **Stage 06 — Remote Operations:** Multi-remote CRUD, upstream management, fetch/pull/push/publish, HTTPS/SSH transport boundaries on Linux, transfer progress, and cancellation.
  - **Stage 07 / 07.1 — GitHub Integration (Linux implementation under review):** GitHub App Device Flow, browser OAuth PKCE prototype on Linux, Linux Secret Service vault, multi-account bindings, repository/PR/check/workflow inspection, forks, and PR checkout.
- **Stage 00 — Project Foundation (`v0.1.0-alpha.0`, preserved historical record):**
  - Initialized multi-crate Cargo Workspace (`gitrust-app`, `gitrust-core`, `gitrust-ui`, `gitrust-git`, `gitrust-storage`, `gitrust-providers`) with Edition 2024, MSRV `1.95`, and workspace-wide `unsafe_code = "forbid"`.
  - Implemented minimal native desktop shell (`gitrust` executable) using `egui` `0.37` and `eframe` `0.37` over the `wgpu` backend (`Vulkan` / `Metal` / `DirectX 12` / `OpenGL ES`), with zero web/WebView dependencies.
  - Added Linux Wayland and X11 windowing support, hybrid GPU low-power default preference, minimum/initial window geometry constraints, clean shutdown handling, and reactive idle rendering.
  - Added shell-free, non-UTF-8-capable `GitCommandSpec` boundary invariants in `gitrust-git` and security baseline policies in `gitrust-storage` and `gitrust-providers`.
  - Added project governance and technical documentation (`README.md`, `AGENTS.md`, `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, `SECURITY.md`, `LICENSE`, `docs/ARCHITECTURE.md`, `docs/ROADMAP.md`, `docs/BUILD.md`, `docs/SECURITY_ARCHITECTURE.md`, `docs/PERFORMANCE.md`).
  - Recorded initial Architecture Decision Records (`ADR-0001` through `ADR-0005`).
  - Configured multi-platform GitHub Actions CI for Linux, Windows, and macOS (formatting, Clippy, tests, release build, and `cargo-deny` license/advisory verification).
