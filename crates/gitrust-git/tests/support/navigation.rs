use super::*;
use gitrust_core::changes::{ChangeKey, ChangeSide, CommitAuthor, CommitDraft};
use gitrust_core::navigation::SequencerKind;
use gitrust_git::{
    AbortProof, BranchList, BranchSource, MergeState, Mutation, MutationAction, NavigationOutcome,
    RefMutation, RefTip,
};
use std::sync::Arc;

fn branch_list(engine: &GitEngine, repo: &TrustedRepository) -> BranchList {
    let TaskValue::Branches(list) = inspect(engine, repo, Inspection::Branches) else {
        panic!("branch list required");
    };
    list
}

fn branch(engine: &GitEngine, repo: &TrustedRepository, name: &str) -> RefTip {
    let reference = branch_list(engine, repo)
        .branches
        .into_iter()
        .find(|branch| branch.name.as_bytes() == name.as_bytes())
        .expect("branch exists");
    RefTip {
        name: reference.name,
        id: reference.id,
    }
}

fn run(
    engine: &GitEngine,
    repo: &TrustedRepository,
    command: RefMutation,
) -> Result<TaskValue, GitError> {
    let expected = Arc::new(status(engine, repo, false));
    mutate(engine, repo, command, expected)
}

fn mutate(
    engine: &GitEngine,
    repo: &TrustedRepository,
    command: RefMutation,
    expected: Arc<RepositoryStatus>,
) -> Result<TaskValue, GitError> {
    submit(
        engine,
        Request::Mutate(
            repo.clone(),
            Box::new(Mutation {
                expected,
                action: MutationAction::Navigate(Box::new(command)),
            }),
        ),
    )
    .result
}

fn author() -> CommitAuthor {
    CommitAuthor {
        name: "Stage Five".into(),
        email: "five@example.invalid".into(),
    }
}

fn outcome(
    value: Result<TaskValue, GitError>,
    expected: NavigationOutcome,
) -> Option<Arc<AbortProof>> {
    let TaskValue::NavigationResult(result) = value.expect("navigation operation") else {
        panic!("expected outcome");
    };
    assert_eq!(result.outcome, expected);
    result.abort
}

#[test]
fn branch_lifecycle_validates_names_and_preserves_local_work() {
    let fixture = Fixture::new(&[]);
    fixture.write("tracked", "base");
    let base = fixture.commit("base");
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    for invalid in ["--force", "@{-1}", "a..b", "HEAD", "bad name"] {
        assert!(matches!(
            run(
                &service,
                &repo,
                RefMutation::Create(invalid.into(), BranchSource::Head)
            ),
            Err(GitError::InvalidReference)
        ));
    }
    outcome(
        run(
            &service,
            &repo,
            RefMutation::Create("topic".into(), BranchSource::Commit(base.clone())),
        ),
        NavigationOutcome::BranchUpdated,
    );
    assert!(
        run(
            &service,
            &repo,
            RefMutation::Create("topic".into(), BranchSource::Head)
        )
        .is_err()
    );
    let topic = branch(&service, &repo, "refs/heads/topic");
    assert_eq!(topic.id, base);
    fixture.write("tracked", "staged");
    fixture.git(["add", "--", "tracked"]);
    fixture.write("tracked", "unstaged");
    outcome(
        run(&service, &repo, RefMutation::Switch(topic)),
        NavigationOutcome::BranchUpdated,
    );
    assert_eq!(fixture.git(["show", ":tracked"]).stdout, b"staged");
    assert_eq!(
        fs::read(fixture.path().join("tracked")).expect("worktree"),
        b"unstaged"
    );
    let topic = branch(&service, &repo, "refs/heads/topic");
    assert!(matches!(
        run(&service, &repo, RefMutation::Delete(topic.clone())),
        Err(GitError::BranchOccupied)
    ));
    outcome(
        run(
            &service,
            &repo,
            RefMutation::Rename(topic, "renamed".into()),
        ),
        NavigationOutcome::BranchUpdated,
    );
    assert_eq!(
        fixture.git(["symbolic-ref", "--short", "HEAD"]).stdout,
        b"renamed\n"
    );
    outcome(
        run(
            &service,
            &repo,
            RefMutation::Switch(branch(&service, &repo, "refs/heads/main")),
        ),
        NavigationOutcome::BranchUpdated,
    );
    outcome(
        run(
            &service,
            &repo,
            RefMutation::Delete(branch(&service, &repo, "refs/heads/renamed")),
        ),
        NavigationOutcome::BranchUpdated,
    );
}

#[test]
fn unsafe_checkout_and_linked_worktree_mutations_are_blocked() {
    let fixture = Fixture::new(&[]);
    fixture.write("tracked", "base");
    fixture.commit("base");
    fixture.git(["checkout", "-b", "topic"]);
    fixture.write("tracked", "different");
    fixture.commit("topic");
    fixture.git(["checkout", "main"]);
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    fixture.write("tracked", "local");
    let topic = branch(&service, &repo, "refs/heads/topic");
    assert!(matches!(
        run(&service, &repo, RefMutation::Switch(topic.clone())),
        Err(GitError::BranchSwitchBlocked)
    ));
    assert!(matches!(
        run(&service, &repo, RefMutation::Delete(topic.clone())),
        Err(GitError::BranchUnmerged)
    ));
    assert_eq!(
        fs::read(fixture.path().join("tracked")).expect("worktree"),
        b"local"
    );
    let sibling = tempfile::tempdir().expect("linked worktree parent");
    let path = sibling.path().join("tree");
    fixture.git([
        OsStr::new("worktree"),
        OsStr::new("add"),
        path.as_os_str(),
        OsStr::new("topic"),
    ]);
    assert!(matches!(
        run(&service, &repo, RefMutation::Delete(topic.clone())),
        Err(GitError::BranchOccupied)
    ));
    assert!(matches!(
        run(&service, &repo, RefMutation::Rename(topic, "moved".into())),
        Err(GitError::BranchOccupied)
    ));
}

#[test]
fn tracking_refs_and_anchored_pages_survive_a_head_change() {
    let fixture = Fixture::new(&[]);
    let root = fixture.commit("root");
    let middle = fixture.commit("middle");
    let latest = fixture.commit("latest");
    fixture.git(["remote", "add", "origin", "https://example.invalid/repo"]);
    fixture.git(["update-ref", "refs/remotes/origin/topic", latest.as_str()]);
    fixture.git(["branch", "--set-upstream-to=origin/topic", "main"]);
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let remote = branch(&service, &repo, "refs/remotes/origin/topic");
    outcome(
        run(
            &service,
            &repo,
            RefMutation::Create("tracking".into(), BranchSource::Reference(remote)),
        ),
        NavigationOutcome::BranchUpdated,
    );
    let branches = branch_list(&service, &repo);
    let tracking = branches
        .branches
        .iter()
        .find(|branch| branch.name.as_bytes() == b"refs/heads/tracking")
        .expect("tracking branch");
    assert_eq!(tracking.divergence, Some((0, 0)));
    assert_eq!(
        tracking.upstream.as_ref().map(ReferenceName::as_bytes),
        Some(b"refs/remotes/origin/topic".as_slice())
    );
    fixture.commit("outside snapshot");
    let TaskValue::History(page) = inspect(
        &service,
        &repo,
        Inspection::AnchoredHistory(latest.clone(), HistoryPage::new(1, 2).expect("page")),
    ) else {
        panic!("expected page");
    };
    assert_eq!(page.root, Some(latest));
    assert_eq!(
        page.commits
            .into_iter()
            .map(|commit| commit.id)
            .collect::<Vec<_>>(),
        [middle, root.clone()]
    );
    fixture.git(["checkout", "--detach", root.as_str()]);
    assert!(matches!(
        branch_list(&service, &repo).head,
        HeadState::Detached(_)
    ));
}

