use crate::{
    workspace::{canonical, canonical_dir, hidden},
    wsl::{WslTarget, WslUser},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env, fmt, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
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
    #[serde(default = "windows_environment")]
    environment: String,
    #[serde(default)]
    linux_uid: Option<u32>,
}

fn windows_environment() -> String {
    "windows".into()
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

    pub fn environment(&self) -> &str {
        &self.environment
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
    TimedOut,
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
            Self::TimedOut => "The WSL worktree command timed out. Inspect the checkout before retrying.",
        })
    }
}

impl std::error::Error for Error {}

fn branch(id: Uuid) -> String {
    format!("omp-gui/{id}")
}

#[derive(Clone, Copy)]
pub enum Backend<'a> {
    Windows,
    Wsl(&'a str),
}

impl<'a> Backend<'a> {
    pub fn for_environment(environment: &'a str) -> Result<Self, Error> {
        if environment == "windows" {
            Ok(Self::Windows)
        } else {
            environment
                .strip_prefix("wsl:")
                .map(Self::Wsl)
                .ok_or(Error::InvalidRepository)
        }
    }

    fn environment(self) -> String {
        match self {
            Self::Windows => windows_environment(),
            Self::Wsl(distro) => format!("wsl:{distro}"),
        }
    }

    fn target(self, root: &Path) -> Result<WslTarget, Error> {
        let Self::Wsl(distro) = self else {
            return Err(Error::InvalidRepository);
        };
        WslTarget::new(
            distro,
            root.to_str().ok_or(Error::InvalidRepository)?,
            WslUser::Default,
        )
        .map_err(|_| Error::InvalidRepository)
    }

    fn shell(self, root: &Path, script: &str) -> Result<Command, Error> {
        let mut command = self
            .target(root)?
            .command("/bin/sh")
            .map_err(|_| Error::GitUnavailable)?;
        command.args(["-c", script, "omp-gui-worktrees"]);
        Ok(command)
    }

    fn join(self, root: &Path, component: &str) -> PathBuf {
        match self {
            Self::Windows => root.join(component),
            Self::Wsl(_) => PathBuf::from(format!(
                "{}/{component}",
                root.to_string_lossy().trim_end_matches('/')
            )),
        }
    }

    pub fn contains(self, root: &Path, path: &Path) -> bool {
        match self {
            Self::Windows => path.starts_with(root),
            Self::Wsl(_) => match (root.to_str(), path.to_str()) {
                (Some(root), Some(path)) => {
                    path == root
                        || path
                            .strip_prefix(root.trim_end_matches('/'))
                            .is_some_and(|rest| rest.starts_with('/'))
                }
                _ => false,
            },
        }
    }

    fn directory(self, path: &Path, error: Error) -> Result<PathBuf, Error> {
        match self {
            Self::Windows => canonical_dir(path).map_err(|_| error),
            Self::Wsl(_) => self
                .target(path)?
                .real_directory()
                .map(PathBuf::from)
                .map_err(|failure| {
                    if failure.kind() == io::ErrorKind::TimedOut {
                        Error::TimedOut
                    } else {
                        error
                    }
                }),
        }
    }

    fn same(self, left: &Path, right: &Path) -> bool {
        match self {
            Self::Windows => left == right,
            Self::Wsl(_) => left.as_os_str() == right.as_os_str(),
        }
    }

    fn run(self, command: Command, limit: u64) -> Result<(ExitStatus, Vec<u8>), Error> {
        let timeout = matches!(self, Self::Wsl(_)).then_some(Duration::from_secs(60));
        run_with_timeout(command, limit, timeout)
    }

    fn checked(self, command: Command, on_failure: Error) -> Result<Vec<u8>, Error> {
        let (status, output) = self.run(command, OUTPUT_LIMIT)?;
        if !status.success() {
            return Err(on_failure);
        }
        Ok(output)
    }
}

