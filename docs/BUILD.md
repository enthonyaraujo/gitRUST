# Build and Platform Guide

This guide documents toolchain requirements, operating-system dependencies, compilation commands, and runtime graphics configuration for **gitRUST**.

---

## 1. Toolchain Requirements and Update Policy

- **Rust Compiler & Cargo:** Validated Minimum Supported Rust Version (MSRV) is **`1.97.1`** (`[workspace.package] rust-version = "1.97.1"`, Rust 2024 Edition, workspace resolver `3`). While the upstream crate floor (`egui` / `eframe` `0.37.0`) declares `1.95.0`, `gitRUST` only declares an MSRV that has been compiled and tested in local/CI validation (`1.97.1` MSRV job + `stable` `1.99.x`).
- **Toolchain Update Policy:** [`rust-toolchain.toml`](../rust-toolchain.toml) tracks the `stable` channel for routine development while CI enforces both `stable` and the pinned `rust-version` (`1.97.1`). Raising `rust-version` requires updating `Cargo.toml`, the `msrv` job in `.github/workflows/ci.yml`, and verifying `--locked` builds.
- **Git:** Native `git >= 2.45.0` on trusted absolute PATH entries is required for repository operations, real-Git integration tests and benchmarks. The floor enables `--no-lazy-fetch`. Use a patched system package.

Verify your toolchain:

```bash
rustc --version
cargo --version
git --version
```

---

## 2. Platform System Dependencies

Stage 08 runs the same check, test and release build on the Ubuntu, Windows and macOS GitHub-hosted runners. Format, Clippy, the Rust 1.97.1 check and tests, and the dependency audit also run on Linux. Native interactive graphics validation remains a separate release requirement.

### Linux (First-Class Platform: Wayland & X11)

`gitRUST` compiles with native support for **both Wayland and X11** and uses **`wgpu` (Vulkan primary, OpenGL ES fallback)** for hardware-accelerated rendering on integrated and discrete GPUs.

#### Fedora / RHEL-compatible

```bash
sudo dnf install \
  gcc pkgconf-pkg-config \
  wayland-devel libxkbcommon-devel libxkbcommon-x11-devel \
  libX11-devel libxcb-devel libXcursor-devel libXi-devel libXrandr-devel \
  mesa-libGL-devel mesa-libEGL-devel vulkan-loader-devel \
  fontconfig-devel
```

#### Debian / Ubuntu

```bash
sudo apt-get update
sudo apt-get install \
  build-essential pkg-config \
  libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libx11-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
  libgl1-mesa-dev libegl1-mesa-dev libvulkan-dev \
  libfontconfig1-dev
```

#### Arch Linux

```bash
sudo pacman -S --needed \
  base-devel pkgconf \
  wayland libxkbcommon libxkbcommon-x11 \
  libx11 libxcb libxcursor libxi libxrandr \
  mesa vulkan-icd-loader fontconfig
```

> **Vulkan Drivers on Linux:** Ensure the appropriate Vulkan ICD package is installed for your GPU (`mesa-vulkan-drivers` / `vulkan-intel` / `vulkan-radeon` for Intel/AMD, or the vendor driver for NVIDIA). In virtual machines or headless containers without a hardware GPU, Mesa's `llvmpipe` (`lvp`) software Vulkan driver can be used for testing.

### Windows

- **Windows 10 (version 1903+) or Windows 11** (`x86_64` or `aarch64`).
- **Build Tools for Visual Studio 2022+** with the *Desktop development with C++* workload and Windows 10/11 SDK (`x86_64-pc-windows-msvc` target).
- **Graphics:** DirectX 12 (built into Windows 10/11) or Vulkan 1.2+ driver. No third-party system packages are required.

### macOS

- **macOS 12 Monterey or newer** (`aarch64-apple-darwin` Apple Silicon or `x86_64-apple-darwin` Intel).
- **Xcode Command Line Tools:**
  ```bash
  xcode-select --install
  ```
- **Graphics:** Apple Metal (included with macOS).

---

## 3. Standard Verification and Build Commands

Run from the workspace root:

```bash
# 1. Verify code formatting
cargo fmt --all -- --check

# 2. Type-check all workspace crates, binaries, tests, and examples
cargo check --locked --workspace --all-targets

# 3. Lint all crates and targets treating warnings as errors
cargo clippy --locked --workspace --all-targets -- -D warnings

# 4. Execute unit and integration tests across the workspace
cargo test --locked --workspace

# 5. Build the optimized release executable (`target/release/gitrust` or `gitrust.exe`)
cargo build --locked --workspace --release
```

---

### Git integration tests and hosted runners