#[test]
fn root_comparison_and_unborn_history_are_supported() {
    let fixture = Fixture::new(&[]);
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let TaskValue::History(page) = inspect(
        &service,
        &repo,
        Inspection::History(HistoryPage::new(0, 10).expect("page")),
    ) else {
        panic!("expected page");
    };
    assert!(page.root.is_none());
    fixture.write("example", "one\ntwo\n");
    let root = fixture.commit("root");
    let TaskValue::CommitDetails(details) = inspect(
        &service,
        &repo,
        Inspection::CommitDetails(root.clone(), None),
    ) else {
        panic!("expected details");
    };
    assert!(details.parent.is_none());
    assert_eq!(details.files[0].lines, Some((2, 0)));
    let TaskValue::Change(patch) = inspect(
        &service,
        &repo,
        Inspection::CommitPatch {
            id: root,
            parent: None,
            path: RepoPath::new("example".into()).expect("path"),
            previous_path: None,
        },
    ) else {
        panic!("expected patch");
    };
    assert!(patch.display().text.contains("+two"));
}

#[test]
fn commit_patch_reuses_the_selected_rename_source() {
    let fixture = Fixture::new(&[]);
    fixture.write("original.txt", "one\ntwo\n");
    let parent = fixture.commit("base");
    fixture.git(["mv", "original.txt", "renamed.txt"]);
    let id = fixture.commit("rename");
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let TaskValue::CommitDetails(mut details) = inspect(
        &service,
        &repo,
        Inspection::CommitDetails(id.clone(), Some(parent.clone())),
    ) else {
        panic!("expected details");
    };
    let file = details.files.pop().expect("file");
    assert_eq!(file.previous.as_deref(), Some(Path::new("original.txt")));
    let report = submit(
        &service,
        Request::Inspect(
            repo,
            Inspection::CommitPatch {
                id,
                parent: Some(parent),
                path: RepoPath::new(file.path).expect("path"),
                previous_path: file
                    .previous
                    .map(|path| RepoPath::new(path).expect("previous path")),
            },
        ),
    );
    assert_eq!(report.processes.len(), 1);
    let TaskValue::Change(patch) = report.result.expect("rename patch") else {
        panic!("expected patch");
    };
    assert!(
        patch
            .display()
            .text
            .contains("rename from original.txt\nrename to renamed.txt")
    );
}

#[test]
fn fast_forward_three_way_and_parent_comparisons() {
    let fixture = Fixture::new(&[]);
    fixture.commit("base");
    fixture.git(["checkout", "-b", "topic"]);
    fixture.write("topic-file", "topic\n");
    let topic = fixture.commit("topic");
    fixture.git(["checkout", "main"]);
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let topic_ref = branch(&service, &repo, "refs/heads/topic");
    outcome(
        run(
            &service,
            &repo,
            RefMutation::Merge(topic_ref.clone(), author()),
        ),
        NavigationOutcome::FastForward,
    );
    assert_eq!(fixture.oid("HEAD"), topic);
    outcome(
        run(&service, &repo, RefMutation::Merge(topic_ref, author())),
        NavigationOutcome::Integrated,
    );
    fixture.git(["checkout", "-b", "side"]);
    fixture.write("side-file", "side\n");
    let side = fixture.commit("side");
    fixture.git(["checkout", "main"]);
    fixture.write("main-file", "main\n");
    let main = fixture.commit("main");
    let side_ref = branch(&service, &repo, "refs/heads/side");
    outcome(
        run(&service, &repo, RefMutation::Merge(side_ref, author())),
        NavigationOutcome::MergePending,
    );
    let draft = CommitDraft {
        title: "Merge side".into(),
        author: author(),
        ..CommitDraft::default()
    };
    outcome(
        run(&service, &repo, RefMutation::Finish(side.clone(), draft)),
        NavigationOutcome::MergeCommitted,
    );
    let head = fixture.oid("HEAD");
    for (parent, changed) in [(main.clone(), "side-file"), (side.clone(), "main-file")] {
        let TaskValue::CommitDetails(details) = inspect(
            &service,
            &repo,
            Inspection::CommitDetails(head.clone(), Some(parent)),
        ) else {
            panic!("expected details");
        };
        assert_eq!(details.commit.parents, [main.clone(), side.clone()]);
        assert_eq!(details.files.len(), 1);
        assert_eq!(details.files[0].path, Path::new(changed));
    }
}

#[test]
fn conflict_abort_protects_subsequent_bytes_and_resolved_index_can_finish() {
    let fixture = Fixture::new(&[]);
    fixture.write("shared", "base\n");
    fixture.commit("base");
    fixture.git(["checkout", "-b", "side"]);
    fixture.write("shared", "side\n");
    let side = fixture.commit("side");
    fixture.git(["checkout", "main"]);
    fixture.write("shared", "main\n");
    let main = fixture.commit("main");
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let tip = branch(&service, &repo, "refs/heads/side");
    let abort = outcome(
        run(&service, &repo, RefMutation::Merge(tip.clone(), author())),
        NavigationOutcome::MergePending,
    )
    .expect("abort receipt");
    outcome(
        run(&service, &repo, RefMutation::Abort(abort)),
        NavigationOutcome::MergeAborted,
    );
    assert_eq!(fixture.oid("HEAD"), main);
    assert_eq!(
        fs::read(fixture.path().join("shared")).expect("aborted content"),
        b"main\n"
    );
    let abort = outcome(
        run(&service, &repo, RefMutation::Merge(tip, author())),
        NavigationOutcome::MergePending,
    )
    .expect("abort receipt");
    let TaskValue::Navigation(snapshot) = inspect(&service, &repo, Inspection::Navigation) else {
        panic!("expected merge state");
    };
    assert_eq!(snapshot.merge, MergeState::Active(side.clone(), 1));
    fixture.write("shared", "manual resolution\n");
    assert!(matches!(
        run(&service, &repo, RefMutation::Abort(abort)),
        Err(GitError::StaleSnapshot)
    ));
    assert_eq!(
        fs::read(fixture.path().join("shared")).expect("resolution preserved"),
        b"manual resolution\n"
    );
    let expected = Arc::new(status(&service, &repo, false));
    let staged = submit(
        &service,
        Request::Mutate(
            repo.clone(),
            Box::new(Mutation {
                expected,
                action: MutationAction::Stage(vec![ChangeKey {
                    path: "shared".into(),
                    side: ChangeSide::Conflict,
                }]),
            }),
        ),
    );
    assert!(matches!(staged.result, Ok(TaskValue::Changed(None))));
    let draft = CommitDraft {
        title: "Resolve shared file".into(),
        author: author(),
        ..CommitDraft::default()
    };
    outcome(
        run(&service, &repo, RefMutation::Finish(side, draft)),
        NavigationOutcome::MergeCommitted,
    );
    assert_eq!(
        fixture.git(["show", "HEAD:shared"]).stdout,
        b"manual resolution\n"
    );
}

#[test]
fn mutation_refuses_stale_status_and_timed_out_writes() {
    let fixture = Fixture::new(&[]);
    fixture.commit("base");
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let expected = Arc::new(status(&service, &repo, false));
    fixture.write("local", "preserve");
    assert!(matches!(
        mutate(
            &service,
            &repo,
            RefMutation::Create("stale".into(), BranchSource::Head),
            expected
        ),
        Err(GitError::StaleSnapshot)
    ));
    let timed = engine(EngineOptions {
        timeout: std::time::Duration::from_nanos(1),
        ..EngineOptions::default()
    });
    let expected = Arc::new(status(&service, &repo, false));
    assert!(matches!(
        mutate(
            &timed,
            &repo,
            RefMutation::Create("timed".into(), BranchSource::Head),
            expected
        ),
        Err(GitError::Timeout)
    ));
    assert_eq!(
        fixture
            .git(["for-each-ref", "--format=%(refname)", "refs/heads/"])
            .stdout,
        b"refs/heads/main\n"
    );
}