fn git_command(backend: Backend<'_>, root: &Path, uid: Option<u32>) -> Result<Command, Error> {
    let mut command = match backend {
        Backend::Windows => windows_git(root)?,
        Backend::Wsl(_) => {
            let mut command = backend.shell(root, r#"
                if [ "$1" != "-" ] && [ "$(id -u)" != "$1" ]; then exit 2; fi
                shift
                exec /usr/bin/env -i HOME="$HOME" PATH="$PATH" XDG_CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}" LC_ALL=C GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0 GIT_NO_LAZY_FETCH=1 GIT_ALLOW_PROTOCOL= git "$@"
            "#)?;
            command.arg(uid.map_or_else(|| "-".into(), |uid| uid.to_string()));
            command
        }
    };
    command.args([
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

fn windows_git(root: &Path) -> Result<Command, Error> {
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
        .env("GIT_ALLOW_PROTOCOL", "");
    Ok(command)
}

fn run_with_timeout(
    mut command: Command,
    limit: u64,
    timeout: Option<Duration>,
) -> Result<(ExitStatus, Vec<u8>), Error> {
    let mut child = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| Error::GitUnavailable)?;
    let stdout = child.stdout.take().expect("piped stdout").take(limit + 1);
    let read = move || {
        let mut stdout = stdout;
        let mut output = Vec::new();
        stdout
            .read_to_end(&mut output)
            .map_err(|_| Error::GitFailed)?;
        if output.len() as u64 > limit {
            return Err(Error::OutputLimit);
        }
        Ok(output)
    };
    let result = if let Some(timeout) = timeout {
        let deadline = Instant::now() + timeout;
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let _ = send.send(read());
        });
        match receive.recv_timeout(timeout) {
            Ok(Ok(output)) => loop {
                match child.try_wait().map_err(|_| Error::GitFailed) {
                    Ok(Some(status)) => break Ok((status, output)),
                    Ok(None) if Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(25))
                    }
                    Ok(None) => break Err(Error::TimedOut),
                    Err(error) => break Err(error),
                }
            },
            Ok(Err(error)) => Err(error),
            Err(_) => Err(Error::TimedOut),
        }
    } else {
        read().and_then(|output| {
            child
                .wait()
                .map(|status| (status, output))
                .map_err(|_| Error::GitFailed)
        })
    };
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn git(
    backend: Backend<'_>,
    root: &Path,
    args: &[&str],
    on_failure: Error,
) -> Result<Vec<u8>, Error> {
    let mut command = git_command(backend, root, None)?;
    command.args(args);
    backend.checked(command, on_failure)
}

fn line(
    backend: Backend<'_>,
    root: &Path,
    args: &[&str],
    on_failure: Error,
) -> Result<String, Error> {
    let output = git(backend, root, args, on_failure)?;
    output_line(&output, on_failure).map(str::to_owned)
}

fn output_line(output: &[u8], on_failure: Error) -> Result<&str, Error> {
    let output = std::str::from_utf8(output).map_err(|_| on_failure)?;
    let value = output
        .strip_suffix("\r\n")
        .or_else(|| output.strip_suffix('\n'))
        .ok_or(on_failure)?;
    if value.is_empty() || value.contains(['\r', '\n', '\0']) {
        return Err(on_failure);
    }
    Ok(value)
}

fn checkout_root(backend: Backend<'_>, requested: &Path) -> Result<PathBuf, Error> {
    let root = backend.directory(requested, Error::InvalidRepository)?;
    if matches!(backend, Backend::Wsl(_)) && !backend.same(&root, requested) {
        return Err(Error::InvalidRepository);
    }
    let top = line(
        backend,
        &root,
        &["rev-parse", "--show-toplevel"],
        Error::InvalidRepository,
    )?;
    if !backend.same(
        &backend.directory(Path::new(&top), Error::InvalidRepository)?,
        &root,
    ) {
        return Err(Error::InvalidRepository);
    }
    Ok(root)
}

