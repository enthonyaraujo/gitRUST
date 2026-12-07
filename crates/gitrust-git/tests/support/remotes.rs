use super::*;
use gitrust_core::remotes::{Auth, Credential, Integration, RemoteAction, RemoteNotice};
use gitrust_git::{
    CloneRepository, RebaseProof, RemoteEndpoint, RemoteRequest, RemoteResult, RemoteSnapshot,
};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

struct Server {
    child: Child,
    directory: TempDir,
    port: u16,
}

fn fixture_tool(names: &[&str]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|directory| directory.is_absolute())
        .flat_map(|directory| names.iter().map(move |name| directory.join(name)))
        .find(|file| file.is_file())
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start() -> Option<Self> {
        let python = fixture_tool(if cfg!(windows) {
            &["python.exe"]
        } else {
            &["python3"]
        });
        let openssl = fixture_tool(if cfg!(windows) {
            &["openssl.exe"]
        } else {
            &["openssl"]
        });
        let (Some(python), Some(openssl)) = (python, openssl) else {
            assert!(
                std::env::var_os("GITRUST_REQUIRE_HTTPS_FIXTURE").is_none(),
                "CI requires Python 3 and OpenSSL for the HTTPS fixture"
            );
            eprintln!("loopback HTTPS fixture skipped: Python 3 or OpenSSL unavailable");
            return None;
        };
        let directory = tempfile::tempdir().expect("server root");
        fs::write(
            directory.path().join("cert.cnf"),
            concat!(
                "[req]\nprompt=no\ndistinguished_name=dn\nx509_extensions=server\n",
                "[dn]\nCN=localhost\n[server]\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n",
            ),
        )
        .expect("disposable certificate configuration");
        let cert = Command::new(openssl)
            .current_dir(directory.path())
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-days",
                "1",
                "-config",
                "cert.cnf",
                "-keyout",
                "fixture.key",
                "-out",
                "fixture.crt",
            ])
            .output()
            .expect("certificate process");
        assert!(cert.status.success(), "{cert:?}");
        for name in ["public.git", "private.git", "protected.git", "slow.git"] {
            let output = fixture_command(directory.path())
                .args(["init", "--quiet", "--bare", "--initial-branch=main", name])
                .output()
                .expect("initialize bare remote");
            assert!(output.status.success(), "{output:?}");
        }
        let mut child = Command::new(python)
            .current_dir(directory.path())
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/smart_https.py"))
            .arg(executable().path())
            .stdout(Stdio::piped())
            .spawn()
            .expect("loopback fixture starts");
        let mut port = String::new();
        BufReader::new(child.stdout.take().expect("loopback fixture stdout"))
            .read_line(&mut port)
            .expect("loopback fixture listening");
        Some(Self {
            child,
            directory,
            port: port.trim().parse().expect("loopback port"),
        })
    }

    fn url(&self, name: &str) -> String {
        format!("https://localhost:{}/{name}.git", self.port)
    }

    fn auth(&self) -> Auth {
        Auth {
            ca: Some(self.directory.path().join("fixture.crt")),
            ..Auth::default()
        }
    }

    fn seed(&self, repo: &Fixture, name: &str) {
        let remote = self.directory.path().join(format!("{name}.git"));
        let output = fixture_command(repo.path())
            .env("GIT_ALLOW_PROTOCOL", "file")
            .arg("push")
            .arg("--")
            .arg(remote)
            .arg("HEAD:refs/heads/main")
            .output()
            .expect("fixture seed");
        assert!(output.status.success(), "{output:?}");
    }

    fn requests(&self) -> String {
        fs::read_to_string(self.directory.path().join("requests")).unwrap_or_default()
    }
}

fn snapshot(engine: &GitEngine, repo: &TrustedRepository) -> RemoteSnapshot {
    let TaskValue::Remotes(value) = inspect(engine, repo, Inspection::Remotes) else {
        panic!("expected remotes");
    };
    value
}

fn request(engine: &GitEngine, repo: &TrustedRepository, action: RemoteAction) -> RemoteRequest {
    RemoteRequest {
        expected: snapshot(engine, repo),
        status: Some(Arc::new(status(engine, repo, false))),
        action,
        bridge: None,
        progress: None,
        rebase: None,
    }
}

fn execute(
    engine: &GitEngine,
    repo: &TrustedRepository,
    request: RemoteRequest,
) -> Result<RemoteResult, GitError> {
    let report = submit(engine, Request::Remote(repo.clone(), Box::new(request)));
    assert!(report.processes.is_empty(), "network diagnostics retained");
    let TaskValue::RemoteResult(result) = report.result? else {
        panic!("expected outcome");
    };
    Ok(result)
}

fn run(engine: &GitEngine, repo: &TrustedRepository, action: RemoteAction) -> RemoteNotice {
    let outcome = execute(engine, repo, request(engine, repo, action));
    match outcome {
        Ok(result) => result.notice,
        Err(GitError::Remote(notice)) => notice,
        Err(error) => panic!("remote action failed: {error:?}"),
    }
}

fn add(engine: &GitEngine, repo: &TrustedRepository, name: &str, endpoint: String) {
    assert_eq!(
        run(engine, repo, RemoteAction::Add(name.into(), endpoint, None)),
        RemoteNotice::Updated
    );
}

fn setup() -> (Fixture, GitEngine, TrustedRepository) {
    let fixture = Fixture::new(&[]);
    fixture.git(["config", "--local", "user.name", "Stage Six"]);
    fixture.git(["config", "--local", "user.email", "six@example.invalid"]);
    fixture.write("shared", "base\n");
    fixture.commit("base");
    let engine = engine(EngineOptions::default());
    let repo = trust(&engine, fixture.path());
    (fixture, engine, repo)
}

