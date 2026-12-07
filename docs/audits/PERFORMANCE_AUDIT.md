# Comparative Performance Audit — gitRUST vs. GitHub Desktop

**Audit Baseline Date:** 2026-12-02 (immutable historical baseline preserved for regression comparison)  
**Audited `gitRUST` Build:** `HEAD` `2532a04` (`cargo build --locked --workspace --release`, `rustc 1.99.1`, `git 2.56.1`)  
**Comparative Reference Build:** `GitHub Desktop` Flatpak `io.github.shiftey.Desktop` `3.4.13-linux1` (Electron, installed on the same host)  
**Reference Host:**
- **OS / Kernel:** Fedora Linux 45 (Workstation Edition), Kernel `7.3.6-300.fc45.x86_64`
- **CPU / RAM:** Intel Core i5-13420H (12 logical threads), `15 GiB` RAM
- **GPUs:** Intel Raptor Lake-P UHD Graphics (default via `PowerPreference::LowPower`) + NVIDIA GeForce RTX 3050 6GB Laptop GPU

> **Strict Evidence Discipline:** Section 2 reports **only empirically measured numbers** collected on `2026-12-02` (plus referenced historical Stage 00–04 baselines from [`docs/PERFORMANCE.md`](../PERFORMANCE.md)). Unmeasured scenarios and Stage D validation protocols are segregated in Section 3. Historical audit baselines in `docs/PERFORMANCE.md` and this document must be preserved intact as future measurements are appended.

---

## 1. Standardized Three-Tier Measurement Methodology

To eliminate ambiguity between microbenchmarks, virtualized compositors, and physical desktop runs, `gitRUST` classifies performance verification into three distinct tiers:

| Tier | Environment | What It Measures | What It Cannot Prove Alone |
| --- | --- | --- | --- |
| **Tier A — Headless Benchmarks** | In-process Rust harnesses (`cargo bench -p gitrust-git --bench engine`, `profile_virtualized_views`) with no compositor | Git subprocess/parser latency, worker throughput, CPU layout & tessellation time per frame | GPU driver overhead, compositor VSync/swapchain latency, real desktop RAM/CPU |
| **Tier B — Isolated Virtual-Monitor Benchmarks** | Private `gnome-shell --headless --wayland --virtual-monitor 1200x800@60` with ephemeral `XDG_*` / `--user-data-dir` (no interference with physical display or user profiles) | Reproducible process-tree memory (`VmRSS`, `PSS`, `USS`, `RssAnon`), process/thread counts, settled idle CPU, warm startup latency across Wayland and XWayland | Real physical display presentation timing, hardware monitor fractional scaling, multi-monitor/IME interaction |
| **Tier C — Real Graphical Desktop Session Tests** | Unlocked physical Fedora and Ubuntu desktop sessions (GNOME Wayland + XWayland, KDE Plasma Wayland where available) | Real interactive responsiveness, VSync/scrolling smoothness, Wayland IME, file-dialog portals, real-display HiDPI scaling, live network transfer responsiveness | Requires human/AT-SPI session orchestration; higher environmental variance |

### Equivalence Rules for Head-to-Head Comparisons (`gitRUST` vs. `GitHub Desktop`)
1. **Process-Tree Accounting:** Memory (`VmRSS`, `PSS`, `USS = Private_Clean + Private_Dirty`, `RssAnon`) and CPU ticks (`/proc/<pid>/stat`) are summed across the **entire live process tree** (1 native process for `gitRUST` vs. all Electron main, zygote, GPU, utility, and renderer processes for `GitHub Desktop`).
2. **Display & Profile Equivalence:** Both applications run against the same display server protocol (e.g., XWayland vs. XWayland in Tier B; Wayland vs. XWayland documented explicitly when one client cannot initialize native Wayland cleanly) with clean ephemeral configuration directories.
3. **Startup Equivalence Caveat (Recorded Honestly):** In the `2026-12-02` baseline below, `gitRUST` reports exact `Initialized gitRUST desktop window` timing (`window + wgpu adapter ready`), whereas `GitHub Desktop` Flatpak was timed to `--type=renderer` process creation (strictly **earlier** than first React paint — making the measured `7.7×` ratio a conservative lower bound). Stage D will add an equivalent **first-interactive-window / open-disposable-repository** timing protocol for both applications.
4. **Functional State Equivalence:** Empty-workspace idle comparisons are recorded separately from open-repository comparisons (same disposable synthetic repository: e.g., 10,000 tracked files, 100 modified files, 3,000 commits).

