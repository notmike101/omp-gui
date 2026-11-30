use crate::workspace::{canonical, canonical_dir, hidden};
use serde::{Deserialize, Serialize};
use std::{
    env, fmt, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
};
use uuid::Uuid;

const OUTPUT_LIMIT: u64 = 1024 * 1024;

/// Persist the full record in host-owned storage after creating a checkout.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Registration {
    id: Uuid,
    repository: PathBuf,
    common_dir: PathBuf,
    path: PathBuf,
    merge_ref: String,
}

impl Registration {
    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn branch(&self) -> String {
        branch(self.id)
    }

    pub fn merge_ref(&self) -> &str {
        &self.merge_ref
    }
}

/// Keep the successful preview server-side until the user confirms cleanup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CleanupPreview {
    registration: Registration,
    tip: String,
    merge_tip: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidRepository,
    InvalidStorage,
    InvalidMergeRef,
    DestinationExists,
    RegistrationMismatch,
    Open,
    Locked,
    Dirty,
    InProgress,
    Unmerged,
    PreviewChanged,
    GitUnavailable,
    GitFailed,
    CreateFailed,
    RemoveFailed,
    OutputLimit,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidRepository => "Select the exact root of a local Git checkout.",
            Self::InvalidStorage => "The app data worktree directory is unavailable or unsafe.",
            Self::InvalidMergeRef => "The source must have a committed local branch to merge into.",
            Self::DestinationExists => "A checkout path already exists for this ID.",
            Self::RegistrationMismatch => "The registered checkout could not be verified.",
            Self::Open => "Close the checkout's sessions and terminals before cleanup.",
            Self::Locked => "Git has locked this worktree.",
            Self::Dirty => "The checkout contains changes, untracked or ignored files, or hidden index entries.",
            Self::InProgress => "Finish the Git operation in this checkout before cleanup.",
            Self::Unmerged => "The worktree branch is not merged into its original base branch.",
            Self::PreviewChanged => "The checkout or base branch changed. Preview cleanup again.",
            Self::GitUnavailable => "Git could not be started.",
            Self::GitFailed => "Git could not verify the checkout.",
            Self::CreateFailed => "Git could not create the checkout. Inspect the local repository before retrying.",
            Self::RemoveFailed => "Git refused or could not finish cleanup. Inspect the local repository before retrying.",
            Self::OutputLimit => "Git returned more data than the worktree safety check can verify.",
        })
    }
}

impl std::error::Error for Error {}

fn branch(id: Uuid) -> String {
    format!("omp-gui/{id}")
}

fn git_command(root: &Path) -> Result<Command, Error> {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    let executable = env::var_os("PATH")
        .as_deref()
        .into_iter()
        .flat_map(env::split_paths)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
        .ok_or(Error::GitUnavailable)?;
    let mut command = Command::new(executable);
    for (key, _) in env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(key);
        }
    }
    hidden(&mut command)
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .args([
            "--no-pager",
            "--no-replace-objects",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.ignoreStat=false",
            "-c",
            "core.untrackedCache=false",
        ]);
    Ok(command)
}

fn run(mut command: Command, limit: u64) -> Result<(ExitStatus, Vec<u8>), Error> {
    let mut child = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| Error::GitUnavailable)?;
    let mut output = Vec::new();
    let read = child
        .stdout
        .take()
        .expect("piped stdout")
        .take(limit + 1)
        .read_to_end(&mut output);
    if read.is_err() || output.len() as u64 > limit {
        let _ = child.kill();
        let _ = child.wait();
        return Err(if read.is_err() {
            Error::GitFailed
        } else {
            Error::OutputLimit
        });
    }
    Ok((child.wait().map_err(|_| Error::GitFailed)?, output))
}

fn checked(command: Command, on_failure: Error) -> Result<Vec<u8>, Error> {
    let (status, output) = run(command, OUTPUT_LIMIT)?;
    if !status.success() {
        return Err(on_failure);
    }
    Ok(output)
}

fn git(root: &Path, args: &[&str], on_failure: Error) -> Result<Vec<u8>, Error> {
    let mut command = git_command(root)?;
    command.args(args);
    checked(command, on_failure)
}

fn line(root: &Path, args: &[&str], on_failure: Error) -> Result<String, Error> {
    let output = git(root, args, on_failure)?;
    let output = String::from_utf8(output).map_err(|_| on_failure)?;
    let value = output
        .strip_suffix("\r\n")
        .or_else(|| output.strip_suffix('\n'))
        .ok_or(on_failure)?;
    if value.is_empty() || value.contains(['\r', '\n', '\0']) {
        return Err(on_failure);
    }
    Ok(value.to_owned())
}