#[test]
fn remote_configuration_is_local_and_stale_or_unsafe_edits_fail() {
    let (fixture, engine, repo) = setup();
    add(
        &engine,
        &repo,
        "work",
        "https://example.invalid/project.git".into(),
    );
    add(
        &engine,
        &repo,
        "backup",
        "git@example.invalid:project.git".into(),
    );
    assert_eq!(snapshot(&engine, &repo).entries.len(), 2);
    let stale = request(&engine, &repo, RemoteAction::Remove("backup".into()));
    assert_eq!(
        run(
            &engine,
            &repo,
            RemoteAction::Edit(
                "backup".into(),
                "https://example.invalid/fetch.git".into(),
                Some("ssh://git@example.invalid:2222/push.git".into()),
            )
        ),
        RemoteNotice::Updated
    );
    assert!(matches!(
        execute(&engine, &repo, stale),
        Err(GitError::StaleSnapshot)
    ));
    assert_eq!(
        run(
            &engine,
            &repo,
            RemoteAction::Rename("backup".into(), "origin".into())
        ),
        RemoteNotice::Updated
    );
    assert_eq!(
        run(
            &engine,
            &repo,
            RemoteAction::Upstream("origin".into(), "team/main".into())
        ),
        RemoteNotice::Updated
    );
    let upstream = snapshot(&engine, &repo).upstream;
    assert_eq!(upstream, Some(("origin".into(), "team/main".into())));
    assert_eq!(
        run(&engine, &repo, RemoteAction::Remove("origin".into())),
        RemoteNotice::Updated
    );
    fixture.git([
        "config",
        "--local",
        "remote.work.fetch",
        "+refs/heads/*:refs/heads/*",
    ]);
    let remove = request(&engine, &repo, RemoteAction::Remove("work".into()));
    assert!(matches!(
        execute(&engine, &repo, remove),
        Err(GitError::UnsupportedRepositoryFeature(_))
    ));
    let head = fixture.oid("HEAD");
    let command = request(
        &engine,
        &repo,
        RemoteAction::Add(
            "--no-tags".into(),
            "https://example.invalid/repo.git".into(),
            None,
        ),
    );
    assert!(matches!(
        execute(&engine, &repo, command),
        Err(GitError::InvalidReference)
    ));
    assert_eq!(head, fixture.oid("HEAD"));
    fixture.git([
        "config",
        "--local",
        "remote.hidden.url",
        "https://account:fixture-password@example.invalid/repo",
    ]);
    let snapshot = snapshot(&engine, &repo);
    assert!(
        snapshot
            .entries
            .iter()
            .any(|remote| remote.name == "hidden" && remote.fetch.is_none())
    );
    assert!(!format!("{snapshot:?}").contains("fixture-password"));
}

#[test]
fn https_clone_requires_tls_and_auth_without_exposing_secrets() {
    let (fixture, engine, _repo) = setup();
    let Some(server) = Server::start() else {
        return;
    };
    server.seed(&fixture, "public");
    server.seed(&fixture, "private");
    let targets = tempfile::tempdir().expect("clone targets");
    let clone = |target: &str, name: &str, auth| {
        let endpoint = RemoteEndpoint::new(&server.url(name)).expect("TLS endpoint");
        let request = CloneRepository::remote(targets.path().join(target), endpoint, auth, None)
            .expect("clone request");
        let report = submit(&engine, Request::Clone(request));
        assert!(report.processes.is_empty());
        assert!(!format!("{report:?}").contains("fixture-password"));
        report.result
    };
    assert!(matches!(
        clone("untrusted", "public", Auth::default()),
        Err(GitError::Remote(RemoteNotice::Certificate))
    ));
    assert!(matches!(
        clone("public", "public", server.auth()),
        Ok(TaskValue::Provisioned(_))
    ));
    assert!(matches!(
        clone("anonymous", "private", server.auth()),
        Err(GitError::Remote(RemoteNotice::Authentication))
    ));
    let account = |secret: &str| Auth {
        credential: Credential::Password {
            user: "fixture".into(),
            secret: secret.into(),
        },
        ..server.auth()
    };
    assert!(matches!(
        clone("wrong", "private", account("incorrect")),
        Err(GitError::Remote(RemoteNotice::Authentication))
    ));
    assert!(matches!(
        clone("private", "private", account("fixture-password")),
        Ok(TaskValue::Provisioned(_))
    ));
    assert!(!targets.path().join("untrusted").exists());
    assert!(!targets.path().join("wrong").exists());
    let config =
        fs::read_to_string(targets.path().join("private/.git/config")).expect("cloned config");
    assert!(!config.contains("fixture-password"));
}

fn push(remote: &str, name: &str, track: bool, auth: Auth) -> RemoteAction {
    RemoteAction::Push {
        remote: remote.into(),
        branch: name.into(),
        track,
        auth,
    }
}

fn pull(strategy: Integration, auth: Auth) -> RemoteAction {
    RemoteAction::Pull("origin".into(), strategy, auth)
}

#[test]
fn remote_publish_fetch_and_fast_forward_use_only_selected_refs() {
    let (fixture, engine, repo) = setup();
    let Some(server) = Server::start() else {
        return;
    };
    server.seed(&fixture, "public");
    add(&engine, &repo, "origin", server.url("public"));
    add(&engine, &repo, "backup", server.url("protected"));
    let before = server.requests();
    snapshot(&engine, &repo);
    inspect(&engine, &repo, Inspection::WorkspaceNavigation);
    assert_eq!(before, server.requests());
    assert_eq!(
        run(
            &engine,
            &repo,
            pull(Integration::FastForward, server.auth())
        ),
        RemoteNotice::NoUpstream
    );
    assert_eq!(
        run(
            &engine,
            &repo,
            RemoteAction::Fetch(vec!["origin".into(), "backup".into()], server.auth())
        ),
        RemoteNotice::Fetched
    );
    assert_eq!(fixture.oid("HEAD"), fixture.oid("origin/main"));
    assert_eq!(
        run(&engine, &repo, push("origin", "topic", true, server.auth())),
        RemoteNotice::Pushed
    );
    assert_eq!(
        run(
            &engine,
            &repo,
            push("origin", "topic", false, server.auth())
        ),
        RemoteNotice::UpToDate
    );
    assert_eq!(
        run(
            &engine,
            &repo,
            push("backup", "topic", false, server.auth())
        ),
        RemoteNotice::Rejected
    );
    assert_eq!(
        snapshot(&engine, &repo).upstream,
        Some(("origin".into(), "topic".into()))
    );
    assert_eq!(
        run(
            &engine,
            &repo,
            RemoteAction::Upstream("origin".into(), "main".into())
        ),
        RemoteNotice::Updated
    );
}

