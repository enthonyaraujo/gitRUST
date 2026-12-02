# Security, Reliability, Data-Safety & Licensing Audit — gitRUST

**Audit Baseline Date:** 2026-12-02 (immutable historical baseline)  
**Audited Commit:** `2532a04` (`main`) · `rustc 1.99.1` · `git 2.56.1` · `cargo-deny 0.22.1`  
**Scope:** All 6 workspace crates (`gitrust-core`, `gitrust-git`, `gitrust-storage`, `gitrust-providers`, `gitrust-ui`, `gitrust-app`), `.github/workflows/ci.yml`, `deny.toml`, `Cargo.lock` (485 external crates), and `THIRD_PARTY_NOTICES.md`.

---

## 1. Verified Security Foundation Controls

The following invariants were verified in code on commit `2532a04` and **must be preserved across all Waves 1–7**:

1. **Zero First-Party `unsafe`:** `[workspace.lints.rust] unsafe_code = "forbid"` (`Cargo.toml:49`), passing `cargo clippy --workspace --all-targets -- -D warnings` with zero warnings.
2. **Shell-Free Subprocess Execution:** Zero shell invocations (`sh -c`, `cmd /C`, `powershell`). All invocations use `Command::new(executable)` with discrete `OsString` arguments, closed `Builtin` subcommand enum (`gitrust-git/src/command.rs:169-237`), `--end-of-options`, and `--`.
3. **Untrusted Repository Isolation:** Cleared environment (`process.rs:68`), `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_ATTR_NOSYSTEM=1`, `GIT_ALLOW_PROTOCOL=""`, `GIT_NO_LAZY_FETCH=1`, `GIT_TERMINAL_PROMPT=0`, `-c core.fsmonitor=false -c core.hooksPath=/dev/null -c core.attributesFile=/dev/null -c core.protectHFS=true -c core.protectNTFS=true -c protocol.allow=never` (`engine.rs:943-963`), and `.git/config` validation under `--no-includes`.
4. **Symlink & Atomic Publication Defenses:** `renameat_with(NOREPLACE)` / `persist_noclobber` (`provision.rs:141-173`), Unix `openat(..., OFlags::NOFOLLOW)` + `unlinkat` (`write.rs:641-658`), `nlink == 1` transaction guards (`navigation.rs:794-802`).
5. **Strict TLS & Zero Askpass Temp Files:** `ureq` with `https_only(true)`, `max_redirects(0)`, native system roots; Git with `http.sslVerify=true`, `http.followRedirects=false`, and `--config-env=http.extraHeader=GITRUST_HTTP_AUTH`.
6. **Secret Redaction in `Debug` & Tracing:** Secrets redacted across domain, provider, transport, and UI `Debug` implementations; zero environment or token logging.
7. **Zero Telemetry:** Verified zero unsolicited network calls at startup or idle.

---

## 2. Live `cargo-deny` Audit Result (`2026-12-02`, `HEAD` `2532a04`)

Executed locally with `cargo-deny 0.22.1` (`cargo deny --locked check`):

```text
error[yanked]: detected yanked crate (try `cargo update -p sha2`)
    ┌─ Cargo.lock:316:1
316 │ sha2 0.11.2 registry+https://github.com/rust-lang/crates.io-index
    ├ sha2 v0.11.2
      ├── gitrust-providers v0.1.0-alpha.0
      └── secret-service v5.2.0 -> gitrust-storage v0.1.0-alpha.0

advisories FAILED, bans ok, licenses ok, sources ok
```

- **Licenses:** `ok` across all 485 external crates (`0` missing SPDX, `0` copyleft-only; `self_cell` -> `Apache-2.0`, `r-efi` -> `MIT`, scoped exception `notify = 9.0.0` -> `CC0-1.0`).
- **Bans:** `ok` (`wildcards = "deny"`; 13 duplicate-version warnings tracked for cleanup review).
- **Sources:** `ok` (crates.io only; no git or unknown registries).
- **Advisories:** **`FAILED`** solely due to newly yanked `sha2 v0.11.2` -> tracked as **`SEC-17` / `P0-20`**, scheduled as the opening fix of **Wave 1**.

