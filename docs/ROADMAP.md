# Official Development Roadmap

This document defines the staged engineering plan for **gitRUST**. Each stage has explicit scope boundaries and quality gates; features are never presented as implemented prior to passing their stage verification criteria.

---

## Stage Overview

| Stage | Name | Status | Included in `v1.0.0` |
| --- | --- | --- | --- |
| **00** | Project Foundation | Completed and integrated | Yes |
| **01** | Design System | Completed and integrated | Yes |
| **02** | Git Engine | Completed and integrated | Yes |
| **03** | Repository Management | Completed on Linux and integrated | Yes |
| **04** | Changes and Commits | Completed on Linux and integrated | Yes |
| **05** | Branches and History | Completed on Linux and integrated | Yes |
| **06** | Remote Operations | Completed on Linux and integrated | Yes |
| **07** | GitHub Integration | Implemented on Linux (Wave 5: secretless Device Flow + PAT, orgs, PRs/CI, clone picker; live disposable-account E2E & Win/macOS vault QA pending Stage D) | Yes |
| **08** | Cross-Platform Portability & 3-OS CI Gate | Implemented and passing hosted 3-OS CI (`ubuntu-latest`, `windows-latest`, `macos-latest`, MSRV `1.97.1`, `cargo-deny`); native Windows/macOS graphical QA remains post-`v1.0.0` | Yes |
| **09** | Daily Workflow Parity & Core Hardening | Implemented and verified locally on Linux (Waves 1–4: P0/P1 Git workflows, diff/image parity, settings, security & performance hardening) | Yes |
| **10** | Additional Provider Integrations & Advanced `v1.1` Git Workflows | Planned (Post-`v1.0.0`: interactive rebase squash/reorder, worktrees UI, full LFS/submodules, GHES, GitLab/Bitbucket) | Post-`v1.0.0` |
| **11** | Continuous Security & Performance Auditing | Active (`2026-12-02` baseline + Stage D Tier A/B measurements recorded; 60-min soak & Tier C physical Ubuntu QA remain open) | Continuous + `v1.0.0` Gate |
| **12** | Distribution and Release | Implemented for Linux Tier 1 (Wave 7: icon branding, `.desktop`/AppStream, reproducible `.deb`/`.rpm`/`.tar.gz`/`.AppImage`, SBOM, `SHA256SUMS`, `release.yml`); `1.0.0` cut awaits remaining Stage D gates | Yes (Linux Tier 1) |

> **Official `v1.0.0` Audit & Execution Artifacts:**
> - [Functional Parity Audit](audits/FUNCTIONAL_PARITY.md) (`128` capabilities vs. GitHub Desktop `3.7.2-beta1` read-only reference)
> - [Comparative Performance Audit](audits/PERFORMANCE_AUDIT.md) (`2026-12-02` baseline + `PERF-01`..`PERF-11`)
> - [Security, Reliability & Licensing Audit](audits/SECURITY_AUDIT.md) (`SEC-01`..`SEC-17` + live `cargo-deny` check)
> - [Backlog Traceability Matrix](audits/TRACEABILITY_MATRIX.md) (`P0-01`..`P0-20`, `P1-01`..`P1-24`, Waves `0`–`7`)
> - [Official `v1.0.0` Release Checklist](RELEASE_CHECKLIST.md)

---

## Detailed Stage Breakdown

### Stage 00 — Project Foundation
- Cargo Workspace structure (`gitrust-app`, `gitrust-core`, `gitrust-ui`, `gitrust-git`, `gitrust-storage`, `gitrust-providers`) with acyclic dependencies and `unsafe_code = "forbid"`.
- Minimal compilable desktop shell using `egui` + `eframe` + `wgpu` with Wayland/X11 support and reactive idle rendering.
- Governance files, preliminary security architecture, benchmark methodology, ADRs `0001`–`0005`, and multi-OS CI validation.

### Stage 01 — Design System
- Original graphite/copper visual system, embedded typography, light/dark/system appearance, English and Brazilian Portuguese, and session zoom.
- Native application shell with opt-in gallery, synthetic repository preview, Changes and History workspaces, and unified/split diff foundations.
- Reusable egui components, semantic accessibility labels, resizable workspace, keyboard navigation, and virtual lists.
- [Design System](DESIGN_SYSTEM.md), [UI architecture](UI_ARCHITECTURE.md), and [accessibility scope](ACCESSIBILITY.md).