---

## 2. Empirically Measured Baseline (`2026-12-02`, `HEAD` `2532a04`)

### 2.1 Tier B — Isolated Virtual-Monitor Comparison (`1200×800@60`, Empty Workspace)

Measured after startup settling (`5 s` for `gitRUST`, `10 s` for `GitHub Desktop`) across a `20.00 s` idle observation window. Memory values use SI MB (`1,000 KiB = 1 MB`) from `/proc/<pid>/status` and `/proc/<pid>/smaps_rollup`.

| Metric | `gitRUST` (Wayland + Vulkan) | `gitRUST` (XWayland + Vulkan) | `gitRUST` 100k-line Diff (Wayland) | `GitHub Desktop` `3.4.13-linux1` (XWayland Electron) | Ratio (`GHD / gitRUST` XWayland) |
| --- | ---: | ---: | ---: | ---: | ---: |
| **On-Disk Footprint** | `38.23 MB` *(unstripped; `28.45 MB` code+data)* | `38.23 MB` | `38.23 MB` | `457.70 MB` *(app only; excludes Freedesktop runtime)* | **12.0× larger** |
| **Warm Startup Latency** | **`156.53 ms`** median *(141.03–164.86, N=5)* | **`139.06 ms`** median *(128.45–149.73, N=5)* | — | **`1,067.08 ms`** *(to `--type=renderer` spawn, pre-paint)* | **>= 7.7× slower** |
| **Smoke Lifecycle (init + 250ms settle + close)** | `451.47 ms` median *(418.00–469.82, N=5)* | `439.55 ms` median *(414.80–448.41, N=5)* | — | N/A | — |
| **Active Processes (Idle)** | **`1`** | **`1`** | **`1`** | **`6`** *(main, 2× zygote, gpu, network, renderer)* | **6.0× more** |
| **Active Threads (Idle)** | **`17`** | **`18`** | **`12`** | **`95`** | **5.3× more** |
| **Idle `VmRSS` (Process Tree)** | `159.61 MB` | `161.38 MB` | `159.42 MB` | `729.75 MB` | **4.5× higher** |
| **Idle `PSS` (Process Tree)** | **`83.58 MB`** | **`83.44 MB`** | **`83.51 MB`** | **`431.40 MB`** | **5.2× higher** |
| **Idle `USS` (Unique Private RAM)** | **`67.10 MB`** | **`65.96 MB`** | **`67.04 MB`** | **`317.04 MB`** | **4.8× higher** |
| **Idle `RssAnon` (Heap + Stack)** | **`36.41 MB`** | **`36.20 MB`** | **`36.48 MB`** | **`215.61 MB`** | **6.0× higher** |
| **20s Idle `USS` Drift** | `0.00 MB` *(byte-identical)* | `0.00 MB` *(byte-identical)* | `0.00 MB` *(byte-identical)* | `-1.62 MB` *(V8 GC)* | Zero drift |
| **20s Settled Idle CPU** | **`0.05%`** (`1` tick) | **`0.00%`** (`0` ticks) | **`0.00%`** (`0` ticks) | **`0.10%`** (`2` ticks) | Both `< 1%` |
| **Unsolicited Startup Network Pings** | **`0`** | **`0`** | **`0`** | **`>= 1`** *(`sendOptInStatusPing` observed in log)* | Privacy advantage |

**`GitHub Desktop` per-process breakdown at end of 20s idle window (`6` processes, `95` threads):**
- `--type=renderer` (23 threads): `244.92 MB` RSS / `179.85 MB` PSS / `149.94 MB` USS
- Main process (37 threads): `170.31 MB` RSS / `94.87 MB` PSS / `61.64 MB` USS
- `--type=gpu-process` (23 threads): `131.39 MB` RSS / `96.89 MB` PSS / `82.08 MB` USS
- `NetworkService` utility (10 threads): `76.26 MB` RSS / `28.30 MB` PSS / `13.32 MB` USS
- `2× --type=zygote` (2 threads): `106.88 MB` RSS / `31.50 MB` PSS / `10.06 MB` USS

### 2.2 Tier A — Headless Git Engine Benchmark (`cargo bench --locked -p gitrust-git --bench engine`)

Measured on `2026-12-02` (`git 2.56.1`, 2 warmups + 21 timed samples per case, ephemeral temp fixtures):