---

## 3. Explicit Disposition of All 17 Security & Reliability Findings (`SEC-01` .. `SEC-17`)

Every finding below has an explicit treatment (remediation or justified accepted residual risk), target Wave, and mandatory verification tests.

### 3.1 High Severity (P0 Release Blockers)

| ID | Domain | Evidence (`file:line`) | Risk Description | Disposition & Treatment | Target Wave | Backlog ID | Mandatory Verification Tests |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **SEC-01** | Auth Distribution & OS Keychain | `gitrust-providers/src/github/auth.rs:340,418`, `gitrust-storage/src/credentials.rs:43-70,161-193`, `gitrust-app/src/browser_oauth.rs:16-32`, `docs/adr/0013-native-browser-oauth.md` | Browser OAuth requires a static `client_secret` provisioned in Linux Secret Service (incompatible with RFC 8252 public desktop clients; secrets must never be embedded in source/binaries). `CredentialVault` returns `Err(Unavailable)` on Windows and macOS. | **Remediate (per Q3):** Make **GitHub App Device Flow** (secretless public client, default browser authorization) the primary sign-in flow with guided App installation; add **PAT** as advanced alternative; implement native Windows Credential Manager and macOS Keychain backends in `gitrust-storage`; never embed any secret in source or binaries. | **Wave 5** | `P0-14` | Device Flow & PAT unit/loopback tests, cross-OS vault tests, binary string scan confirming zero embedded secrets, disposable real-account E2E. |
| **SEC-02** | Data-Loss Prevention (Discard / Trash / Atomicity) | `gitrust-git/src/write.rs:213-225,314-339,640-665`, `gitrust-ui/src/shell/changes.rs:899-905` | (1) `remove_untracked()` permanently unlinks files instead of using OS Trash and returns `UnsupportedRepositoryFeature` on Windows; (2) `discard()` mutates the worktree before `remove_untracked()` and `edit.publish()`, risking index/worktree inconsistency on cancel/error; (3) `discard_dialog` places confirm before Cancel without focusing Cancel. | **Remediate:** Route discarded untracked/modified backups to OS Trash (with explicit permanent-delete fallback if Trash fails), support Windows, fix operation ordering/atomicity under lock, and standardize all destructive modals to focus Cancel with `danger` confirmation styling. | **Wave 1** (engine) + **Wave 2** (modal std) | `P0-05`, `P0-13` | OS Trash discard test, fallback permanent-delete test, Windows discard test, mid-discard cancellation consistency test, headless modal default-focus test. |
| **SEC-03** | Interrupted Operation Recovery | `gitrust-git/src/navigation.rs:328-334,618-632,816-832`, `gitrust-git/src/remote_ops.rs:958-1001` | Merge abort and rebase continue/abort depend exclusively on in-memory proofs (`AbortProof`/`RebaseProof`), leaving repos unrecoverable in-app after a crash, restart, or conflict edit; external `CHERRY_PICK_HEAD`/`REVERT_HEAD`/`rebase-apply` lock the workspace with no recovery UI. | **Remediate:** Detect on-disk transaction state (`MERGE_HEAD`, `rebase-merge`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`) across restarts and external CLI runs, exposing safe `Continue`, `Skip`, and explicitly reviewed `Abort` (confirming any discarded uncommitted edits when no in-memory proof exists). | **Wave 1** | `P0-08` | Tests simulating restart mid-merge/rebase/cherry-pick/revert, external CLI conflict recovery, and symlink rejection on sequencer files. |
| **SEC-17** | Supply-Chain (`cargo-deny` yanked crate) | `Cargo.lock:316` (`sha2 v0.11.2`) | Live `cargo deny --locked check` on `2026-12-02` failed `advisories` because `sha2 v0.11.2` was yanked on crates.io (`yanked = "deny"`). | **Remediate (Wave 1 opening task):** Run `cargo update -p sha2` to latest non-yanked compatible `0.11.x`, update `THIRD_PARTY_NOTICES.md` if needed, and verify `cargo deny --locked check` passes 4/4 locally and in CI. | **Wave 1** | `P0-20` | `cargo deny --locked check` exits `0` (`advisories ok, bans ok, licenses ok, sources ok`). |

### 3.2 Medium Severity (P0/P1 Hardening & Justified Residual Risk)

| ID | Domain | Evidence (`file:line`) | Risk Description | Disposition & Treatment | Target Wave | Backlog ID | Mandatory Verification Tests |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **SEC-04** | Memory Zeroization & UI Secret Retention | `gitrust-core/src/remotes.rs:13-21`, `gitrust-providers/src/github/{auth.rs:102-114,204-206; browser.rs:30-34,92-95}`, `gitrust-storage/src/credentials.rs:43-70`, `gitrust-git/src/transport.rs:261-263`, `gitrust-ui/src/shell/remotes.rs:32,538-541` | Secrets (`ScopedToken`, `Password`, OAuth tokens, verifiers, `GITRUST_HTTP_AUTH`, vault JSON) are not zeroized on drop; `RemoteUi::dialog` drops dialog on version mismatch without clearing `self.auth.password`. | **Remediate:** Wrap all secret buffers in `zeroize::Zeroizing<String>` (MIT/Apache-2.0, already in `Cargo.lock`) and clear `self.auth` on every close/invalidate path of `RemoteUi::dialog`. | **Wave 2** | `P0-13` | Unit tests verifying `RemoteUi::dialog` clears `auth` on stale version, plus `Zeroizing` drop wrappers on credential/session structs. |
| **SEC-05** | Logout vs. Token Expiration vs. Remote Revocation | `gitrust-storage/src/credentials.rs:140-157`, `gitrust-providers/src/github/auth.rs` | Disconnecting removes only the local OS vault record; GitHub's `DELETE /applications/{client_id}/token` endpoint requires a `client_secret` that secretless public desktop clients (`Q3`) cannot embed. | **Remediate UX + Accepted Justified Residual Risk:** Differentiate **local disconnect** (immediate vault deletion + memory zeroization), **token expiration** (refresh/re-auth flow on `401`), and **remote revocation**. Accept the residual inability to call secret-gated remote revocation APIs from a public client without `client_secret`; in the Disconnect confirmation and post-disconnect notice, display an explicit direct link to GitHub Authorized Applications / Personal Access Tokens settings so the user can revoke remote access in one click. | **Wave 5** | `P0-14` | Tests verifying local disconnect clears vault + bindings + memory immediately and exposes validated GitHub settings URL (`https://github.com/settings/...`) for remote revocation. |
| **SEC-06** | Global vs. Origin-Scoped `http.extraHeader` | `gitrust-git/src/transport.rs:264-265` | Uses `--config-env=http.extraHeader=GITRUST_HTTP_AUTH` instead of origin-scoped `http.<origin>.extraHeader`. | **Remediate:** Scope header strictly to validated origin (`http.<scheme>://<host>[:port]/.extraHeader`), preventing future credential leakage to third-party hosts if LFS/submodules are ever enabled. | **Wave 2** | `P0-13` | Unit & loopback HTTPS tests asserting exact `http.<origin>.extraHeader` argument and zero header transmission to mismatched origins. |
| **SEC-07** | Silent Failure on Empty TLS Roots | `gitrust-providers/src/github.rs:49-55` | `Client::new` ignores `rustls_native_certs` errors and empty certificate sets, silently presenting broken TLS configuration as `Notice::Offline`. | **Remediate:** Return an explicit TLS trust-store initialization error if zero native roots load (never disabling verification). | **Wave 2** | `P0-13` | Unit test verifying empty root-store construction returns typed TLS configuration error instead of silent success. |
| **SEC-08** | Silent Keyring Unlock Prompt & 32-Item Cap | `gitrust-storage/src/credentials.rs:72-87`, `gitrust-app/src/workspace_github.rs:46-53`, `docs/GITHUB_AUTHENTICATION.md:7` | `CredentialVault::load` invokes `unlock_all(...)` on startup (causing unsolicited OS keyring prompts and contradicting docs) and silently truncates at 32 items. | **Remediate:** Do not force `unlock_all` silently during passive startup (surface an explicit `Unlock saved accounts` action when the vault is locked), remove silent truncation (raise cap and surface warning if exceeded), and keep docs strictly aligned. | **Wave 5** | `P0-14` | Isolated D-Bus Secret Service test verifying locked-collection handling without silent truncation. |
| **SEC-09** | Unrecoverable Worker Panics & Unchecked Slice | `gitrust-app/src/workspace_github.rs:319-356`, `gitrust-app/src/workspaces.rs:508-520`, `gitrust-ui/src/shell/navigation/history.rs:737` | Panic in `gitrust-github` wedges `github.busy = true` permanently; panic in `rfd` wedges `dialog_open = true` permanently; `Workspaces::drop` does not join helper threads; `&parent[..12]` is unguarded. | **Remediate:** Handle `Disconnected` cleanly by resetting `busy`/`cancellation`/`worker`/`dialog_open` and surfacing a recoverable error notice; join worker threads cleanly on `Drop`; replace `&parent[..12]` with `.get(..12).unwrap_or(parent)`. | **Wave 2** | `P0-13` | Unit tests simulating worker channel disconnect recovery and short-OID formatting safety. |
| **SEC-10** | TOCTOU `symlink_metadata` -> `File::open` & Dir Permissions | `gitrust-storage/src/persistence.rs:480-488,509`, `gitrust-git/src/{repository.rs:424-433,write.rs:708-712,navigation.rs:649-656,remote_ops.rs:1108-1114}` | Path-based `symlink_metadata` followed by `File::open` leaves a local TOCTOU window; config/data directories use default umask rather than `0o700`. | **Remediate:** Open sensitive files with `O_NOFOLLOW` on Unix (`OpenOptionsExt::custom_flags`) and enforce `0o700` on `gitRUST` config/data directories. | **Wave 2** | `P0-13` | Unix symlink-rejection tests on storage read, repo metadata read, index edit, and `0o700` directory-permission assertion. |
| **SEC-11** | `ssh_bridge` Environment Variable Hijack | `gitrust-git/src/transport.rs:361-369` | Inheriting `GITRUST_SSH_ENDPOINT` in the parent environment causes normal GUI launches to enter SSH-bridge mode and exit immediately with failure. | **Remediate:** Require an explicit internal CLI flag (`--internal-ssh-bridge`) alongside the env payload to activate bridge mode. | **Wave 2** | `P0-13` | Integration test verifying GUI launch ignores stray `GITRUST_SSH_ENDPOINT` without the explicit flag, while SSH bridge works when properly invoked. |
| **SEC-12** | Trojan Source (Bidirectional Unicode) in Diff | `gitrust-ui/src/diff.rs` | Diff viewer does not warn about invisible bidirectional Unicode control characters (`U+202A..U+202E`, `U+2066..U+2069`, `U+200E/F`). | **Remediate:** Scan diff lines for bidirectional override/isolate codepoints and display a clear warning banner in the diff header. | **Wave 3** | `P1-07` | Unit & headless UI tests with Trojan Source fixtures confirming banner appears and escapes/highlights safely. |

### 3.3 Low Severity / Technical Hygiene

| ID | Evidence (`file:line`) | Finding | Disposition & Treatment | Target Wave | Backlog ID | Mandatory Verification Tests |
| --- | --- | --- | --- | --- | --- | --- |
| **SEC-13** | `gitrust-git/src/engine.rs:439-443,459-462` | `Scheduler::lock` recovers poisoned mutexes (`into_inner()`), potentially masking an internal worker panic. | **Remediate:** Fail closed by returning a fatal scheduler error instead of continuing over poisoned state. | **Wave 2** | `P0-13` | Unit test verifying scheduler fails cleanly without undefined queue corruption on panic. |
| **SEC-14** | `gitrust-git/src/remote_ops.rs:132-139` | `std::str::from_utf8(name).ok()` silently drops non-UTF-8 branch names in `RemoteSnapshot` (violating `AGENTS.md` §4). | **Remediate:** Store raw byte-oriented branch names (`Vec<u8>`/`OsString`) in `RemoteSnapshot`, using lossy conversion strictly for UI display. | **Wave 1** | `P0-01` / `P0-13` | Unix integration test inspecting/pushing a non-UTF-8 local branch name without dropping `current`. |
| **SEC-15** | `gitrust-storage/src/persistence.rs:147-151` | `save_runtime_log` has no maximum byte size. | **Remediate:** Enforce `<= 2 MiB` rotating cap (current + 1 rotated backup) plus sanitized panic hook. | **Wave 2** | `P1-19` | Unit test writing >2 MiB of logs confirming rotation and bounded disk usage. |
| **SEC-16** | `gitrust-git/src/executable.rs:112-116` | `discover_in` aborts on the first non-native `git` shim in `PATH` instead of continuing to search subsequent entries. | **Remediate:** Skip invalid shims (logging a safe diagnostic) and continue searching trusted `PATH` entries for a valid native `git >= 2.45.0`. | **Wave 2** | `P0-13` | Unit test with a decoy non-native shim ahead of the real `git` binary in `PATH`. |

---

## 4. Mandatory Security Regression Test Categories (Waves 1–6 & Stage D)

Every Wave touching caching, repository metadata, concurrency, filesystem I/O, or transactions must verify:
1. **Security Cache Invalidation (`PERF-01`):** External edits to `.git/config` adding forbidden keys (`core.fsmonitor`, `core.sshCommand`, `core.hooksPath`, `filter.*.clean`) MUST invalidate the cached `preflight` stamp immediately and fail closed.
2. **External Repository Modifications:** External commits, branch switches, `.git/index` edits, `HEAD` detachment, and repo relocation while `gitRUST` is open MUST reconcile safely without stale CAS mutations or data loss.
3. **Concurrency & Locking:** Simultaneous status/diff reads alongside stage/commit/fetch/push writes across same-repo linked worktrees and distinct repos MUST preserve exclusive `common_dir` write locks and never corrupt `.git/index` or leave orphaned locks.
4. **Symlink & Hardlink Defenses:** Symlinks injected at `.git/config`, `.git/HEAD`, `.git/MERGE_HEAD`, `.git/rebase-merge/*`, untracked paths, `.gitignore`, and `gitrust-storage` profile files MUST be rejected (`O_NOFOLLOW` / `symlink_metadata`).
5. **Interrupted Operations:** Simulated kill/restart mid-merge, mid-rebase, mid-cherry-pick, mid-revert, mid-discard, and mid-push MUST leave repositories recoverable without silent data loss.
6. **Unsupported Repository Anti-Corruption Guard (Q4 #5):** Repositories using unsupported features (e.g., active `filter.lfs`, submodules, `extensions.refstorage=reftable`, promisor/partial clones) MUST be detected safely and blocked from destructive/corrupting writes with clear diagnostics.

---

## 5. Licensing & Binary Redistribution Compliance

- **Project License:** MIT ([`LICENSE`](../../LICENSE)).
- **GitHub Desktop MIT Independence:** Confirmed zero source code, SCSS, icons, or assets copied from `/home/enthony/GitHub/desktop`; GitHub Desktop serves exclusively as behavioral/workflow reference.
- **Required Packaging Notices (`Wave 7` gate):**
  1. Ship full SIL OFL 1.1 texts (`crates/gitrust-ui/assets/SourceSans3-LICENSE.md`, `SourceCodePro-LICENSE.md`) alongside all distributed binaries.
  2. Bundle full license texts for `epaint_default_fonts` (`Ubuntu-Light.ttf` / `Ubuntu-font-1.0`, `NotoEmoji-Regular.ttf` / `OFL-1.1`, `Hack-Regular.ttf` / `MIT` + Bitstream Vera, `emoji-icon-font.ttf` / `MIT`) — or remove redundant fallback fonts if unused — plus `ring 0.17.14` (`Apache-2.0 AND ISC`) and all statically linked crate notices via automated license aggregation in `release.yml`.