#[test]
fn remote_pull_fast_forward_and_rejected_push_preserve_worktree() {
    let (fixture, engine, repo) = setup();
    let Some(server) = Server::start() else {
        return;
    };
    server.seed(&fixture, "public");
    add(&engine, &repo, "origin", server.url("public"));
    run(
        &engine,
        &repo,
        RemoteAction::Upstream("origin".into(), "main".into()),
    );
    let base = fixture.oid("HEAD");
    fixture.write("server-only", "remote\n");
    let tip = fixture.commit("remote");
    server.seed(&fixture, "public");
    fixture.git(["reset", "--hard", base.as_str()]);
    assert_eq!(
        run(&engine, &repo, push("origin", "main", false, server.auth())),
        RemoteNotice::NonFastForward
    );
    fixture.write("untracked", "keep\n");
    let dirty = request(
        &engine,
        &repo,
        pull(Integration::FastForward, server.auth()),
    );
    assert!(matches!(
        execute(&engine, &repo, dirty),
        Err(GitError::MergeDirty)
    ));
    assert_eq!(
        fs::read(fixture.path().join("untracked")).expect("preserved"),
        b"keep\n"
    );
    fs::remove_file(fixture.path().join("untracked")).expect("remove fixture file");
    assert_eq!(
        run(
            &engine,
            &repo,
            pull(Integration::FastForward, server.auth())
        ),
        RemoteNotice::Integrated
    );
    assert_eq!(fixture.oid("HEAD"), tip);
    assert_eq!(
        run(
            &engine,
            &repo,
            pull(Integration::FastForward, server.auth())
        ),
        RemoteNotice::UpToDate
    );
}

fn diverge(fixture: &Fixture, server: &Server, conflict: bool) -> (ObjectId, ObjectId) {
    let base = fixture.oid("HEAD");
    fixture.write(if conflict { "shared" } else { "remote" }, "theirs\n");
    let theirs = fixture.commit("remote work");
    server.seed(fixture, "public");
    fixture.git(["reset", "--hard", base.as_str()]);
    fixture.write(if conflict { "shared" } else { "local" }, "ours\n");
    (fixture.commit("local work"), theirs)
}

#[test]
fn remote_pull_rebase_moves_the_local_commit_onto_the_fetched_tip() {
    let (fixture, engine, repo) = setup();
    let Some(server) = Server::start() else {
        return;
    };
    add(&engine, &repo, "origin", server.url("public"));
    run(
        &engine,
        &repo,
        RemoteAction::Upstream("origin".into(), "main".into()),
    );
    let (ours, theirs) = diverge(&fixture, &server, false);
    let result = execute(
        &engine,
        &repo,
        request(
            &engine,
            &repo,
            pull(Integration::FastForward, server.auth()),
        ),
    )
    .expect("fetch succeeded");
    assert_eq!(result.notice, RemoteNotice::Diverged);
    assert_eq!(result.fetched, ["origin"]);
    assert_eq!(fixture.oid("HEAD"), ours);
    assert_eq!(
        run(&engine, &repo, pull(Integration::Rebase, server.auth())),
        RemoteNotice::Integrated
    );
    assert_eq!(fixture.oid("HEAD^"), theirs);
    assert!(fixture.path().join("local").is_file());
    assert!(fixture.path().join("remote").is_file());
}

fn recover(
    engine: &GitEngine,
    repo: &TrustedRepository,
    proof: Arc<RebaseProof>,
    action: RemoteAction,
) -> Result<RemoteResult, GitError> {
    let mut request = request(engine, repo, action);
    request.rebase = Some(proof);
    execute(engine, repo, request)
}

#[test]
fn remote_pull_rebase_conflicts_protect_resolutions_and_can_continue_or_abort() {
    for abort in [true, false] {
        let (fixture, engine, repo) = setup();
        let Some(server) = Server::start() else {
            return;
        };
        add(&engine, &repo, "origin", server.url("public"));
        run(
            &engine,
            &repo,
            RemoteAction::Upstream("origin".into(), "main".into()),
        );
        let (ours, theirs) = diverge(&fixture, &server, true);
        let result = execute(
            &engine,
            &repo,
            request(&engine, &repo, pull(Integration::Rebase, server.auth())),
        )
        .expect("fetch and rebase");
        assert_eq!(result.notice, RemoteNotice::RebasePending);
        let proof = result.rebase.expect("rebase proof");
        if abort {
            let original = fs::read(fixture.path().join("shared")).expect("conflict markers");
            fixture.write("shared", "new work\n");
            assert!(matches!(
                recover(
                    &engine,
                    &repo,
                    Arc::clone(&proof),
                    RemoteAction::AbortRebase
                ),
                Err(GitError::StaleSnapshot)
            ));
            assert_eq!(
                fs::read(fixture.path().join("shared")).expect("preserved"),
                b"new work\n"
            );
            fixture.write("shared", original);
            assert_eq!(
                recover(&engine, &repo, proof, RemoteAction::AbortRebase)
                    .expect("valid abort")
                    .notice,
                RemoteNotice::RebaseAborted
            );
            assert_eq!(fixture.oid("HEAD"), ours);
        } else {
            fixture.write("shared", "resolved\n");
            fixture.git(["add", "--", "shared"]);
            assert_eq!(
                recover(&engine, &repo, proof, RemoteAction::ContinueRebase)
                    .expect("valid continue")
                    .notice,
                RemoteNotice::Integrated
            );
            assert_eq!(fixture.oid("HEAD^"), theirs);
            assert_eq!(
                fs::read(fixture.path().join("shared")).expect("preserved"),
                b"resolved\n"
            );
        }
        assert!(!fixture.path().join(".git/rebase-merge").exists());
    }
}

#[test]
fn remote_pull_merge_preserves_pending_merge_for_the_changes_workspace() {
    for conflict in [false, true] {
        let (fixture, engine, repo) = setup();
        let Some(server) = Server::start() else {
            return;
        };
        add(&engine, &repo, "origin", server.url("public"));
        run(
            &engine,
            &repo,
            RemoteAction::Upstream("origin".into(), "main".into()),
        );
        let (ours, theirs) = diverge(&fixture, &server, conflict);
        let result = execute(
            &engine,
            &repo,
            request(&engine, &repo, pull(Integration::Merge, server.auth())),
        )
        .expect("fetch and merge");
        assert_eq!(result.notice, RemoteNotice::MergePending);
        assert!(result.merge.is_some());
        assert_eq!(fixture.oid("HEAD"), ours);
        assert_eq!(fixture.oid("MERGE_HEAD"), theirs);
        assert_eq!(!fixture.git(["ls-files", "-u"]).stdout.is_empty(), conflict);
    }
}