| Case | Units | min (ms) | p50 (ms) | p95 (ms) | p99 (ms) | max (ms) | Throughput @ p50 | Harness RSS (KiB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `cli_version` | 1 | 1.070 | 1.251 | 1.332 | 1.375 | 1.375 | 799.3/s | 3,484 |
| `engine_version_validation` | 1 | 1.070 | 1.181 | 1.296 | 1.321 | 1.321 | 846.4/s | 3,532 |
| `cli_status_100` | 1 | 2.057 | **2.744** | 3.135 | 3.374 | 3.374 | 364.5/s | 3,604 |
| `engine_status_100` | 1 | 4.883 | **5.840** | 6.673 | 7.088 | 7.088 | 171.2/s | 3,768 |
| `parser_porcelain_100` | 100 | 0.084 | 0.088 | 0.100 | 0.115 | 0.115 | 1.14M/s | 3,852 |
| `cli_status_1000` | 1 | 7.351 | **8.969** | 10.609 | 11.015 | 11.015 | 111.5/s | 3,864 |
| `engine_status_1000` | 1 | 11.320 | **12.934** | 15.935 | 16.301 | 16.301 | 77.3/s | 3,868 |
| `parser_porcelain_1000` | 1,000 | 0.567 | 0.902 | 1.382 | 1.421 | 1.421 | 1.11M/s | 4,076 |
| `cli_status_10000` | 1 | 26.964 | **28.849** | 35.229 | 37.711 | 37.711 | 34.7/s | 3,952 |
| `engine_status_10000` | 1 | 31.792 | **34.374** | 37.780 | 39.413 | 39.413 | 29.1/s | 4,004 |
| `parser_porcelain_10000` | 10,000 | 4.589 | 4.616 | 4.728 | 5.461 | 5.461 | 2.17M/s | 8,260 |
| `cli_status_100000` | 1 | 42.853 | **48.500** | 59.796 | 64.150 | 64.150 | 20.6/s | 6,968 |
| `engine_status_100000` | 1 | 48.762 | **60.713** | 73.686 | 74.368 | 74.368 | 16.5/s | 7,776 |
| `parser_porcelain_100000` | 100,000 | 46.985 | 47.189 | 47.347 | 47.362 | 47.362 | 2.12M/s | 55,812 |
| `cli_diff_100000_lines` | 1 | 20.314 | **20.895** | 29.718 | 31.708 | 31.708 | 47.9/s | 42,832 |
| `engine_diff_100000_lines` | 1 | 29.866 | **35.502** | 40.635 | 41.177 | 41.177 | 28.2/s | 71,556 |
| `parser_diff_100000_lines` | 100,000 | 4.721 | **4.765** | 4.834 | 4.850 | 4.850 | **20.99M/s** | 71,556 |
| `cli_history_3000_page_50` | 1 | 8.686 | **11.217** | 12.802 | 13.426 | 13.426 | 89.2/s | 71,556 |
| `engine_history_3000_page_50` | 1 | 15.539 | **21.960** | 31.655 | 35.464 | 35.464 | 45.5/s | 71,588 |
| `engine_status_batch_workers_1` | 32 | 135.292 | **149.149** | 157.159 | 168.278 | 168.278 | 214.6/s | 71,704 |
| `engine_status_batch_workers_2` | 32 | 54.061 | **74.222** | 84.777 | 88.911 | 88.911 | 431.1/s | 71,800 |
| `engine_status_batch_workers_4` | 32 | 28.009 | **35.749** | 42.572 | 44.259 | 44.259 | 895.1/s | 72,284 |

### 2.3 Tier A — Headless Virtualized UI Benchmark (`profile_virtualized_views`, Release)

Measured on `2026-12-02` (`100` frames after `10` warmups at `640×400`, CPU layout & tessellation only):

| Fixture | Median (ms/frame) | p95 (ms/frame) | Share of 60 FPS Budget (16.67 ms) |
| --- | ---: | ---: | ---: |
| `100` list entries | `0.147 ms` | `0.161 ms` | `0.88%` |
| `1,000` list entries | `0.071 ms` | `0.075 ms` | `0.43%` |
| `10,000` list entries | `0.070 ms` | `0.072 ms` | `0.42%` |
| `100,000` diff lines | **`0.096 ms`** | **`0.102 ms`** | **`0.58%`** |

### 2.4 Release Binary Anatomy (`HEAD` `2532a04`)
Measured via `stat` and `readelf -S target/release/gitrust` on `2026-12-02`:
- **Total unstripped size (default Cargo release profile):** `38,225,608` bytes (**`38.23 MB`** / `36.45 MiB`) — **exceeds the `<= 30 MB` target by `+8.23 MB`**.
- **Code + read-only data + data (`.rodata` + `.text` + `.data.rel.ro` + `.data`):** ~**`28.45 MB`** (`0x01b21490` bytes).
- **Unstripped `.symtab` + `.strtab`:** ~**`9.78 MB`** (`25.6%`).

### 2.5 Preserved Historical Baselines (`docs/PERFORMANCE.md`)
- Stage 00.1 (`26.74 MB`), Stage 01 (`28.62 MB`), Stage 01.1 (`28.55 MB`), Stage 01.2 (30×60s idle medians `0.0000%–0.0167%`, `USS 55.8–59.0 MB`), Stage 01.3/01.4 Wayland IME focused-input fix (`0.53%–0.70%` vs `30.63%` before), and Stage 03/03.1 real-repo measurements (`<= 0.0167%` idle CPU, `USS 74.2 MB` Wayland / `88.2 MB` XWayland) remain preserved intact in [`docs/PERFORMANCE.md`](../PERFORMANCE.md).

---

## 3. Unmeasured Scenarios & Stage D Required Protocols

The following scenarios are **not yet empirically measured** and are mandatory gates for Stage D (`Wave 7`):

1. **Symmetric Open-Repository Comparison (Tier B & Tier C):** Measure both `gitRUST` and `GitHub Desktop` opening the **same disposable 10,000-file / 3,000-commit repository** (measuring repo-open latency, status-refresh latency, diff-render latency, peak RAM during operation, and settled idle RAM/CPU).
2. **Real Graphical Session Validation (Tier C):** Measure `gitRUST` on physical unlocked Fedora and Ubuntu sessions (Wayland and XWayland) across 60-second idle windows (both pre-fetch and post-fetch), focused input, scrolling large diffs with syntax highlighting enabled, and image diff rendering.
3. **Live Network Transfer Responsiveness (Tier C):** Measure UI responsiveness and memory stability during `clone`, `fetch`, `pull`, and `push` against disposable repositories.
4. **60-Minute Soak Test (Tier B/C):** Exercise repeated refreshes, workspace switches, diff views, modal openings, and external FS changes over 60 minutes; verify `< 5 MB` `USS` drift and stable thread/file-descriptor counts.
5. **Cold-Start & Hybrid GPU (`D3cold`) Verification:** Document cold-start behavior separately from warm-start medians; preserve documented `WGPU_BACKEND=gl` workaround for upstream Mesa Intel ANV + XWayland 2×.

---

## 4. Explicit Treatment of All 11 Performance Findings (`PERF-01` .. `PERF-11`)

Every performance optimization **must preserve all existing security invariants** (zero shell execution, untrusted-repo config allowlist, symlink/hardlink checks, strict TLS, bounded output/memory caps) and ship with dedicated regression tests (including security cache invalidation tests!).

| ID | Severity | Evidence (`file:line`) | Root Cause & Impact | Target Wave | Backlog ID | Security Invariants That Must Be Preserved | Required Verification & Tests |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **PERF-01** | **High** | `gitrust-git/src/repository.rs:229-329,481-511`, `engine.rs:561,664` | `Runner::prepare()` calls `trusted.preflight()` on **every** request (2× in `pull`/`provision`), recursively `lstat`-ing every file in `.git/objects/` & `.git/refs/` (unbounded count) + spawning 2 extra `git` subprocesses (`config`, `rev-parse`). Severe latency on repos with many loose objects/refs. | **Wave 2** | `P0-17` | Cache MUST invalidate immediately when `.git/config`, `HEAD`, `.git` dir stamp, or worktree root changes (`inode`, `mtime`, `ctime`, `size`), when any external edit or symlink swap occurs, and MUST run full validation on initial trust, repo mutations, and config writes. | Tests: (1) external `.git/config` tamper invalidates cache and rejects forbidden key; (2) symlink swap on `.git/config` or metadata dir fails closed; (3) concurrent read/write cache invalidation; (4) `cargo bench -p gitrust-git --bench engine` shows measurable p50 drop. |
| **PERF-02** | **High** | `gitrust-git/src/remote_ops.rs:934-943` | `rebase_start()` spawns 1 `git cat-file commit <id>` subprocess per commit in the range (O(N) subprocesses; hits 30s timeout on large rebases). | **Wave 1** | `P0-17` | Preserve exact commit signature detection and bounded output limits via single `git cat-file --batch` with `--end-of-options` / validated OIDs. | Tests: rebase signature check over 100+ commits in disposable repo completes well under timeout and still detects signed commits accurately. |
| **PERF-03** | **High** | `gitrust-app/src/workspaces.rs:240,251` | `Coordinator::publish` clones `service.view` and runs deep `previous != service.view` (`Arc::eq` does full element-by-element equality across up to 8,000 `HistoryRow`s and full diffs on every event). | **Wave 2** | `P0-17` | No security impact; ensure state transitions still wake UI accurately without dropping error/security notices. | Tests: unit test verifying `dirty`/`revision` publishes exactly on state change and stays silent (0 repaints) on no-op events. |
| **PERF-04** | **Medium-High** | `gitrust-git/src/write.rs:24,161-175,667-744` | Every staging/discard/commit copies the entire `.git/index` twice and hard-rejects `split-index` or indices `> 64 MiB`. | **Wave 2** | `P1-18` | Preserve exclusive `common_dir` write lock, atomic `index.lock` discipline, CAS OID checks, and bounded memory safety (no unbounded reads into RAM). | Tests: staging/commit on repo with `core.splitIndex=true` and large-index test fixture without double full-index copy regression. |
| **PERF-05** | **Medium** | `gitrust-ui/src/shell/remotes.rs:822`, `fetch.rs:57` | `last_fetch_text()` schedules `request_repaint_after(30s)` forever after first fetch (preventing `Duration::MAX` even when `age >= 86400s` static UTC); `Icon::SyncRotating` repaints at full display refresh rate (60–144 FPS). | **Wave 2** | `P0-17` | None. | Tests: headless UI test proving `Duration::MAX` after fetch timestamp `>= 24h`, adaptive intervals (`30s`/`60s`/`3600s`) below 24h, ~30 FPS cap during active fetch, and static icon under `reduce_motion`. |
| **PERF-06** | **Medium** | `gitrust-app/src/workspaces.rs:980-1017` | `reveal()` invokes `command.status()` synchronously on `gitrust-workspaces` Coordinator thread; `launch_desktop_tool`/`launch_browser` keep 1 blocked reaper thread per spawned external app. | **Wave 2** | `P0-17` | Preserve shell-free direct executable invocation, `--` option termination, and `browser_url_allowed` validation. | Tests: non-blocking `reveal()` dispatch test and thread-count stability verification across repeated tool launches. |
| **PERF-07** | **Medium** | `gitrust-ui/src/shell/{github.rs:599-613,922-932,1054-1071; navigation.rs:212-282,606-615; changes.rs:222-227,859-890; navigation/history.rs:560-570}` | Per-frame filtering/sorting/lowercasing in `GithubUi`; unvirtualized `branch_rows`, `github-checks`, `discard_dialog`; per-frame diff stat summation; `O(S×N)` selection retain. | **Wave 4** | `P1-18` | None. | Tests: headless frame-time benchmark with 1,000+ branches, 500+ checks, and 1,000+ changed files confirming bounded per-frame cost. |
| **PERF-08** | **Medium** | `gitrust-git/src/{engine.rs:147,506,909-922; mutation.rs:38-108}` | `TaskReport.processes` retains up to 32 MiB raw `stdout` alongside parsed models; `ChangePatch::display()` eagerly duplicates `raw`, `text`, `PatchLine.text`, and both `unified` & `split` vectors. | **Wave 2** | `P1-18` | Retain redaction of secrets in `TaskReport` metadata and preserve exact byte-CAS verification for partial staging/discard. | Tests: memory/unit test verifying `TaskReport` drops raw inspection stdout after parse and lazy split-row generation preserves exact unified/split parity. |
| **PERF-09** | **Medium** | `gitrust-git/src/{write.rs:66-80,129-141; navigation.rs:890-951}` | `review_discard()` runs O(K) full `git status` calls for K staged files; `commit_patch()` runs redundant `git diff --name-status`. | **Wave 2** | `P1-18` | Preserve fresh-status validation under write lock before mutating discard bytes. | Tests: instrument/verify single `git status` invocation during multi-file `review_discard` and accurate rename handling in `commit_patch`. |
| **PERF-10** | **Medium** | `gitrust-app/src/{workspaces.rs:168,190,192; workspace_github.rs:28,167-173}`, `persistence.rs:147-151` | Unbounded channels (`events`, `complete`), uncapped `local_repositories`/`trusted`, unpruned `GithubBindings` on `Forget`, uncapped `runtime.log`. | **Wave 2** | `P1-18`, `P1-19` | Enforces `AGENTS.md` §5 bounded channels and prevents local disk/memory exhaustion (`SEC-15`). | Tests: bounded-channel backpressure test, `Forget` cleanup test, LRU eviction test (`trusted`), and `<= 2 MiB` log rotation test. |
| **PERF-11** | **Medium** | `Cargo.toml` (missing `[profile.release]` tuning), `gitrust-ui/src/theme.rs:175` | Default release binary is `38.23 MB` (`+8.23 MB` over `30 MB` target) due to `9.78 MB` unstripped `.symtab`/`.strtab` and redundant `epaint_default_fonts`. | **Wave 2** (profile) + **Wave 7** (packaging) | `P0-17`, `P0-18` | Preserve `panic = "unwind"` for clean diagnostics/panic hook (`P1-19`) and full license compliance for retained fonts. | Verify `stat -c %s target/release/gitrust` `<= 30,000,000` bytes on `cargo build --locked --workspace --release` while preserving clean stack/diagnostic behavior in `release-debug`. |

---

## 5. `v1.0.0` Performance Acceptance Gates (Stage D)

| Metric | `v1.0.0` Target Gate | `2026-12-02` Baseline (`2532a04`) | Gate Status |
| --- | --- | --- | --- |
| Idle Private RAM (`USS`, Linux Tier B/C) | `<= 100 MB` (ideal `<= 80 MB`) | `66.0 – 67.1 MB` | PASS (baseline); re-verify Stage D |
| Idle CPU (`60s` settled, pre- and post-fetch) | `< 1.0%` (`Duration::MAX` >= 24h) | `0.00% – 0.05%` pre-fetch; `PERF-05` open | OPEN (`PERF-05`) |
| Warm Startup Latency (Linux Tier B/C) | `<= 500 ms` (hard cap `<= 1.0 s`) | `139 – 157 ms` | PASS (baseline); re-verify Stage D |
| `engine_status_100000` (Tier A) | `<= 100 ms` p50 | `60.71 ms` p50 | PASS; improve via `PERF-01` |
| Diff Render 100k lines w/ syntax highlight (Tier A) | `<= 1.0 ms` p95 (target `<= 0.5 ms`) | `0.102 ms` p95 (no syntax highlight yet) | Re-verify after `P1-08` |
| Distributed Release Binary Size | `<= 30 MB` | `38.23 MB` (unstripped) | FAIL — fix via `PERF-11` |
| 60-Minute Soak Test (`USS` drift, threads, FDs) | `< 5 MB` drift, stable threads/FDs | Not executed | PENDING (Stage D) |
| Real Physical Desktop Validation (Fedora/Ubuntu Wayland & XWayland) | Smooth interaction, zero UI-thread stalls | Partial historical stages only | PENDING (Stage D) |

## 6. Wave 2 Follow-up Measurements (2026-12-04)

The Linux x86_64 release executable fell from **38,721,984 bytes** before T2.5 to **25,658,448 bytes** after symbol stripping, thin LTO, and one codegen unit. The measured binary is below the 30,000,000-byte target. The `release-debug` profile inherits those optimizations and retains the symbol table and line information for profiling. Build the app for profiling with `cargo build --locked -p gitrust-app --profile release-debug`.

`cargo bench --locked -p gitrust-git --bench engine` used Git 2.56.1, two warmups and 21 measured samples on Linux x86_64 with 12 logical CPUs. The original baseline in Section 2 remains unchanged.

| Case | 2026-12-02 p50 (ms) | Wave 2 p50 (ms) |
| --- | ---: | ---: |
| `engine_status_100` | 5.840 | 4.565 |
| `engine_status_1000` | 12.934 | 8.661 |
| `engine_status_10000` | 34.374 | 31.644 |
| `engine_status_100000` | 60.713 | 72.624 |
| `cli_status_100000` | 48.500 | 78.700 |
| `engine_diff_100000_lines` | 35.502 | 33.103 |
| `engine_history_3000_page_50` | 21.960 | 22.206 |
| `engine_status_batch_workers_1` | 149.149 | 74.894 |
| `engine_status_batch_workers_2` | 74.222 | 37.579 |
| `engine_status_batch_workers_4` | 35.749 | 20.958 |

The 100,000-file case met its 100 ms target, but its absolute p50 was higher than the historical run. The native Git control also slowed in that run. The shorter status cases, large diff, and all three batch cases improved. The local smoke tests exercised Wayland and XWayland on the Intel Vulkan adapter. The Stage D physical-session and soak gates remain open.

---

## 7. Stage D Wave 7 Measurements (2026-12-07)

Measured on the same Fedora Linux 45 Workstation reference host (Intel Core i5-13420H, 12 logical CPUs, Intel RPL-P UHD Graphics via `PowerPreference::LowPower`, `rustc 1.99.1`, `git 2.56.1`) with the Wave 7 release build (`target/release/gitrust` with embedded 256×256 icon). The `2026-12-02` baseline in Section 2 and the Wave 2 record in Section 6 remain unchanged.

- **Distributed Release Binary Size (`<= 30,000,000` bytes target):**
  - Fedora 45 host release build: **`26,805,992` bytes** (`26.81 MB` / `25.56 MiB`) — **PASS**.
  - `ubuntu:24.04` (`glibc 2.39`) portable Linux Tier 1 release candidate build: **`26,792,024` bytes** (`26.79 MB` / `25.55 MiB`) — **PASS**.

### 7.1 Tier A — Headless Benchmarks (`cargo bench --locked -p gitrust-git --bench engine` & `gitrust-ui`)

| Case | `2026-12-02` p50 (ms) | Wave 7 p50 (ms) | Wave 7 p95 (ms) | Delta vs. `2026-12-02` |
| --- | ---: | ---: | ---: | ---: |
| `engine_status_100` | `5.840` | **`2.807`** | `3.275` | `-51.9%` |
| `engine_status_1000` | `12.934` | **`8.135`** | `10.405` | `-37.1%` |
| `engine_status_10000` | `34.374` | **`29.509`** | `41.902` | `-14.2%` |
| `engine_status_100000` | `60.713` | **`57.346`** | `70.551` | **`-5.5%`** *(target `<= 100 ms`)* |
| `engine_diff_100000_lines` | `35.502` | **`34.394`** | `49.836` | `-3.1%` |
| `engine_history_3000_page_50` | `21.960` | **`14.878`** | `36.613` | `-32.2%` |
| `engine_status_batch_workers_1` | `149.149` | **`53.504`** | `77.540` | `-64.1%` |
| `engine_status_batch_workers_2` | `74.222` | **`29.290`** | `38.118` | `-60.5%` |
| `engine_status_batch_workers_4` | `35.749` | **`19.569`** | `26.171` | `-45.3%` |

Virtualized release UI benchmarks (`cargo test --locked --release -p gitrust-ui -- --ignored --nocapture`):

| Fixture | Median (ms/frame) | p95 (ms/frame) | Gate (`<= 1.0 ms` p95) |
| --- | ---: | ---: | --- |
| `100` list entries | `0.064 ms` | `0.071 ms` | PASS |
| `1,000` list entries | `0.062 ms` | `0.072 ms` | PASS |
| `10,000` list entries | `0.062 ms` | `0.065 ms` | PASS |
| `100,000` highlighted Rust diff lines | **`0.062 ms`** | **`0.065 ms`** | **PASS** *(ideal `<= 0.5 ms`)* |
| `1,024` branches | `0.059 ms` | `0.069 ms` | PASS |
| `512` GitHub checks | `0.039 ms` | `0.043 ms` | PASS |
| `1,024` files in discard review | `0.013 ms` | `0.013 ms` | PASS |

### 7.2 Tier B — Isolated Virtual-Monitor Startup, 60s Idle & Symmetric 10k-File / 3k-Commit Comparison

Measured inside a private `gnome-shell --headless --wayland --virtual-monitor 1200x800@60` compositor with ephemeral profiles. Warm startup uses `N = 5` PTY-timed runs after one warmup. Idle windows settle (`5 s` empty, `6 s` open repo for `gitRUST`; `12 s` for `GitHub Desktop`) before a `60.0 s` observation window.

- **Warm Startup Latency (`<= 500 ms` target):**
  - `gitRUST` (Wayland + Vulkan): **`139.91 ms`** median (`129.09 – 174.98 ms`, smoke lifecycle `435.36 ms`) — **PASS**.
  - `gitRUST` (XWayland + Vulkan): **`156.48 ms`** median (`126.19 – 161.85 ms`, smoke lifecycle `447.32 ms`) — **PASS**.

- **60s Settled Idle — Empty Workspace vs. Symmetric Disposable 10,000-File / 100-Modified / 3,000-Commit Repository:**

| Metric (End of `60.0 s` Window) | `gitRUST` Empty (Wayland) | `gitRUST` Empty (XWayland) | `gitRUST` 10k/3k Repo (Wayland) | `gitRUST` 10k/3k Repo (XWayland) | `GitHub Desktop` `3.4.13-linux1` 10k/3k Repo (XWayland) | Ratio (`GHD / gitRUST` XWayland 10k/3k) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| **Active Processes** | `1` | `1` | **`1`** | **`1`** | **`12`** | **12.0× more** |
| **Active Threads** | `16` | `17` | **`17`** | **`18`** | **`100`** | **5.6× more** |
| **60s Settled Idle CPU** | **`0.0167%`** (`1` tick) | **`0.0000%`** (`0` ticks) | **`0.0167%`** (`1` tick) | **`0.0000%`** (`0` ticks) | **`0.5667%`** (`34` ticks) | Lower CPU (`< 1%`) |
| **Idle `VmRSS` (Process Tree)** | `158.14 MB` | `111.03 MB` | `158.06 MB` | `160.55 MB` | `756.10 MB` | **4.7× higher** |
| **Idle `PSS` (Process Tree)** | `81.87 MB` | `48.58 MB` | **`95.60 MB`** | **`97.46 MB`** | **`420.68 MB`** | **4.3× higher** |
| **Idle `USS` (Unique Private RAM)** | **`63.02 MB`** | **`35.29 MB`** | **`81.67 MB`** | **`83.84 MB`** | **`282.94 MB`** | **3.4× higher** |
| **Idle `RssAnon` (Heap + Stack)** | `35.56 MB` | `35.21 MB` | **`36.11 MB`** | **`38.88 MB`** | **`165.01 MB`** | **4.2× higher** |
| **60s Idle `USS` Drift** | `-0.02 MB` | `-25.70 MB` | `-0.45 MB` | `-0.02 MB` | `-59.80 MB` | Stable |

### 7.3 Additional Wave 7 Follow-up Checks (`0a677cc`, 2026-12-07)

- **Physical Fedora 45 Tier C Spot Checks:**
  - Fractional HiDPI scaling (`--scale 100`, `125`, `150`, `200`) captured non-blank GPU framebuffers (`--smoke-screenshot`) on both native Wayland (`1024×644` logical viewport scaling cleanly) and XWayland (`2048×1288`, `2350×1300`, `2820×1560`, `3840×2022`).
  - Wayland IME focused editor diagnostic views (`compose-summary`, `compose-description`, `keyboard`) passed lifecycle smoke on Fedora 45 Wayland; live `public_https_clone_materializes_and_validates_a_workspace` cloned `https://github.com/enthonyaraujo/gitRUST.git` cleanly in `1.65 s`; `org.freedesktop.portal.FileChooser` (`v4`) and native editors/terminals (`code`, `codium`, `ptyxis`, `kitty`) were verified on the host.
- **Ubuntu 26.04 `.deb` Graphical Smoke (Container on Isolated Virtual Monitor):**
  - Installing the `ubuntu:24.04`-built `.deb` (`0a677cc`, `26,792,024` bytes) inside `ubuntu:26.04` passed `--smoke-test` over both native Wayland and XWayland with Intel RPL-P Vulkan.
- **Abbreviated 15-Minute Soak Run (Stopped Early at Maintainer Request):**
  - On the isolated `1200x800@60` virtual monitor exercising external file edits, commits, and branch switches/merges on a 1,000-file / 100-commit disposable repo (`0a677cc`), telemetry across minutes `0`–`15` remained flat: `USS` `73.94 MB` → `73.58 MB` (`-0.36 MB` drift), `threads` `17` → `17`, `fds` `71` → `71`, interval CPU `0.0333%`–`0.0667%`.

### 7.4 Remaining Open Stage D Performance Gates

- **Full 60-minute soak test (Tier B/C):** Interrupted at minute 15 by maintainer request; full uninterrupted 60-minute run remains open before the `v1.0.0` version cut.
- **Tier C physical interactive desktop validation:** Physical bare-metal **Ubuntu** GNOME session (Wayland & XWayland) and interactive human walkthrough of Wayland IME composition, file picker dialog, external editor/terminal launch, Orca screen reader with AT-SPI active, and live clone/fetch/pull/push cancellation remain open before the final `v1.0.0` version cut.
