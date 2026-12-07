# Official `v1.0.0` Release Readiness Checklist

**Target Version:** `v1.0.0` (keep `Cargo.toml` at `0.1.0-alpha.0` until **every** mandatory gate below passes with verifiable evidence)  
**Primary Supported Platform (Tier 1):** Linux (`x86_64` — Fedora, Ubuntu, and compatible distributions; Wayland and XWayland)  
**Cross-Platform Posture:** Stage 08 requires automatic CI on Linux, Windows, and macOS. Official Windows and macOS desktop support requires native graphical and functional QA.
**Traceability:** Every gate links to [`docs/audits/TRACEABILITY_MATRIX.md`](audits/TRACEABILITY_MATRIX.md).

---

## 1. Functional Completeness (Zero Open P0 / P1 Items)

- [ ] **All 20 P0 blockers closed (`P0-01`..`P0-20`):**
  - [x] `P0-01`: Rebase and `Pull(Rebase)` succeed in repositories containing ignored files (`target/`, `node_modules/`, etc.). *(Wave 1: `92f6862`)*
  - [x] `P0-02`: `.git/config` allowlist safely opens real-world repositories (benign keys allowed, arbitrary execution blocked with exact key diagnostic) and fails closed to prevent corruption on unsupported features. *(Wave 1: `498f55a`)*
  - [x] `P0-03`: Complete Stash lifecycle (`push` with custom message, `list`/diff, `apply`, `pop`, confirmed `drop`). *(Wave 1: `c92167d`)*
  - `P0-04`: The commit composer no longer exposes Undo, per maintainer direction. The engine transaction and its Wave 1 tests remain in the codebase (`5ff9130`).
  - [x] `P0-05`: Safe Discard to OS Trash (with explicit permanent fallback), Windows untracked discard, atomic worktree/index handling. *(Wave 1: `22a8d98`)*
  - [x] `P0-06`: OID-pinned `Push --force-with-lease` + toolbar promotion for `Pull (↓ N)` and diverged states. *(Wave 1: `955a67e`)*
  - [x] `P0-07`: Guided conflict resolution (`Use Ours` / `Use Theirs` incl. modify/delete, marker counts, `Open in Editor`, progress). *(Wave 1: `1759fa9`)*
  - [x] `P0-08`: On-disk recovery of interrupted `MERGE_HEAD`, `rebase-merge`, `CHERRY_PICK_HEAD`, `REVERT_HEAD` across restarts and external CLI runs. *(Wave 1: `0c24dc7`)*
  - [x] `P0-09`: GPG and SSH commit signing with portable binary discovery and scoped agent/pinentry environment forwarding. *(Wave 1: `af99971`)*
  - [x] `P0-10`: Persistent Git author identity (`user.name`/`user.email` global/local) and `init.defaultBranch` via safe non-executing config reader/writer.
  - [x] `P0-11`: Multi-tab Settings + cross-platform configurable external Editors & Terminals (including `ptyxis`, `alacritty`, `kitty`, `ghostty`, VS Code, Codium, Zed, JetBrains, Flatpak, custom path/args) and accurate Clean Workspace landing.
  - [x] `P0-12`: Native context menus (Changes, History, Diff, Repos) and `Up`/`Down`/`Home`/`End`/`Space` keyboard navigation on real lists.
  - [x] `P0-13`: Standardized destructive modals (Cancel focused, `danger` confirm style) + all Wave 2 security fixes (`SEC-04`, `SEC-06`, `SEC-07`, `SEC-09`, `SEC-10`, `SEC-11`, `SEC-13`, `SEC-14`, `SEC-16`). *(T2.2–T2.4 Linux gates)*
  - [ ] `P0-14`: Secretless **GitHub App Device Flow** (primary) + **PAT** (advanced), native OS vaults (Linux/Windows/macOS), clear local-disconnect vs. expiration vs. guided remote revocation (`SEC-05`), and real disposable-account E2E verification.
  - T5.1 implements primary Device Flow, advanced PAT and native vault adapters. The release gate still requires a live disposable GitHub account and native Windows/macOS vault sessions. See [GitHub App sign-in](GITHUB_APP_SETUP.md).
  - [ ] `P0-15`: Cross-platform HTTPS credential helper & OpenSSH discovery, interactive SSH TOFU host-key confirmation (`known_hosts`), controlled passphrase handling.
  - T5.2 adds platform helper discovery and bounded native OpenSSH prompts. Linux loopback covers trust, rejection, changed keys and encrypted identities. Verify native Windows and macOS transport and helpers before release.
  - [x] `P0-16`: Cross-platform portability fixes (`NUL`, portable Git editor policy, cross-OS remote/rebase tests) and automatic 3-OS CI (`ubuntu-latest`, `windows-latest`, `macos-latest`) green. *(Hosted CI run `47835997885` passed all 6 jobs on Wave 7 commit `0a677cc`, including `cargo-deny` after remediating `RUSTSEC-2026-0650`)*
  - [x] `P0-17`: Critical performance fixes (`PERF-01`, `PERF-02`, `PERF-03`, `PERF-05`, `PERF-06`, `PERF-11`) and Linux release executable `<= 30 MB`. *(Waves 1–2; re-verified in Wave 7: `26.81 MB` Fedora 45 / `26.79 MB` Ubuntu 24.04)*
  - [x] `P0-18`: Linux Tier 1 branding, packaging (`.desktop`, AppStream, icons, `.deb`, `.rpm`, `.tar.gz`, `.AppImage`), `release.yml` (reproducible `SHA256SUMS` + SPDX 2.3 SBOM + full license notices). *(Wave 7: verified with `desktop-file-validate`, `appstreamcli validate --pedantic --no-net`, double-build `SHA256SUMS` parity, `ubuntu:26.04` `.deb` and `fedora:44` `.rpm` install/upgrade/uninstall, and AppImage Wayland/XWayland smoke tests)*
  - [ ] `P0-19`: All repository documentation synchronized with actual behavior and free of stale alpha/stage claims. *(Wave 7 synchronized active docs; final `1.0.0` docs freeze occurs alongside the post-Stage D version bump)*
  - [x] `P0-20`: Yanked `sha2 v0.11.2` remediated (`SEC-17`) and `cargo deny --locked check` passing 4/4. *(Wave 1: `90dd02e`)*