#[test]
fn interrupted_fetch_never_publishes_tracking_refs() {
    let (fixture, engine, repo) = setup();
    let Some(server) = Server::start() else {
        return;
    };
    server.seed(&fixture, "slow");
    add(&engine, &repo, "origin", server.url("slow"));
    let action = || RemoteAction::Fetch(vec!["origin".into()], server.auth());
    let task = engine
        .submit(Request::Remote(
            repo.clone(),
            Box::new(request(&engine, &repo, action())),
        ))
        .expect("queued fetch");
    let start = Instant::now();
    while server.requests().is_empty() && start.elapsed() < Duration::from_secs(4) {
        thread::sleep(Duration::from_millis(20));
    }
    assert_ne!(server.requests(), "");
    task.cancel();
    let report = task.wait().expect("cancel report");
    assert!(matches!(
        report.result,
        Ok(TaskValue::RemoteResult(RemoteResult {
            notice: RemoteNotice::Cancelled,
            ..
        })) | Err(GitError::Cancelled)
    ));
    assert!(!fixture.path().join(".git/refs/remotes/origin").exists());
    let deadline = super::engine(EngineOptions {
        timeout: Duration::from_secs(1),
        ..EngineOptions::default()
    });
    assert_eq!(run(&deadline, &repo, action()), RemoteNotice::Timeout);
    assert!(!fixture.path().join(".git/refs/remotes/origin").exists());
}

#[test]
fn push_keeps_signed_object_bytes_and_rebase_refuses_to_replace_them() {
    let (fixture, engine, repo) = setup();
    let program = if cfg!(windows) {
        "ssh-keygen.exe"
    } else {
        "ssh-keygen"
    };
    let Some(keygen) = fixture_tool(&[program]) else {
        eprintln!("signed Git fixture skipped: ssh-keygen unavailable");
        return;
    };
    let Some(server) = Server::start() else {
        return;
    };
    add(&engine, &repo, "origin", server.url("public"));
    run(
        &engine,
        &repo,
        RemoteAction::Upstream("origin".into(), "main".into()),
    );
    let (local, _) = diverge(&fixture, &server, false);
    let signed = sign_fixture_head(&fixture, &keygen, &local);
    assert_ne!(signed, local);
    assert_eq!(
        run(&engine, &repo, pull(Integration::Rebase, server.auth())),
        RemoteNotice::SignedRebase
    );
    assert_eq!(fixture.oid("HEAD"), signed);
    assert_eq!(
        run(
            &engine,
            &repo,
            push("origin", "signed", false, server.auth())
        ),
        RemoteNotice::Pushed
    );
    let output = fixture_command(&server.directory.path().join("public.git"))
        .args(["cat-file", "commit", "refs/heads/signed"])
        .output()
        .expect("retrieve pushed object");
    assert!(output.status.success());
    assert_eq!(
        output.stdout,
        fixture.git(["cat-file", "commit", signed.as_str()]).stdout
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("BEGIN SSH SIGNATURE"));
}