#[test]
fn checkout_and_merge_do_not_overwrite_ignored_files() {
    let fixture = Fixture::new(&[]);
    fixture.write(".gitignore", "ignored\n");
    fixture.commit("base");
    fixture.git(["checkout", "-b", "topic"]);
    fixture.write("ignored", "tracked on topic");
    fixture.git(["add", "-f", "--", "ignored"]);
    fixture.commit("topic");
    fixture.git(["checkout", "main"]);
    fixture.write("ignored", "preserve the ignored copy");
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let topic = branch(&service, &repo, "refs/heads/topic");
    assert!(matches!(
        run(&service, &repo, RefMutation::Switch(topic.clone())),
        Err(GitError::BranchSwitchBlocked)
    ));
    assert!(run(&service, &repo, RefMutation::Merge(topic, author())).is_err());
    assert_eq!(
        fs::read(fixture.path().join("ignored")).expect("untracked data"),
        b"preserve the ignored copy"
    );
    assert_eq!(
        fixture.git(["symbolic-ref", "--short", "HEAD"]).stdout,
        b"main\n"
    );
}

#[test]
fn branch_comparison_counts_divergence_and_rejects_moved_tips() {
    let fixture = Fixture::new(&[]);
    fixture.commit("base");
    fixture.git(["switch", "-c", "topic"]);
    fixture.write("topic", "topic");
    fixture.commit("on topic");
    fixture.git(["switch", "main"]);
    fixture.write("main", "main");
    let head = fixture.commit("on main");
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let topic = branch(&service, &repo, "refs/heads/topic");
    assert!(matches!(
        inspect(
            &service,
            &repo,
            Inspection::CompareBranches(head.clone(), topic.clone())
        ),
        TaskValue::BranchComparison(1, 1)
    ));
    fixture.git(["branch", "-f", "topic", "HEAD"]);
    assert!(matches!(
        submit(
            &service,
            Request::Inspect(repo, Inspection::CompareBranches(head, topic))
        )
        .result,
        Err(GitError::StaleSnapshot)
    ));
}

#[test]
fn squash_stages_changes_without_rewriting_the_target_or_creating_merge_state() {
    let fixture = Fixture::new(&[]);
    let base = fixture.commit("base");
    fixture.git(["switch", "-c", "topic"]);
    fixture.write("topic", "from topic");
    fixture.commit("on topic");
    fixture.git(["switch", "main"]);
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let topic = branch(&service, &repo, "refs/heads/topic");
    fixture.write("local", "keep");
    assert!(matches!(
        run(
            &service,
            &repo,
            RefMutation::Squash(topic.clone(), author())
        ),
        Err(GitError::MergeDirty)
    ));
    assert_eq!(
        fs::read(fixture.path().join("local")).expect("local file"),
        b"keep"
    );
    fs::remove_file(fixture.path().join("local")).expect("remove fixture file");
    outcome(
        run(&service, &repo, RefMutation::Squash(topic, author())),
        NavigationOutcome::SquashStaged,
    );
    assert_eq!(fixture.oid("HEAD"), base);
    assert!(!fixture.path().join(".git/MERGE_HEAD").exists());
    assert_eq!(fixture.git(["show", ":topic"]).stdout, b"from topic");
}

#[test]
fn stash_preserves_index_worktree_and_untracked_content_with_ignored_files_in_place() {
    let fixture = Fixture::new(&[]);
    fixture.write("tracked", "base");
    fixture.write(".gitignore", "ignored\n");
    fixture.commit("base");
    fixture.git(["config", "--local", "user.name", "Fixture"]);
    fixture.git(["config", "--local", "user.email", "fixture@example.invalid"]);
    fixture.write("tracked", "staged");
    fixture.git(["add", "--", "tracked"]);
    fixture.write("tracked", "unstaged");
    fixture.write("new file", "untracked");
    fixture.write("ignored", "ignored contents");
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    outcome(
        run(&service, &repo, RefMutation::Stash(None)),
        NavigationOutcome::Stashed,
    );
    let TaskValue::Stashes(entries) = inspect(&service, &repo, Inspection::Stashes) else {
        panic!("expected saved stash");
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id, fixture.oid("refs/stash").as_str());
    assert_eq!(
        String::from_utf8_lossy(&fixture.git(["status", "--porcelain"]).stdout),
        ""
    );
    assert_eq!(
        fixture.git(["show", "stash@{0}:tracked"]).stdout,
        b"unstaged"
    );
    assert_eq!(
        fixture.git(["show", "stash@{0}^2:tracked"]).stdout,
        b"staged"
    );
    assert_eq!(
        fixture.git(["show", "stash@{0}^3:new file"]).stdout,
        b"untracked"
    );
    assert_eq!(
        fs::read(fixture.path().join("ignored")).expect("ignored file"),
        b"ignored contents"
    );
}

#[test]
#[allow(clippy::too_many_lines)] // Exercise custom message push, CAS check, apply, drop, and pop.
fn stash_lifecycle_supports_custom_message_apply_pop_drop_and_stale_cas_rejection() {
    let fixture = Fixture::new(&[]);
    fixture.write("tracked", "base\n");
    fixture.commit("base");
    fixture.git(["config", "--local", "user.name", "Fixture"]);
    fixture.git(["config", "--local", "user.email", "fixture@example.invalid"]);
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());

    // Push first stash with a custom message starting with dashes (safe from option injection).
    fixture.write("tracked", "first edit\n");
    fixture.write("untracked.txt", "extra\n");
    outcome(
        run(
            &service,
            &repo,
            RefMutation::Stash(Some("--wip-auth-refactor".into())),
        ),
        NavigationOutcome::Stashed,
    );
    let TaskValue::Stashes(entries) = inspect(&service, &repo, Inspection::Stashes) else {
        panic!("expected stashes");
    };
    assert_eq!(entries.len(), 1);
    assert!(
        entries[0].subject.contains("--wip-auth-refactor"),
        "missing custom message in {:?}",
        entries[0].subject
    );
    let first_id = ObjectId::new(&entries[0].id).expect("first stash oid");

    // Push second stash so we have two slots.
    fixture.write("tracked", "second edit\n");
    outcome(
        run(
            &service,
            &repo,
            RefMutation::Stash(Some("second stash".into())),
        ),
        NavigationOutcome::Stashed,
    );
    let TaskValue::Stashes(entries) = inspect(&service, &repo, Inspection::Stashes) else {
        panic!("expected two stashes");
    };
    assert_eq!(entries.len(), 2);
    let second_id = ObjectId::new(&entries[0].id).expect("second stash oid");
    assert_eq!(entries[1].id, first_id.as_str());

    // Stale CAS check rejects mismatched OID at slot 0.
    assert!(matches!(
        run(
            &service,
            &repo,
            RefMutation::StashApply {
                index: 0,
                expected_id: first_id.clone(),
            },
        ),
        Err(GitError::StaleSnapshot)
    ));

    // Apply stash@{1} keeps both stashes and restores tracked + untracked files.
    outcome(
        run(
            &service,
            &repo,
            RefMutation::StashApply {
                index: 1,
                expected_id: first_id.clone(),
            },
        ),
        NavigationOutcome::StashApplied,
    );
    assert_eq!(
        fs::read(fixture.path().join("tracked")).expect("applied tracked"),
        b"first edit\n"
    );
    assert_eq!(
        fs::read(fixture.path().join("untracked.txt")).expect("applied untracked"),
        b"extra\n"
    );
    let TaskValue::Stashes(entries) = inspect(&service, &repo, Inspection::Stashes) else {
        panic!("expected stashes preserved after apply");
    };
    assert_eq!(entries.len(), 2);

    // Clean worktree, drop stash@{1}, then pop stash@{0}.
    fixture.git(["checkout", "--", "tracked"]);
    fs::remove_file(fixture.path().join("untracked.txt")).expect("remove untracked");
    outcome(
        run(
            &service,
            &repo,
            RefMutation::StashDrop {
                index: 1,
                expected_id: first_id,
            },
        ),
        NavigationOutcome::StashDropped,
    );
    let TaskValue::Stashes(entries) = inspect(&service, &repo, Inspection::Stashes) else {
        panic!("expected one stash left");
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id, second_id.as_str());

    outcome(
        run(
            &service,
            &repo,
            RefMutation::StashPop {
                index: 0,
                expected_id: second_id,
            },
        ),
        NavigationOutcome::StashPopped,
    );
    assert_eq!(
        fs::read(fixture.path().join("tracked")).expect("popped tracked"),
        b"second edit\n"
    );
    let TaskValue::Stashes(entries) = inspect(&service, &repo, Inspection::Stashes) else {
        panic!("expected empty stash list after pop");
    };
    assert_eq!(entries.len(), 0);
}