### Stage 02 — Git Engine
- Local repository discovery, trust gating and typed, shell-free inspection with system Git 2.45 or newer.
- Status, two-way diff, paged history and local/remote-tracking branches preserve byte-oriented paths and support SHA-1 and SHA-256.
- Bounded background concurrency, write reservations by common Git directory, read cancellation, structured errors, temporary-repository tests and opt-in benchmarks.
- Integrated into develop with the implementation commits preserved. [Git Engine contract and validation](GIT_ENGINE.md#stage-02-validation) · [PR #4](https://github.com/enthonyaraujo/gitRUST/pull/4)

### Stage 03 — Repository Management
- Open, authorize, track, reopen and remove local workspace entries.
- Initialize new workspaces and clone public HTTPS repositories with progress, cancellation and secure publication.
- Persist appearance and workspace history and refresh the active workspace on filesystem changes, focus or manual request.
- Validated on Linux and integrated into `develop` at `dc9a6eb`. [Repository management](REPOSITORY_MANAGEMENT.md) · [PR #6](https://github.com/enthonyaraujo/gitRUST/pull/6)

### Stage 04 — Changes and Commits
- Working tree and index inspection (staged, unstaged, untracked, conflicted, and renamed files).
- Unified and split diff viewer with virtualized rendering for large diffs and binary file indicators.
- File-level and hunk/line-level staging and unstaging, reviewed discard, commit authoring, amend, and explicit OpenPGP and SSH signing. [Changes and Commits](CHANGES_AND_COMMITS.md) · [ADR 0009](adr/0009-local-changes-and-commits.md) · [Integration](https://github.com/enthonyaraujo/gitRUST/pull/10)

### Stage 05 — Branches and History
- Local and remote-tracking branch listing, creation, switching, renaming, and safe deletion.
- Paginated/virtualized commit history list and commit detail inspector (changed files, author/committer metadata, parent links, diffs).
- Basic merge workflows and clear conflict state detection. [Branches and History](BRANCHES_AND_HISTORY.md) · [ADR 0010](adr/0010-branches-history-and-merge.md) · [PR #11](https://github.com/enthonyaraujo/gitRUST/pull/11)

### Stage 06 — Remote Operations
- Manage remotes and upstreams and explicitly fetch, pull, publish or push.
- HTTPS and SSH clone and authentication on Linux, with routed progress, cancellation and reviewed conflict recovery. [Remote operations](REMOTE_OPERATIONS.md) · [Authentication](AUTHENTICATION.md) · [ADR-0011](adr/0011-remote-operations.md)

---

### Stage 07 — GitHub Integration
- GitHub App Device Flow, Linux Secret Service, repository exploration and account associations.
- GitHub clone and publication, forks, pull requests, checks and workflow status through the native UI. [GitHub integration](GITHUB_INTEGRATION.md) · [App setup](GITHUB_APP_SETUP.md)

### Stage 07.1 — Native browser authorization
- Primary GitHub OAuth App login with PKCE, a native Linux callback and isolated GitHub App Device Flow sessions. Real account verification and public credential provisioning remain release criteria. [OAuth App setup](GITHUB_OAUTH_SETUP.md) · [ADR-0013](adr/0013-native-browser-oauth.md)

### Stage 08 — Cross-Platform Validation
- Re-enable the Windows and macOS automatic CI matrix. Verify native tests and desktop behavior on Linux, Windows, and macOS.
- Recheck exclusive repository publication on Windows, the directory picker, graphics, filesystem notifications, signing integrations, and other portability issues against the completed MVP.
- The initial Stage 03 Windows CI failed when a concurrently created empty directory could be replaced. The correction passed native tests on the Stage 03 merge. Track the regression through the Stage 08 validation. [First failed job](https://github.com/enthonyaraujo/gitRUST/actions/runs/45836809755/job/139967749025) · [Stage 03 merge](https://github.com/enthonyaraujo/gitRUST/actions/runs/45848058298)

## First Official Stable Release: `v1.0.0` (Linux Tier 1)

`gitRUST` remains at `0.1.0-alpha.0` in `Cargo.toml` until **all** `v1.0.0` release criteria in [`docs/RELEASE_CHECKLIST.md`](RELEASE_CHECKLIST.md) pass with verifiable evidence. No Alpha/Beta label will be applied to `v1.0.0`, and no official Windows or macOS desktop support will be claimed until physical graphical and functional QA is completed on those platforms (while Windows and macOS compilation and automated tests are re-enabled in CI in Stage 08 / Wave 6).

Advancing from `0.1.0-alpha.0` to `v1.0.0` requires:
1. Closing all **20 P0 blockers (`P0-01`..`P0-20`)** and **24 P1 essentials (`P1-01`..`P1-24`)** tracked in [`docs/audits/TRACEABILITY_MATRIX.md`](audits/TRACEABILITY_MATRIX.md), including secretless **GitHub App Device Flow** (primary) + **PAT** (advanced), safe LFS/submodule detection, `>100 MiB` oversized-file warnings, skipped-hook notices, and fail-closed anti-corruption guards.
2. Passing all automated quality, MSRV (`1.97.1`), 3-OS CI (`ubuntu-latest`, `windows-latest`, `macos-latest`), and `cargo deny --locked check` gates.
3. Closing all Critical/High security findings (`SEC-01`..`SEC-17`, preserving `unsafe_code = "forbid"`, shell-free execution, strict TLS, zero telemetry, and explicit security regression tests).
4. Meeting all performance SLOs and real graphical session validation on Fedora and Ubuntu (Wayland & XWayland) with a distributed binary `<= 30 MB` and verified install/upgrade/uninstall packaging.

---

## Post-`v1.0.0` Stages (`v1.1+`)

### Stage 10 — Advanced Git Operations & Additional Provider Integrations
- Interactive rebase (`squash` / `reorder` local commits with Undo), `Reset to Commit…`, multi-commit range diff, Git Worktrees UI, full Submodule and Git LFS transfers, GitHub Enterprise Server (GHES), Actions job steps / re-run, CLI companion (`gitrust open`/`clone`), and optional integrations in `gitrust-providers` for GitLab, Bitbucket, and compatible self-hosted instances.
- Explicit exclusions (out of scope): GitHub Copilot SDK, Alive WebSocket real-time notification daemon, interactive tutorial repository, usage telemetry, and proprietary Squirrel auto-updater.

### Stage 11 — Continuous Security and Performance
- Fuzzing of Git output parsers (`cargo-fuzz` / property-based tests), large-monorepo profiling, and targeted evaluation of `gitoxide` (`gix`) for read-intensive hotspots where justified by measurements.

### Stage 12 — Cross-Platform Physical QA & Distribution Expansion
- Linux Tier 1 packaging (`.desktop`, AppStream metainfo, `.deb`, `.rpm`, AppImage / Flatpak, SHA-256, SBOM, full third-party license notices) ships as part of `v1.0.0` Wave 7. Windows installers (MSI/winget) and signed macOS `.app`/`.dmg` bundles follow physical graphical QA on Windows and macOS.