- [ ] **All 24 P1 essentials closed (`P1-01`..`P1-24`):**
  - [x] `P1-01`: Cherry-pick and Revert from the History context menu, including first-parent merges and guided conflict recovery. *(T3.1 Linux workspace gate, headless History menu test, and Wayland/XWayland smoke tests)*
  - [x] `P1-02`: Tag badges in History, lightweight and annotated creation, confirmed local deletion, and tag-only fetch/push without forcing divergent tags. *(T3.1 Linux workspace gate, headless UI, and HTTPS loopback tests)*
  - [x] `P1-03`: Confirmed force deletion, lease-protected remote branch deletion, detached HEAD checkout, and guided `Stash & Switch` with stash retention on failure. *(T3.2 Git, HTTPS loopback, and headless UI tests)*
  - [x] `P1-04`: Ahead/Behind counts and the first 100 commits per side, on-demand patches between branch tips, and reviewed remote-tracking merges with an isolated `merge-tree` preview. *(T3.2 Git and headless UI tests)*
  - [x] `P1-05` and `P1-06`: Safe root ignore editing, untracked-file context actions, optional templates and initial commit, and nested destination detection. *(T3.3)*
  - [x] `P1-07` through `P1-09`: Whitespace and context controls, in-diff search, visible bidi controls, WCAG AA Rust syntax highlighting, binary details, and four image comparison modes. *(T3.4 Linux workspace gate and Wayland/XWayland smoke tests)*
  - [x] `P1-10` through `P1-12`: Reviewed partial worktree discard, synchronized selection, commit composer controls, and repository-wide History search. *(T3.5 disposable Git, coordinator, and headless UI tests)*
  - [x] `P1-13`: GitHub organizations, branch picker pull requests and CI, contextual links and confirmed external CI links. *(T5.3 Linux gates)*
  - [x] `P1-14` and `P1-20`: Remote recovery, explicit session-scoped ownership approval, and opt-in focused-window auto-fetch. *(T5.4 Linux gates)*
  - [x] T5.5: Filter and select GitHub repositories from the clone dialog. Keep manual HTTPS and SSH in the URL tab. Headless states and GitHub catalog scope are validated, and live public HTTPS and loopback SSH clones passed.
  - [ ] Verify a private repository clone from the picker with an authorized disposable GitHub account.
  - [x] `P1-15` through `P1-18`: Toasts, single-instance focus on Linux, file reveal, layout persistence, repository state isolation, accessibility controls, translation fixes, and large-list performance. *(T4.4)*
  - [x] `P1-21`: Automated regression coverage across all six crates. The audit records the cases added in T6.2. The hosted three-OS result is tracked below.
  - [x] `P1-22`: Safe detection & read-only status reporting for **Git LFS** and **Submodules** (preventing corruption; full support scheduled for `v1.1`). *(Wave 1: `498f55a`)*
  - [x] `P1-23`: Pre-commit and pre-push warning for Git blobs over 100 MiB, with explicit approval required to proceed. *(T3.3)*
  - [x] `P1-24`: Explicit user notice when **existing local Git hooks** are skipped for security reasons. *(Wave 1: `498f55a`)*