#[test]
fn stash_pop_conflict_preserves_stash_entry_and_reports_conflicts() {
    let fixture = Fixture::new(&[]);
    fixture.write("conflict.txt", "base\n");
    fixture.commit("base");
    fixture.git(["config", "--local", "user.name", "Fixture"]);
    fixture.git(["config", "--local", "user.email", "fixture@example.invalid"]);
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());

    fixture.write("conflict.txt", "from stash\n");
    outcome(
        run(
            &service,
            &repo,
            RefMutation::Stash(Some("conflict test".into())),
        ),
        NavigationOutcome::Stashed,
    );
    let TaskValue::Stashes(entries) = inspect(&service, &repo, Inspection::Stashes) else {
        panic!("expected stash");
    };
    let stash_id = ObjectId::new(&entries[0].id).expect("stash oid");

    fixture.write("conflict.txt", "from main\n");
    fixture.commit("diverge");

    outcome(
        run(
            &service,
            &repo,
            RefMutation::StashPop {
                index: 0,
                expected_id: stash_id.clone(),
            },
        ),
        NavigationOutcome::StashConflicts,
    );
    let current = status(&service, &repo, false);
    assert!(
        current
            .entries
            .iter()
            .any(|entry| matches!(entry.kind, EntryKind::Unmerged { .. })),
        "expected unmerged conflict entry"
    );
    let TaskValue::Stashes(after) = inspect(&service, &repo, Inspection::Stashes) else {
        panic!("expected preserved stash");
    };
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, stash_id.as_str());
}

#[test]
fn applies_and_reverts_history_commits_including_the_first_parent_of_a_merge() {
    let fixture = Fixture::new(&[]);
    fixture.write("base", "original\n");
    fixture.commit("base");
    fixture.git(["config", "--local", "user.name", "Fixture"]);
    fixture.git(["config", "--local", "user.email", "fixture@example.invalid"]);
    fixture.git(["branch", "destination"]);
    fixture.git(["switch", "-c", "topic"]);
    fixture.write("topic", "topic change\n");
    let topic = fixture.commit("topic change");
    fixture.git(["switch", "main"]);
    fixture.write("main", "main change\n");
    fixture.commit("main change");
    fixture.git(["merge", "--no-ff", "--no-edit", "--", "topic"]);
    let merge = fixture.oid("HEAD");
    fixture.git(["switch", "destination"]);

    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    for revision in [topic, merge] {
        outcome(
            run(&service, &repo, RefMutation::CherryPick(revision.clone())),
            NavigationOutcome::SequencerCompleted(SequencerKind::CherryPick),
        );
        assert_eq!(
            fs::read(fixture.path().join("topic")).expect("read cherry-picked file"),
            b"topic change\n"
        );
        assert!(!fixture.path().join("main").exists());
        outcome(
            run(&service, &repo, RefMutation::Revert(revision)),
            NavigationOutcome::SequencerCompleted(SequencerKind::Revert),
        );
        assert!(!fixture.path().join("topic").exists());
    }
}

#[test]
fn cherry_pick_and_revert_protect_dirty_worktrees_and_ignored_files() {
    let fixture = Fixture::new(&[]);
    fixture.write(".gitignore", "*.tmp\n");
    let base = fixture.commit("ignore local files");
    fixture.git(["config", "--local", "user.name", "Fixture"]);
    fixture.git(["config", "--local", "user.email", "fixture@example.invalid"]);
    fixture.git(["switch", "-c", "topic"]);
    fixture.write("data.tmp", "tracked\n");
    fixture.git(["add", "--force", "--", "data.tmp"]);
    let addition = fixture.commit("add tracked data");
    fs::remove_file(fixture.path().join("data.tmp")).expect("remove tracked fixture");
    let removal = fixture.commit("remove tracked data");
    fixture.git(["switch", "main"]);
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());

    fixture.write(".gitignore", "*.tmp\n# local change\n");
    assert!(matches!(
        run(&service, &repo, RefMutation::CherryPick(addition.clone())),
        Err(GitError::MergeDirty)
    ));
    assert_eq!(fixture.oid("HEAD"), base);
    fixture.write(".gitignore", "*.tmp\n");
    fixture.write("data.tmp", "local ignored data\n");
    for command in [
        RefMutation::CherryPick(addition),
        RefMutation::Revert(removal),
    ] {
        assert!(matches!(
            run(&service, &repo, command),
            Err(GitError::MergeDirty)
        ));
        assert_eq!(fixture.oid("HEAD"), base);
        assert_eq!(
            fs::read(fixture.path().join("data.tmp")).expect("read protected ignored file"),
            b"local ignored data\n"
        );
    }
}

#[test]
fn history_started_conflicts_allow_continue_skip_and_abort() {
    let fixture = Fixture::new(&[]);
    fixture.write("file.txt", "base\n");
    fixture.commit("base");
    fixture.git(["config", "--local", "user.name", "Fixture"]);
    fixture.git(["config", "--local", "user.email", "fixture@example.invalid"]);
    fixture.git(["switch", "-c", "topic"]);
    fixture.write("file.txt", "topic\n");
    let topic = fixture.commit("topic");
    fixture.git(["switch", "main"]);
    fixture.write("file.txt", "main\n");
    let main = fixture.commit("main");
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());

    for (start, kind) in [
        (RefMutation::CherryPick(topic), SequencerKind::CherryPick),
        (RefMutation::Revert(main.clone()), SequencerKind::Revert),
    ] {
        outcome(
            run(&service, &repo, start),
            NavigationOutcome::SequencerPending,
        );
        let TaskValue::Navigation(nav) = inspect(&service, &repo, Inspection::Navigation) else {
            panic!("expected navigation");
        };
        assert_eq!(nav.merge, MergeState::Sequencer(kind, 1));
        if kind == SequencerKind::CherryPick {
            outcome(
                run(&service, &repo, RefMutation::SkipSequencer(kind)),
                NavigationOutcome::SequencerSkipped,
            );
            assert_eq!(fixture.oid("HEAD"), main);
            fixture.write("file.txt", "follow-up\n");
            fixture.commit("change main again");
        } else {
            let head = fixture.oid("HEAD");
            outcome(
                run(&service, &repo, RefMutation::AbortSequencer(kind)),
                NavigationOutcome::SequencerAborted,
            );
            assert_eq!(fixture.oid("HEAD"), head);
            outcome(
                run(&service, &repo, RefMutation::Revert(main.clone())),
                NavigationOutcome::SequencerPending,
            );
            fixture.write("file.txt", "resolution\n");
            fixture.git(["add", "--", "file.txt"]);
            outcome(
                run(&service, &repo, RefMutation::ContinueSequencer(kind)),
                NavigationOutcome::SequencerContinued,
            );
            assert_eq!(
                fs::read(fixture.path().join("file.txt")).expect("read resolved revert"),
                b"resolution\n"
            );
        }
    }
}

