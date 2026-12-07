# Third-Party Notices and License Attributions

**gitRUST** is licensed under the [MIT License](LICENSE).

Compiled binaries of `gitRUST` link against permissive open-source Rust crates from [crates.io](https://crates.io/) and embed default UI typography provided by `epaint_default_fonts` (`egui` project). The UI also embeds Adobe Source Sans 3 and Source Code Pro. This file records the required redistribution notices and explicit license elections for dual-licensed dependencies.

---

## 1. Explicit License Elections for Multi-Licensed Crates

Where upstream crates offer a choice of licenses (`OR` expressions in SPDX), `gitRUST` elects the permissive, MIT-compatible option:

- **`self_cell` (`1.3.0`):** Published under `Apache-2.0 OR GPL-2.0-only`. `gitRUST` elects **`Apache-2.0`**.
- **`r-efi` (`6.0.0`, transitive target dependency):** Published under `MIT OR Apache-2.0 OR LGPL-2.1-or-later`. `gitRUST` elects **`MIT`**.
- **`process-wrap` (`10.0.2`) and Unix transitive `nix` (`0.31.4`):** The Stage 02 process supervisor elects MIT for `process-wrap` and uses `nix` under MIT. The synchronous features wrap Unix process groups and Windows Job Objects. The system Git executable is obtained separately from the host.
- **All `MIT OR Apache-2.0` / `Zlib OR Apache-2.0 OR MIT` / `Unlicense OR MIT` / `0BSD OR MIT OR Apache-2.0` crates:** Compatible under **`MIT`** (or `Apache-2.0` / `Zlib` / `BSD` permissive terms).

---

## 2. Embedded Font Assets (`epaint_default_fonts` `0.37.0`)

The existing `egui` / `epaint_default_fonts` fallback configuration (`(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0`) embeds the following four font files into the executable:

1. **`Ubuntu-Light.ttf`**
   - Copyright (c) 2010–2011 Canonical Ltd.
   - Licensed under the **Ubuntu Font Licence, Version 1.0** (`Ubuntu-font-1.0`).
2. **`NotoEmoji-Regular.ttf`**
   - Copyright (c) Google LLC.
   - Licensed under the **SIL Open Font License, Version 1.1** (`OFL-1.1`).
3. **`Hack-Regular.ttf`**
   - Copyright (c) 2018 Source Foundry Authors; Bitstream Vera Sans Mono Copyright (c) 2003 Bitstream, Inc.
   - Licensed under the **MIT License** and **Bitstream Vera License**.
4. **`emoji-icon-font.ttf`**
   - Licensed under the **MIT License**.

Full upstream font license texts are distributed in the `epaint_default_fonts` crate source archive (`crates/epaint_default_fonts/fonts/` in <https://github.com/emilk/egui>) and are automatically bundled into `/usr/share/licenses/gitrust/fonts/epaint_default_fonts/` (and `share/licenses/gitrust/fonts/epaint_default_fonts/` in portable archives) by [`packaging/scripts/collect_notices.py`](packaging/scripts/collect_notices.py) and [`.github/workflows/release.yml`](.github/workflows/release.yml).

---

## 3. Bundled Adobe Typeface Assets

The original upstream TTFs are embedded with `include_bytes!`. Redistribute the corresponding SIL Open Font License 1.1 notices with packaged binaries.

| Font | Upstream release | Copyright and license |
| --- | --- | --- |
| Source Sans 3, Regular and Semibold | [3.052R](https://github.com/adobe-fonts/source-sans/releases/tag/3.052R) | © 2010–2022 Adobe, Reserved Font Name “Source”. [OFL-1.1](crates/gitrust-ui/assets/SourceSans3-LICENSE.md) |
| Source Code Pro, Regular | [2.042R-u/1.062R-i/1.026R-vf](https://github.com/adobe-fonts/source-code-pro/releases/tag/2.042R-u%2F1.062R-i%2F1.026R-vf) | © 2023 Adobe, Reserved Font Name “Source”. [OFL-1.1](crates/gitrust-ui/assets/SourceCodePro-LICENSE.md) |

The UI icon paths and gitRUST product mark were authored for this project and are covered by the project MIT license.

## 4. Permissive Crate Ecosystem Summary

All external crates in the `Linux`, `Windows`, and `macOS` dependency graphs use OSI/FSF-recognized permissive licenses verified by [`deny.toml`](deny.toml):

- `MIT`
- `Apache-2.0` and `Apache-2.0 WITH LLVM-exception`
- `BSD-2-Clause` and `BSD-3-Clause`
- `ISC`
- `Zlib`
- `0BSD` and `Unlicense`
- `BSL-1.0` (Boost Software License 1.0)
- `Unicode-3.0` (Unicode License v3)
- `OFL-1.1` and `Ubuntu-font-1.0` (embedded default fonts)


## Stage 03 dependencies

- `rfd` 0.18.0 uses MIT for the native directory chooser.
- `notify` 9.0.0 uses CC0-1.0 for native filesystem events. The cargo-deny exception names this exact package and version. Other packages still use the existing global allowlist.
- `crossbeam-channel`, `directories`, `tempfile`, `url` and `rustix` use permissive license options. They supply event delivery, native directory paths, temporary staging, HTTPS URL parsing and atomic no-replace publication. Tempfile and rustix were already present in the lockfile. Directories 4.0.1 provides the required platform path API without the MPL-2.0 dependency introduced by later versions.
- The workspace MSRV remains Rust 1.97.1. Rfd and notify declare Rust 1.92 and 1.91 respectively.


## Stage 04 system executables

Local mutations add no Cargo dependencies or bundled assets. Git remains a separately installed system executable. On Linux, explicitly requested signing can invoke the installed GnuPG or OpenSSH executable. Neither executable nor any key is distributed with gitRUST.

## Remote operations

Stage 06 adds no Cargo dependencies. HTTPS and smart Git are supplied by the installed Git executable and its transport helper. SSH uses the installed OpenSSH client. Git's credential cache and an installed Git Secret Service helper are opt-in runtime tools. These programs are invoked from the system and are not redistributed with the application. Python 3, OpenSSL and the OpenSSH server are used only by the Linux loopback test fixtures.

## GitHub integration and native windowing additions

- `ureq` and its `rustls` stack (with `ring` `0.17.14`, `Apache-2.0 AND ISC` — whose `LICENSE`, `LICENSE-BoringSSL`, `LICENSE-other-bits`, and `third_party/fiat/LICENSE` notices are bundled in every release package under `ring/`) supply native HTTPS transport with `rustls-native-certs` for system trust roots.
- `serde` and `serde_json` decode wire and vault records; `base64`, `getrandom`, `sha2`, `subtle` (`BSD-3-Clause`), and `form_urlencoded` support OAuth/PKCE encoding and constant-time comparison.
- `sha2` also fingerprints Git config and HEAD files for Linux read validation without retaining their raw contents in the cache.
- `zeroize` (MIT OR Apache-2.0) clears credential buffers owned by gitRUST on drop. The package was already present in the lockfile through the TLS stack.
- `secret-service` supplies encrypted Linux desktop vault I/O (`gitrust-storage` also targets native Windows Credential Manager and macOS Keychain); `winit` (`Apache-2.0`, Linux `wayland-csd-adwaita`) supplies client-side Wayland decoration fallback; `image` supplies bounded PNG avatar and embedded window-icon decoding.
- `trash` (`5.4.0`, `MIT`) and `urlencoding` (`2.1.3`, `MIT`) provide cross-platform OS Trash / Recycle Bin integration for safe untracked file discard (FreeDesktop.org Trash on Linux, Finder Trash on macOS, Recycle Bin on Windows).

## Linux Tier 1 packaging and redistribution bundle

- [`packaging/scripts/collect_notices.py`](packaging/scripts/collect_notices.py) bundles `LICENSE`, `THIRD_PARTY_NOTICES.md`, `THIRD_PARTY_CRATES.txt` (sorted resolved crate inventory and upstream `NOTICE` files), `licenses/APACHE-2.0.txt`, Adobe `SourceSans3-LICENSE.md` and `SourceCodePro-LICENSE.md`, `epaint_default_fonts` font licenses (`Hack-Regular.txt`, `OFL.txt`, `UFL.txt`, `egui-icons.txt`, `emoji-icon-font-mit-license.txt`), and `ring` notices into every `.deb`, `.rpm`, `.tar.gz`, and `.AppImage` artifact.
- The optional portable `.AppImage` distribution prepends the pinned `AppImage/type2-runtime` `20251108` (`runtime-x86_64`, MIT License, verified by SHA-256) to a reproducible SquashFS image of the staged `gitrust` AppDir. The `.deb`, `.rpm`, and `.tar.gz` distributions do not include the AppImage runtime.
