# Architecture Overview

> **Document Scope:** Reflects the active 6-crate workspace architecture through Waves 1–7 (`v1.0.0` Linux Tier 1 release preparation). [UI architecture](UI_ARCHITECTURE.md) details the presentation layer, [`packaging/README.md`](../packaging/README.md) documents Linux Tier 1 distribution packaging, and [`docs/audits/TRACEABILITY_MATRIX.md`](audits/TRACEABILITY_MATRIX.md) tracks the `v1.0.0` hardening and parity waves.

---

## 1. Architectural Goals

1. **Native Desktop Performance & Predictability:** Written 100% in Rust with immediate-mode UI (`egui`/`eframe`) over `wgpu`, avoiding embedded browsers or JavaScript runtimes.
2. **Strict Separation of Concerns:** Acyclic Cargo Workspace crates separating pure application state (`gitrust-core`) from UI rendering (`gitrust-ui`), process execution (`gitrust-git`), persistence (`gitrust-storage`), and remote provider integrations (`gitrust-providers`).
3. **Linux First-Class Portability:** Seamless execution on Linux (Wayland and X11), Windows, and macOS, respecting integrated vs. discrete GPU power profiles.
4. **Security by Construction:** Workspace-wide `#![forbid(unsafe_code)]`, shell-free subprocess execution, non-UTF-8 path fidelity, untrusted repository isolation, and OS-native secret storage.

---

## 2. Cargo Workspace Dependency Graph

All workspace crates form a strict **Directed Acyclic Graph (DAG)**. Circular dependencies and lateral coupling between infrastructure crates are prohibited.

```mermaid
flowchart TD
    app["gitrust-app (binary: gitrust)"]
    ui["gitrust-ui (egui views & theme)"]
    git["gitrust-git (Git inspection & provisioning)"]
    storage["gitrust-storage (local profile)"]
    providers["gitrust-providers (GitHub API — Stage 07)"]
    core["gitrust-core (pure state, models & events)"]

    app --> ui
    app --> core
    app --> git
    app --> storage
    app --> providers
    ui --> core
    git --> core
    storage --> core
    providers --> core
```

### Crate Responsibilities

| Crate | Status | Responsibility | External Dependencies |
| --- | --- | --- | --- |
| `gitrust-core` | **Implemented** | Pure domain models, workspace/changes/navigation/remotes/GitHub contracts, runtime diagnostics, and the deterministic `AppEvent` reducer. | None (`std` only) |
| `gitrust-ui` | **Implemented** | Native `egui` shell and design system decoupled from OS windowing and headlessly testable via `egui::Context`. | `gitrust-core`, `egui` |
| `gitrust-app` | **Implemented (Waves 1–7)** | Native entrypoint (`gitrust`), embedded application icon, workspace coordinator, GitHub actor, native file/OAuth/desktop integrations, watcher lifecycle, and `eframe`/`wgpu` bootstrap. | `gitrust-core`, `gitrust-git`, `gitrust-storage`, `gitrust-ui`, `gitrust-providers`, `eframe`, `egui`, `rfd`, `notify`, `crossbeam-channel`, `image`, `tracing`, `tracing-subscriber`, `tempfile`; Linux: `winit`, `rustix` |
| `gitrust-git` | **Implemented (Waves 1–6)** | Typed repository discovery, inspection, provisioning, local writes, OS Trash discard, conflict recovery, branch/tag/merge/stash/rebase operations, and cross-platform HTTPS/SSH remote operations. | `gitrust-core`, `process-wrap`, `tempfile`, `trash`, `url`, `urlencoding`, `zeroize`; Unix: `rustix`; Linux: `notify`, `sha2` |
| `gitrust-storage` | **Implemented (Waves 1–6)** | Versioned preferences, layout, integrations, recents, workspace approvals, GitHub bindings, rotating runtime logs, and native OS credential vaults (Linux Secret Service, Windows Credential Manager, macOS Keychain). | `gitrust-core`, `directories`, `tempfile`, `zeroize`; Linux: `secret-service` |
| `gitrust-providers` | **Implemented (Wave 5)** | Native GitHub REST, secretless Device Flow + PAT authentication, organizations, pull requests, and CI checks under strict HTTPS policy. Additional providers remain post-`v1.0.0` (Stage 10). | `gitrust-core`, `ureq`, `rustls-native-certs`, `serde`, `serde_json`, `base64`, `getrandom`, `sha2`, `subtle`, `form_urlencoded`, `crossbeam-channel`, `zeroize` |

### Documented Adjustments to the Reference Directory Layout

Per Stage 00 engineering guidelines, two intentional refinements were made relative to the reference directory skeleton:

1. **Workspace Integration Tests (`crates/gitrust-app/tests/` instead of root `tests/`):** Because the root `Cargo.toml` is a **virtual Cargo manifest** (`[workspace]` without a root `[package]`), Cargo only discovers and executes integration tests placed inside member crates (`crates/*/tests/`). Placing `workspace_integration.rs` inside `crates/gitrust-app/tests/` ensures `cargo test --workspace` compiles and executes cross-crate and binary CLI integration tests automatically.
2. **Asset and Benchmark Directories (`assets/` and `benches/`).** Empty directories with placeholder files were omitted in Stage 00. Stage 01 introduces licensed typography in `crates/gitrust-ui/assets` and first-party painted icons. Stage 02 adds an opt-in benchmark harness in `crates/gitrust-git/benches`. Stage 11 can expand measurements based on workloads observed in practice.
3. **Supply-Chain Policy (`deny.toml`):** Added at the workspace root to enforce MIT-compatible dependency licensing and vulnerability checks in CI.

---

## 3. Desktop Shell and Rendering Pipeline (Implemented)

- **Windowing:** `eframe` delegates native OS window management to `winit`, supporting Wayland (`libwayland-client`) and X11 (`x11` / `xcb`) on Linux, Win32 on Windows, and AppKit on macOS.
- **Graphics Backend (`wgpu`):** Selected as the primary backend (`Vulkan` on Linux/Windows, `DirectX 12` on Windows, `Metal` on macOS, with `OpenGL ES` fallback inside `wgpu`).
- **Hybrid GPU Power Policy:** `WgpuSetupCreateNew` defaults to `wgpu::PowerPreference::LowPower` (while honoring `WGPU_POWER_PREF=high|low|none`), preventing a desktop productivity tool from unnecessarily selecting power-hungry discrete GPUs on Optimus/hybrid laptops while still supporting dedicated GPUs seamlessly.
- **Verified Session Diagnostics:** Active windowing protocol (`Wayland`, `X11`, `Win32`, `AppKit`) is verified directly from the runtime `RawDisplayHandle` rather than inferred from environment variables.
- **Event-Driven Repaint:** Views render in response to OS/input events (`ControlFlow::Wait`) and never call `Context::request_repaint()` unconditionally, keeping idle CPU consumption near `0%`.

---

## 4. Git Engine Architecture (Stage 02)

System Git supplies the initial implementation behind a typed `gitrust-git` boundary. [ADR-0003](adr/0003-git-cli-initial-integration-strategy.md) records the adapter choice. [ADR-0007](adr/0007-local-git-inspection.md) defines the narrower local-read trust policy.

Discovery and authorization are separate. Allowlisted requests run in a bounded worker pool and return typed models through a completion channel. The engine constructs every command, using the absolute Git executable, discrete native arguments, literal file selectors and a cleared subprocess environment. Machine formats preserve bytes for Git paths and commit content. The engine keeps subprocess supervision and decoding independent of presentation.

The canonical common Git directory is the scheduler identity for a working tree and its linked worktrees. Read-only operations may coexist. Reserved write classes require exclusive access with writer ordering. The workspace coordinator consumes engine completion notifications. [Git Engine contract](GIT_ENGINE.md)

## 5. Workspace coordination (Stage 03)

The shell sends the repository actions defined in gitrust-core to an application-owned coordinator. The coordinator resolves preferences, invokes the typed Git Engine, handles native folder selection, and owns cancellation and refresh. Only immutable presentation data returns to egui. The engine and storage remain independent of the UI. [Repository management](REPOSITORY_MANAGEMENT.md) · [ADR-0008](adr/0008-workspace-management.md)


## 6. Changes and commits (Stage 04)

`gitrust-core` defines file/layer identity, immutable display projections and versioned intents. `gitrust-ui` renders the actual Changes workspace and sends intents. `gitrust-app` retains the opaque patch and pending approval on the workspace coordinator and reconciles mutating jobs through the existing notification channel. `gitrust-git` owns command construction, exact bytes, locks and trust checks. This path adds no dependency edges.

[Changes and Commits](CHANGES_AND_COMMITS.md) · [ADR 0009](adr/0009-local-changes-and-commits.md)


## Stage 05 branches and history

The app coordinator builds bounded graph rows from paged Git objects. The shared domain represents reference choices, commit summaries and merge state. The UI paints the graph with egui and uses the existing diff viewport.

[Branches and History](BRANCHES_AND_HISTORY.md) · [ADR 0010](adr/0010-branches-history-and-merge.md)

## Stage 06 remote operations

Core defines the authentication choices, remote intents and sanitized outcomes. UI builds confirmations from workspace snapshots. App submits typed requests, publishes bounded progress, and refreshes the workspace after completion. Git owns transport policy, config and ref changes, and local pull integration. Storage retains the existing preferences and workspace history. Provider integrations remain reserved for a later stage. [ADR-0011](adr/0011-remote-operations.md)

## Stage 07 GitHub integration

The provider owns GitHub wire formats and HTTPS policy. The storage crate holds Linux Secret Service and public workspace associations. A bounded application worker handles provider jobs, and the coordinator submits reviewed Git effects through the existing Git Engine. [ADR-0012](adr/0012-github-integration.md)