#[test]
#[allow(clippy::too_many_lines)] // Exercise on-disk merge, cherry-pick, revert recovery, and symlink guard.
fn on_disk_recovery_handles_external_merge_cherry_pick_revert_and_rejects_symlinks() {
    // 1. External CLI merge aborted cleanly across restart with AbortConfirmed.
    let fixture = Fixture::new(&[]);
    fixture.write("file.txt", "base\n");
    fixture.commit("base");
    fixture.git(["switch", "-c", "topic"]);
    fixture.write("file.txt", "topic\n");
    let topic_oid = fixture.commit("topic change");
    fixture.git(["switch", "main"]);
    fixture.write("file.txt", "main\n");
    let main_oid = fixture.commit("main change");
    fixture.git(["config", "--local", "user.name", "Fixture"]);
    fixture.git(["config", "--local", "user.email", "fixture@example.invalid"]);

    let merge = fixture_command(fixture.path())
        .args(["merge", "topic"])
        .output()
        .expect("start external merge");
    assert!(!merge.status.success());

    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let TaskValue::Navigation(nav) = inspect(&service, &repo, Inspection::Navigation) else {
        panic!("expected navigation");
    };
    assert!(matches!(nav.merge, MergeState::Active(_, 1)));
    outcome(
        run(&service, &repo, RefMutation::AbortConfirmed),
        NavigationOutcome::MergeAborted,
    );
    assert_eq!(fixture.oid("HEAD"), main_oid);
    assert!(!fixture.path().join(".git/MERGE_HEAD").exists());

    // 2. External CLI cherry-pick: detect, resolve, continue cleanly.
    let cp = fixture_command(fixture.path())
        .args(["cherry-pick", topic_oid.as_str()])
        .output()
        .expect("start external cherry-pick");
    assert!(!cp.status.success());
    let TaskValue::Navigation(nav) = inspect(&service, &repo, Inspection::Navigation) else {
        panic!("expected navigation");
    };
    assert_eq!(
        nav.merge,
        MergeState::Sequencer(SequencerKind::CherryPick, 1)
    );
    assert!(matches!(
        run(
            &service,
            &repo,
            RefMutation::ContinueSequencer(SequencerKind::CherryPick)
        ),
        Err(GitError::MergeDirty)
    ));
    fixture.write("file.txt", "resolved cherry-pick\n");
    fixture.git(["add", "--", "file.txt"]);
    outcome(
        run(
            &service,
            &repo,
            RefMutation::ContinueSequencer(SequencerKind::CherryPick),
        ),
        NavigationOutcome::SequencerContinued,
    );
    assert!(!fixture.path().join(".git/CHERRY_PICK_HEAD").exists());
    assert_eq!(
        fs::read(fixture.path().join("file.txt")).expect("resolved"),
        b"resolved cherry-pick\n"
    );

    // 3. External CLI cherry-pick: skip works cleanly.
    let cp2 = fixture_command(fixture.path())
        .args(["cherry-pick", topic_oid.as_str()])
        .output()
        .expect("start second cherry-pick");
    assert!(!cp2.status.success());
    outcome(
        run(
            &service,
            &repo,
            RefMutation::SkipSequencer(SequencerKind::CherryPick),
        ),
        NavigationOutcome::SequencerSkipped,
    );
    assert!(!fixture.path().join(".git/CHERRY_PICK_HEAD").exists());

    // 4. External CLI revert: detect and abort cleanly.
    let rev = fixture_command(fixture.path())
        .args(["revert", main_oid.as_str()])
        .output()
        .expect("start external revert");
    assert!(!rev.status.success());
    let TaskValue::Navigation(nav) = inspect(&service, &repo, Inspection::Navigation) else {
        panic!("expected navigation");
    };
    assert_eq!(nav.merge, MergeState::Sequencer(SequencerKind::Revert, 1));
    outcome(
        run(
            &service,
            &repo,
            RefMutation::AbortSequencer(SequencerKind::Revert),
        ),
        NavigationOutcome::SequencerAborted,
    );
    assert!(!fixture.path().join(".git/REVERT_HEAD").exists());

    // 5. Symlink at CHERRY_PICK_HEAD is rejected by security policy.
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().expect("outside");
        let target = outside.path().join("oid");
        fs::write(&target, format!("{}\n", main_oid.as_str())).expect("write oid");
        std::os::unix::fs::symlink(&target, fixture.path().join(".git/CHERRY_PICK_HEAD"))
            .expect("symlink CHERRY_PICK_HEAD");
        let err = submit(&service, Request::Inspect(repo, Inspection::Navigation))
            .result
            .expect_err("symlinked sequencer file must be rejected");
        assert!(
            matches!(err, GitError::SecurityPolicyViolation(_)),
            "got {err:?}"
        );
    }
}

#[test]
fn tag_mutations_require_the_reviewed_object() {
    let fixture = Fixture::new(&[]);
    fixture.write("tracked", "base");
    let commit = fixture.commit("base");
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());

    for (name, annotation) in [
        ("preview", None),
        ("release/v1", Some("Release notes\nSecond line\n".into())),
    ] {
        outcome(
            run(
                &service,
                &repo,
                RefMutation::CreateTag(name.into(), commit.clone(), annotation, author()),
            ),
            NavigationOutcome::TagsUpdated,
        );
    }
    let TaskValue::Navigation(view) = inspect(&service, &repo, Inspection::Navigation) else {
        panic!("expected navigation");
    };
    assert_eq!(view.tags.len(), 2);
    assert!(
        view.tags
            .iter()
            .all(|tag| tag.commit.as_ref() == Some(&commit))
    );
    assert_eq!(view.tags[0].name.as_bytes(), b"refs/tags/preview");
    assert_eq!(view.tags[0].id, commit);
    let annotated = &view.tags[1];
    assert_eq!(annotated.name.as_bytes(), b"refs/tags/release/v1");
    assert_ne!(annotated.id, commit);
    let annotation = fixture
        .git(["cat-file", "tag", annotated.id.as_str()])
        .stdout;
    assert!(annotation.ends_with(b"\n\nRelease notes\nSecond line\n"));
    assert!(
        run(
            &service,
            &repo,
            RefMutation::CreateTag("preview".into(), commit.clone(), None, author())
        )
        .is_err()
    );
    assert!(matches!(
        run(
            &service,
            &repo,
            RefMutation::CreateTag("--force".into(), commit.clone(), None, author())
        ),
        Err(GitError::InvalidReference)
    ));
    let expected = RefTip {
        name: annotated.name.clone(),
        id: annotated.id.clone(),
    };
    fixture.git(["tag", "--force", "release/v1", commit.as_str()]);
    assert!(matches!(
        run(&service, &repo, RefMutation::DeleteTag(expected)),
        Err(GitError::StaleSnapshot)
    ));
    let expected = RefTip {
        name: annotated.name.clone(),
        id: commit.clone(),
    };
    outcome(
        run(&service, &repo, RefMutation::DeleteTag(expected)),
        NavigationOutcome::TagsUpdated,
    );
    assert!(matches!(
        inspect(&service, &repo, Inspection::Navigation),
        TaskValue::Navigation(view) if view.tags.len() == 1 && view.tags[0].id == commit
    ));
}