fn checkout_root(root: &Path) -> Result<PathBuf, Error> {
    let root = canonical_dir(root).map_err(|_| Error::InvalidRepository)?;
    let top = line(
        &root,
        &["rev-parse", "--show-toplevel"],
        Error::InvalidRepository,
    )?;
    if canonical_dir(Path::new(&top)).ok().as_ref() != Some(&root) {
        return Err(Error::InvalidRepository);
    }
    Ok(root)
}

fn git_dir(root: &Path, option: &str) -> Result<PathBuf, Error> {
    let value = line(
        root,
        &["rev-parse", "--path-format=absolute", option],
        Error::GitFailed,
    )?;
    canonical_dir(Path::new(&value)).map_err(|_| Error::GitFailed)
}

fn plain_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return false;
            }
        }
        metadata.is_dir() && !metadata.file_type().is_symlink()
    }) && canonical(path).is_ok_and(|resolved| resolved == path)
}

fn storage(data_dir: &Path, root: &Path, create: bool) -> Result<PathBuf, Error> {
    let base = canonical_dir(data_dir)
        .map_err(|_| Error::InvalidStorage)?
        .join("worktrees");
    if base.starts_with(root) || root.starts_with(&base) {
        return Err(Error::InvalidStorage);
    }
    if create {
        match fs::create_dir(&base) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(Error::InvalidStorage),
        }
    }
    if !plain_directory(&base) {
        return Err(Error::InvalidStorage);
    }
    Ok(base)
}

fn commit(root: &Path, reference: &str, on_failure: Error) -> Result<String, Error> {
    let revision = format!("{reference}^{{commit}}");
    let hash = line(
        root,
        &["rev-parse", "--verify", "--end-of-options", &revision],
        on_failure,
    )?;
    if !matches!(hash.len(), 40 | 64) || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(on_failure);
    }
    Ok(hash)
}

pub fn create(data_dir: &Path, repository_root: &Path, id: Uuid) -> Result<Registration, Error> {
    let repository = checkout_root(repository_root)?;
    let common_dir = git_dir(&repository, "--git-common-dir")?;
    let merge_ref = line(
        &repository,
        &["symbolic-ref", "--quiet", "HEAD"],
        Error::InvalidMergeRef,
    )?;
    if !merge_ref.starts_with("refs/heads/") || merge_ref.starts_with("refs/heads/omp-gui/") {
        return Err(Error::InvalidMergeRef);
    }
    let base_tip = commit(&repository, &merge_ref, Error::InvalidMergeRef)?;
    let base = storage(data_dir, &repository, true)?;
    if common_dir.starts_with(&base) {
        return Err(Error::InvalidStorage);
    }
    let path = base.join(id.to_string());
    match fs::symlink_metadata(&path) {
        Ok(_) => return Err(Error::DestinationExists),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(Error::InvalidStorage),
    }
    let mut command = git_command(&repository)?;
    command
        .args(["worktree", "add", "--no-track", "-b", &branch(id), "--"])
        .arg(&path)
        .arg(&base_tip);
    checked(command, Error::CreateFailed)?;
    Ok(Registration {
        id,
        repository,
        common_dir,
        path,
        merge_ref,
    })
}

