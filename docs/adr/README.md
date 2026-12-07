# Architecture Decision Records (ADRs)

This directory records significant architectural decisions made in **gitRUST**, capturing context, evaluated alternatives, rationale, and trade-offs using the MADR format.

## Index

| ADR | Title | Status | Stage |
| --- | --- | --- | --- |
| [ADR-0001](0001-rust-as-primary-language.md) | Use Rust as the Sole Application Language | Accepted | 00 |
| [ADR-0002](0002-egui-and-eframe-ui-framework.md) | Adopt `egui`, `eframe`, and `wgpu` for Native Desktop UI | Accepted | 00 |
| [ADR-0003](0003-git-cli-initial-integration-strategy.md) | Use Git CLI Initially Behind an Abstract Engine Boundary | Accepted | 00 |
| [ADR-0004](0004-cargo-workspace-organization.md) | Organize Codebase as a Multi-Crate Acyclic Cargo Workspace | Accepted | 00 |
| [ADR-0005](0005-cross-platform-strategy.md) | Linux-First Cross-Platform Strategy (Wayland, X11, Windows, macOS) | Accepted | 00 |
| [ADR-0006](0006-opt-in-ui-diagnostics.md) | Keep synthetic data in opt-in UI diagnostics | Proposed | 01 |
| [ADR-0007](0007-local-git-inspection.md) | Local Git inspection with an explicit metadata trust boundary | Accepted | 02 |
| [ADR-0008](0008-workspace-management.md) | Session-authorized workspaces and local provisioning | Accepted | 03 |
| [ADR-0009](0009-local-changes-and-commits.md) | Local changes and commits | Accepted | 04 |
| [ADR-0010](0010-branches-history-and-merge.md) | Branches, history, and merge | Proposed | 05 |
| [ADR-0011](0011-remote-operations.md) | Explicit network operations and authentication | Proposed | 06 |
| [ADR-0012](0012-github-integration.md) | Native GitHub App integration | Proposed | 07 |
| [ADR-0013](0013-native-browser-oauth.md) | Native GitHub OAuth browser authorization *(public `v1.0.0` release adopts secretless Device Flow + PAT; follow-up ADR planned in Wave 5)* | Proposed | 07.1 |

## Lifecycle States

- **Proposed:** Under review before implementation.
- **Accepted:** Approved and active architectural constraint.
- **Deprecated:** No longer applicable due to scope changes.
- **Superseded:** Replaced by a newer ADR (the original ADR remains immutable except for its status link).