#[cfg(unix)]
#[test]
fn tag_mutations_preserve_native_names() {
    use std::os::unix::ffi::OsStrExt as _;

    let fixture = Fixture::new(&[]);
    let commit = fixture.commit("base");
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let raw = if cfg!(target_os = "macos") {
        "raw-🦀".as_bytes()
    } else {
        b"raw-\xfe"
    };
    fixture.git([
        std::ffi::OsStr::new("tag"),
        std::ffi::OsStr::from_bytes(raw),
    ]);
    fixture.git(["pack-refs", "--all"]);
    let full = ReferenceName::new([b"refs/tags/".as_slice(), raw].concat()).expect("raw name");
    assert!(matches!(
        inspect(&service, &repo, Inspection::Navigation),
        TaskValue::Navigation(view) if view.tags.iter().any(|tag| tag.name == full)
    ));
    outcome(
        run(
            &service,
            &repo,
            RefMutation::DeleteTag(RefTip {
                name: full,
                id: commit,
            }),
        ),
        NavigationOutcome::TagsUpdated,
    );
}

#[test]
fn confirmed_force_delete_and_detached_checkout_preserve_the_current_branch() {
    let fixture = Fixture::new(&[]);
    fixture.write("tracked", "main\n");
    let main = fixture.commit("base");
    fixture.git(["switch", "-c", "topic"]);
    fixture.write("tracked", "topic\n");
    let detached = fixture.commit("topic");
    fixture.git(["switch", "main"]);

    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let topic = branch(&service, &repo, "refs/heads/topic");
    assert!(matches!(
        run(&service, &repo, RefMutation::Delete(topic.clone())),
        Err(GitError::BranchUnmerged)
    ));
    let current = branch(&service, &repo, "refs/heads/main");
    assert!(matches!(
        run(&service, &repo, RefMutation::ForceDelete(current)),
        Err(GitError::BranchOccupied)
    ));
    outcome(
        run(&service, &repo, RefMutation::ForceDelete(topic)),
        NavigationOutcome::BranchUpdated,
    );
    assert_eq!(fixture.oid("HEAD"), main);
    assert!(
        !branch_list(&service, &repo)
            .branches
            .iter()
            .any(|ref_| ref_.name.as_bytes() == b"refs/heads/topic")
    );

    outcome(
        run(
            &service,
            &repo,
            RefMutation::CheckoutDetached(detached.clone()),
        ),
        NavigationOutcome::BranchUpdated,
    );
    assert_eq!(
        branch_list(&service, &repo).head,
        HeadState::Detached(detached)
    );
    assert_eq!(fixture.oid("refs/heads/main"), main);
    assert_eq!(
        fs::read(fixture.path().join("tracked")).expect("detached file"),
        b"topic\n"
    );
}

#[test]
fn stash_and_switch_keeps_reviewed_work_when_checkout_succeeds_or_is_blocked() {
    let fixture = Fixture::new(&[]);
    fixture.write(".gitignore", "local.tmp\n");
    fixture.write("tracked", "main\n");
    let main = fixture.commit("base");
    fixture.git(["config", "user.name", "Fixture"]);
    fixture.git(["config", "user.email", "fixture@example.invalid"]);
    fixture.git(["switch", "-c", "topic"]);
    fixture.write("tracked", "topic\n");
    fixture.write("local.tmp", "tracked in topic\n");
    fixture.git(["add", "-f", "--", "local.tmp"]);
    let topic_commit = fixture.commit("topic");
    fixture.git(["switch", "main"]);

    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let topic = branch(&service, &repo, "refs/heads/topic");
    fixture.write("tracked", "staged\n");
    fixture.git(["add", "--", "tracked"]);
    fixture.write("untracked", "untracked work\n");
    assert!(matches!(
        run(&service, &repo, RefMutation::Switch(topic.clone())),
        Err(GitError::BranchSwitchBlocked)
    ));
    outcome(
        run(&service, &repo, RefMutation::StashAndSwitch(topic.clone())),
        NavigationOutcome::StashedAndSwitched,
    );
    assert_eq!(fixture.oid("HEAD"), topic_commit);
    assert_eq!(
        fixture.git(["show", "stash@{0}^2:tracked"]).stdout,
        b"staged\n"
    );
    assert_eq!(
        fixture.git(["show", "stash@{0}^3:untracked"]).stdout,
        b"untracked work\n"
    );
    fixture.git(["switch", "main"]);
    fixture.write("tracked", "another change\n");
    fixture.write("local.tmp", "ignored local bytes\n");
    outcome(
        run(&service, &repo, RefMutation::StashAndSwitch(topic)),
        NavigationOutcome::StashedSwitchBlocked,
    );
    assert_eq!(fixture.oid("HEAD"), main);
    assert_eq!(
        fixture.git(["show", "stash@{0}:tracked"]).stdout,
        b"another change\n"
    );
    assert_eq!(
        fs::read(fixture.path().join("local.tmp")).expect("ignored file"),
        b"ignored local bytes\n"
    );
}

#[test]
fn compare_details_lists_divergence_and_reads_a_renamed_file_patch() {
    let fixture = Fixture::new(&[]);
    fixture.write("old.txt", "rename fixture line\n".repeat(30));
    fixture.commit("base");
    fixture.git(["switch", "-c", "topic"]);
    fixture.git(["mv", "--", "old.txt", "new.txt"]);
    let target = fixture.commit("rename");
    fixture.git(["switch", "main"]);
    fixture.write("main.txt", "main-only\n");
    let head = fixture.commit("main-only");
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let tip = branch(&service, &repo, "refs/heads/topic");
    let TaskValue::CompareDetails(compared) = inspect(
        &service,
        &repo,
        Inspection::CompareDetails(head.clone(), tip.clone()),
    ) else {
        panic!("expected detailed comparison");
    };
    assert_eq!((compared.ahead, compared.behind), (1, 1));
    assert_eq!(compared.ahead_commits[0].id, head);
    assert_eq!(compared.behind_commits[0].id, target);
    let rename = compared
        .files
        .iter()
        .find(|file| file.path == Path::new("new.txt"))
        .expect("renamed file");
    assert_eq!(rename.previous.as_deref(), Some(Path::new("old.txt")));
    assert!(
        compared
            .files
            .iter()
            .any(|file| file.path == Path::new("main.txt"))
    );
    let TaskValue::Change(patch) = inspect(
        &service,
        &repo,
        Inspection::ComparePatch {
            head: head.clone(),
            tip: tip.clone(),
            path: RepoPath::new(rename.path.clone()).expect("new path"),
            previous_path: rename
                .previous
                .clone()
                .map(RepoPath::new)
                .transpose()
                .expect("old path"),
        },
    ) else {
        panic!("expected tip patch");
    };
    assert!(patch.display().text.contains("rename from old.txt"));
    fixture.write("later", "changed HEAD\n");
    fixture.commit("later");
    assert!(matches!(
        submit(
            &service,
            Request::Inspect(repo, Inspection::CompareDetails(head, tip))
        )
        .result,
        Err(GitError::StaleSnapshot)
    ));
}

