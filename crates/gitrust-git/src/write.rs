use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use gitrust_core::changes::{
    ChangeKey, ChangeSide, ChangedPath, CommitAuthor, CommitDraft, CommitSigning,
};

use crate::{
    ChangePatch, CommitInfo, Mutation, MutationAction, RepoPath, RepositoryStatus, Signature,
    change_rows, history::parse_commit, model::records, mutation::path_operands,
};

use super::{
    Builtin, DiffTarget, GitCommandSpec, GitError, HeadState, ObjectId, RepositoryDiff, Runner,
    TaskValue, TrustedRepository, checked, git_path, object, path_from_bytes, process, status_spec,
    strip_line_end,
};

const MAX_INDEX_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_KEYS: usize = 4096;
const MAX_REVIEW_BYTES: usize = 16 * 1024 * 1024;

impl Runner<'_> {
    pub(super) fn preview(
        &self,
        repo: &TrustedRepository,
        key: &ChangeKey,
        width: usize,
    ) -> Result<ChangePatch, GitError> {
        self.preview_with_status(
            repo,
            key,
            width,
            None,
            gitrust_core::changes::DiffOptions::default(),
        )
    }

    pub(super) fn display_change(
        &self,
        repo: &TrustedRepository,
        key: &ChangeKey,
        width: usize,
        options: gitrust_core::changes::DiffOptions,
    ) -> Result<TaskValue, GitError> {
        let mut patch = self.preview_with_status(repo, key, width, None, options)?;
        let worktree = repo
            .repository()
            .worktree()
            .filter(|_| key.side != ChangeSide::Staged);
        self.decorate_binary(repo.repository().location(), &mut patch, worktree);
        if key.side == ChangeSide::Unstaged
            && options == gitrust_core::changes::DiffOptions::default()
            && patch.file.as_ref().is_some_and(|file| {
                file.change == crate::FileChange::Modified
                    && matches!(file.modes, [0o100_644, 0o100_644] | [0o100_755, 0o100_755])
                    && !file.binary
                    && !file.hunks.is_empty()
            })
            && let Some(root) = worktree
        {
            patch.worktree_bytes = read_partial_bytes(root, &key.path)
                .ok()
                .map(|(bytes, _)| Arc::from(bytes));
        }
        Ok(TaskValue::Change(patch))
    }

    fn preview_with_status(
        &self,
        repo: &TrustedRepository,
        key: &ChangeKey,
        width: usize,
        status: Option<&crate::RepositoryStatus>,
        options: gitrust_core::changes::DiffOptions,
    ) -> Result<ChangePatch, GitError> {
        let cwd = repo
            .repository()
            .worktree()
            .ok_or(GitError::UnsupportedRepositoryFeature(
                "changes in a bare repository",
            ))?;
        let native = RepoPath::new(key.path.clone())?;
        inspect_path(cwd, native.as_path(), key.side == ChangeSide::Untracked)?;
        if key.side == ChangeSide::Conflict {
            let spec = GitCommandSpec::new(Builtin::Diff)
                .args(["--cc", "--no-color", "--no-ext-diff", "--no-textconv", "--"])
                .arg(git_path(native.as_path()));
            let output = checked(self.run(Some(cwd), spec, &[], self.limits)?, false)?;
            return Ok(ChangePatch {
                key: key.clone(),
                raw: output.stdout,
                file: None,
                media: None,
                worktree_bytes: None,
                options,
            });
        }
        let target = if key.side == ChangeSide::Staged {
            DiffTarget::Index
        } else {
            DiffTarget::Worktree
        };
        let spec = self.diff_spec(
            cwd,
            &target,
            Some(&native),
            width,
            key.side == ChangeSide::Untracked,
            options,
        )?;
        let spec = if key.side == ChangeSide::Staged {
            let fresh_status;
            let status = if let Some(status) = status {
                status
            } else {
                fresh_status = self.status_for_preview(repo, width)?;
                &fresh_status
            };
            let from = status.entries.iter().find_map(|entry| match &entry.kind {
                crate::EntryKind::RenamedOrCopied { from, .. }
                    if entry.path.to_path_buf().is_ok_and(|path| path == key.path) =>
                {
                    Some(from)
                }
                _ => None,
            });
            if let Some(from) = from {
                spec.arg(git_path(&from.to_path_buf()?))
            } else {
                spec
            }
        } else {
            spec
        };
        let output = checked(self.run(Some(cwd), spec, &[], self.limits)?, true)?;
        // Some Git builds emit raw records for changes suppressed in the
        // whitespace-filtered patch. The diff exit code reflects its content.
        let bytes = if options.ignore_whitespace && output.status.success() {
            &[][..]
        } else {
            &output.stdout
        };
        let mut files = RepositoryDiff::parse(bytes)?.files;
        let raw = bytes
            .windows(2)
            .position(|window| window == [0, 0])
            .map_or(&[][..], |boundary| &bytes[boundary + 2..]);
        let file_index = files
            .iter()
            .position(|file| file.path.to_path_buf().is_ok_and(|path| path == key.path));
        let raw = match (files.len(), file_index) {
            (0 | 1, _) => raw,
            (count, Some(index)) => single_patch(raw, index, count)
                .ok_or(GitError::MalformedOutput("ambiguous file patch"))?,
            _ => return Err(GitError::StaleSnapshot),
        };
        let file = file_index.map(|index| files.swap_remove(index));
        Ok(ChangePatch {
            key: key.clone(),
            raw: raw.to_vec(),
            file,
            options,
            media: None,
            worktree_bytes: None,
        })
    }

    fn status_for_preview(
        &self,
        repo: &TrustedRepository,
        width: usize,
    ) -> Result<crate::RepositoryStatus, GitError> {
        let spec = status_spec(false);
        let symbolic = repo.head_reference()?;
        let data = checked(
            self.run(Some(repo.repository().location()), spec, &[], self.limits)?,
            false,
        )?;
        crate::RepositoryStatus::parse_with_head(&data.stdout, symbolic.as_ref(), Some(width))
    }

    pub(super) fn review_discard(
        &mut self,
        repo: &TrustedRepository,
        keys: &[ChangeKey],
        width: usize,
    ) -> Result<Vec<ChangePatch>, GitError> {
        check_batch(keys.len())?;
        let status = self.worktree_status(repo, width, false)?;
        let rows = change_rows(&status)?;
        check_discard_keys(&rows, keys.iter())?;
        let mut total = 0;
        let mut patches = Vec::new();
        for key in keys {
            let patch = self.preview_with_status(
                repo,
                key,
                width,
                Some(&status),
                gitrust_core::changes::DiffOptions::default(),
            )?;
            total += patch.raw.len();
            if total > MAX_REVIEW_BYTES {
                return Err(GitError::ParsedLimitExceeded("discard review bytes"));
            }
            patches.push(patch);
        }
        Ok(patches)
    }

    #[allow(clippy::too_many_lines)] // Keep index transaction dispatch in one place.
    pub(super) fn mutate(
        &mut self,
        repo: &TrustedRepository,
        mutation: &Mutation,
    ) -> Result<TaskValue, GitError> {
        if let MutationAction::Navigate(operation) = &mutation.action {
            return self.mutate_navigation(repo, &mutation.expected, operation);
        }
        let prepared = self.prepare(repo)?;
        if prepared.safety.has_lfs {
            return Err(GitError::UnsupportedRepositoryFeature(
                "Git LFS mutations are disabled to prevent pointer corruption",
            ));
        }
        let width = prepared.width;
        if let MutationAction::Ignore(change) = &mutation.action {
            if self.worktree_status(repo, width, false)? != *mutation.expected {
                return Err(GitError::StaleSnapshot);
            }
            return self.edit_ignore(repo, change);
        }
        let cwd = repo
            .repository()
            .worktree()
            .ok_or(GitError::UnsupportedRepositoryFeature(
                "mutation in a bare repository",
            ))?;
        let mut edit = IndexEdit::acquire(repo.repository().git_dir())?;
        let shared = self.run(
            Some(cwd),
            GitCommandSpec::new(Builtin::RevParse).arg("--shared-index-path"),
            &[],
            self.limits,
        )?;
        let split_index = !checked(shared, false)?.stdout.is_empty();
        let actual = self.worktree_status(repo, width, false)?;
        if actual != *mutation.expected {
            return Err(GitError::StaleSnapshot);
        }
        let rows = change_rows(&actual)?;
        let head = self.head(repo, width)?;
        if split_index {
            // Expand the private copy before writing. Git can keep using its configured
            // split-index policy when external clients next update the published index.
            self.run_index(
                cwd,
                &edit,
                GitCommandSpec::new(Builtin::UpdateIndex).arg("--no-split-index"),
                &[],
            )?;
        }
        match &mutation.action {
            MutationAction::Navigate(_) | MutationAction::Ignore(_) => {
                return Err(GitError::InvalidArgument("mutation dispatch"));
            }
            MutationAction::Stage(keys) => {
                check_submodule_targets(
                    &actual.entries,
                    keys.iter().map(|key| key.path.as_path()),
                )?;
                let paths = selection_paths(cwd, keys, &rows, false)?;
                self.run_paths(
                    cwd,
                    &edit,
                    GitCommandSpec::new(Builtin::Add).arg("-A"),
                    &paths,
                )?;
            }
            MutationAction::Unstage(keys) => {
                check_submodule_targets(
                    &actual.entries,
                    keys.iter().map(|key| key.path.as_path()),
                )?;
                let paths = selection_paths(cwd, keys, &rows, true)?;
                self.run_paths(cwd, &edit, unstage_spec(&head), &paths)?;
            }
            MutationAction::Partial { patch, selection } => {
                check_submodule_targets(
                    &actual.entries,
                    std::iter::once(patch.key().path.as_path()),
                )?;
                self.apply_partial(repo, cwd, &edit, &rows, patch, selection, width)?;
            }
            MutationAction::DiscardPartial { patch, selection } => {
                check_submodule_targets(
                    &actual.entries,
                    std::iter::once(patch.key().path.as_path()),
                )?;
                self.discard_partial(repo, &rows, patch, selection, width)?;
                return Ok(TaskValue::Changed(None));
            }
            MutationAction::Discard { patches, mode } => {
                check_submodule_targets(
                    &actual.entries,
                    patches.iter().map(|patch| patch.key().path.as_path()),
                )?;
                self.discard(repo, &mut edit, patches, *mode, &rows, &head, width)?;
                return Ok(TaskValue::Changed(None));
            }
            MutationAction::Commit(draft) | MutationAction::CommitReviewed(draft) => {
                if matches!(mutation.action, MutationAction::Commit(_)) {
                    self.check_staged_size(cwd, &actual)?;
                }
                let id = self.commit(repo, &edit, &head, &rows, width, draft)?;
                return Ok(TaskValue::Changed(Some(id)));
            }
            MutationAction::UndoLastCommit { expected_head } => {
                let (title, description) =
                    self.undo_last_commit(repo, &head, &rows, width, expected_head)?;
                return Ok(TaskValue::UndoneCommit { title, description });
            }
            MutationAction::ResolveConflict { path, strategy } => {
                check_submodule_targets(&actual.entries, std::iter::once(path.as_path()))?;
                self.resolve_conflict(cwd, &mut edit, &actual.entries, path, *strategy)?;
                return Ok(TaskValue::Changed(None));
            }
        }
        self.control.check()?;
        edit.publish()?;
        Ok(TaskValue::Changed(None))
    }

    fn check_staged_size(&self, cwd: &Path, status: &RepositoryStatus) -> Result<(), GitError> {
        let mut ids = std::collections::BTreeSet::new();
        for entry in &status.entries {
            if entry.index.is_some()
                && entry.modes.is_some_and(|modes| modes[1] != 0o160_000)
                && let Some(objects) = &entry.objects
                && !objects[1].as_str().bytes().all(|byte| byte == b'0')
            {
                ids.insert(objects[1].as_str());
            }
        }
        let mut input = ids.into_iter().collect::<Vec<_>>().join("\n");
        input.push('\n');
        if input.len() > 1 {
            self.check_object_sizes(cwd, input.as_bytes())?;
        }
        Ok(())
    }

    pub(super) fn check_object_sizes(&self, cwd: &Path, ids: &[u8]) -> Result<(), GitError> {
        if ids.is_empty() {
            return Ok(());
        }
        let command =
            GitCommandSpec::new(Builtin::CatFile).arg("--batch-check=%(objecttype) %(objectsize)");
        let output = checked(self.run(Some(cwd), command, ids, self.limits)?, false)?;
        for line in output.stdout.split(|&byte| byte == b'\n') {
            if let Some(size) = line.strip_prefix(b"blob ") {
                if crate::model::decimal::<u64>(size, "object size")? > self.large_object_limit {
                    return Err(GitError::LargeObject);
                }
            } else if line.ends_with(b" missing") {
                return Err(GitError::StaleSnapshot);
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_partial(
        &self,
        repo: &TrustedRepository,
        cwd: &Path,
        edit: &IndexEdit,
        rows: &[ChangedPath],
        patch: &ChangePatch,
        selection: &[gitrust_core::changes::PatchSelection],
        width: usize,
    ) -> Result<(), GitError> {
        path_operands(patch.key(), rows)?;
        if !patch.same_patch(&self.preview(repo, patch.key(), width)?) {
            return Err(GitError::StaleSnapshot);
        }
        let subset = patch.subset(selection)?;
        for check in [true, false] {
            let mut spec = GitCommandSpec::new(Builtin::Apply).args([
                "--cached",
                "--unidiff-zero",
                "--whitespace=nowarn",
            ]);
            if check {
                spec = spec.arg("--check");
            }
            self.run_index(cwd, edit, spec.args(["--", "-"]), &subset)?;
        }
        Ok(())
    }

    fn discard_partial(
        &self,
        repo: &TrustedRepository,
        rows: &[ChangedPath],
        patch: &ChangePatch,
        selection: &[gitrust_core::changes::PatchSelection],
        width: usize,
    ) -> Result<(), GitError> {
        path_operands(patch.key(), rows)?;
        let root = repo
            .repository()
            .worktree()
            .ok_or(GitError::StaleSnapshot)?;
        let relative = &patch.key().path;
        inspect_path(root, relative, true)?;
        if !patch.same_patch(&self.preview(repo, patch.key(), width)?) {
            return Err(GitError::StaleSnapshot);
        }
        let (original, metadata) = read_partial_bytes(root, relative)?;
        if patch.worktree_bytes.as_deref() != Some(original.as_slice()) {
            return Err(GitError::StaleSnapshot);
        }
        let reverse = patch.reverse_subset(selection)?;
        let result = crate::diff::apply_exact_patch(&reverse, &original)?;
        if result.len() > MAX_REVIEW_BYTES {
            return Err(GitError::ParsedLimitExceeded("partial discard bytes"));
        }
        #[cfg(target_os = "linux")]
        let parent =
            super::binary::open_worktree_parent(root, relative).ok_or(GitError::StaleSnapshot)?;
        #[cfg(target_os = "linux")]
        let target = {
            use std::os::fd::AsRawFd as _;
            PathBuf::from("/proc/self/fd")
                .join(parent.as_raw_fd().to_string())
                .join(relative.file_name().ok_or(GitError::StaleSnapshot)?)
        };
        #[cfg(not(target_os = "linux"))]
        let target = root.join(relative);
        let directory = target.parent().ok_or(GitError::StaleSnapshot)?;
        let mut draft = tempfile::NamedTempFile::new_in(directory).map_err(GitError::io)?;
        draft.write_all(&result).map_err(GitError::io)?;
        draft
            .as_file()
            .set_permissions(metadata.permissions())
            .map_err(GitError::io)?;
        draft.as_file().sync_all().map_err(GitError::io)?;
        self.control.check()?;
        let (live, current) = read_partial_bytes(root, relative)?;
        if live != original
            || !super::ignore::same_file(Some(&metadata), Some(&current))
            || metadata.permissions() != current.permissions()
        {
            return Err(GitError::StaleSnapshot);
        }
        draft
            .persist(&target)
            .map_err(|error| GitError::io(error.error))?;
        Ok(())
    }

    fn run_index(
        &self,
        cwd: &Path,
        edit: &IndexEdit,
        spec: GitCommandSpec,
        input: &[u8],
    ) -> Result<crate::ProcessOutput, GitError> {
        checked(
            self.run_policy(
                Some(cwd),
                spec,
                input,
                self.limits,
                process::Policy::Index(&edit.scratch, &[], process::SigningEnv::None),
                &["-c".into(), "core.splitIndex=false".into()],
            )?,
            false,
        )
    }

    fn run_paths(
        &self,
        cwd: &Path,
        edit: &IndexEdit,
        spec: GitCommandSpec,
        paths: &[PathBuf],
    ) -> Result<(), GitError> {
        let mut input = Vec::new();
        for path in paths {
            input.extend_from_slice(git_path(path).as_encoded_bytes());
            input.push(0);
        }
        self.run_index(
            cwd,
            edit,
            spec.args(["--pathspec-from-file=-", "--pathspec-file-nul", "--"]),
            &input,
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn discard(
        &self,
        repo: &TrustedRepository,
        edit: &mut IndexEdit,
        patches: &[ChangePatch],
        mode: gitrust_core::changes::DiscardMode,
        rows: &[ChangedPath],
        head: &HeadState,
        width: usize,
    ) -> Result<(), GitError> {
        check_batch(patches.len())?;
        check_discard_keys(rows, patches.iter().map(ChangePatch::key))?;
        let cwd = repo.repository().location();
        for patch in patches {
            if self.preview(repo, patch.key(), width)? != *patch {
                return Err(GitError::StaleSnapshot);
            }
        }
        let mut plan = plan_discard(patches, rows, head)?;
        for path in plan.staged.iter().chain(&plan.unstaged) {
            inspect_path(cwd, path, false)?;
        }
        for path in &plan.untracked {
            inspect_path(cwd, path, true)?;
            validate_untracked_regular(cwd, path)?;
        }
        self.control.check()?;

        // Update the scratch index and publish atomically BEFORE mutating any worktree files
        // so cancellation or I/O errors can never leave `.git/index` out of sync with the worktree.
        let published_index = !plan.staged.is_empty();
        if published_index {
            plan.staged.sort_unstable();
            plan.staged.dedup();
            self.run_paths(
                cwd,
                edit,
                GitCommandSpec::new(Builtin::Restore).args(["--source=HEAD", "--staged"]),
                &plan.staged,
            )?;
            self.control.check()?;
            edit.publish()?;
        }

        let staged_added_set: HashSet<&PathBuf> = plan.staged_added.iter().collect();
        let mut worktree_restore: Vec<PathBuf> = plan
            .staged_in_head
            .into_iter()
            .chain(
                plan.unstaged
                    .into_iter()
                    .filter(|path| !staged_added_set.contains(path)),
            )
            .collect();
        worktree_restore.sort_unstable();
        worktree_restore.dedup();
        if !worktree_restore.is_empty() {
            if published_index {
                let mut input = Vec::new();
                for path in &worktree_restore {
                    input.extend_from_slice(git_path(path).as_encoded_bytes());
                    input.push(0);
                }
                checked(
                    self.run(
                        Some(cwd),
                        GitCommandSpec::new(Builtin::Restore).args([
                            "--worktree",
                            "--pathspec-from-file=-",
                            "--pathspec-file-nul",
                            "--",
                        ]),
                        &input,
                        self.limits,
                    )?,
                    false,
                )?;
            } else {
                self.run_paths(
                    cwd,
                    edit,
                    GitCommandSpec::new(Builtin::Restore).arg("--worktree"),
                    &worktree_restore,
                )?;
            }
        }

        for path in plan.staged_added {
            self.control.check()?;
            match fs::symlink_metadata(cwd.join(&path)) {
                Ok(_) => discard_untracked_file(cwd, &path, mode)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(GitError::io(error)),
            }
        }
        for path in plan.untracked {
            self.control.check()?;
            discard_untracked_file(cwd, &path, mode)?;
        }
        Ok(())
    }

    pub(super) fn draft(
        &self,
        repo: &TrustedRepository,
        width: usize,
        amend: bool,
    ) -> Result<(CommitDraft, Option<ObjectId>), GitError> {
        let cwd = repo.repository().location();
        let raw = checked(
            self.run(
                Some(cwd),
                GitCommandSpec::new(Builtin::Config).args([
                    "--local",
                    "--no-includes",
                    "--null",
                    "--list",
                ]),
                &[],
                self.limits,
            )?,
            false,
        )?;
        let mut author = CommitAuthor::default();
        let mut gpg_sign = false;
        let mut gpg_format = None::<String>;
        let mut signing_key = None::<String>;
        for record in records(&raw.stdout)? {
            if let Some(name) = record.strip_prefix(b"user.name\n") {
                author.name = String::from_utf8_lossy(name).into_owned();
            } else if let Some(email) = record.strip_prefix(b"user.email\n") {
                author.email = String::from_utf8_lossy(email).into_owned();
            } else if let Some(value) = record.strip_prefix(b"commit.gpgsign\n") {
                gpg_sign = value.eq_ignore_ascii_case(b"true");
            } else if let Some(value) = record.strip_prefix(b"gpg.format\n") {
                gpg_format = Some(String::from_utf8_lossy(value).trim().to_ascii_lowercase());
            } else if let Some(value) = record.strip_prefix(b"user.signingkey\n") {
                signing_key = Some(String::from_utf8_lossy(value).trim().to_owned());
            }
        }
        if author.name.is_empty() || author.email.is_empty() {
            let global = self.global_identity();
            if author.name.is_empty() {
                author.name = global.name;
            }
            if author.email.is_empty() {
                author.email = global.email;
            }
        }
        let signing = default_signing(gpg_sign, gpg_format.as_deref(), signing_key.as_deref());
        let mut draft = CommitDraft {
            author,
            signing,
            amend,
            ..CommitDraft::default()
        };
        let mut amended = None;
        if amend {
            let HeadState::Attached(_, id) = self.head(repo, width)? else {
                return Err(GitError::UnsupportedRepositoryFeature(
                    "amend requires an existing branch commit",
                ));
            };
            let (commit, _) = self.read_commit(cwd, id.clone())?;
            amended = Some(id);
            let message = String::from_utf8_lossy(&commit.message);
            let (title, body) = message.split_once('\n').unwrap_or((&message, ""));
            title.clone_into(&mut draft.title);
            body.strip_prefix('\n')
                .unwrap_or(body)
                .trim_end_matches('\n')
                .clone_into(&mut draft.description);
        }
        Ok((draft, amended))
    }

    pub(super) fn read_commit(
        &self,
        cwd: &Path,
        id: ObjectId,
    ) -> Result<(CommitInfo, bool), GitError> {
        let spec = GitCommandSpec::new(Builtin::CatFile).args(["commit", id.as_str()]);
        let output = checked(self.run(Some(cwd), spec, &[], self.limits)?, false)?;
        let signed = output
            .stdout
            .split(|byte| *byte == b'\n')
            .take_while(|line| !line.is_empty())
            .any(|line| line.starts_with(b"gpgsig ") || line.starts_with(b"gpgsig-sha256 "));
        Ok((parse_commit(id, &output.stdout)?, signed))
    }

    fn commit(
        &self,
        repo: &TrustedRepository,
        edit: &IndexEdit,
        head: &HeadState,
        rows: &[ChangedPath],
        width: usize,
        draft: &CommitDraft,
    ) -> Result<ObjectId, GitError> {
        if rows.iter().any(|row| row.key.side == ChangeSide::Conflict) {
            return Err(GitError::UnsupportedRepositoryFeature(
                "unresolved conflict",
            ));
        }
        if !draft.amend
            && !draft.options.allow_empty
            && !rows.iter().any(|row| row.key.side == ChangeSide::Staged)
        {
            return Err(GitError::InvalidArgument("commit requires staged changes"));
        }
        for name in [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-apply",
            "rebase-merge",
            "sequencer",
        ] {
            match fs::symlink_metadata(repo.repository().git_dir().join(name)) {
                Ok(_) => {
                    return Err(GitError::UnsupportedRepositoryFeature(
                        "operation in progress",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(GitError::io(error)),
            }
        }
        let cwd = repo.repository().location();
        let (reference, previous) = match head {
            HeadState::Attached(branch, id) => (branch, Some(id)),
            HeadState::Unborn(branch) if !draft.amend => (branch, None),
            _ => {
                return Err(GitError::UnsupportedRepositoryFeature(
                    "commit requires an attached branch",
                ));
            }
        };
        if !reference.as_bytes().starts_with(b"refs/heads/") {
            return Err(GitError::InvalidReference);
        }
        let message = commit_message(draft)?;
        let mut original = None;
        let parents = if draft.amend {
            let (old, signed) =
                self.read_commit(cwd, previous.ok_or(GitError::StaleSnapshot)?.clone())?;
            if signed && matches!(draft.signing, CommitSigning::None) {
                return Err(GitError::SigningFailed);
            }
            original = Some(old.author);
            old.parents
        } else {
            previous.cloned().into_iter().collect()
        };
        let identity = identity(&draft.author, original.as_ref())?;
        let tree = self.run_index(cwd, edit, GitCommandSpec::new(Builtin::WriteTree), &[])?;
        let tree = object(strip_line_end(&tree.stdout)?, width)?;
        let (signature, options) = signing_options(&draft.signing)?;
        let mut spec = GitCommandSpec::new(Builtin::CommitTree)
            .arg(tree.as_str())
            .arg(signature)
            .args(["-F", "-"]);
        for parent in &parents {
            spec = spec.args(["-p", parent.as_str()]);
        }
        let policy =
            process::Policy::Index(&edit.scratch, &identity, signing_env_for(&draft.signing));
        let output = self.run_policy(Some(cwd), spec, &message, self.limits, policy, &options)?;
        if !output.status.success() && !matches!(draft.signing, CommitSigning::None) {
            return Err(GitError::SigningFailed);
        }
        let id = object(strip_line_end(&checked(output, false)?.stdout)?, width)?;
        repo.validate_reflogs(self.control)?;
        if self.head(repo, width)? != *head {
            return Err(GitError::StaleSnapshot);
        }
        self.control.check()?;
        let missing = "0".repeat(width);
        let spec = GitCommandSpec::new(Builtin::UpdateRef)
            .args(["--no-deref", "-m", "commit from gitRUST", "--"])
            .arg(path_from_bytes(reference.as_bytes())?.into_os_string())
            .args([
                id.as_str(),
                previous.map_or(missing.as_str(), ObjectId::as_str),
            ]);
        checked(
            self.run_policy(
                Some(cwd),
                spec,
                &[],
                self.limits,
                process::Policy::Index(&edit.scratch, &identity, process::SigningEnv::None),
                &[],
            )?,
            false,
        )?;
        Ok(id)
    }

    fn undo_last_commit(
        &self,
        repo: &TrustedRepository,
        head: &HeadState,
        rows: &[ChangedPath],
        width: usize,
        expected_head: &ObjectId,
    ) -> Result<(String, String), GitError> {
        if rows.iter().any(|row| row.key.side == ChangeSide::Conflict) {
            return Err(GitError::UnsupportedRepositoryFeature(
                "unresolved conflict",
            ));
        }
        for name in [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-apply",
            "rebase-merge",
            "sequencer",
        ] {
            match fs::symlink_metadata(repo.repository().git_dir().join(name)) {
                Ok(_) => {
                    return Err(GitError::UnsupportedRepositoryFeature(
                        "operation in progress",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(GitError::io(error)),
            }
        }
        let HeadState::Attached(reference, current_id) = head else {
            return Err(GitError::UnsupportedRepositoryFeature(
                "undo requires an attached branch commit",
            ));
        };
        if current_id != expected_head {
            return Err(GitError::StaleSnapshot);
        }
        if !reference.as_bytes().starts_with(b"refs/heads/") {
            return Err(GitError::InvalidReference);
        }
        let cwd = repo.repository().location();
        let (commit, _) = self.read_commit(cwd, current_id.clone())?;
        if commit.parents.len() > 1 {
            return Err(GitError::UnsupportedRepositoryFeature(
                "undoing a merge commit",
            ));
        }
        let message = String::from_utf8_lossy(&commit.message);
        let (title, body) = message.split_once('\n').unwrap_or((&message, ""));
        let title = title.to_owned();
        let description = body
            .strip_prefix('\n')
            .unwrap_or(body)
            .trim_end_matches('\n')
            .to_owned();
        repo.validate_reflogs(self.control)?;
        if self.head(repo, width)? != *head {
            return Err(GitError::StaleSnapshot);
        }
        self.control.check()?;
        let spec = if let Some(parent) = commit.parents.first() {
            GitCommandSpec::new(Builtin::UpdateRef)
                .args(["--no-deref", "-m", "undo commit from gitRUST", "--"])
                .arg(path_from_bytes(reference.as_bytes())?.into_os_string())
                .args([parent.as_str(), current_id.as_str()])
        } else {
            GitCommandSpec::new(Builtin::UpdateRef)
                .args([
                    "--no-deref",
                    "-d",
                    "-m",
                    "undo initial commit from gitRUST",
                    "--",
                ])
                .arg(path_from_bytes(reference.as_bytes())?.into_os_string())
                .arg(current_id.as_str())
        };
        checked(
            self.run_policy(
                Some(cwd),
                spec,
                &[],
                self.limits,
                process::Policy::Local,
                &["-c".into(), "maintenance.auto=false".into()],
            )?,
            false,
        )?;
        Ok((title, description))
    }

    fn resolve_conflict(
        &self,
        cwd: &Path,
        edit: &mut IndexEdit,
        entries: &[crate::StatusEntry],
        path: &Path,
        strategy: gitrust_core::changes::ConflictResolution,
    ) -> Result<(), GitError> {
        let resource = RepoPath::new(path.to_path_buf())?;
        inspect_path(cwd, resource.as_path(), false)?;
        let raw_path = git_path(resource.as_path());
        let entry = entries
            .iter()
            .find(|entry| entry.path.as_bytes() == raw_path.as_encoded_bytes())
            .ok_or(GitError::StaleSnapshot)?;
        let crate::EntryKind::Unmerged { modes, .. } = entry.kind else {
            return Err(GitError::StaleSnapshot);
        };
        let keep = match strategy {
            gitrust_core::changes::ConflictResolution::Ours => modes[1] != 0,
            gitrust_core::changes::ConflictResolution::Theirs => modes[2] != 0,
        };
        self.control.check()?;
        if keep {
            let side_flag = match strategy {
                gitrust_core::changes::ConflictResolution::Ours => "--ours",
                gitrust_core::changes::ConflictResolution::Theirs => "--theirs",
            };
            self.run_index(
                cwd,
                edit,
                GitCommandSpec::new(Builtin::Restore)
                    .args([side_flag, "--worktree", "--"])
                    .arg(&raw_path),
                &[],
            )?;
            self.run_index(
                cwd,
                edit,
                GitCommandSpec::new(Builtin::Add).arg("--").arg(&raw_path),
                &[],
            )?;
            self.control.check()?;
            edit.publish()?;
        } else {
            self.run_index(
                cwd,
                edit,
                GitCommandSpec::new(Builtin::Rm)
                    .args(["--cached", "-f", "--"])
                    .arg(&raw_path),
                &[],
            )?;
            self.control.check()?;
            edit.publish()?;
            match fs::symlink_metadata(cwd.join(resource.as_path())) {
                Ok(_) => remove_untracked(cwd, resource.as_path())?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(GitError::io(error)),
            }
        }
        Ok(())
    }
}

fn single_patch(raw: &[u8], index: usize, file_count: usize) -> Option<&[u8]> {
    let mut starts = raw
        .windows(11)
        .enumerate()
        .filter_map(|(i, bytes)| {
            (bytes == b"diff --git ")
                .then_some(i)
                .filter(|&i| i == 0 || raw[i - 1] == b'\n')
        })
        .collect::<Vec<_>>();
    if starts.len() != file_count {
        return None;
    }
    starts.push(raw.len());
    raw.get(*starts.get(index)?..*starts.get(index + 1)?)
}

fn check_submodule_targets<'a>(
    entries: &[crate::StatusEntry],
    targets: impl Iterator<Item = &'a Path>,
) -> Result<(), GitError> {
    let submodules: HashSet<&[u8]> = entries
        .iter()
        .filter(|entry| {
            matches!(
                entry.submodule,
                Some(crate::SubmoduleState::Submodule { .. })
            )
        })
        .map(|entry| entry.path.as_bytes())
        .collect();
    if submodules.is_empty() {
        return Ok(());
    }
    for target in targets {
        if submodules.contains(git_path(target).as_encoded_bytes()) {
            return Err(GitError::UnsupportedRepositoryFeature(
                "submodule mutations are not supported yet",
            ));
        }
    }
    Ok(())
}

#[derive(Default)]
struct DiscardPlan {
    staged: Vec<PathBuf>,
    staged_in_head: Vec<PathBuf>,
    staged_added: Vec<PathBuf>,
    unstaged: Vec<PathBuf>,
    untracked: Vec<PathBuf>,
}

fn plan_discard(
    patches: &[ChangePatch],
    rows: &[ChangedPath],
    head: &HeadState,
) -> Result<DiscardPlan, GitError> {
    let mut plan = DiscardPlan::default();
    for patch in patches {
        let key = patch.key();
        match key.side {
            ChangeSide::Staged => {
                let row = rows
                    .iter()
                    .find(|row| row.key == *key)
                    .ok_or(GitError::StaleSnapshot)?;
                plan.staged.extend(path_operands(key, rows)?);
                match row.status {
                    'A' => plan.staged_added.push(key.path.clone()),
                    'R' => {
                        plan.staged_added.push(key.path.clone());
                        if let Some(original) = &row.from {
                            plan.staged_in_head.push(original.clone());
                        }
                    }
                    _ => plan.staged_in_head.push(key.path.clone()),
                }
            }
            ChangeSide::Unstaged => plan.unstaged.extend(path_operands(key, rows)?),
            ChangeSide::Untracked => plan.untracked.extend(path_operands(key, rows)?),
            ChangeSide::Conflict => {
                return Err(GitError::UnsupportedRepositoryFeature(
                    "discarding conflicts",
                ));
            }
        }
    }
    if !plan.staged.is_empty() && matches!(head, HeadState::Unborn(_)) {
        return Err(GitError::UnsupportedRepositoryFeature(
            "discard staged changes in an unborn repository; unstage first",
        ));
    }
    Ok(plan)
}

fn check_batch(count: usize) -> Result<(), GitError> {
    if !(1..=MAX_KEYS).contains(&count) {
        return Err(GitError::InvalidArgument("path selection count"));
    }
    Ok(())
}

fn check_discard_keys<'a>(
    rows: &[ChangedPath],
    keys: impl Iterator<Item = &'a ChangeKey>,
) -> Result<(), GitError> {
    let selected: Vec<&'a ChangeKey> = keys.collect();
    let mut seen_keys = HashSet::new();
    let mut selected_unstaged = HashSet::new();
    for key in &selected {
        if key.side == ChangeSide::Conflict || !seen_keys.insert(*key) {
            return Err(GitError::UnsupportedRepositoryFeature(
                "discard requires distinct resolved paths",
            ));
        }
        if key.side == ChangeSide::Unstaged {
            selected_unstaged.insert(&key.path);
        }
    }
    for key in &selected {
        let operands = path_operands(key, rows)?;
        if key.side == ChangeSide::Staged
            && rows.iter().any(|row| {
                row.key.side != ChangeSide::Staged
                    && operands.contains(&row.key.path)
                    && !(row.key.side == ChangeSide::Unstaged
                        && selected_unstaged.contains(&row.key.path))
            })
        {
            return Err(GitError::UnsupportedRepositoryFeature(
                "staged discard would overwrite unstaged content",
            ));
        }
    }
    Ok(())
}

fn selection_paths(
    cwd: &Path,
    keys: &[ChangeKey],
    rows: &[ChangedPath],
    staged: bool,
) -> Result<Vec<PathBuf>, GitError> {
    if keys.is_empty() || keys.len() > rows.len() {
        return Err(GitError::InvalidArgument("path selection count"));
    }
    let indexed: HashMap<_, _> = rows.iter().map(|row| (&row.key, row)).collect();
    let mut paths = Vec::new();
    for key in keys {
        if (key.side == ChangeSide::Staged) != staged {
            return Err(GitError::InvalidArgument("selected comparison layer"));
        }
        let row = indexed.get(key).ok_or(GitError::StaleSnapshot)?;
        paths.push(key.path.clone());
        if row.status == 'R'
            && let Some(original) = &row.from
        {
            paths.push(original.clone());
        }
    }
    paths.sort_unstable();
    paths.dedup();
    for path in &paths {
        inspect_path(cwd, path, false)?;
    }
    Ok(paths)
}

fn unstage_spec(head: &HeadState) -> GitCommandSpec {
    if matches!(head, HeadState::Unborn(_)) {
        GitCommandSpec::new(Builtin::Rm).args(["--cached", "-f"])
    } else {
        GitCommandSpec::new(Builtin::Restore).args(["--staged", "--source=HEAD"])
    }
}

pub(super) fn inspect_path(root: &Path, path: &Path, regular: bool) -> Result<(), GitError> {
    let resource = RepoPath::new(path.to_path_buf())?;
    let mut path = root.to_path_buf();
    let mut parts = resource.as_path().components().peekable();
    while let Some(part) = parts.next() {
        if part
            .as_os_str()
            .as_encoded_bytes()
            .eq_ignore_ascii_case(b".git")
        {
            return Err(GitError::InvalidArgument("repository metadata path"));
        }
        path.push(part);
        let leaf = parts.peek().is_none();
        match fs::symlink_metadata(&path) {
            Ok(meta) if leaf && (meta.is_file() || (!regular && meta.file_type().is_symlink())) => {
            }
            Ok(meta) if !leaf && meta.is_dir() => {}
            Ok(_) => {
                return Err(GitError::UnsupportedRepositoryFeature(
                    "non-file or symlink ancestor",
                ));
            }
            Err(error) if !regular && error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(GitError::io(error)),
        }
    }
    Ok(())
}

fn read_partial_bytes(root: &Path, path: &Path) -> Result<(Vec<u8>, fs::Metadata), GitError> {
    let file = super::binary::open_worktree_file(root, path).ok_or(GitError::StaleSnapshot)?;
    let metadata = file.metadata().map_err(GitError::io)?;
    if !metadata.is_file() || crate::repository::is_link(&metadata) {
        return Err(GitError::StaleSnapshot);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if metadata.nlink() != 1 {
            return Err(GitError::StaleSnapshot);
        }
    }
    let size = metadata.len();
    if size > MAX_REVIEW_BYTES as u64 {
        return Err(GitError::ParsedLimitExceeded("partial discard bytes"));
    }
    let mut data = Vec::new();
    file.take(MAX_REVIEW_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(GitError::io)?;
    if data.len() as u64 != size {
        return Err(GitError::StaleSnapshot);
    }
    Ok((data, metadata))
}

fn discard_untracked_file(
    root: &Path,
    path: &Path,
    mode: gitrust_core::changes::DiscardMode,
) -> Result<(), GitError> {
    match mode {
        gitrust_core::changes::DiscardMode::Trash => trash_untracked(root, path),
        gitrust_core::changes::DiscardMode::Permanent => remove_untracked(root, path),
    }
}

fn trash_untracked(root: &Path, path: &Path) -> Result<(), GitError> {
    validate_untracked_regular(root, path)?;
    let full = root.join(path);
    let canonical_root = fs::canonicalize(root).map_err(GitError::io)?;
    let parent = full
        .parent()
        .ok_or(GitError::InvalidArgument("untracked deletion path"))?;
    let canonical_parent = fs::canonicalize(parent).map_err(GitError::io)?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err(GitError::security("untracked discard escapes repository"));
    }
    trash::delete(&full).map_err(|_| GitError::TrashUnavailable)?;
    match fs::symlink_metadata(&full) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(GitError::TrashUnavailable),
        Err(error) => Err(GitError::io(error)),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn validate_untracked_regular(root: &Path, path: &Path) -> Result<(), GitError> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, open, openat, statat};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let err = |error| GitError::io(io::Error::from(error));
    let mut parent = open(root, flags, Mode::empty()).map_err(err)?;
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            let leaf = statat(&parent, part.as_os_str(), AtFlags::SYMLINK_NOFOLLOW).map_err(err)?;
            if FileType::from_raw_mode(leaf.st_mode) != FileType::RegularFile || leaf.st_nlink != 1
            {
                return Err(GitError::StaleSnapshot);
            }
            return Ok(());
        }
        parent = openat(&parent, part.as_os_str(), flags, Mode::empty()).map_err(err)?;
    }
    Err(GitError::InvalidArgument("untracked deletion path"))
}

#[cfg(windows)]
fn validate_untracked_regular(root: &Path, path: &Path) -> Result<(), GitError> {
    use std::os::windows::fs::MetadataExt as _;
    let mut current = root.to_path_buf();
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        current.push(part);
        let meta = fs::symlink_metadata(&current).map_err(GitError::io)?;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(GitError::security(
                "reparse point in untracked discard path",
            ));
        }
        if parts.peek().is_none() {
            if !meta.is_file() {
                return Err(GitError::StaleSnapshot);
            }
            return Ok(());
        }
        if !meta.is_dir() {
            return Err(GitError::StaleSnapshot);
        }
    }
    Err(GitError::InvalidArgument("untracked deletion path"))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn validate_untracked_regular(root: &Path, path: &Path) -> Result<(), GitError> {
    inspect_path(root, path, true)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn remove_untracked(root: &Path, path: &Path) -> Result<(), GitError> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, open, openat, statat, unlinkat};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let err = |error| GitError::io(io::Error::from(error));
    let mut parent = open(root, flags, Mode::empty()).map_err(err)?;
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            let leaf = statat(&parent, part.as_os_str(), AtFlags::SYMLINK_NOFOLLOW).map_err(err)?;
            if FileType::from_raw_mode(leaf.st_mode) != FileType::RegularFile || leaf.st_nlink != 1
            {
                return Err(GitError::StaleSnapshot);
            }
            return unlinkat(&parent, part.as_os_str(), AtFlags::empty()).map_err(err);
        }
        parent = openat(&parent, part.as_os_str(), flags, Mode::empty()).map_err(err)?;
    }
    Err(GitError::InvalidArgument("untracked deletion path"))
}

#[cfg(windows)]
fn remove_untracked(root: &Path, path: &Path) -> Result<(), GitError> {
    validate_untracked_regular(root, path)?;
    fs::remove_file(root.join(path)).map_err(GitError::io)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn remove_untracked(_root: &Path, _path: &Path) -> Result<(), GitError> {
    Err(GitError::UnsupportedRepositoryFeature(
        "descriptor-relative untracked deletion",
    ))
}

struct IndexEdit {
    _private: tempfile::TempDir,
    scratch: PathBuf,
    index: PathBuf,
    lock: PathBuf,
    own: Option<File>,
    locked: bool,
}

impl IndexEdit {
    fn acquire(git_dir: &Path) -> Result<Self, GitError> {
        let index = git_dir.join("index");
        let lock = git_dir.join("index.lock");
        let mut builder = tempfile::Builder::new();
        builder.prefix(".gitrust-index-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let private = builder.tempdir_in(git_dir).map_err(GitError::io)?;
        let scratch = private.path().join("index");
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    GitError::RepositoryLocked
                } else {
                    GitError::io(error)
                }
            })?;
        let edit = Self {
            _private: private,
            scratch,
            index,
            lock,
            own: Some(file),
            locked: true,
        };
        match fs::symlink_metadata(&edit.index) {
            Ok(meta) if meta.is_file() && !crate::repository::is_link(&meta) => {
                let mut input = open_index(&edit.index, false)?.take(MAX_INDEX_BYTES + 1);
                let mut output = File::create_new(&edit.scratch).map_err(GitError::io)?;
                if io::copy(&mut input, &mut output).map_err(GitError::io)? > MAX_INDEX_BYTES {
                    return Err(GitError::ParsedLimitExceeded("index bytes"));
                }
            }
            Ok(_) => {
                return Err(GitError::UnsupportedRepositoryFeature("redirected index"));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(GitError::io(error)),
        }
        Ok(edit)
    }

    fn publish(&mut self) -> Result<(), GitError> {
        let scratch = open_index(&self.scratch, true)?;
        scratch.sync_all().map_err(GitError::io)?;
        drop(scratch);
        // The scratch file is on the same filesystem. Replace the lock's
        // contents by rename, then publish and release the lock atomically.
        drop(self.own.take());
        fs::rename(&self.scratch, &self.lock).map_err(GitError::io)?;
        fs::rename(&self.lock, &self.index).map_err(GitError::io)?;
        self.locked = false;
        Ok(())
    }
}

impl Drop for IndexEdit {
    fn drop(&mut self) {
        drop(self.own.take());
        if self.locked {
            let _ = fs::remove_file(&self.lock);
        }
    }
}

fn open_index(path: &Path, writable: bool) -> Result<File, GitError> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let file = {
        use rustix::fs::{Mode, OFlags, open};
        let access = if writable {
            OFlags::RDWR
        } else {
            OFlags::RDONLY
        };
        open(
            path,
            access | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map(File::from)
        .map_err(|error| GitError::io(error.into()))?
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let file = OpenOptions::new()
        .read(true)
        .write(writable)
        .open(path)
        .map_err(GitError::io)?;
    let meta = file.metadata().map_err(GitError::io)?;
    if !meta.is_file() || crate::repository::is_link(&meta) {
        return Err(GitError::security("redirected index"));
    }
    if meta.len() > MAX_INDEX_BYTES {
        return Err(GitError::ParsedLimitExceeded("index bytes"));
    }
    Ok(file)
}

pub(super) fn commit_message(draft: &CommitDraft) -> Result<Vec<u8>, GitError> {
    let title = draft.title.trim();
    if title.is_empty()
        || title.len() > 4096
        || title.chars().any(char::is_control)
        || draft.description.len() > 128 * 1024
        || draft.description.as_bytes().contains(&0)
    {
        return Err(GitError::InvalidArgument("commit message"));
    }
    let mut body = draft.description.trim_end_matches('\n').to_owned();
    if draft.options.signoff {
        if !draft.author.is_valid() {
            return Err(GitError::AuthorRequired);
        }
        let trailer = format!(
            "Signed-off-by: {} <{}>",
            draft.author.name.trim(),
            draft.author.email.trim()
        );
        let block = body.rsplit("\n\n").next().unwrap_or_default();
        let is_trailer_block = block.lines().next().is_some_and(|line| {
            line.split_once(": ").is_some_and(|(key, _)| {
                !key.is_empty()
                    && key
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
        });
        if !is_trailer_block || !block.lines().any(|line| line == trailer) {
            if !body.is_empty() {
                body.push_str(if is_trailer_block { "\n" } else { "\n\n" });
            }
            body.push_str(&trailer);
        }
    }
    if body.is_empty() {
        Ok(format!("{title}\n").into_bytes())
    } else {
        Ok(format!("{title}\n\n{body}\n").into_bytes())
    }
}

pub(super) fn identity(
    author: &CommitAuthor,
    original: Option<&Signature>,
) -> Result<Vec<(&'static str, OsString)>, GitError> {
    if !author.is_valid() {
        return Err(GitError::AuthorRequired);
    }
    let name = author.name.trim();
    let email = author.email.trim();
    let mut env = vec![
        ("GIT_COMMITTER_NAME", name.into()),
        ("GIT_COMMITTER_EMAIL", email.into()),
    ];
    if let Some(author) = original {
        let offset = author.offset_minutes.unsigned_abs();
        let sign = if author.offset_minutes < 0 { '-' } else { '+' };
        env.extend([
            (
                "GIT_AUTHOR_NAME",
                path_from_bytes(&author.name)?.into_os_string(),
            ),
            (
                "GIT_AUTHOR_EMAIL",
                path_from_bytes(&author.email)?.into_os_string(),
            ),
            (
                "GIT_AUTHOR_DATE",
                format!(
                    "@{} {sign}{:02}{:02}",
                    author.unix_seconds,
                    offset / 60,
                    offset % 60
                )
                .into(),
            ),
        ]);
    } else {
        env.extend([
            ("GIT_AUTHOR_NAME", name.into()),
            ("GIT_AUTHOR_EMAIL", email.into()),
        ]);
    }
    Ok(env)
}

pub(super) const fn signing_env_for(signing: &CommitSigning) -> process::SigningEnv {
    match signing {
        CommitSigning::None => process::SigningEnv::None,
        CommitSigning::OpenPgp(_) => process::SigningEnv::OpenPgp,
        CommitSigning::Ssh(_) => process::SigningEnv::Ssh,
    }
}

fn default_signing(enabled: bool, format: Option<&str>, key: Option<&str>) -> CommitSigning {
    if !enabled {
        return CommitSigning::None;
    }
    let Some(key) = key.filter(|value| !value.is_empty() && !value.as_bytes().contains(&0)) else {
        return CommitSigning::None;
    };
    match format {
        Some("ssh") => {
            let resolved = resolve_home_path(key);
            if resolved.is_absolute() {
                CommitSigning::Ssh(resolved)
            } else {
                CommitSigning::None
            }
        }
        None | Some("openpgp")
            if matches!(key.len(), 16 | 40 | 64)
                && key.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
        {
            CommitSigning::OpenPgp(key.to_owned())
        }
        _ => CommitSigning::None,
    }
}

fn resolve_home_path(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME").filter(|dir| Path::new(dir).is_absolute())
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(raw)
}

pub(super) fn signing_options(
    signing: &CommitSigning,
) -> Result<(OsString, Vec<OsString>), GitError> {
    let (format, program_key, names, key): (&str, &str, &[&str], OsString) = match signing {
        CommitSigning::None => return Ok(("--no-gpg-sign".into(), Vec::new())),
        CommitSigning::OpenPgp(fingerprint)
            if matches!(fingerprint.len(), 16 | 40 | 64)
                && fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            (
                "openpgp",
                "gpg.openpgp.program",
                if cfg!(windows) {
                    &["gpg.exe"]
                } else {
                    &["gpg", "gpg2"]
                },
                OsString::from(fingerprint),
            )
        }
        CommitSigning::Ssh(path)
            if path.is_absolute() && !path.as_os_str().as_encoded_bytes().contains(&0) =>
        {
            (
                "ssh",
                "gpg.ssh.program",
                if cfg!(windows) {
                    &["ssh-keygen.exe"]
                } else {
                    &["ssh-keygen"]
                },
                git_path(path),
            )
        }
        _ => return Err(GitError::SigningFailed),
    };
    let program = discover_trusted_signer(names).ok_or(GitError::SigningFailed)?;
    let mut flag = OsString::from("--gpg-sign=");
    flag.push(key);
    let mut program_cfg = OsString::from(format!("{program_key}="));
    program_cfg.push(git_path(&program));
    Ok((
        flag,
        vec![
            "-c".into(),
            format!("gpg.format={format}").into(),
            "-c".into(),
            program_cfg,
        ],
    ))
}

fn discover_trusted_signer(names: &[&str]) -> Option<PathBuf> {
    let path_env = std::env::var_os("PATH");
    discover_trusted_signer_in(names, path_env.as_deref(), platform_signer_fallbacks())
}

fn discover_trusted_signer_in(
    names: &[&str],
    path_env: Option<&std::ffi::OsStr>,
    fallbacks: Vec<PathBuf>,
) -> Option<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(raw) = path_env {
        for dir in std::env::split_paths(raw) {
            if dir.is_absolute() && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    for dir in fallbacks {
        if dir.is_absolute() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    for dir in dirs {
        if !trusted_signer_dir(&dir) {
            continue;
        }
        for name in names {
            let candidate = dir.join(name);
            if let Some(resolved) = trusted_signer(&candidate) {
                return Some(resolved);
            }
        }
    }
    None
}

fn platform_signer_fallbacks() -> Vec<PathBuf> {
    #[cfg(unix)]
    {
        vec![
            PathBuf::from("/usr/bin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/opt/homebrew/bin"),
        ]
    }
    #[cfg(windows)]
    {
        let mut dirs = Vec::new();
        if let Some(root) = std::env::var_os("SystemRoot").filter(|v| Path::new(v).is_absolute()) {
            dirs.push(PathBuf::from(root).join("System32").join("OpenSSH"));
        }
        if let Some(pf) = std::env::var_os("ProgramFiles").filter(|v| Path::new(v).is_absolute()) {
            dirs.push(Path::new(&pf).join("GnuPG").join("bin"));
            dirs.push(PathBuf::from(pf).join("Git").join("usr").join("bin"));
        }
        dirs
    }
    #[cfg(not(any(unix, windows)))]
    {
        Vec::new()
    }
}

fn trusted_signer_dir(dir: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if !dir.is_absolute() {
            return false;
        }
        let Ok(resolved) = fs::canonicalize(dir) else {
            return false;
        };
        resolved.is_dir()
            && resolved
                .ancestors()
                .all(|entry| fs::metadata(entry).is_ok_and(|meta| meta.mode() & 0o002 == 0))
    }
    #[cfg(windows)]
    {
        dir.is_absolute() && fs::metadata(dir).is_ok_and(|meta| meta.is_dir())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
        false
    }
}

fn trusted_signer(path: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let resolved = fs::canonicalize(path).ok()?;
        let meta = fs::metadata(&resolved).ok()?;
        if !meta.is_file() || meta.mode() & 0o111 == 0 || meta.mode() & 0o002 != 0 {
            return None;
        }
        if !resolved
            .ancestors()
            .all(|entry| fs::metadata(entry).is_ok_and(|m| m.mode() & 0o002 == 0))
        {
            return None;
        }
        Some(resolved)
    }
    #[cfg(windows)]
    {
        let resolved = fs::canonicalize(path).ok()?;
        (resolved.is_absolute() && resolved.is_file()).then_some(resolved)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

#[cfg(test)]
mod signer_tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[cfg(unix)]
    #[test]
    fn signer_discovery_accepts_non_root_safe_dir_and_rejects_world_writable_or_relative() {
        use std::os::unix::fs::PermissionsExt as _;

        // Create a non-root user-owned safe directory (0o700) inside a safe parent.
        let safe_root = tempfile::Builder::new()
            .prefix("gitrust-signer-safe-")
            .tempdir_in(std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into()))
            .expect("safe root");
        // Verify if safe_root itself has a world-writable ancestor (like /tmp); if HOME is usable it won't.
        let safe_dir = safe_root.path().join("bin");
        fs::create_dir(&safe_dir).expect("safe bin");
        fs::set_permissions(&safe_dir, fs::Permissions::from_mode(0o755)).expect("chmod bin");
        let bin = safe_dir.join("fake-signer");
        fs::write(&bin, b"#!/bin/sh\n").expect("write fake signer");
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("chmod fake signer");

        if trusted_signer_dir(&safe_dir) {
            let found = discover_trusted_signer_in(
                &["fake-signer"],
                Some(safe_dir.as_os_str()),
                Vec::new(),
            );
            assert_eq!(found, Some(fs::canonicalize(&bin).expect("canonical")));
        }

        // World-writable directory (0o777) MUST be rejected.
        let writable_dir = safe_root.path().join("world-writable");
        fs::create_dir(&writable_dir).expect("writable dir");
        fs::set_permissions(&writable_dir, fs::Permissions::from_mode(0o777)).expect("chmod 0777");
        let bad_bin = writable_dir.join("fake-signer");
        fs::write(&bad_bin, b"#!/bin/sh\n").expect("write bad signer");
        fs::set_permissions(&bad_bin, fs::Permissions::from_mode(0o755)).expect("chmod bad");
        assert!(
            discover_trusted_signer_in(
                &["fake-signer"],
                Some(writable_dir.as_os_str()),
                Vec::new(),
            )
            .is_none(),
            "world-writable directory must be rejected"
        );

        // Relative PATH entry MUST be rejected.
        assert!(
            discover_trusted_signer_in(
                &["fake-signer"],
                Some(std::ffi::OsStr::new(".")),
                Vec::new()
            )
            .is_none(),
            "relative PATH entry must be rejected"
        );
    }

    #[test]
    fn default_signing_reads_only_valid_local_gpg_and_ssh_defaults() {
        let absolute = if cfg!(windows) {
            r"C:\Users\fixture\.ssh\id_ed25519.pub"
        } else {
            "/home/user/.ssh/id_ed25519.pub"
        };
        assert_eq!(
            default_signing(false, Some("ssh"), Some("/key")),
            CommitSigning::None
        );
        assert_eq!(
            default_signing(true, Some("ssh"), Some(absolute)),
            CommitSigning::Ssh(PathBuf::from(absolute))
        );
        assert_eq!(
            default_signing(true, Some("ssh"), Some("relative/key")),
            CommitSigning::None
        );
        let fp = "A1B2C3D4E5F60718293A4B5C6D7E8F9012345678";
        assert_eq!(
            default_signing(true, Some("openpgp"), Some(fp)),
            CommitSigning::OpenPgp(fp.to_owned())
        );
        assert_eq!(
            default_signing(true, None, Some("0123456789ABCDEF")),
            CommitSigning::OpenPgp("0123456789ABCDEF".to_owned())
        );
        assert_eq!(
            default_signing(true, Some("openpgp"), Some("not-hex!")),
            CommitSigning::None
        );
    }
}
