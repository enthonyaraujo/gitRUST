# Changelog

All notable changes to **gitRUST** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- **Wave 7 — Linux Tier 1 Branding, Packaging, Release Pipeline & Stage D Validation (`feat/official-release-v1`, `Cargo.toml` kept at `0.1.0-alpha.0` until all Stage D gates pass):**
  - Added official first-party graphite/copper vector SVG (`packaging/linux/icons/hicolor/scalable/apps/gitrust.svg`) and hicolor PNG icons (`16x16` through `512x512`) and embedded the 256×256 window icon via `ViewportBuilder::with_icon(...)` in `gitrust-app`.
  - Added validated Linux FreeDesktop metadata (`packaging/linux/gitrust.desktop`) and AppStream 1.0 component metadata (`packaging/linux/io.github.enthonyaraujo.gitrust.metainfo.xml`), verified with `desktop-file-validate` and `appstreamcli validate --pedantic --no-net`.
  - Added deterministic, `SOURCE_DATE_EPOCH`-reproducible Linux packaging scripts (`packaging/scripts/collect_notices.py`, `generate_sbom.py`, `package_linux.py`) and `packaging/linux/gitrust.spec` generating `.tar.gz`, `.deb`, `.rpm`, `.AppImage`, SPDX 2.3 JSON SBOM, `SHA256SUMS`, and complete third-party redistribution notices (`MIT`, `Apache-2.0`, `ring`, Adobe `OFL-1.1`, `epaint_default_fonts`).
  - Added `.github/workflows/release.yml` with SHA-pinned actions, double-build reproducibility verification, clean Ubuntu `.deb` and Fedora `.rpm` install/upgrade/uninstall container tests, portable tarball/AppImage checks, and tag-gated GitHub Release publication.
  - Recorded Stage D Tier A and Tier B measurements in `docs/audits/PERFORMANCE_AUDIT.md`, including the symmetric 10,000-file / 3,000-commit open-repository comparison against `GitHub Desktop` `3.4.13-linux1`.
- **Waves 1–6 — `v1.0.0` Functional Parity, Security, Performance & 3-OS CI (`feat/official-release-v1`):**
  - **Wave 1 (Core Git Reliability & Data Safety):** Fixed rebase with ignored files, expanded `.git/config` allowlist with LFS/submodule anti-corruption guards and skipped-hook notices, completed Stash lifecycle, OS Trash discard with atomic ordering, OID-pinned `--force-with-lease`, guided conflict resolution, on-disk interrupted operation recovery, portable GPG/SSH commit signing, and remediated yanked `sha2`.
  - **Wave 2 (Performance & Security Hardening):** Read-validation preflight cache, split/large index support, lazy split diff and stdout release, dirty-flag view publication, `zeroize` credential wrappers, origin-scoped HTTPS auth headers, strict non-empty CA validation, `O_NOFOLLOW`/`0o700` storage hardening, explicit `--internal-ssh-bridge`, standardized destructive modals, sanitized panic hook, rotating 2 MiB runtime log, and release binary optimization (`<= 30 MB`).
  - **Wave 3 (Daily Git Workflow Parity):** Cherry-pick and revert (`-m 1`), tag management, force/remote branch delete, detached HEAD checkout, `Stash & Switch`, branch tip comparison and `merge-tree` conflict preview, `.gitignore` editor, repository creation templates, `>100 MiB` blob warnings, diff whitespace/context/search/Trojan Source bidi warnings, WCAG AA Rust syntax highlighting, 4-mode image diff viewer, partial hunk/line discard, and repository-wide History search.
  - **Wave 4 (Desktop Settings, Menus & UX Polish):** Persistent global/local Git author identity and `init.defaultBranch`, multi-tab Settings with cross-platform editor/terminal discovery, native context menus and keyboard navigation, single-timer toasts, single-instance focus on Linux, layout persistence, accessibility options (`Reduce motion`, `Underline links`), and large-list UI virtualization.
  - **Wave 5 (GitHub & Transport Hardening):** Secretless GitHub App Device Flow (primary) + PAT (advanced) with native OS vaults and remote revocation guidance, cross-platform HTTPS credential helper and OpenSSH discovery with interactive SSH TOFU confirmation and masked passphrases, `/user/orgs`, branch picker Pull Requests + CI badges, GitHub repository clone picker, actionable remote error recovery, session-scoped `safe.directory`, and strictly opt-in auto-fetch.
  - **Wave 6 (Portability, 3-OS CI & Regression Closure):** Restored automatic Linux/Windows/macOS CI matrix (all 6 jobs green on `feat/official-release-v1`) and closed automated regression coverage across all 6 crates.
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