pub fn preview_cleanup(
    data_dir: &Path,
    repository_root: &Path,
    registered: &Registration,
    is_open: bool,
) -> Result<CleanupPreview, Error> {
    if is_open {
        return Err(Error::Open);
    }
    let root = checkout_root(repository_root)?;
    if root != registered.repository || git_dir(&root, "--git-common-dir")? != registered.common_dir
    {
        return Err(Error::RegistrationMismatch);
    }
    let base = canonical_dir(data_dir)
        .map_err(|_| Error::InvalidStorage)?
        .join("worktrees");
    let path = &registered.path;
    if base.join(registered.id.to_string()) != *path || registered.common_dir.starts_with(&base) {
        return Err(Error::RegistrationMismatch);
    }
    storage(data_dir, &root, false)?;
    if !plain_directory(path)
        || checkout_root(path).ok().as_ref() != Some(path)
        || git_dir(path, "--git-common-dir")? != registered.common_dir
    {
        return Err(Error::RegistrationMismatch);
    }

    let expected_branch = format!("refs/heads/{}", registered.branch());
    let listing = git(
        &root,
        &["worktree", "list", "--porcelain", "-z"],
        Error::GitFailed,
    )?;
    let listing = std::str::from_utf8(&listing).map_err(|_| Error::GitFailed)?;
    let mut matching = listing.split("\0\0").filter(|entry| {
        entry
            .split('\0')
            .next()
            .and_then(|line| line.strip_prefix("worktree "))
            .is_some_and(|name| canonical_dir(Path::new(name)).ok().as_ref() == Some(path))
    });
    let entry = matching.next().ok_or(Error::RegistrationMismatch)?;
    if matching.next().is_some()
        || entry
            .split('\0')
            .any(|field| field == "prunable" || field.starts_with("prunable "))
    {
        return Err(Error::RegistrationMismatch);
    }
    let branch_field = format!("branch {expected_branch}");
    if !entry.split('\0').any(|field| field == branch_field)
        || line(
            path,
            &["symbolic-ref", "--quiet", "HEAD"],
            Error::RegistrationMismatch,
        )? != expected_branch
    {
        return Err(Error::RegistrationMismatch);
    }
    if entry
        .split('\0')
        .any(|field| field == "locked" || field.starts_with("locked "))
    {
        return Err(Error::Locked);
    }

    let admin = git_dir(path, "--absolute-git-dir")?;
    if admin.parent() != Some(registered.common_dir.join("worktrees").as_path()) {
        return Err(Error::RegistrationMismatch);
    }
    for operation in [
        "MERGE_HEAD",
        "REBASE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
        "BISECT_START",
        "index.lock",
    ] {
        match fs::symlink_metadata(admin.join(operation)) {
            Ok(_) => return Err(Error::InProgress),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(Error::GitFailed),
        }
    }
    let index = git(path, &["ls-files", "-v", "-z"], Error::GitFailed)?;
    if index
        .split(|byte| *byte == 0)
        .filter_map(|entry| entry.first())
        .any(|byte| *byte == b'S' || byte.is_ascii_lowercase())
        || !git(
            path,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--ignored",
                "--ignore-submodules=none",
            ],
            Error::GitFailed,
        )?
        .is_empty()
    {
        return Err(Error::Dirty);
    }

    let tip = commit(&root, &expected_branch, Error::RegistrationMismatch)?;
    if !registered.merge_ref.starts_with("refs/heads/")
        || registered.merge_ref.starts_with("refs/heads/omp-gui/")
    {
        return Err(Error::InvalidMergeRef);
    }
    let merge_tip = commit(&root, &registered.merge_ref, Error::InvalidMergeRef)?;
    let mut ancestor = git_command(&root)?;
    ancestor.args(["merge-base", "--is-ancestor", &tip, &merge_tip]);
    match run(ancestor, OUTPUT_LIMIT)?.0.code() {
        Some(0) => {}
        Some(1) => return Err(Error::Unmerged),
        _ => return Err(Error::GitFailed),
    }
    Ok(CleanupPreview {
        registration: registered.clone(),
        tip,
        merge_tip,
    })
}

