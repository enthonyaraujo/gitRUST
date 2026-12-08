# Linux Tier 1 Packaging

This directory contains first-party branding assets, FreeDesktop/AppStream metadata, RPM spec files, and deterministic Python packaging scripts for **gitRUST** on Linux (`x86_64`).

## Layout

- `linux/gitrust.desktop` — FreeDesktop application entry (`StartupWMClass=gitrust`, `Icon=gitrust`).
- `linux/io.github.enthonyaraujo.gitrust.metainfo.xml` — AppStream 1.0 component metadata validated with `appstreamcli validate --pedantic --no-net`.
- `linux/icons/hicolor/` — Vector SVG mark (`scalable/apps/gitrust.svg`) and rendered PNG icons (`16x16` through `512x512`).
- `linux/gitrust.spec` — Reproducible Fedora/RHEL RPM package specification (`Requires: git-core >= 2.45.0`).
- `scripts/collect_notices.py` — Collects and verifies verbatim redistribution notices (`MIT`, `Apache-2.0`, `ring`, Adobe `OFL-1.1`, `epaint_default_fonts`, and resolved crate inventory) from the locked Cargo graph.
- `scripts/generate_sbom.py` — Generates a deterministic SPDX 2.3 JSON SBOM from `cargo metadata --locked` and the compiled binary's SHA-256.
- `scripts/package_linux.py` — Assembles reproducible `.tar.gz`, `.deb`, `.rpm`, and optional `.AppImage` packages plus `SHA256SUMS`, enforcing the `<= 30,000,000`-byte executable budget.

## Reproducible Assembly

Set `SOURCE_DATE_EPOCH` to a fixed Unix timestamp (for example, `git log -1 --format=%ct`) to produce bit-for-bit identical archives and checksums across repeated runs:

```bash
cargo build --locked --workspace --release
SOURCE_DATE_EPOCH="$(git log -1 --format=%ct)" \
python3 packaging/scripts/package_linux.py \
  --binary target/release/gitrust \
  --output-dir dist/linux \
  --formats tarball deb rpm \
  --require-validators
```

To also produce a portable Type-2 AppImage, pass `--formats tarball deb rpm appimage --appimage-runtime /path/to/runtime-x86_64` with `squashfs-tools` (`mksquashfs`) installed.

## Metadata Validation

```bash
desktop-file-validate packaging/linux/gitrust.desktop
appstreamcli validate --pedantic --no-net packaging/linux/io.github.enthonyaraujo.gitrust.metainfo.xml
```

## Bundled Redistribution Notices

Every generated package (`.tar.gz`, `.deb`, `.rpm`, and `.AppImage`) includes:

- Project `LICENSE` (MIT) and `THIRD_PARTY_NOTICES.md`.
- Complete sorted third-party crate inventory and upstream `NOTICE` files (`THIRD_PARTY_CRATES.txt`).
- Canonical `APACHE-2.0.txt`.
- Adobe `SourceSans3-LICENSE.md` and `SourceCodePro-LICENSE.md` (SIL OFL 1.1).
- `epaint_default_fonts` notices (`Hack-Regular.txt`, `OFL.txt`, `UFL.txt`, `egui-icons.txt`, `emoji-icon-font-mit-license.txt`).
- `ring` notices (`LICENSE`, `LICENSE-BoringSSL`, `LICENSE-other-bits`, `third_party-fiat-LICENSE`).

## Uninstall & Per-User Data Cleanup

`gitRUST` provides a native `--purge-user-data` CLI flag that removes only verified `gitRUST`-owned configuration, local data, cache, Linux OAuth handler, and OS keychain/Secret Service credentials without touching user Git repositories:

- **Fedora / RHEL (`.rpm`):** `%preun` runs `gitrust --purge-user-data` automatically on full uninstall (`$1 == 0`) while preserving data across upgrades (`$1 >= 1`).
- **Ubuntu / Debian (`.deb`):** `postrm` removes verified `gitRUST` user directories and clears Secret Service entries (when `secret-tool` is available) on `apt purge gitrust`, preserving data on upgrades and plain `remove`. Users can also run `gitrust --purge-user-data` before removal.
- **Windows (Inno Setup):** the uninstaller prompts whether to remove local settings, data, and saved GitHub credentials via `gitrust.exe --purge-user-data` (or accepts `/PURGEUSERDATA` during silent uninstall).
- **macOS (`.app` / `.dmg`) and portable Linux builds (`.tar.gz`, `.AppImage`):** run `gitrust --purge-user-data` (for example `/Applications/gitRUST.app/Contents/MacOS/gitrust --purge-user-data`) before deleting the application bundle or binary.