fn git_dir(backend: Backend<'_>, root: &Path, option: &str) -> Result<PathBuf, Error> {
    let value = line(
        backend,
        root,
        &["rev-parse", "--path-format=absolute", option],
        Error::GitFailed,
    )?;
    backend.directory(Path::new(&value), Error::GitFailed)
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

fn storage_location(
    backend: Backend<'_>,
    data_dir: &Path,
) -> Result<(PathBuf, Option<u32>), Error> {
    let data = canonical_dir(data_dir).map_err(|_| Error::InvalidStorage)?;
    if let Backend::Windows = backend {
        return Ok((data.join("worktrees"), None));
    }
    let command = backend.shell(
        Path::new("/"),
        r#"
        set -eu
        case "$HOME" in /*) ;; *) exit 1 ;; esac
        uid=$(id -u)
        cd -P "$HOME"
        printf '%s\n' "$uid"
        pwd -P
    "#,
    )?;
    let output = backend.checked(command, Error::InvalidStorage)?;
    let (uid, home) = std::str::from_utf8(&output)
        .map_err(|_| Error::InvalidStorage)?
        .split_once('\n')
        .ok_or(Error::InvalidStorage)?;
    let uid = uid.parse().map_err(|_| Error::InvalidStorage)?;
    let home = Path::new(output_line(home.as_bytes(), Error::InvalidStorage)?);
    backend.target(home).map_err(|_| Error::InvalidStorage)?;
    let namespace = format!("{:x}", Sha256::digest(data.as_os_str().as_encoded_bytes()));
    let parent = backend.join(home, ".omp-gui-worktrees");
    Ok((backend.join(&parent, &namespace), Some(uid)))
}

fn verify_storage(
    backend: Backend<'_>,
    base: &Path,
    root: &Path,
    uid: Option<u32>,
    create: bool,
) -> Result<(), Error> {
    if backend.contains(root, base) || backend.contains(base, root) {
        return Err(Error::InvalidStorage);
    }
    if let Some(uid) = uid {
        let mut command = backend.shell(
            Path::new("/"),
            r#"
            set -eu
            [ "$(id -u)" = "$2" ] || exit 1
            for dir in "${1%/*}" "$1"; do
                if [ "$3" = create ] && [ ! -e "$dir" ] && [ ! -L "$dir" ]; then
                    (umask 077; mkdir -- "$dir")
                fi
                [ ! -L "$dir" ] && [ -d "$dir" ] || exit 1
                [ "$(stat -c '%u:%a' -- "$dir")" = "$2:700" ] || exit 1
                [ "$(cd -P "$dir" && pwd -P)" = "$dir" ] || exit 1
            done
        "#,
        )?;
        command
            .arg(base)
            .arg(uid.to_string())
            .arg(if create { "create" } else { "verify" });
        backend.checked(command, Error::InvalidStorage)?;
        return Ok(());
    }
    if create {
        match fs::create_dir(base) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(Error::InvalidStorage),
        }
    }
    if !plain_directory(base) {
        return Err(Error::InvalidStorage);
    }
    Ok(())
}

fn commit(
    backend: Backend<'_>,
    root: &Path,
    reference: &str,
    on_failure: Error,
) -> Result<String, Error> {
    let revision = format!("{reference}^{{commit}}");
    let hash = line(
        backend,
        root,
        &["rev-parse", "--verify", "--end-of-options", &revision],
        on_failure,
    )?;
    if !matches!(hash.len(), 40 | 64) || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(on_failure);
    }
    Ok(hash)
}

pub fn create(
    backend: Backend<'_>,
    data_dir: &Path,
    repository_root: &Path,
    id: Uuid,
) -> Result<Registration, Error> {
    let repository = checkout_root(backend, repository_root)?;
    let common_dir = git_dir(backend, &repository, "--git-common-dir")?;
    let merge_ref = line(
        backend,
        &repository,
        &["symbolic-ref", "--quiet", "HEAD"],
        Error::InvalidMergeRef,
    )?;
    if !merge_ref.starts_with("refs/heads/") || merge_ref.starts_with("refs/heads/omp-gui/") {
        return Err(Error::InvalidMergeRef);
    }
    let base_tip = commit(backend, &repository, &merge_ref, Error::InvalidMergeRef)?;
    let (base, linux_uid) = storage_location(backend, data_dir)?;
    if backend.contains(&base, &common_dir) || backend.contains(&common_dir, &base) {
        return Err(Error::InvalidStorage);
    }
    verify_storage(backend, &base, &repository, linux_uid, true)?;
    let path = backend.join(&base, &id.to_string());
    if let Backend::Wsl(_) = backend {
        let mut command = backend.shell(&base, r#"[ -e "$1" ] || [ -L "$1" ]"#)?;
        command.arg(&path);
        match backend.run(command, OUTPUT_LIMIT)?.0.code() {
            Some(0) => return Err(Error::DestinationExists),
            Some(1) => {}
            _ => return Err(Error::InvalidStorage),
        }
    } else {
        match fs::symlink_metadata(&path) {
            Ok(_) => return Err(Error::DestinationExists),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(Error::InvalidStorage),
        }
    }
    let mut command = git_command(backend, &repository, linux_uid)?;
    command
        .args(["worktree", "add", "--no-track", "-b", &branch(id), "--"])
        .arg(&path)
        .arg(&base_tip);
    backend.checked(command, Error::CreateFailed)?;
    Ok(Registration {
        id,
        repository,
        common_dir,
        path,
        merge_ref,
        environment: backend.environment(),
        linux_uid,
    })
}

pub fn preview_cleanup(
    backend: Backend<'_>,
    data_dir: &Path,
    repository_root: &Path,
    registered: &Registration,
    is_open: bool,
) -> Result<CleanupPreview, Error> {
    if is_open {
        return Err(Error::Open);
    }
    if backend.environment() != registered.environment {
        return Err(Error::RegistrationMismatch);
    }
    let root = checkout_root(backend, repository_root)?;
    if !backend.same(&root, &registered.repository)
        || !backend.same(
            &git_dir(backend, &root, "--git-common-dir")?,
            &registered.common_dir,
        )
    {
        return Err(Error::RegistrationMismatch);
    }
    let (base, linux_uid) = storage_location(backend, data_dir)?;
    let path = &registered.path;
    if linux_uid != registered.linux_uid
        || !backend.same(&backend.join(&base, &registered.id.to_string()), path)
        || backend.contains(&base, &registered.common_dir)
        || backend.contains(&registered.common_dir, &base)
    {
        return Err(Error::RegistrationMismatch);
    }
    verify_storage(backend, &base, &root, linux_uid, false)?;
    if matches!(backend, Backend::Windows) && !plain_directory(path) {
        return Err(Error::RegistrationMismatch);
    }
    let physical_checkout = checkout_root(backend, path).map_err(|error| {
        if error == Error::TimedOut {
            error
        } else {
            Error::RegistrationMismatch
        }
    })?;
    if !backend.same(&physical_checkout, path)
        || !backend.same(
            &git_dir(backend, path, "--git-common-dir")?,
            &registered.common_dir,
        )
    {
        return Err(Error::RegistrationMismatch);
    }

    let expected_branch = format!("refs/heads/{}", registered.branch());
    let listing = git(
        backend,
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
            .is_some_and(|name| match backend {
                Backend::Windows => canonical_dir(Path::new(name)).ok().as_ref() == Some(path),
                Backend::Wsl(_) => backend.same(Path::new(name), path),
            })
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
            backend,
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

    let admin = git_dir(backend, path, "--absolute-git-dir")?;
    let admin_parent = match backend {
        Backend::Windows => admin.parent(),
        Backend::Wsl(_) => admin
            .to_str()
            .and_then(|path| path.rsplit_once('/').map(|(parent, _)| Path::new(parent))),
    };
    if !admin_parent.is_some_and(|parent| {
        backend.same(parent, &backend.join(&registered.common_dir, "worktrees"))
    }) {
        return Err(Error::RegistrationMismatch);
    }
    let operations = [
        "MERGE_HEAD",
        "REBASE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
        "BISECT_START",
        "index.lock",
    ];
    if let Backend::Wsl(_) = backend {
        let mut command = backend.shell(
            &admin,
            r#"
            [ -r . ] && [ -x . ] || exit 2
            for marker in "$@"; do
                if [ -e "$marker" ] || [ -L "$marker" ]; then exit 3; fi
            done
        "#,
        )?;
        command.args(operations);
        match backend.run(command, OUTPUT_LIMIT)?.0.code() {
            Some(0) => {}
            Some(3) => return Err(Error::InProgress),
            _ => return Err(Error::GitFailed),
        }
    } else {
        for operation in operations {
            match fs::symlink_metadata(admin.join(operation)) {
                Ok(_) => return Err(Error::InProgress),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => return Err(Error::GitFailed),
            }
        }
    }
    let index = git(backend, path, &["ls-files", "-v", "-z"], Error::GitFailed)?;
    if index
        .split(|byte| *byte == 0)
        .filter_map(|entry| entry.first())
        .any(|byte| *byte == b'S' || byte.is_ascii_lowercase())
        || !git(
            backend,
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

    let tip = commit(
        backend,
        &root,
        &expected_branch,
        Error::RegistrationMismatch,
    )?;
    if !registered.merge_ref.starts_with("refs/heads/")
        || registered.merge_ref.starts_with("refs/heads/omp-gui/")
    {
        return Err(Error::InvalidMergeRef);
    }
    let merge_tip = commit(
        backend,
        &root,
        &registered.merge_ref,
        Error::InvalidMergeRef,
    )?;
    let mut ancestor = git_command(backend, &root, linux_uid)?;
    ancestor.args(["merge-base", "--is-ancestor", &tip, &merge_tip]);
    match backend.run(ancestor, OUTPUT_LIMIT)?.0.code() {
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
    backend: Backend<'_>,
    data_dir: &Path,
    repository_root: &Path,
    registered: &Registration,
    is_open: bool,
    confirmed: &CleanupPreview,
) -> Result<(), Error> {
    if &preview_cleanup(backend, data_dir, repository_root, registered, is_open)? != confirmed {
        return Err(Error::PreviewChanged);
    }
    let mut command = git_command(backend, &registered.repository, registered.linux_uid)?;
    command
        .args(["worktree", "remove", "--"])
        .arg(&registered.path);
    backend.checked(command, Error::RemoveFailed)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const NATIVE: Backend<'_> = Backend::Windows;

    #[test]
    fn legacy_registration_stays_native() {
        let registration: Registration = serde_json::from_value(serde_json::json!({
            "id": Uuid::nil(),
            "repository": "C:/source",
            "common_dir": "C:/source/.git",
            "path": "C:/app/worktrees/00000000-0000-0000-0000-000000000000",
            "merge_ref": "refs/heads/main"
        }))
        .unwrap();
        assert_eq!(registration.environment(), "windows");
        assert_eq!(registration.linux_uid, None);
    }

    #[test]
    fn linux_paths_use_linux_components_on_a_windows_host() {
        let target = Backend::Wsl("Fixture distro");
        let path = Path::new("/home/dev/repo \\named");
        assert_eq!(
            target.join(path, "child").as_os_str(),
            "/home/dev/repo \\named/child"
        );
        assert!(target.contains(path, Path::new("/home/dev/repo \\named/child")));
        assert!(!target.contains(path, Path::new("/home/dev/repo \\named-sibling")));
        assert!(!target.contains(path, Path::new("/home/dev/repo /named/child")));
    }

    #[cfg(windows)]
    #[test]
    fn linux_git_keeps_distribution_path_and_mutation_arguments_separate() {
        let source = "/home/dev/repo & quote'";
        let destination = "/home/dev/worktree $()";
        let backend = Backend::Wsl("Fixture distro");
        let mut command = git_command(backend, Path::new(source), Some(1001)).unwrap();
        command.args(["worktree", "remove", "--", destination]);
        let arguments: Vec<_> = command.get_args().collect();
        assert_eq!(&arguments[..2], ["--distribution", "Fixture distro"]);
        assert!(!arguments.iter().any(|value| *value == "--user"));
        assert!(arguments.contains(&std::ffi::OsStr::new(source)));
        let launcher = arguments
            .iter()
            .position(|value| *value == "omp-gui-worktrees")
            .unwrap();
        assert_eq!(arguments[launcher + 1], "1001");
        assert_eq!(
            &arguments[arguments.len() - 4..],
            ["worktree", "remove", "--", destination]
        );
    }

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
            create(NATIVE, &self.data, &self.root, Uuid::new_v4()).unwrap()
        }

        fn preview(&self, record: &Registration, open: bool) -> Result<CleanupPreview, Error> {
            preview_cleanup(NATIVE, &self.data, &self.root, record, open)
        }
    }

    fn fixture_git(root: &Path, args: &[&str]) {
        let output = git_command(NATIVE, root, None)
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
            create(NATIVE, &f.data, &f.root, record.id()),
            Err(Error::DestinationExists)
        );
        assert_eq!(f.preview(&record, true), Err(Error::Open));
        let preview = f.preview(&record, false).unwrap();
        assert!(record.path().exists());
        assert_eq!(
            cleanup(NATIVE, &f.data, &f.root, &record, true, &preview),
            Err(Error::Open)
        );
        cleanup(NATIVE, &f.data, &f.root, &record, false, &preview).unwrap();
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
                cleanup(NATIVE, &f.data, &f.root, &record, false, &preview),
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
            cleanup(NATIVE, &f.data, &f.root, &record, false, &preview),
            Err(Error::PreviewChanged)
        );
        cleanup(
            NATIVE,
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
        assert_eq!(
            preview_cleanup(
                Backend::Wsl("Another distro"),
                &f.data,
                &f.root,
                &record,
                false
            ),
            Err(Error::RegistrationMismatch)
        );
        let wrong_data = f.dir.path().join("other app data");
        fs::create_dir(&wrong_data).unwrap();
        assert_eq!(
            preview_cleanup(NATIVE, &wrong_data, &f.root, &record, false),
            Err(Error::RegistrationMismatch)
        );
        let subdir = f.root.join("subdir");
        fs::create_dir(&subdir).unwrap();
        assert_eq!(
            create(NATIVE, &f.data, &subdir, Uuid::new_v4()),
            Err(Error::InvalidRepository)
        );
        let other = Fixture::new();
        assert_eq!(
            preview_cleanup(NATIVE, &f.data, &other.root, &record, false),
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
        let mut command = git_command(NATIVE, &f.root, None).unwrap();
        command.args(["rev-parse", "HEAD"]);
        assert_eq!(NATIVE.run(command, 3), Err(Error::OutputLimit));
    }

    #[test]
    fn blocks_hidden_index_changes_and_operations_in_progress() {
        let f = Fixture::new();
        let record = f.create();
        let admin = git_dir(NATIVE, record.path(), "--absolute-git-dir").unwrap();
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
            cleanup(NATIVE, &f.data, &f.root, &record, false, &preview),
            Err(Error::RegistrationMismatch)
        );
        assert_eq!(fs::read_to_string(marker).unwrap(), "keep me");
        assert!(relocated.join(".git").is_file());
    }
}