fn sign_fixture_head(fixture: &Fixture, keygen: &Path, local: &ObjectId) -> ObjectId {
    // Exercise transport against a genuinely signed commit independently of
    // Git's platform-specific subprocess environment for signing.
    let keys = tempfile::tempdir().expect("ephemeral signing key directory");
    let key = keys.path().join("signing-key");
    let output = Command::new(keygen)
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .output()
        .expect("create ephemeral signing key");
    assert!(output.status.success());
    let unsigned = fixture.git(["cat-file", "commit", local.as_str()]).stdout;
    let message = keys.path().join("commit");
    fs::write(&message, &unsigned).expect("unsigned commit bytes");
    let output = Command::new(keygen)
        .args(["-Y", "sign", "-n", "git", "-f"])
        .arg(&key)
        .arg(&message)
        .output()
        .expect("sign isolated fixture commit");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let signature = fs::read_to_string(message.with_extension("sig")).expect("SSH signature");
    let header_end = unsigned
        .windows(2)
        .position(|pair| pair == b"\n\n")
        .expect("header boundary");
    let mut signed = unsigned[..=header_end].to_vec();
    for (number, line) in signature.lines().enumerate() {
        signed.extend_from_slice(if number == 0 { b"gpgsig " } else { b" " });
        signed.extend_from_slice(line.as_bytes());
        signed.push(b'\n');
    }
    signed.extend_from_slice(&unsigned[header_end + 1..]);
    let mut child = fixture_command(fixture.path())
        .args(["hash-object", "-w", "-t", "commit", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("store signed fixture commit");
    child
        .stdin
        .take()
        .expect("commit input")
        .write_all(&signed)
        .expect("write signed commit bytes");
    let output = child.wait_with_output().expect("signed object result");
    assert!(output.status.success());
    let hash = std::str::from_utf8(&output.stdout).expect("ASCII Git ID");
    let signed = ObjectId::new(hash.trim()).expect("signed commit ID");
    fixture.git(["update-ref", "HEAD", signed.as_str(), local.as_str()]);
    signed
}

#[test]
fn publication_can_resume_after_git_rejection_without_overwriting_remotes() {
    let (fixture, engine, repo) = setup();
    let Some(server) = Server::start() else {
        return;
    };
    let publish = |endpoint| RemoteAction::Publish {
        remote: "published".into(),
        url: endpoint,
        branch: "main".into(),
        auth: server.auth(),
    };
    let endpoint = server.url("protected");
    assert_eq!(
        run(&engine, &repo, publish(endpoint.clone())),
        RemoteNotice::Rejected
    );
    let after = snapshot(&engine, &repo);
    assert_eq!(after.entries.len(), 1);
    assert_eq!(after.entries[0].fetch.as_ref(), Some(&endpoint));
    assert!(after.upstream.is_none());
    let mismatch = request(&engine, &repo, publish(server.url("public")));
    assert!(matches!(
        execute(&engine, &repo, mismatch),
        Err(GitError::DestinationExists)
    ));
    fs::write(server.directory.path().join("allow-protected"), b"yes").expect("allow fixture push");
    assert_eq!(run(&engine, &repo, publish(endpoint)), RemoteNotice::Pushed);
    let after = snapshot(&engine, &repo);
    assert_eq!(after.entries.len(), 1);
    assert_eq!(after.upstream, Some(("published".into(), "main".into())));
    let contents = fixture_command(&server.directory.path().join("protected.git"))
        .args(["rev-parse", "refs/heads/main"])
        .output()
        .expect("read server branch");
    assert!(contents.status.success());
    assert_eq!(contents.stdout, fixture.git(["rev-parse", "HEAD"]).stdout);
}

#[test]
fn reviewed_checkout_pins_the_commit_and_preserves_local_work() {
    let (fixture, engine, repo) = setup();
    let Some(server) = Server::start() else {
        return;
    };
    let (_local, reviewed) = diverge(&fixture, &server, false);
    let checkout = || RemoteAction::CheckoutReview {
        endpoint: server.url("public"),
        revision: reviewed.as_str().into(),
        branch: "review/pr-1".into(),
        auth: server.auth(),
    };
    fixture.write("untracked", "keep");
    let dirty = request(&engine, &repo, checkout());
    assert!(matches!(
        execute(&engine, &repo, dirty),
        Err(GitError::MergeDirty)
    ));
    assert_eq!(
        fs::read(fixture.path().join("untracked")).expect("kept"),
        b"keep"
    );
    assert_eq!(server.requests(), "");
    fs::remove_file(fixture.path().join("untracked")).expect("remove disposable file");
    assert_eq!(run(&engine, &repo, checkout()), RemoteNotice::Updated);
    assert_eq!(fixture.oid("HEAD"), reviewed);
    assert_eq!(
        fixture.git(["branch", "--show-current"]).stdout,
        b"review/pr-1\n"
    );
    assert!(fixture.path().join("remote").is_file());
}

#[test]
fn local_rebase_uses_the_reviewed_branch_without_a_remote() {
    let (fixture, engine, repo) = setup();
    fixture.git(["switch", "-c", "topic"]);
    fixture.write("topic", "new base");
    let onto = fixture.commit("topic");
    fixture.git(["switch", "main"]);
    fixture.write("main", "local commit");
    let before = fixture.commit("main");
    let branch = gitrust_core::navigation::Reference {
        name: Arc::from(b"refs/heads/topic".as_slice()),
        label: "topic".into(),
        commit: onto.as_str().to_owned(),
        upstream: None,
        divergence: None,
        remote: false,
        current: false,
        occupied: false,
    };
    let mut stale = branch.clone();
    stale.commit = before.as_str().to_owned();
    assert!(matches!(
        execute(
            &engine,
            &repo,
            request(&engine, &repo, RemoteAction::RebaseLocal(stale))
        ),
        Err(GitError::StaleSnapshot)
    ));
    assert_eq!(fixture.oid("HEAD"), before);
    assert_eq!(
        run(&engine, &repo, RemoteAction::RebaseLocal(branch)),
        RemoteNotice::Integrated
    );
    assert_eq!(fixture.oid("HEAD^"), onto);
    assert_eq!(fixture.oid("topic"), onto);
    assert_eq!(
        fs::read(fixture.path().join("main")).expect("main contents"),
        b"local commit"
    );
}

#[test]
fn local_rebase_and_pull_rebase_succeed_with_non_colliding_ignored_files() {
    let (fixture, engine, repo) = setup();
    fixture.write(".gitignore", "target/\n.env\n");
    fixture.commit("ignore build artifacts");
    fixture.git(["switch", "-c", "topic"]);
    fixture.write("topic", "new base\n");
    let onto = fixture.commit("topic");
    fixture.git(["switch", "main"]);
    fixture.write("main_local", "local commit\n");
    fixture.commit("main local");
    fs::create_dir_all(fixture.path().join("target")).expect("target dir");
    fixture.write("target/artifact.bin", "keep-artifact");
    fixture.write(".env", "LOCAL_SECRET=1\n");

    let branch = gitrust_core::navigation::Reference {
        name: Arc::from(b"refs/heads/topic".as_slice()),
        label: "topic".into(),
        commit: onto.as_str().to_owned(),
        upstream: None,
        divergence: None,
        remote: false,
        current: false,
        occupied: false,
    };
    assert_eq!(
        run(&engine, &repo, RemoteAction::RebaseLocal(branch)),
        RemoteNotice::Integrated
    );
    assert_eq!(fixture.oid("HEAD^"), onto);
    assert_eq!(
        fs::read(fixture.path().join("target/artifact.bin")).expect("target preserved"),
        b"keep-artifact"
    );
    assert_eq!(
        fs::read(fixture.path().join(".env")).expect(".env preserved"),
        b"LOCAL_SECRET=1\n"
    );

    let Some(server) = Server::start() else {
        return;
    };
    add(&engine, &repo, "origin", server.url("public"));
    run(
        &engine,
        &repo,
        RemoteAction::Upstream("origin".into(), "main".into()),
    );
    let (_ours, theirs) = diverge(&fixture, &server, false);
    assert_eq!(
        run(&engine, &repo, pull(Integration::Rebase, server.auth())),
        RemoteNotice::Integrated
    );
    assert_eq!(fixture.oid("HEAD^"), theirs);
    assert_eq!(
        fs::read(fixture.path().join("target/artifact.bin")).expect("target kept after pull"),
        b"keep-artifact"
    );
    assert_eq!(
        fs::read(fixture.path().join(".env")).expect(".env kept after pull"),
        b"LOCAL_SECRET=1\n"
    );
}

#[test]
fn rebase_refuses_to_overwrite_colliding_ignored_file() {
    let (fixture, engine, repo) = setup();
    fixture.write(".gitignore", "*.env\n");
    fixture.commit("ignore env");
    fixture.git(["switch", "-c", "topic"]);
    fixture.write("secret.env", "tracked-in-topic\n");
    fixture.git(["add", "-f", "--", "secret.env"]);
    let onto = fixture.commit("add tracked secret.env");
    fixture.git(["switch", "main"]);
    fixture.write("main_only", "local\n");
    let before = fixture.commit("main commit");
    fixture.write("secret.env", "local-ignored-secret\n");

    let branch = gitrust_core::navigation::Reference {
        name: Arc::from(b"refs/heads/topic".as_slice()),
        label: "topic".into(),
        commit: onto.as_str().to_owned(),
        upstream: None,
        divergence: None,
        remote: false,
        current: false,
        occupied: false,
    };
    assert!(matches!(
        execute(
            &engine,
            &repo,
            request(&engine, &repo, RemoteAction::RebaseLocal(branch))
        ),
        Err(GitError::MergeDirty)
    ));
    assert_eq!(fixture.oid("HEAD"), before);
    assert_eq!(
        fs::read(fixture.path().join("secret.env")).expect("ignored file preserved"),
        b"local-ignored-secret\n"
    );
}

#[test]
fn rebase_batch_signature_check_handles_many_commits() {
    let (fixture, engine, repo) = setup();
    fixture.git(["switch", "-c", "topic"]);
    fixture.write("topic", "onto\n");
    let onto = fixture.commit("topic base");
    fixture.git(["switch", "main"]);
    for index in 0..60 {
        fixture.write("counter", format!("{index}\n"));
        fixture.commit(&format!("commit {index}"));
    }
    let branch = gitrust_core::navigation::Reference {
        name: Arc::from(b"refs/heads/topic".as_slice()),
        label: "topic".into(),
        commit: onto.as_str().to_owned(),
        upstream: None,
        divergence: None,
        remote: false,
        current: false,
        occupied: false,
    };
    assert_eq!(
        run(&engine, &repo, RemoteAction::RebaseLocal(branch)),
        RemoteNotice::Integrated
    );
    assert_eq!(
        fs::read(fixture.path().join("counter")).expect("replayed counter"),
        b"59\n"
    );
    assert!(fixture.path().join("topic").is_file());
}

#[cfg(unix)]
#[test]
fn remote_snapshot_and_push_preserve_native_branch_names() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let (fixture, engine, repo) = setup();
    let Some(server) = Server::start() else {
        return;
    };
    let raw_branch = if cfg!(target_os = "macos") {
        "feature-🦀".as_bytes()
    } else {
        b"feature-\xff"
    };
    let branch_os = OsStr::from_bytes(raw_branch);
    let output = fixture_command(fixture.path())
        .arg("switch")
        .arg("-c")
        .arg(branch_os)
        .output()
        .expect("create non-utf8 branch");
    assert!(output.status.success(), "{output:?}");

    add(&engine, &repo, "origin", server.url("public"));
    let snap = snapshot(&engine, &repo);
    assert_eq!(snap.current_bytes.as_deref(), Some(raw_branch));
    assert!(snap.current.is_some());

    assert_eq!(
        run(
            &engine,
            &repo,
            RemoteAction::Upstream("origin".into(), "main".into())
        ),
        RemoteNotice::Updated
    );
    let snap = snapshot(&engine, &repo);
    assert_eq!(snap.upstream, Some(("origin".into(), "main".into())));
    assert_eq!(
        run(&engine, &repo, push("origin", "main", false, server.auth())),
        RemoteNotice::Pushed
    );
}

#[test]
#[allow(clippy::too_many_lines)] // Exercise non-ff rejection, stale-lease protection, and pinned force push.
fn force_push_with_lease_succeeds_when_oid_matches_and_rejects_concurrent_remote_update() {
    let Some(server) = Server::start() else {
        return;
    };
    let (fixture, engine, repo) = setup();
    add(&engine, &repo, "origin", server.url("public"));
    fixture.write("note.txt", "v1\n");
    fixture.commit("v1");
    assert_eq!(
        run(&engine, &repo, push("origin", "main", true, server.auth())),
        RemoteNotice::Pushed
    );
    assert_eq!(
        run(
            &engine,
            &repo,
            RemoteAction::Fetch(vec!["origin".into()], server.auth())
        ),
        RemoteNotice::Fetched
    );
    let snap = snapshot(&engine, &repo);
    let pinned_oid = snap.upstream_oid.clone().expect("resolved upstream oid");

    // Rewrite local history so regular push is non-fast-forward.
    fixture.write("note.txt", "amended\n");
    fixture.git(["add", "--", "note.txt"]);
    fixture.git(["commit", "--amend", "-m", "v1 amended"]);
    assert_eq!(
        run(&engine, &repo, push("origin", "main", false, server.auth())),
        RemoteNotice::NonFastForward
    );

    // Local CAS rejects mismatched expected OID before touching the network.
    let wrong_oid = "0".repeat(pinned_oid.as_str().len());
    let stale_err = submit(
        &engine,
        Request::Remote(
            repo.clone(),
            Box::new(RemoteRequest {
                expected: snapshot(&engine, &repo),
                status: Some(Arc::new(status(&engine, &repo, false))),
                action: RemoteAction::ForcePushWithLease {
                    remote: "origin".into(),
                    branch: "main".into(),
                    expected_remote_oid: wrong_oid,
                    auth: server.auth(),
                },
                bridge: None,
                progress: None,
                rebase: None,
            }),
        ),
    )
    .result;
    assert!(matches!(stale_err, Err(GitError::StaleSnapshot)));

    // Simulate a concurrent push from another collaborator updating the remote directly.
    let remote_bare = server.directory.path().join("public.git");
    let collab = Fixture::new(&[]);
    collab.git([
        "remote",
        "add",
        "origin",
        remote_bare.to_str().expect("utf8 path"),
    ]);
    let fetch_out = fixture_command(collab.path())
        .env("GIT_ALLOW_PROTOCOL", "file")
        .args(["fetch", "origin", "main"])
        .output()
        .expect("collab fetch");
    assert!(fetch_out.status.success());
    collab.git(["reset", "--hard", "FETCH_HEAD"]);
    collab.write("collab.txt", "concurrent push\n");
    collab.commit("concurrent collaborator commit");
    let push_out = fixture_command(collab.path())
        .env("GIT_ALLOW_PROTOCOL", "file")
        .args(["push", "origin", "HEAD:refs/heads/main"])
        .output()
        .expect("collab push");
    assert!(push_out.status.success());
    let collab_tip = collab.oid("HEAD");

    // Force push pinned to the old OID MUST fail safely without overwriting collaborator commit.
    assert_eq!(
        run(
            &engine,
            &repo,
            RemoteAction::ForcePushWithLease {
                remote: "origin".into(),
                branch: "main".into(),
                expected_remote_oid: pinned_oid.as_str().to_owned(),
                auth: server.auth(),
            }
        ),
        RemoteNotice::Stale
    );
    assert_eq!(
        String::from_utf8_lossy(
            &fixture_command(&remote_bare)
                .args(["rev-parse", "refs/heads/main"])
                .output()
                .expect("remote tip")
                .stdout
        )
        .trim(),
        collab_tip.as_str()
    );

    // After fetching the new remote tip, force push with lease pinned to the current OID succeeds.
    assert_eq!(
        run(
            &engine,
            &repo,
            RemoteAction::Fetch(vec!["origin".into()], server.auth())
        ),
        RemoteNotice::Fetched
    );
    let refreshed = snapshot(&engine, &repo)
        .upstream_oid
        .expect("refreshed upstream oid");
    assert_eq!(refreshed, collab_tip);
    assert_eq!(
        run(
            &engine,
            &repo,
            RemoteAction::ForcePushWithLease {
                remote: "origin".into(),
                branch: "main".into(),
                expected_remote_oid: refreshed.as_str().to_owned(),
                auth: server.auth(),
            }
        ),
        RemoteNotice::Pushed
    );
    assert_eq!(
        String::from_utf8_lossy(
            &fixture_command(&remote_bare)
                .args(["rev-parse", "refs/heads/main"])
                .output()
                .expect("updated remote tip")
                .stdout
        )
        .trim(),
        fixture.oid("HEAD").as_str()
    );
}

#[test]
#[allow(clippy::too_many_lines)] // Exercise on-disk rebase continue, skip, abort, exec guard, and symlink guard.
fn on_disk_rebase_recovery_supports_continue_skip_abort_and_rejects_exec_and_symlinks() {
    let make_conflicting_rebase = || {
        let (fixture, engine, repo) = setup();
        fixture.write("conflict.txt", "base\n");
        fixture.commit("base");
        fixture.git(["switch", "-c", "topic"]);
        fixture.write("conflict.txt", "topic\n");
        fixture.commit("topic");
        fixture.git(["switch", "main"]);
        fixture.write("conflict.txt", "main\n");
        let pre_rebase = fixture.commit("main");
        let out = fixture_command(fixture.path())
            .args(["rebase", "topic"])
            .output()
            .expect("start external rebase");
        assert!(!out.status.success(), "expected rebase conflict");
        (fixture, engine, repo, pre_rebase)
    };

    // 1. ContinueRebaseOnDisk rejects unmerged conflicts, then succeeds after staging resolution.
    let (fixture, engine, repo, _) = make_conflicting_rebase();
    assert!(snapshot(&engine, &repo).rebase);
    assert!(matches!(
        submit(
            &engine,
            Request::Remote(
                repo.clone(),
                Box::new(RemoteRequest {
                    expected: snapshot(&engine, &repo),
                    status: Some(Arc::new(status(&engine, &repo, false))),
                    action: RemoteAction::ContinueRebaseOnDisk,
                    bridge: None,
                    progress: None,
                    rebase: None,
                }),
            ),
        )
        .result,
        Err(GitError::MergeDirty)
    ));
    fixture.write("conflict.txt", "resolved\n");
    fixture.git(["add", "--", "conflict.txt"]);
    assert_eq!(
        run(&engine, &repo, RemoteAction::ContinueRebaseOnDisk),
        RemoteNotice::Integrated
    );
    assert!(!snapshot(&engine, &repo).rebase);
    assert_eq!(
        fs::read(fixture.path().join("conflict.txt")).expect("resolved"),
        b"resolved\n"
    );

    // 2. SkipRebase skips the conflicting commit cleanly.
    let (fixture, engine, repo, _) = make_conflicting_rebase();
    assert_eq!(
        run(&engine, &repo, RemoteAction::SkipRebase),
        RemoteNotice::Integrated
    );
    assert!(!snapshot(&engine, &repo).rebase);
    assert_eq!(
        fs::read(fixture.path().join("conflict.txt")).expect("skipped to topic"),
        b"topic\n"
    );

    // 3. AbortRebaseConfirmed aborts even after local edits and restores pre-rebase HEAD.
    let (fixture, engine, repo, pre_rebase) = make_conflicting_rebase();
    fixture.write("conflict.txt", "manual edit before abort\n");
    assert_eq!(
        run(&engine, &repo, RemoteAction::AbortRebaseConfirmed),
        RemoteNotice::RebaseAborted
    );
    assert!(!snapshot(&engine, &repo).rebase);
    assert_eq!(fixture.oid("HEAD"), pre_rebase);

    // 4. Security: malicious `exec` instruction in rebase-merge/git-rebase-todo is blocked.
    let (fixture, engine, repo, _) = make_conflicting_rebase();
    let marker = fixture.path().join("pwned");
    let todo = fixture.path().join(".git/rebase-merge/git-rebase-todo");
    fs::write(&todo, format!("exec touch \"{}\"\n", marker.display())).expect("inject exec");
    fixture.write("conflict.txt", "resolved\n");
    fixture.git(["add", "--", "conflict.txt"]);
    let err = submit(
        &engine,
        Request::Remote(
            repo.clone(),
            Box::new(RemoteRequest {
                expected: snapshot(&engine, &repo),
                status: Some(Arc::new(status(&engine, &repo, false))),
                action: RemoteAction::ContinueRebaseOnDisk,
                bridge: None,
                progress: None,
                rebase: None,
            }),
        ),
    )
    .result
    .expect_err("exec in git-rebase-todo must fail closed");
    assert!(
        matches!(
            err,
            GitError::UnsupportedRepositoryFeature("rebase contains non-pick instructions")
        ),
        "got {err:?}"
    );
    assert!(!marker.exists(), "exec command must never execute");

    // 5. Security: symlink at .git/rebase-merge is rejected.
    #[cfg(unix)]
    {
        let (fixture, engine, repo) = setup();
        let outside = tempfile::tempdir().expect("outside");
        std::os::unix::fs::symlink(outside.path(), fixture.path().join(".git/rebase-merge"))
            .expect("symlink rebase-merge");
        let err = submit(&engine, Request::Inspect(repo, Inspection::Remotes))
            .result
            .expect_err("symlinked rebase-merge must fail closed");
        assert!(
            matches!(err, GitError::SecurityPolicyViolation(_)),
            "got {err:?}"
        );
    }
}

#[test]
fn tag_transfer_uses_only_tag_refs_and_preserves_conflicting_tags() {
    let Some(server) = Server::start() else {
        return;
    };
    let (publisher, engine, publishing_repo) = setup();
    let (reader, _, reading_repo) = setup();
    let origin = || server.url("public");
    add(&engine, &publishing_repo, "origin", origin());
    add(&engine, &reading_repo, "origin", origin());
    publisher.write("shared", "release\n");
    let release_id = publisher.commit("release");
    publisher.git(["tag", "preview"]);
    publisher.git(["tag", "--annotate", "-m", "Release note", "v1"]);
    let annotated = publisher.oid("refs/tags/v1");

    let push = || RemoteAction::PushTags("origin".into(), server.auth());
    let fetch = || RemoteAction::FetchTags("origin".into(), server.auth());
    assert_eq!(run(&engine, &publishing_repo, push()), RemoteNotice::Pushed);

    let original = reader.oid("HEAD");
    reader.git(["tag", "v1"]);
    assert_ne!(run(&engine, &reading_repo, fetch()), RemoteNotice::Fetched);
    assert_eq!(reader.oid("refs/tags/v1"), original);
    assert!(!reader.path().join(".git/refs/tags/preview").exists());
    reader.git(["tag", "--delete", "v1"]);
    reader.git(["tag", "local-only"]);
    reader.git(["config", "--local", "fetch.pruneTags", "true"]);
    assert_eq!(run(&engine, &reading_repo, fetch()), RemoteNotice::Fetched);
    assert_eq!(reader.oid("HEAD"), original);
    assert_eq!(reader.oid("refs/tags/local-only"), original);
    assert_eq!(reader.oid("refs/tags/preview"), release_id);
    assert_eq!(reader.oid("refs/tags/v1"), annotated);

    publisher.git(["tag", "--force", "v1", release_id.as_str()]);
    assert_ne!(run(&engine, &publishing_repo, push()), RemoteNotice::Pushed);
    assert_eq!(run(&engine, &reading_repo, fetch()), RemoteNotice::Fetched);
    assert_eq!(reader.oid("refs/tags/v1"), annotated);
    let remote = server.directory.path().join("public.git");
    let refs = fixture_command(&remote)
        .args(["for-each-ref", "--format=%(refname)"])
        .output()
        .expect("list remote refs");
    assert!(refs.status.success());
    assert_eq!(refs.stdout, b"refs/tags/preview\nrefs/tags/v1\n");
}

#[test]
fn reviewed_remote_branch_delete_uses_a_lease_and_updates_tracking() {
    let Some(server) = Server::start() else {
        return;
    };
    let (fixture, engine, repo) = setup();
    let remote_dir = server.directory.path().join("public.git");
    let initial = fixture.oid("HEAD");
    let update_remote = |id: &ObjectId| {
        let output = fixture_command(fixture.path())
            .env("GIT_ALLOW_PROTOCOL", "file")
            .arg("push")
            .arg("--")
            .arg(&remote_dir)
            .arg(format!("{}:refs/heads/topic", id.as_str()))
            .output()
            .expect("seed remote topic");
        assert!(output.status.success(), "{output:?}");
    };
    update_remote(&initial);
    add(&engine, &repo, "origin", server.url("public"));
    let fetch = || {
        run(
            &engine,
            &repo,
            RemoteAction::Fetch(vec!["origin".into()], server.auth()),
        )
    };
    let delete = |expected: &ObjectId| {
        use gitrust_core::navigation::Reference;
        RemoteAction::DeleteRemoteBranch {
            remote: "origin".into(),
            branch: Reference {
                name: (&b"refs/remotes/origin/topic"[..]).into(),
                label: "origin/topic".into(),
                commit: expected.as_str().into(),
                upstream: None,
                divergence: None,
                remote: true,
                current: false,
                occupied: false,
            },
            auth: server.auth(),
        }
    };
    assert_eq!(fetch(), RemoteNotice::Fetched);
    fixture.write("shared", "advanced\n");
    let advanced = fixture.commit("advanced");
    update_remote(&advanced);
    assert_ne!(
        run(&engine, &repo, delete(&initial)),
        RemoteNotice::BranchDeleted
    );
    assert_eq!(fixture.oid("refs/remotes/origin/topic"), initial);
    assert_eq!(fetch(), RemoteNotice::Fetched);
    assert_eq!(fixture.oid("refs/remotes/origin/topic"), advanced);
    assert_eq!(
        run(&engine, &repo, delete(&advanced)),
        RemoteNotice::BranchDeleted
    );
    for (cwd, name) in [
        (fixture.path(), "refs/remotes/origin/topic"),
        (remote_dir.as_path(), "refs/heads/topic"),
    ] {
        let result = fixture_command(cwd)
            .args(["show-ref", "--verify", "--quiet", "--", name])
            .status()
            .expect("check ref deletion");
        assert_eq!(result.code(), Some(1));
    }
    assert_eq!(fixture.oid("HEAD"), advanced);
}

#[test]
fn push_large_blob_warning_precedes_transport_and_accepts_explicit_review() {
    let Some(server) = Server::start() else {
        return;
    };
    let (fixture, _, _) = setup();
    let service = engine(EngineOptions {
        large_object_limit: 64,
        ..EngineOptions::default()
    });
    let repo = trust(&service, fixture.path());
    add(&service, &repo, "origin", server.url("public"));
    fixture.write("large", "x".repeat(65));
    let expected = fixture.commit("large blob");
    let push = |reviewed| RemoteAction::Push {
        remote: "origin".into(),
        branch: "main".into(),
        track: false,
        auth: Auth {
            allow_large_objects: reviewed,
            ..server.auth()
        },
    };
    assert!(matches!(
        execute(&service, &repo, request(&service, &repo, push(false))),
        Err(GitError::LargeObject)
    ));
    assert_eq!(server.requests(), "");
    assert_eq!(run(&service, &repo, push(true)), RemoteNotice::Pushed);
    let bare = server.directory.path().join("public.git");
    let actual = fixture_command(&bare)
        .args(["rev-parse", "--verify", "refs/heads/main"])
        .output()
        .expect("remote HEAD");
    assert_eq!(
        String::from_utf8_lossy(&actual.stdout).trim(),
        expected.as_str()
    );
}