#[test]
fn merge_tree_preview_isolates_objects_and_reports_remote_tracking_conflicts() {
    let fixture = Fixture::new(&[]);
    fixture.write("shared", "base\n");
    let base = fixture.commit("base");
    fixture.git(["switch", "-c", "topic"]);
    fixture.write("shared", "other changes\n");
    let target = fixture.commit("topic");
    fixture.git(["switch", "main"]);
    fixture.git(["update-ref", "refs/remotes/origin/topic", target.as_str()]);
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let tip = branch(&service, &repo, "refs/remotes/origin/topic");

    let TaskValue::MergePreview(clean) = inspect(
        &service,
        &repo,
        Inspection::MergePreview(base.clone(), tip.clone()),
    ) else {
        panic!("expected clean preview");
    };
    assert!(clean.clean);
    assert_eq!(clean.conflicts, Vec::<PathBuf>::new());

    fixture.write("shared", "current changes\n");
    let head = fixture.commit("current");
    let objects = fixture.git(["count-objects", "-v"]).stdout;
    let TaskValue::MergePreview(conflict) = inspect(
        &service,
        &repo,
        Inspection::MergePreview(head.clone(), tip.clone()),
    ) else {
        panic!("expected conflict preview");
    };
    assert!(!conflict.clean);
    assert_eq!(conflict.conflicts, [PathBuf::from("shared")]);
    assert_eq!(fixture.git(["count-objects", "-v"]).stdout, objects);
    assert_eq!(fixture.oid("HEAD"), head);
    assert!(!fixture.path().join(".git/MERGE_HEAD").exists());
    assert_eq!(
        fs::read(fixture.path().join("shared")).expect("unmodified worktree"),
        b"current changes\n"
    );

    assert!(matches!(
        run(
            &service,
            &repo,
            RefMutation::MergeReviewed(base, tip.clone(), author())
        ),
        Err(GitError::StaleSnapshot)
    ));
    outcome(
        run(
            &service,
            &repo,
            RefMutation::MergeReviewed(head, tip, author()),
        ),
        NavigationOutcome::MergePending,
    );
    let TaskValue::Navigation(navigation) = inspect(&service, &repo, Inspection::Navigation) else {
        panic!("expected active merge");
    };
    assert_eq!(navigation.merge, MergeState::Active(target, 1));
}

#[test]
fn root_ignore_rules_preserve_crlf_deduplicate_and_reject_symlinks() {
    use gitrust_core::changes::{IgnoreEdit, IgnoreKind};
    let fixture = Fixture::new(&[]);
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let apply = |edit| {
        let expected = Arc::new(status(&service, &repo, false));
        submit(
            &service,
            Request::Mutate(
                repo.clone(),
                Box::new(Mutation {
                    expected,
                    action: MutationAction::Ignore(edit),
                }),
            ),
        )
        .result
    };
    fixture.write(".gitignore", "old\r\n");
    for kind in [
        IgnoreKind::File,
        IgnoreKind::File,
        IgnoreKind::Extension,
        IgnoreKind::Folder,
    ] {
        apply(IgnoreEdit::Append {
            path: "cache/a[b].tmp".into(),
            kind,
        })
        .expect("append ignore pattern");
    }
    let expected = "old\r\n/cache/a\\[b\\].tmp\r\n*.tmp\r\n/cache/\r\n";
    assert!(
        matches!(inspect(&service, &repo, Inspection::IgnoreFile), TaskValue::IgnoreFile(value) if value == expected)
    );
    assert!(matches!(
        apply(IgnoreEdit::Replace {
            expected: "out of date".into(),
            text: "new".into()
        }),
        Err(GitError::StaleSnapshot)
    ));
    apply(IgnoreEdit::Replace {
        expected: expected.into(),
        text: "new\nrule\n".into(),
    })
    .expect("save reviewed text");
    assert_eq!(
        fs::read(fixture.path().join(".gitignore")).expect("saved file"),
        b"new\r\nrule\r\n"
    );
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().expect("outside root");
        let target = outside.path().join("untouched");
        fs::write(&target, "outside\n").expect("outside content");
        fs::remove_file(fixture.path().join(".gitignore")).expect("remove fixture ignore");
        std::os::unix::fs::symlink(&target, fixture.path().join(".gitignore")).expect("symlink");
        assert!(
            apply(IgnoreEdit::Append {
                path: "new.tmp".into(),
                kind: IgnoreKind::File
            })
            .is_err()
        );
        fs::remove_file(fixture.path().join(".gitignore")).expect("remove symlink");
        fs::hard_link(&target, fixture.path().join(".gitignore")).expect("hard-link fixture");
        assert!(matches!(
            apply(IgnoreEdit::Append {
                path: "new.tmp".into(),
                kind: IgnoreKind::File
            }),
            Err(GitError::SecurityPolicyViolation(_))
        ));
        assert_eq!(fs::read(&target).expect("outside content"), b"outside\n");
    }
}

#[test]
fn reviewed_large_blob_warning_uses_index_size_before_commit() {
    let fixture = Fixture::new(&[]);
    fixture.write("base", "base\n");
    let previous = fixture.commit("base");
    fixture.write("large", "x".repeat(65));
    fixture.git(["add", "--", "large"]);
    fixture.write("large", "small worktree content");
    let service = engine(EngineOptions {
        large_object_limit: 64,
        ..EngineOptions::default()
    });
    let repo = trust(&service, fixture.path());
    let request = |action| {
        Request::Mutate(
            repo.clone(),
            Box::new(Mutation {
                expected: Arc::new(status(&service, &repo, false)),
                action,
            }),
        )
    };
    let draft = CommitDraft {
        title: "Large data".into(),
        author: author(),
        ..CommitDraft::default()
    };
    assert!(matches!(
        submit(&service, request(MutationAction::Commit(draft.clone()))).result,
        Err(GitError::LargeObject)
    ));
    assert_eq!(fixture.oid("HEAD"), previous);
    assert!(matches!(
        submit(&service, request(MutationAction::CommitReviewed(draft))).result,
        Ok(TaskValue::Changed(Some(_)))
    ));
    assert_eq!(fixture.git(["show", "HEAD:large"]).stdout.len(), 65);
}

#[test]
fn advanced_patch_options_are_bounded_read_only_and_expose_bidi_controls() {
    use gitrust_core::changes::DiffOptions;
    let fixture = Fixture::new(&[]);
    let prefix = "context line\n".repeat(40);
    fixture.write("main.rs", format!("{prefix}fn test() {{}}\n"));
    fixture.commit("base");
    fixture.write("main.rs", format!("{prefix}fn test() {{  }}\n"));
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let key = ChangeKey {
        path: "main.rs".into(),
        side: ChangeSide::Unstaged,
    };
    let options = DiffOptions {
        ignore_whitespace: true,
        ..DiffOptions::default()
    };
    let TaskValue::Change(patch) = inspect(
        &service,
        &repo,
        Inspection::ChangeOptions(key.clone(), options),
    ) else {
        panic!("expected advanced patch");
    };
    assert_eq!(patch.display().hunks, []);
    fixture.write(
        "main.rs",
        format!("{prefix}fn test() {{ // {} }}\n", '\u{202e}'),
    );
    let options = DiffOptions {
        context: 23,
        ..DiffOptions::default()
    };
    let TaskValue::Change(patch) = inspect(
        &service,
        &repo,
        Inspection::ChangeOptions(key.clone(), options),
    ) else {
        panic!("expected expanded patch");
    };
    let shown = patch.display();
    assert!(shown.has_bidi);
    assert_eq!(shown.partial, gitrust_core::changes::PartialActions::None);
    assert_eq!(shown.hunks[0].lines.len(), 25);
    assert!(matches!(
        submit(
            &service,
            Request::Inspect(
                repo,
                Inspection::ChangeOptions(
                    key,
                    DiffOptions {
                        context: 121,
                        ..options
                    }
                )
            )
        )
        .result,
        Err(GitError::InvalidArgument("diff context limit"))
    ));
}

