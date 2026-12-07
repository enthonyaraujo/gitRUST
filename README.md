# gitRUST

A fast, native desktop Git client written 100% in Rust with [`egui`](https://github.com/emilk/egui), [`eframe`](https://github.com/emilk/egui/tree/main/crates/eframe), and [`wgpu`](https://github.com/gfx-rs/wgpu).

No Electron, no WebView, no JavaScript, and no telemetry. Built with **Linux (Wayland and X11)** as Tier 1, with cross-platform Windows and macOS builds verified in CI.

## Preview

| Dark | Light | GitHub Desktop |
| :---: | :---: | :---: |
| <img src="docs/screenshots/dark.png" alt="gitRUST dark theme" width="100%"> | <img src="docs/screenshots/light.png" alt="gitRUST light theme" width="100%"> | <img src="docs/screenshots/github-desktop.png" alt="gitRUST GitHub Desktop theme" width="100%"> |

## Highlights

- **Native performance:** Single process, event-driven rendering (`< 1%` idle CPU, `<= 100 MB` idle USS, `< 30 MB` stripped binary).
- **Daily Git workflow:** Virtualized unified & split diffs with Rust syntax highlighting, 4-mode image diff, file/hunk/line staging & OS Trash discard, guided conflict resolution, stashes, tags, branches, cherry-pick/revert, and full history search.
- **GitHub integration:** Secretless GitHub App Device Flow (primary) and PAT (advanced) stored in native OS vaults, repository clone picker, organizations, pull requests, and CI checks.
- **Security by default:** Workspace-wide `unsafe_code = "forbid"`, shell-free Git execution, untrusted-repository isolation (blocked hooks/exec config), strict TLS, and explicit SSH TOFU host-key confirmation.

## Installation

Download Linux (`x86_64`) packages — `.deb`, `.rpm`, `.AppImage`, `.tar.gz`, SPDX SBOM, and `SHA256SUMS` — from [GitHub Releases](https://github.com/enthonyaraujo/gitRUST/releases).

## Build from Source

Requires Rust `>= 1.97.1`, native `git >= 2.45.0`, and platform graphics libraries (see [`docs/BUILD.md`](docs/BUILD.md)).

```bash
cargo build --locked --workspace --release
./target/release/gitrust
```

## Documentation

- [Build & Platform Guide](docs/BUILD.md) · [Linux Packaging](packaging/README.md)
- [Architecture](docs/ARCHITECTURE.md) · [Security Architecture](docs/SECURITY_ARCHITECTURE.md) · [Performance](docs/PERFORMANCE.md)
- [Changelog](CHANGELOG.md) · [Roadmap](docs/ROADMAP.md) · [Release Checklist](docs/RELEASE_CHECKLIST.md)
- [Contributing](CONTRIBUTING.md) · [Security Policy](SECURITY.md) · [Third-Party Notices](THIRD_PARTY_NOTICES.md)

## License

[MIT](LICENSE)