---

## 2. Automated Quality, MSRV & Supply-Chain Gates

- [x] `cargo fmt --all -- --check` exits `0`.
- [x] `cargo check --locked --workspace --all-targets` exits `0`.
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings` exits `0`.
- [x] `cargo test --locked --workspace` passes `100%` with zero regressions.
- [x] `cargo build --locked --workspace --release` succeeds cleanly.
- [x] `cargo deny --locked check` passes 4/4 (`advisories ok, bans ok, licenses ok, sources ok`). *(Verified in hosted CI run `47835997885` on `0a677cc` after upgrading `serde_json` to `1.0.157` for `RUSTSEC-2026-0650`)*
- [x] MSRV `1.97.1` check + tests pass locally and in CI (`msrv` job, run `47835997885`).
- [x] Automatic 3-OS CI (`ubuntu-latest`, `windows-latest`, `macos-latest`) passes 100% (run `47835997885` on `0a677cc`; re-confirm on final `1.0.0` version-bump commit).

---

## 3. Security, Reliability & Data-Safety Gates

- [x] `unsafe_code = "forbid"` intact at workspace root; zero shell invocations; zero embedded secrets in source or compiled binaries. *(Verified on Wave 7 release binary `target/release/gitrust`)*
- [x] Zero unresolved Critical or High vulnerabilities (`SEC-01`..`SEC-17` verified closed or accepted residual risk explicitly documented for `SEC-05`).
- [x] Zero known data-loss bugs (OS Trash discard, atomic worktree/index writes, CAS OID checks, fail-closed unsupported-repo guards).
- [x] Mandatory automated security regression categories verified on Linux (T6.2):
  - [x] Security cache invalidation (`PERF-01`). T2.1 tests cover external config edits, symlink replacements, and concurrent readers on Linux.
  - [x] External index changes, commit, checkout, and move while the workspace is active (coordinator fixture).
  - [x] Exclusive `common_dir` write scheduling for real linked worktrees. Independent repositories remain eligible.
  - [x] Unix symlink and hardlink rejection for repository control metadata, the root ignore file, untracked discard, and profile files. Windows reparse-point guards compile for the Windows target.
  - [x] Interrupted operations recovery (simulated restart & external CLI mid-merge/rebase/cherry-pick/revert). *(Wave 1: `0c24dc7`)*
- T2.3 passed the Linux gate with stale-form, scoped HTTPS authentication, empty CA store, private profile, SSH entrypoint, scheduler poison, and PATH shim regression coverage. Both Linux display smoke tests passed.
- [x] `P1-19` and `SEC-15` covered by a child-process panic fixture and the 2 MiB log rotation test (T2.4).
- [ ] Disposable GitHub account E2E verified (personal, private, and organization repositories; Device Flow + PAT; token refresh; expiration; local disconnect + remote revocation guidance).

---

## 4. Performance & Real Graphical Session Gates (Stage D)

- T2.1 passed the full Linux Cargo gate, `cargo-deny`, and Wayland and XWayland smoke tests. Same-host `engine_status_100000` p50 improved from 67.910 ms to 62.850 ms. The historical comparison and final release profile measurement remain scheduled for T2.5.
- T2.2 passed the full Linux Cargo gate, `cargo-deny`, and Wayland and XWayland smoke tests. Coordinator regression tests cover completion channel backpressure, the 64-entry trust cache, non-blocking folder reveal, and GitHub and folder worker failure recovery.
- T2.4 passed the Linux gate and both display smoke tests. Headless tests confirmed the 24-hour fetch repaint cutoff and reduced motion. The empty workspace used zero CPU ticks in one settled 10-second Wayland sample.
- T2.5 measured the optimized Linux executable at **25,658,448 bytes**. The final engine benchmark met the 100 ms p50 target for 100,000 files. Its absolute p50 exceeded the historical result in a run where the native Git control also slowed. See the [Wave 2 follow-up measurements](audits/PERFORMANCE_AUDIT.md#6-wave-2-follow-up-measurements-2026-12-04).

- T3.4 measured 0.061 ms p95 in `profile_virtualized_views` with 100,000 Rust diff lines and syntax highlighting enabled.

- T4.4 release list profiling measured p95 of 0.060 ms for 1,024 branches, 0.054 ms for 512 GitHub checks, and 0.019 ms for 1,024 discard-review files. The 100,000-line highlighted Rust diff measured 0.067 ms p95.

- [x] **Tier A (Headless):** `cargo bench --locked -p gitrust-git --bench engine` (`engine_status_100000 = 57.346 ms` p50 `<= 100 ms`, `-5.5%` vs. `2026-12-02` baseline) and `profile_virtualized_views` (`0.065 ms` p95 `<= 1.0 ms` at 100k lines with syntax highlighting enabled). *(Wave 7, `2026-12-07`)*
- [ ] **Tier B (Isolated Virtual Monitor, Wayland & XWayland):**
  - [x] Warm startup `<= 500 ms` (hard cap `<= 1.0 s`): measured `139.91 ms` (Wayland) and `156.48 ms` (XWayland) median (`N = 5`). *(Wave 7, `2026-12-07`)*
  - [x] Settled 60s idle CPU `< 1.0%`: measured `0.0167%` (Wayland) and `0.0000%` (XWayland) on both empty workspace and 10k-file/3k-commit open repository; post-fetch `Duration::MAX` cutoff after 24h verified headlessly in Wave 2. *(Wave 7, `2026-12-07`)*
  - [x] Settled idle `USS <= 100 MB`: measured `63.02 MB` / `35.29 MB` empty and `81.67 MB` / `83.84 MB` on 10k-file/3k-commit open repository. *(Wave 7, `2026-12-07`)*
  - [x] Symmetric open-repository comparison (`gitRUST` vs. `GitHub Desktop` `3.4.13-linux1` opening the same disposable 10k-file / 3k-commit repository) recorded in [`docs/audits/PERFORMANCE_AUDIT.md`](audits/PERFORMANCE_AUDIT.md#7-stage-d-wave-7-measurements-2026-12-07) (`83.84 MB` vs `282.94 MB` USS, `97.46 MB` vs `420.68 MB` PSS, `1` vs `12` processes).
  - [ ] 60-minute soak test: `< 5 MB` `USS` drift, stable thread and file-descriptor counts. *(Abbreviated 15-minute run on `0a677cc` measured `-0.36 MB` USS drift, `17` threads, `71` FDs before stopping early at maintainer request; full 60-minute run pending)*
- [ ] **Tier C (Real Physical Desktop Sessions — Linux Tier 1):**
  - [ ] Interactive validation on real **Fedora** desktop session (GNOME Wayland and XWayland — Fedora 45 Wayland/XWayland HiDPI `100%`–`200%` framebuffer captures, IME views, live public HTTPS clone, portal/editor/terminal checks, and AppImage smoke passed; interactive human walkthrough pending).
  - [ ] Interactive validation on real **Ubuntu** desktop session (GNOME Wayland and XWayland — installed `ubuntu:26.04` `.deb` passed graphical Wayland and XWayland smoke on an isolated virtual monitor; physical bare-metal Ubuntu session pending).
  - [ ] Verified responsiveness during real `clone`, `fetch`, `pull`, and `push` (UI remains interactive, Cancel works).
  - [ ] Verified Wayland IME composition, HiDPI fractional scaling (`125%`, `150%`, `200%`), native file picker portal, external editor/terminal launch, and AccessKit/Orca checks.
- [x] **Release Binary Size:** Distributed release executable `<= 30 MB` (`26,805,992` bytes Fedora 45; `26,792,024` bytes `ubuntu:24.04` glibc-2.39 candidate).

---

## 5. Packaging, Licensing & Official Release Cut (Final Step Only)

- [x] Linux desktop metadata validated (`desktop-file-validate`, `appstreamcli validate --pedantic --no-net`), application icon embedded via `.with_icon(...)` and packaged.
- [x] Clean **install**, **launch**, **upgrade**, and **uninstall** verified on Fedora 44 (`.rpm`) and Ubuntu 26.04 (`.deb`) containers plus portable Linux `.tar.gz` and `.AppImage` (`APPIMAGE_EXTRACT_AND_RUN=1` Wayland + XWayland smoke).
- [x] Complete third-party redistribution notices bundled with every binary package (`MIT`, `Apache-2.0`, `ring`, Adobe `OFL-1.1`, and `epaint_default_fonts` notices under `/usr/share/licenses/gitrust/`).
- [x] Reproducible `.github/workflows/release.yml` generating `SHA256SUMS` and SPDX 2.3 JSON SBOM (verified bit-for-bit identical across repeated runs in `ubuntu:24.04`).
- [x] Known limitations honestly documented (Linux Tier 1 official support; Windows/macOS compiled & tested in CI pending physical graphical QA; upstream Mesa Intel ANV + XWayland `WGPU_BACKEND=gl` workaround; `v1.1` P2 roadmap items).
- [ ] **Only after every checkbox above is verified:** bump workspace version in `Cargo.toml` from `0.1.0-alpha.0` to `1.0.0`, finalize `CHANGELOG.md`, and request explicit maintainer authorization before merging to `main` or tagging `v1.0.0`.