#[test]
fn image_comparison_decodes_current_and_blob_pixels_and_bounds_binary_reads() {
    let fixture = Fixture::new(&[]);
    let image_path = fixture.path().join("image.png");
    let save = |bytes| {
        image::RgbaImage::from_pixel(2, 1, image::Rgba(bytes))
            .save(&image_path)
            .expect("fixture PNG");
    };
    save([120, 20, 40, 255]);
    fixture.commit("original image");
    save([220, 80, 50, 255]);
    let service = engine(EngineOptions::default());
    let repo = trust(&service, fixture.path());
    let key = ChangeKey {
        path: "image.png".into(),
        side: ChangeSide::Unstaged,
    };
    let media = || {
        let TaskValue::Change(patch) = inspect(&service, &repo, Inspection::Change(key.clone()))
        else {
            panic!("expected binary diff");
        };
        patch.display().media.expect("binary metadata")
    };
    let valid = media();
    assert_eq!(valid.images[0].as_ref().expect("old image").size, [2, 1]);
    assert_eq!(
        &valid.images[1].as_ref().expect("new image").rgba[..4],
        [220, 80, 50, 255]
    );
    assert_eq!(
        &valid.difference.as_ref().expect("pixel difference").rgba[..4],
        [100, 60, 10, 255]
    );
    fixture.write("image.png", b"\x89PNG\r\n\x1a\n\x00bad");
    assert!(media().images[1].is_none());
    fs::OpenOptions::new()
        .write(true)
        .open(&image_path)
        .expect("large binary")
        .set_len(16 * 1024 * 1024 + 1)
        .expect("large fixture");
    let oversized = media();
    assert!(oversized.images[1].is_none());
    assert_eq!(oversized.sizes[1], Some(16 * 1024 * 1024 + 1));
}

#[test]
fn full_history_search_finds_old_commits_by_literal_message_author_sha_and_path() {
    use gitrust_core::navigation::HistoryQuery;
    let fixture = Fixture::new(&[]);
    fixture.write("[legacy].rs", "old content\n");
    fixture.git(["add", "--", "[legacy].rs"]);
    fixture.git([
        "commit",
        "--author=Legacy [Owner] <older@example.invalid>",
        "-m",
        "first release",
        "-m",
        "body-only [hint]",
    ]);
    let oldest = fixture.oid("HEAD");
    for _ in 0..81 {
        fixture.git(["commit", "--allow-empty", "-m", "newer"]);
    }
    let engine = engine(EngineOptions::default());
    let repo = trust(&engine, fixture.path());
    let TaskValue::History(first_page) = inspect(
        &engine,
        &repo,
        Inspection::History(HistoryPage::new(0, 80).expect("page")),
    ) else {
        panic!("expected first page");
    };
    assert!(!first_page.commits.iter().any(|commit| commit.id == oldest));
    for query in [
        HistoryQuery::Message("[hint]".into()),
        HistoryQuery::Author("[Owner]".into()),
        HistoryQuery::Sha(oldest.as_str()[..12].to_ascii_uppercase()),
        HistoryQuery::Path("[legacy].rs".into()),
    ] {
        let TaskValue::HistorySearch(commits, truncated) =
            inspect(&engine, &repo, Inspection::HistorySearch(query))
        else {
            panic!("expected search matches");
        };
        assert!(!truncated);
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].id, oldest);
    }
}

#[test]
fn partial_worktree_discard_preserves_index_and_unselected_bytes_and_rejects_stale_preview() {
    use gitrust_core::changes::PatchSelection;
    let fixture = Fixture::new(&[]);
    fixture.write("tracked", b"original\r\nkeep\r\nlast\r\n");
    fixture.commit("base");
    fixture.write("tracked", b"new\r\nkeep\r\nlast\r\nadded");
    let engine = engine(EngineOptions::default());
    let repo = trust(&engine, fixture.path());
    let key = ChangeKey {
        path: "tracked".into(),
        side: ChangeSide::Unstaged,
    };
    let preview = || {
        let TaskValue::Change(patch) = inspect(&engine, &repo, Inspection::Change(key.clone()))
        else {
            panic!("expected preview");
        };
        assert_eq!(
            patch.display().partial,
            gitrust_core::changes::PartialActions::Worktree
        );
        Arc::new(patch)
    };
    let discard = |patch, selection| {
        submit(
            &engine,
            Request::Mutate(
                repo.clone(),
                Box::new(Mutation {
                    expected: Arc::new(status(&engine, &repo, false)),
                    action: MutationAction::DiscardPartial { patch, selection },
                }),
            ),
        )
        .result
    };
    let outdated = preview();
    fixture.write("tracked", b"new\r\nkeep\r\nlast\r\nother");
    assert!(matches!(
        discard(
            outdated,
            vec![PatchSelection {
                hunk: 0,
                line: None
            }]
        ),
        Err(GitError::StaleSnapshot)
    ));
    let reviewed = preview();
    assert!(matches!(
        discard(
            reviewed,
            vec![
                PatchSelection {
                    hunk: 0,
                    line: Some(0)
                },
                PatchSelection {
                    hunk: 0,
                    line: Some(1)
                }
            ]
        ),
        Ok(TaskValue::Changed(None))
    ));
    assert_eq!(
        fs::read(fixture.path().join("tracked")).expect("worktree"),
        b"original\r\nkeep\r\nlast\r\nother"
    );
    assert_eq!(
        fixture.git(["show", ":tracked"]).stdout,
        b"original\r\nkeep\r\nlast\r\n"
    );
    assert!(matches!(
        discard(
            preview(),
            vec![PatchSelection {
                hunk: 0,
                line: None
            }]
        ),
        Ok(TaskValue::Changed(None))
    ));
    assert_eq!(status(&engine, &repo, false).entries.len(), 0);
}

#[test]
fn explicit_empty_commit_adds_one_signoff_without_changing_the_tree() {
    let fixture = Fixture::new(&[]);
    fixture.write("tracked", b"before");
    fixture.commit("base");
    let initial_tree = fixture.oid("HEAD^{tree}");
    let engine = engine(EngineOptions::default());
    let repo = trust(&engine, fixture.path());
    let mut draft = CommitDraft {
        title: "Empty marker".into(),
        description: "Recorded intentionally.\n\nSigned-off-by: Stage Five <five@example.invalid>"
            .into(),
        author: author(),
        options: gitrust_core::changes::CommitOptions {
            signoff: true,
            ..gitrust_core::changes::CommitOptions::default()
        },
        ..CommitDraft::default()
    };
    let save = |draft| {
        submit(
            &engine,
            Request::Mutate(
                repo.clone(),
                Box::new(Mutation {
                    expected: Arc::new(status(&engine, &repo, false)),
                    action: MutationAction::Commit(draft),
                }),
            ),
        )
        .result
    };
    assert!(matches!(
        save(draft.clone()),
        Err(GitError::InvalidArgument("commit requires staged changes"))
    ));
    draft.options.allow_empty = true;
    let expected = "Signed-off-by: Stage Five <five@example.invalid>";
    for description in [
        "Recorded intentionally.".to_owned(),
        format!("Recorded intentionally.\n\n{expected}"),
    ] {
        draft.description = description;
        assert!(matches!(
            save(draft.clone()),
            Ok(TaskValue::Changed(Some(_)))
        ));
        assert_eq!(fixture.oid("HEAD^{tree}"), initial_tree);
        let message = fixture.git(["show", "-s", "--format=%B", "HEAD"]).stdout;
        assert_eq!(
            String::from_utf8(message)
                .expect("UTF-8")
                .matches(expected)
                .count(),
            1
        );
    }
}