pub fn cleanup(
    data_dir: &Path,
    repository_root: &Path,
    registered: &Registration,
    is_open: bool,
    confirmed: &CleanupPreview,
) -> Result<(), Error> {
    if &preview_cleanup(data_dir, repository_root, registered, is_open)? != confirmed {
        return Err(Error::PreviewChanged);
    }
    let mut command = git_command(&registered.repository)?;
    command
        .args(["worktree", "remove", "--"])
        .arg(&registered.path);
    checked(command, Error::RemoveFailed)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        dir: tempfile::TempDir,
        root: PathBuf,
        data: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("repo with spaces");
            let data = dir.path().join("app data");
            fs::create_dir(&root).unwrap();
            fs::create_dir(&data).unwrap();
            fixture_git(&root, &["init", "--initial-branch=main", "--template="]);
            fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
            fixture_git(&root, &["add", ".gitignore"]);
            fixture_git(&root, &["commit", "-m", "base"]);
            Self { dir, root, data }
        }

        fn create(&self) -> Registration {
            create(&self.data, &self.root, Uuid::new_v4()).unwrap()
        }

        fn preview(&self, record: &Registration, open: bool) -> Result<CleanupPreview, Error> {
            preview_cleanup(&self.data, &self.root, record, open)
        }
    }

    fn fixture_git(root: &Path, args: &[&str]) {
        let output = git_command(root)
            .unwrap()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", root.join("fixture-nonexistent-config"))
            .env("GIT_AUTHOR_NAME", "Worktree Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Worktree Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .args(["-c", "commit.gpgSign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn creates_deterministic_checkout_and_removes_only_after_confirmation() {
        let f = Fixture::new();
        let record = f.create();
        assert_eq!(
            record.path(),
            canonical_dir(&f.data)
                .unwrap()
                .join("worktrees")
                .join(record.id().to_string())
        );
        assert_eq!(record.branch(), format!("omp-gui/{}", record.id()));
        assert_eq!(
            create(&f.data, &f.root, record.id()),
            Err(Error::DestinationExists)
        );
        assert_eq!(f.preview(&record, true), Err(Error::Open));
        let preview = f.preview(&record, false).unwrap();
        assert!(record.path().exists());
        assert_eq!(
            cleanup(&f.data, &f.root, &record, true, &preview),
            Err(Error::Open)
        );
        cleanup(&f.data, &f.root, &record, false, &preview).unwrap();
        assert!(!record.path().exists());
        assert!(f.root.join(".gitignore").exists());
        fixture_git(
            &f.root,
            &[
                "show-ref",
                "--verify",
                &format!("refs/heads/{}", record.branch()),
            ],
        );
        assert_eq!(f.preview(&record, false), Err(Error::RegistrationMismatch));
    }

    #[test]
    fn blocks_dirty_ignored_unmerged_and_stale_cleanup() {
        let f = Fixture::new();
        let record = f.create();
        let preview = f.preview(&record, false).unwrap();
        fixture_git(&f.root, &["branch", "other"]);
        for file in [".gitignore", "ignored.txt", "untracked.txt"] {
            fs::write(record.path().join(file), "keep me").unwrap();
            assert_eq!(
                cleanup(&f.data, &f.root, &record, false, &preview),
                Err(Error::Dirty)
            );
            if file == ".gitignore" {
                fixture_git(record.path(), &["restore", "--", file]);
            } else {
                fs::remove_file(record.path().join(file)).unwrap();
            }
        }
        fixture_git(
            record.path(),
            &["commit", "--allow-empty", "-m", "worktree commit"],
        );
        assert_eq!(f.preview(&record, false), Err(Error::Unmerged));
        fixture_git(&f.root, &["merge", "--ff-only", &record.branch()]);
        fixture_git(&f.root, &["switch", "other"]);
        assert_eq!(
            cleanup(&f.data, &f.root, &record, false, &preview),
            Err(Error::PreviewChanged)
        );
        cleanup(
            &f.data,
            &f.root,
            &record,
            false,
            &f.preview(&record, false).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn rejects_wrong_root_data_and_worktree_branch() {
        let f = Fixture::new();
        let record = f.create();
        let wrong_data = f.dir.path().join("other app data");
        fs::create_dir(&wrong_data).unwrap();
        assert_eq!(
            preview_cleanup(&wrong_data, &f.root, &record, false),
            Err(Error::RegistrationMismatch)
        );
        let subdir = f.root.join("subdir");
        fs::create_dir(&subdir).unwrap();
        assert_eq!(
            create(&f.data, &subdir, Uuid::new_v4()),
            Err(Error::InvalidRepository)
        );
        let other = Fixture::new();
        assert_eq!(
            preview_cleanup(&f.data, &other.root, &record, false),
            Err(Error::RegistrationMismatch)
        );
        fixture_git(record.path(), &["switch", "--detach"]);
        assert_eq!(f.preview(&record, false), Err(Error::RegistrationMismatch));
    }

    #[test]
    fn blocks_locked_worktree_and_bounds_git_output() {
        let f = Fixture::new();
        let record = f.create();
        fixture_git(
            &f.root,
            &["worktree", "lock", record.path().to_str().unwrap()],
        );
        assert_eq!(f.preview(&record, false), Err(Error::Locked));
        let mut command = git_command(&f.root).unwrap();
        command.args(["rev-parse", "HEAD"]);
        assert_eq!(run(command, 3), Err(Error::OutputLimit));
    }

    #[test]
    fn blocks_hidden_index_changes_and_operations_in_progress() {
        let f = Fixture::new();
        let record = f.create();
        let admin = git_dir(record.path(), "--absolute-git-dir").unwrap();
        fs::write(admin.join("index.lock"), "").unwrap();
        assert_eq!(f.preview(&record, false), Err(Error::InProgress));
        fs::remove_file(admin.join("index.lock")).unwrap();

        fixture_git(
            record.path(),
            &["update-index", "--assume-unchanged", ".gitignore"],
        );
        fs::write(record.path().join(".gitignore"), "local edit").unwrap();
        assert_eq!(f.preview(&record, false), Err(Error::Dirty));
    }

    #[test]
    fn cleanup_preserves_a_replacement_directory() {
        let f = Fixture::new();
        let record = f.create();
        let preview = f.preview(&record, false).unwrap();
        let relocated = f.dir.path().join("relocated");
        fixture_git(
            &f.root,
            &[
                "worktree",
                "move",
                record.path().to_str().unwrap(),
                relocated.to_str().unwrap(),
            ],
        );
        fs::create_dir(record.path()).unwrap();
        let marker = record.path().join("keep.txt");
        fs::write(&marker, "keep me").unwrap();
        assert_eq!(
            cleanup(&f.data, &f.root, &record, false, &preview),
            Err(Error::RegistrationMismatch)
        );
        assert_eq!(fs::read_to_string(marker).unwrap(), "keep me");
        assert!(relocated.join(".git").is_file());
    }
}