`cargo test --locked --workspace` runs real-Git integration tests in temporary repositories. Missing, invalid and older Git binaries fail the tests explicitly. The Linux MSRV job and the platform test jobs record `git --version` before running the suites. The currently published Linux, Windows and macOS images include versions above the floor. For a self-hosted runner, provision an updated native Git and prefer its installation directory in PATH before running the jobs. The test suite neither installs nor upgrades system Git. The Unix path fixture exercises tabs, newlines and literal pathspecs on Linux and macOS. Linux also exercises a non-UTF-8 filename on disk. The macOS fixture checks non-UTF-8 bytes at the parser boundary because the hosted filesystem rejects that filename. To verify the floor, prepend the absolute directory of a separately built Git 2.45.0 executable to the test process PATH and run `cargo test --locked -p gitrust-git --test inspection`. [Ubuntu runner](https://github.com/actions/runner-images/blob/main/images/ubuntu/Ubuntu2604-Readme.md) · [Windows runner](https://github.com/actions/runner-images/blob/main/images/windows/Windows2025-VS2026-Readme.md) · [macOS runner](https://github.com/actions/runner-images/blob/main/images/macos/macos-26-arm64-Readme.md)

### Local Trello access

Run `python3 scripts/trello-gitrust.py` from the repository root to read the open cards in `Em andamento`, `A fazer`, and `Documentos Importantes` on the [gitRUST board](https://trello.com/b/xlfMvQY4/gitrust). The script returns the title, description, link, due date, and due date completion as JSON. Pass `--list 'A fazer'` to select one list, or repeat `--list` to select several. The script uses Python 3.10 or newer and its standard library.

Use a [Trello API key and a token with the `read` scope](https://developer.atlassian.com/cloud/trello/guides/rest-api/authorization/) from an account with access to the board. Keep the JSON file outside the repository with permissions `600` on POSIX systems. It must contain `key` and `token` string fields. The script checks `$XDG_CONFIG_HOME/gitrust/trello.json` first and falls back to `$XDG_CONFIG_HOME/layout-studio/trello.json` when the first file is absent. The default configuration directory is `~/.config` when `XDG_CONFIG_HOME` is unset. Use `--config /absolute/path/to/trello.json` to select credentials explicitly.

Local Codex chats running under the same OS account can reuse the file. Each teammate running the script under a different account or on another machine needs local credentials from a Trello account with access to the board. Read mode only sends GET requests.

To update a card, authorize a separate Trello token with `read,write` using the same API key. On Linux, store the token in the system keyring through `secret-tool`. The command prompts for the token locally.

```sh
secret-tool store --label='gitRUST Trello write token' service gitrust-trello access write
python3 scripts/trello-gitrust.py --update CARD_ID \
  --move-to 'REVISÃO (BACK END)' --append-report /absolute/path/to/report.md
```

Use the eight-character ID from the card URL. The command keeps the original description, appends the report once, and verifies the list and description after the update. It accepts only open cards on gitRUST and permits moves to `Em andamento` or either review list. The write token is retrieved from the keyring and the API key is read from the existing local configuration.

## 4. Running the Desktop Application

```bash
# Run release build (uses Wayland natively when WAYLAND_DISPLAY is active)
./target/release/gitrust

# Force X11 / XWayland on a dual Wayland+X11 Linux session (winit 0.29+ honors WAYLAND_DISPLAY / DISPLAY)
env -u WAYLAND_DISPLAY ./target/release/gitrust

# Display CLI version or help
./target/release/gitrust --version
./target/release/gitrust --help

# Run automated desktop window lifecycle smoke check (opens window, resizes, exits cleanly)
./target/release/gitrust --smoke-test
```

### Runtime Display and GPU Environment Variables

> **Note on `winit` `0.30`:** Upstream `winit` removed the legacy `WINIT_UNIX_BACKEND` variable in `v0.29`. On Linux, protocol selection follows standard `WAYLAND_DISPLAY` and `DISPLAY` variables, and `gitRUST` verifies the active protocol directly from the OS `RawDisplayHandle`.

| Variable | Values | Purpose |
| --- | --- | --- |
| `WAYLAND_DISPLAY` / `DISPLAY` | Socket / X11 display | Standard Unix display selection (`env -u WAYLAND_DISPLAY` selects X11/XWayland when `DISPLAY` is set). |
| `WGPU_POWER_PREF` | `low` \| `high` \| `none` | Overrides default `LowPower` GPU selection (e.g., `WGPU_POWER_PREF=high` selects a discrete NVIDIA/AMD GPU). |
| `WGPU_BACKEND` | `vulkan` \| `dx12` \| `metal` \| `gl` | Restricts `wgpu` backend selection (for example, `WGPU_BACKEND=gl` tests the built-in OpenGL ES path). |
| `WGPU_ADAPTER_NAME` | Substring match | Filters adapter selection by substring when multiple GPUs are exposed. |


### Stage 03 verification

The Linux folder chooser uses the XDG Desktop Portal backend. The manual path field works without an available chooser. The folder reveal action uses the desktop's GIO opener on Linux. To repeat the opt-in HTTPS integration test, set GITRUST_PUBLIC_CLONE_TEST_URL to a small public HTTPS repository and run the command below. The default tests use isolated temporary repositories and an ephemeral loopback TLS probe.

```sh
cargo test --locked -p gitrust-git --test inspection public_https_clone_materializes_and_validates_a_workspace -- --ignored
```

For the minimum-version check use an isolated Git 2.45.0 build with its matching HTTPS helper when exercising clone. The installed Git remains the default outside the test process.


### Stage 04 verification

On Linux, run the locked stable and MSRV checks and tests, Clippy, the release build, and the dependency audit. The Git integration fixtures use disposable repositories and can be rerun with Git 2.45.0 first on `PATH`. Use the built native desktop app against another disposable repository to verify staging, partial operations, commits, amend and reviewed discard. OpenPGP and SSH signing use system tools only when selected. Stage 08 restores the automatic Windows and macOS CI jobs.

[Changes and Commits](CHANGES_AND_COMMITS.md) · [Cross-platform validation](ROADMAP.md#stage-08--cross-platform-validation)

## Stage 06 remote integration fixtures

The workspace test suite uses Python 3 and OpenSSL on Linux, Windows and macOS for an ephemeral loopback HTTPS server backed by the same native Git executable used by the engine. CI sets `GITRUST_REQUIRE_HTTPS_FIXTURE=1` so missing tools fail the gate. The Linux OpenSSH fixture starts a temporary loopback server with disposable keys and invokes the application's native bridge when its tools are available. These fixtures require no provider account or access to a public service. Run both explicitly with:

```bash
cargo test --locked -p gitrust-git --test inspection remotes:: -- --nocapture
cargo test --locked -p gitrust-app --test remote_ssh -- --nocapture
```

Fixtures report missing prerequisites on standard error. To validate the Git 2.45.0 floor, prepend an installed Git 2.45.0 with its matching transport helpers to the test command's `PATH`. For HTTPS, system helper selection discovers Linux libsecret, macOS osxkeychain, or Git Credential Manager in a system Git for Windows installation. The Git memory cache is available where the native `credential-cache` helper is installed. The application does not load repository-selected helpers.

SSH uses OpenSSH installed in a trusted system location. Choose a key file or use an SSH agent. Compare a first connection's SHA-256 fingerprint with a trusted source before approving it. OpenSSH writes the approved key to its default `known_hosts` or the file selected in the authentication dialog. Changed keys stop the operation. A protected explicit identity can request its passphrase through a masked dialog for the current transfer. The Linux loopback fixture exercises first-use approval, rejection, key changes, and encrypted identities. Native Windows and macOS validation is tracked in the release checklist.

The **Auto-fetch** preference is off by default. An enabled interval targets the active repository's upstream remote, then its origin or first eligible remote. The timer pauses when the window loses focus and restarts when focus returns. Background transfers do not request SSH approvals or private-key passphrases.

If Git reports dubious ownership, inspect the canonical path in the approval dialog before proceeding. The approval applies to that directory in the current gitRUST session. It is passed to the necessary Git operations as an exact `safe.directory` value. User and system Git configuration files need no edits.

## Stage 07 GitHub fixtures

Run `cargo test --locked -p gitrust-providers` for deterministic HTTPS policy and REST contract tests using controlled loopback responses. The Linux vault integration test is opt-in and requires an isolated Secret Service session. A live Device Flow requires the owner's [GitHub App](GITHUB_APP_SETUP.md).

## Linux Tier 1 Packaging (Wave 7)

Reproducible Linux packages (`.tar.gz`, `.deb`, `.rpm`, and optional `.AppImage`) plus an SPDX 2.3 SBOM, bundled third-party license notices, and `SHA256SUMS` are assembled by [`packaging/scripts/package_linux.py`](../packaging/scripts/package_linux.py). See [`packaging/README.md`](../packaging/README.md) for prerequisites, `SOURCE_DATE_EPOCH` usage, and container install/upgrade/uninstall checks.

```bash
desktop-file-validate packaging/linux/gitrust.desktop
appstreamcli validate --pedantic --no-net packaging/linux/io.github.enthonyaraujo.gitrust.metainfo.xml
SOURCE_DATE_EPOCH="$(git log -1 --format=%ct)" \
python3 packaging/scripts/package_linux.py \
  --binary target/release/gitrust \
  --output-dir dist/linux \
  --formats tarball deb rpm \
  --require-validators
```
