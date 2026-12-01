use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

const PREVIEW_BYTES: u64 = 512 * 1024;
const PATCH_BYTES: u64 = 1024 * 1024;
static REVIEW_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Serialize)]
pub struct Root {
    pub id: String,
    pub path: PathBuf,
    pub environment: String,
}

impl Root {
    pub fn wsl(&self) -> io::Result<Option<crate::wsl::WslTarget>> {
        self.environment
            .strip_prefix("wsl:")
            .map(|distribution| {
                crate::wsl::WslTarget::new(
                    distribution,
                    &self.path.to_string_lossy(),
                    crate::wsl::WslUser::Default,
                )
            })
            .transpose()
    }

    pub fn visible_path(&self) -> io::Result<PathBuf> {
        self.wsl()?
            .map_or_else(|| Ok(self.path.clone()), |target| target.unc_path())
    }
}

#[derive(Serialize)]
pub struct FileEntry {
    name: String,
    path: String,
    directory: bool,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum Files {
    Directory {
        entries: Vec<FileEntry>,
    },
    Text {
        path: String,
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        omp_mention: Option<String>,
    },
}

#[derive(Serialize)]
pub struct Review {
    branch: String,
    status: String,
    diff: String,
    staged: String,
    token: String,
    files: Vec<FileStatus>,
    truncated: bool,
}

#[derive(Serialize)]
pub struct FileStatus {
    path: String,
    old_path: Option<String>,
    index: char,
    worktree: char,
    binary: bool,
}

#[derive(Serialize)]
pub struct FileReview {
    file: FileStatus,
    token: String,
    diff: String,
    staged: String,
    hunks: Vec<Hunk>,
    truncated: bool,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Side {
    Index,
    Worktree,
}

#[derive(Serialize)]
struct Hunk {
    id: String,
    side: Side,
    header: String,
    #[serde(skip)]
    range: std::ops::Range<usize>,
}

#[derive(Serialize)]
pub struct Search {
    matches: Vec<SearchMatch>,
    truncated: bool,
}

#[derive(Serialize)]
struct SearchMatch {
    path: String,
    line: usize,
    text: String,
}

pub fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

pub fn canonical_dir(path: &Path) -> io::Result<PathBuf> {
    if !path.is_absolute() || !path.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose an existing absolute directory",
        ));
    }
    canonical(path)
}

pub fn canonical(path: &Path) -> io::Result<PathBuf> {
    Ok(display_path(path.canonicalize()?))
}

fn display_path(resolved: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let name = resolved.to_string_lossy();
        if let Some(drive) = name.strip_prefix(r"\\?\") {
            if drive.as_bytes().get(1) == Some(&b':') {
                return PathBuf::from(drive);
            }
            if let Some(unc) = drive.strip_prefix(r"UNC\") {
                return PathBuf::from(format!(r"\\{unc}"));
            }
        }
    }
    resolved
}

fn selected_base(root: &Root) -> io::Result<PathBuf> {
    let visible = root.visible_path()?;
    let base = canonical_dir(&visible)?;
    let is_registered = if let Some(target) = root.wsl()? {
        Path::new(&target.real_directory()?) == root.path
    } else {
        base == root.path
    };
    if !is_registered {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The selected root now resolves to another directory",
        ));
    }
    Ok(base)
}

pub fn under_root(root: &Path, relative: &str) -> io::Result<PathBuf> {
    let relative_path = Path::new(relative);
    if relative_path
        .components()
        .any(|part| !matches!(part, Component::Normal(name) if !name.eq_ignore_ascii_case(".git")))
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Path must be relative to the selected root",
        ));
    }
    // Never follow junctions or symlinks outside the explicit target.
    let base = canonical_dir(root)?;
    let candidate = canonical(&base.join(relative_path))?;
    check_containment(&base, &candidate)?;
    Ok(candidate)
}

fn check_containment(base: &Path, candidate: &Path) -> io::Result<()> {
    if candidate.strip_prefix(base).is_ok_and(|relative| {
        relative.components().all(
            |part| matches!(part, Component::Normal(name) if !name.eq_ignore_ascii_case(".git")),
        )
    }) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Path escapes the selected root or enters Git metadata",
        ))
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn link_or_reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0 || metadata.is_symlink()
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

fn legal_component(name: &str) -> bool {
    if name.is_empty() || matches!(name, "." | "..") || name.eq_ignore_ascii_case(".git") {
        return false;
    }
    if cfg!(windows) {
        if name.ends_with([' ', '.'])
            || name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
            || name.chars().any(char::is_control)
        {
            return false;
        }
        let stem = name
            .split('.')
            .next()
            .unwrap()
            .trim_end()
            .to_ascii_uppercase();
        if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || stem
                .strip_prefix("COM")
                .or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|suffix| {
                    matches!(
                        suffix,
                        "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
        {
            return false;
        }
    }
    !name.contains('\0')
}

// Walk each component before opening it so aliases into metadata and through links never enter
// the traversal. A missing suffix is allowed for deleted Git paths.
fn checked_path(base: &Path, path: &str) -> io::Result<(PathBuf, Option<fs::Metadata>)> {
    let mut candidate = base.to_owned();
    let mut metadata = Some(fs::symlink_metadata(base)?);
    for name in path.split('/').filter(|_| !path.is_empty()) {
        if !legal_component(name) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Path must be relative to the selected root",
            ));
        }
        candidate.push(name);
        metadata = match fs::symlink_metadata(&candidate) {
            Ok(info) if !link_or_reparse(&info) => {
                check_containment(base, &canonical(&candidate)?)?;
                Some(info)
            }
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Links and junctions are excluded",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
    }
    Ok((candidate, metadata))
}

pub(crate) fn open_checked(base: &Path, path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, GetFinalPathNameByHandleW,
        };
        let file = options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let info = file.metadata()?;
        if !info.is_file() || link_or_reparse(&info) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Choose a local regular file inside the selected root",
            ));
        }
        let mut final_name = vec![0; 32768];
        // The handle stays open, and the writable buffer has the stated capacity.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle().cast(),
                final_name.as_mut_ptr(),
                final_name.len() as u32,
                0,
            )
        } as usize;
        if length == 0 || length >= final_name.len() {
            return Err(io::Error::other("Could not verify the opened file path"));
        }
        let final_path = PathBuf::from(std::ffi::OsString::from_wide(&final_name[..length]));
        check_containment(base, &display_path(final_path))?;
        Ok(file)
    }
    #[cfg(not(windows))]
    {
        check_containment(base, &canonical(path)?)?;
        options.open(path)
    }
}

pub fn files(root: &Path, relative: &str) -> io::Result<Files> {
    let relative_path = Path::new(relative);
    let candidate = under_root(root, relative)?;
    if candidate.is_dir() {
        let mut entries = Vec::new();
        for entry in fs::read_dir(candidate)?.take(2000) {
            let entry = entry?;
            let kind = entry.file_type()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".git" || !kind.is_dir() && !kind.is_file() {
                continue;
            }
            entries.push(FileEntry {
                path: relative_path.join(&name).to_string_lossy().into_owned(),
                name,
                directory: kind.is_dir(),
            });
        }
        entries.sort_by(|a, b| {
            (!a.directory, a.name.to_lowercase()).cmp(&(!b.directory, b.name.to_lowercase()))
        });
        return Ok(Files::Directory { entries });
    }
    let mut bytes = Vec::new();
    if !candidate.is_file() {
        return Err(invalid("Choose a regular file"));
    }
    File::open(candidate)?
        .take(PREVIEW_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > PREVIEW_BYTES || bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Preview supports text files up to 512 KiB",
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Preview requires UTF-8 text"))?;
    Ok(Files::Text {
        path: relative.into(),
        text,
        omp_mention: None,
    })
}

pub fn search(root: &Root, relative: &str, query: &str) -> io::Result<Search> {
    const ENTRIES: usize = 10_000;
    const DEPTH: usize = 32;
    const MATCHES: usize = 200;
    const BYTES: u64 = 16 * 1024 * 1024;
    if query.is_empty() || query.len() > 256 || query.contains(['\0', '\n', '\r']) {
        return Err(invalid("Search needs a single line of 1–256 UTF-8 bytes"));
    }
    let relative = normalized_relative(root, relative);
    if relative.len() > 1024 || relative.split('/').count() > DEPTH {
        return Err(invalid("Search path exceeds the path limit"));
    }
    let base = selected_base(root)?;
    let (directory, metadata) = checked_path(&base, &relative)?;
    if !metadata
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Search directory was not found"))?
        .is_dir()
    {
        return Err(invalid("Choose a directory to search"));
    }
    let depth = if relative.is_empty() {
        0
    } else {
        relative.split('/').count()
    };
    let mut directories = vec![(directory, relative, depth)];
    let mut matches = Vec::new();
    let mut truncated = false;
    let mut entries = 0;
    let mut available = BYTES;
    let deadline = Instant::now() + Duration::from_secs(5);
    'walk: while let Some((directory, parent, depth)) = directories.pop() {
        if Instant::now() >= deadline {
            truncated = true;
            break;
        }
        if !fs::symlink_metadata(&directory).is_ok_and(|info| !link_or_reparse(&info))
            || canonical(&directory)
                .and_then(|path| check_containment(&base, &path))
                .is_err()
        {
            truncated = true;
            continue;
        }
        let Ok(children) = fs::read_dir(directory) else {
            truncated = true;
            continue;
        };
        for child in children {
            if entries == ENTRIES || Instant::now() >= deadline {
                truncated = true;
                break 'walk;
            }
            entries += 1;
            let Ok(child) = child else {
                truncated = true;
                continue;
            };
            let name = child.file_name();
            let Some(name) = name.to_str().filter(|name| legal_component(name)) else {
                continue;
            };
            let path = if parent.is_empty() {
                name.into()
            } else {
                format!("{parent}/{name}")
            };
            if path.len() > 1024 || depth == DEPTH {
                truncated = true;
                continue;
            }
            let file = child.path();
            let Ok(info) = fs::symlink_metadata(&file) else {
                truncated = true;
                continue;
            };
            if link_or_reparse(&info) {
                continue;
            }
            if info.is_dir() {
                directories.push((file, path, depth + 1));
                continue;
            }
            if !info.is_file() || info.len() > PREVIEW_BYTES {
                continue;
            }
            if info.len() >= available {
                truncated = true;
                break 'walk;
            }
            // Reopen through the validated path and charge the actual read against the budget.
            let mut bytes = Vec::new();
            let limit = available.min(PREVIEW_BYTES + 1);
            let read = open_checked(&base, &file)
                .and_then(|file| file.take(limit).read_to_end(&mut bytes));
            available -= bytes.len() as u64;
            if read.is_err() {
                truncated = true;
                continue;
            }
            if available == 0 {
                truncated = true;
                break 'walk;
            }
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            if bytes.len() as u64 > PREVIEW_BYTES || bytes.contains(&0) {
                continue;
            }
            for (line, text) in text.lines().enumerate() {
                if let Some(position) = text.find(query) {
                    if matches.len() == MATCHES {
                        truncated = true;
                        break 'walk;
                    }
                    let start = text[..position]
                        .char_indices()
                        .rev()
                        .nth(79)
                        .map_or(0, |(index, _)| index);
                    let snippet = text[start..].chars().take(512).collect();
                    matches.push(SearchMatch {
                        path: path.clone(),
                        line: line + 1,
                        text: snippet,
                    });
                }
            }
        }
    }
    matches.sort_unstable_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    Ok(Search { matches, truncated })
}

fn normalized_relative(root: &Root, path: &str) -> String {
    if cfg!(windows) && root.environment == "windows" {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    }
}

fn git_bytes(root: &Root, args: &[&str], limit: u64, input: Option<&[u8]>) -> io::Result<Vec<u8>> {
    let mut command = if let Some(target) = root.wsl()? {
        target.git_command()?
    } else {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let exe = std::env::split_paths(&path)
            .filter(|part| part.is_absolute())
            .map(|part| part.join(if cfg!(windows) { "git.exe" } else { "git" }))
            .find(|path| path.is_file())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "Git executable was not found")
            })?;
        let mut command = Command::new(exe);
        command.current_dir(&root.path);
        command.args([
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=false",
        ]);
        command
    };
    let mut child = hidden(&mut command)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_EXTERNAL_DIFF")
        .env_remove("GIT_DIFF_OPTS")
        .env_remove("GIT_PREFIX")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .arg("--literal-pathspecs")
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    if let Some(input) = input {
        // Apply writes diagnostics to stderr and has no stdout in this mode.
        if let Err(error) = child.stdin.take().expect("piped stdin").write_all(input) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    }
    let mut output = Vec::new();
    if let Err(error) = child
        .stdout
        .take()
        .expect("piped stdout")
        .take(limit + 1)
        .read_to_end(&mut output)
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    if output.len() as u64 > limit {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Git output exceeded the review limit",
        ));
    }
    let status = child.wait()?;
    if !(status.success() || status.code() == Some(1) && args.contains(&"--no-index")) {
        return Err(io::Error::other(
            "Git rejected the operation in the selected checkout",
        ));
    }
    Ok(output)
}

fn git(root: &Root, args: &[&str], limit: u64) -> io::Result<String> {
    Ok(String::from_utf8_lossy(&git_bytes(root, args, limit, None)?).into_owned())
}

fn checkout(root: &Root, base: &Path) -> io::Result<()> {
    let top = git(root, &["rev-parse", "--show-toplevel"], 32768).map_err(|error| {
        if error.kind() == io::ErrorKind::Other {
            io::Error::other(
                "Git review needs an accessible checkout. Use Files to browse this folder.",
            )
        } else {
            error
        }
    })?;
    let top = top.trim_end_matches(['\r', '\n']);
    let same = if root.environment == "windows" {
        canonical_dir(Path::new(top))? == base
    } else {
        Path::new(top) == root.path
    };
    if !same {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Select the Git checkout root to review it",
        ));
    }
    Ok(())
}

const STATUS: &[&str] = &[
    "status",
    "--porcelain=v1",
    "--untracked-files=all",
    "--find-renames",
    "--ignore-submodules=dirty",
];
const DIFF: &[&str] = &[
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--find-renames",
    "--no-relative",
    "--ignore-submodules=dirty",
];

fn diff_args(side: Side) -> Vec<&'static str> {
    let mut args = DIFF.to_vec();
    if side == Side::Index {
        args.push("--cached");
    }
    args
}

fn patch_paths<'a>(args: &mut Vec<&'a str>, side: Side, entry: &'a FileStatus) {
    args.push("--");
    let code = if side == Side::Index {
        entry.index
    } else {
        entry.worktree
    };
    if matches!(code, 'R' | 'C')
        && let Some(old) = &entry.old_path
    {
        args.push(old);
    }
    args.push(&entry.path);
}

fn binary_paths(
    root: &Root,
    entry: Option<&FileStatus>,
) -> io::Result<std::collections::HashSet<Vec<u8>>> {
    let mut binary = std::collections::HashSet::new();
    for side in [Side::Index, Side::Worktree] {
        let mut args = diff_args(side);
        args.extend(["--numstat", "-z"]);
        if let Some(entry) = entry {
            patch_paths(&mut args, side, entry);
        }
        let stats = git_bytes(root, &args, PATCH_BYTES, None)?;
        let mut fields = stats.split(|byte| *byte == 0);
        while let Some(row) = fields.next().filter(|row| !row.is_empty()) {
            let mut fields_in_row = row.splitn(3, |byte| *byte == b'\t');
            let added = fields_in_row.next();
            let removed = fields_in_row.next();
            let Some(mut path) = fields_in_row.next() else {
                continue;
            };
            if path.is_empty() {
                // For renames Git emits an empty third field, then old and new names.
                fields.next();
                path = fields.next().unwrap_or_default();
            }
            if added == Some(b"-") && removed == Some(b"-") {
                binary.insert(path.to_vec());
            }
        }
    }
    Ok(binary)
}

fn status_rows(status: &[u8]) -> io::Result<Vec<FileStatus>> {
    let mut rows = status.split(|byte| *byte == 0);
    let mut files = Vec::new();
    while let Some(row) = rows.next().filter(|row| !row.is_empty()) {
        let [index, worktree, b' ', path @ ..] = row else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unexpected Git status record",
            ));
        };
        let old_path = if matches!(index, b'R' | b'C') || matches!(worktree, b'R' | b'C') {
            Some(rows.next().unwrap_or_default())
        } else {
            None
        };
        let (Ok(name), Ok(old_path)) = (
            std::str::from_utf8(path),
            old_path.map(std::str::from_utf8).transpose(),
        ) else {
            continue;
        };
        files.push(FileStatus {
            path: name.into(),
            old_path: old_path.map(str::to_owned),
            index: char::from(*index),
            worktree: char::from(*worktree),
            binary: false,
        });
    }
    Ok(files)
}

fn untracked_binary(base: &Path, path: &Path) -> bool {
    let mut prefix = Vec::new();
    open_checked(base, path)
        .and_then(|file| file.take(8_000).read_to_end(&mut prefix))
        .is_ok()
        && prefix.contains(&0)
}

fn fingerprint(
    base: &Path,
    path: &str,
    available: &mut u64,
    digest: &mut Sha256,
) -> io::Result<()> {
    let (file, info) = checked_path(base, path)?;
    let Some(info) = info else {
        digest.update([0]);
        return Ok(());
    };
    if !info.is_file() {
        return Err(invalid("Choose a regular checkout file"));
    }
    if info.len() > *available {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "File exceeds the review fingerprint limit",
        ));
    }
    digest.update([1]);
    digest.update(info.len().to_le_bytes());
    let mut read = 0;
    let mut file = open_checked(base, &file)?.take(info.len() + 1);
    let mut buffer = [0; 16384];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
        read += count as u64;
    }
    if read != info.len() {
        return Err(stale());
    }
    *available -= read;
    Ok(())
}

fn digest_fields(parts: &[&[u8]]) -> Sha256 {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part);
    }
    digest
}

fn patch(root: &Root, side: Side, entry: Option<&FileStatus>, binary: bool) -> io::Result<Vec<u8>> {
    let mut args = diff_args(side);
    args.extend([
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--unified=3",
        "--inter-hunk-context=0",
        "--full-index",
    ]);
    if binary {
        args.push("--binary");
    }
    if let Some(entry) = entry {
        if entry.index == '?' {
            if side == Side::Index {
                return Ok(Vec::new());
            }
            return git_bytes(
                root,
                &[
                    "diff",
                    "--no-index",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                    "--full-index",
                    "--",
                    "/dev/null",
                    &entry.path,
                ],
                PATCH_BYTES,
                None,
            );
        }
        patch_paths(&mut args, side, entry);
    }
    git_bytes(root, &args, PATCH_BYTES, None)
}

fn bounded_patch(
    root: &Root,
    side: Side,
    entry: Option<&FileStatus>,
    truncated: &mut bool,
) -> io::Result<Vec<u8>> {
    match patch(root, side, entry, false) {
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            *truncated = true;
            Ok(Vec::new())
        }
        result => result,
    }
}

fn review_unlocked(root: &Root) -> io::Result<Review> {
    let base = selected_base(root)?;
    checkout(root, &base)?;
    let branch = git(root, &["rev-parse", "--abbrev-ref", "HEAD"], 32768)
        .or_else(|_| git(root, &["symbolic-ref", "--short", "HEAD"], 32768))?;
    let raw = git_bytes(root, &[STATUS, &["-z"]].concat(), PREVIEW_BYTES, None)?;
    let mut files = status_rows(&raw)?;
    let mut unsafe_tracked = false;
    files.retain_mut(|entry| {
        let current = checked_path(&base, &entry.path);
        if entry.index == '?' {
            let Ok((path, Some(info))) = current else {
                return false;
            };
            if !info.is_file() {
                return false;
            }
            entry.binary = untracked_binary(&base, &path);
        } else if current.is_err()
            || entry
                .old_path
                .as_ref()
                .is_some_and(|old| checked_path(&base, old).is_err())
        {
            unsafe_tracked = true;
        }
        true
    });
    let mut status = String::new();
    use std::fmt::Write as _;
    for entry in &files {
        let _ = write!(status, "{}{} ", entry.index, entry.worktree);
        if let Some(old) = &entry.old_path {
            write_status_path(&mut status, old);
            status.push_str(" -> ");
        }
        write_status_path(&mut status, &entry.path);
        status.push('\n');
    }
    let mut truncated = false;
    let (diff, staged) = if unsafe_tracked {
        // Git for Windows traverses junctions. Avoid aggregate patches for changed paths
        // that the host could not validate, while leaving safe per-file views available.
        truncated = true;
        (Vec::new(), Vec::new())
    } else {
        let binary = binary_paths(root, None)?;
        for entry in &mut files {
            entry.binary |= binary.contains(entry.path.as_bytes());
        }
        (
            bounded_patch(root, Side::Worktree, None, &mut truncated)?,
            bounded_patch(root, Side::Index, None, &mut truncated)?,
        )
    };
    let mut digest = digest_fields(&[
        root.id.as_bytes(),
        base.as_os_str().as_encoded_bytes(),
        branch.as_bytes(),
        status.as_bytes(),
        &raw,
        &diff,
        &staged,
    ]);
    // Paths inaccessible to the safe reader can still appear in status. They cannot be mutated.
    let mut budget = 128 * 1024 * 1024;
    let mut token_available = !truncated;
    for entry in &files {
        if !token_available {
            break;
        }
        if entry.worktree == ' ' {
            continue;
        }
        match fingerprint(&base, &entry.path, &mut budget, &mut digest) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {}
            Err(_) => {
                token_available = false;
                break;
            }
        }
    }
    Ok(Review {
        branch: branch.trim().into(),
        status,
        diff: String::from_utf8_lossy(&diff).into_owned(),
        staged: String::from_utf8_lossy(&staged).into_owned(),
        token: if token_available {
            format!("{:x}", digest.finalize())
        } else {
            String::new()
        },
        files,
        truncated,
    })
}

fn write_status_path(status: &mut String, path: &str) {
    if path
        .bytes()
        .any(|byte| byte <= b' ' || matches!(byte, b'"' | b'\\' | 127))
    {
        use std::fmt::Write as _;
        let _ = write!(status, "{path:?}");
    } else {
        status.push_str(path);
    }
}

fn lock_review() -> io::Result<std::sync::MutexGuard<'static, ()>> {
    REVIEW_LOCK
        .lock()
        .map_err(|_| io::Error::other("Review lock is unavailable"))
}

pub fn review(root: &Root) -> io::Result<Review> {
    let _guard = lock_review()?;
    review_unlocked(root)
}

fn hunk_ranges(patch: &[u8], side: Side, code: char) -> Vec<Hunk> {
    if code != 'M' || !patch.starts_with(b"diff --git ") {
        return Vec::new();
    }
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut offset = 0;
    for line in patch.split_inclusive(|byte| *byte == b'\n') {
        if offset != 0 && line.starts_with(b"diff --git ")
            || line.starts_with(b"old mode ")
            || line.starts_with(b"new mode ")
        {
            return Vec::new();
        }
        if line.starts_with(b"@@ ") {
            if let Some(previous) = hunks.last_mut() {
                previous.range.end = offset;
            }
            let side_key = if side == Side::Index {
                "index"
            } else {
                "worktree"
            };
            hunks.push(Hunk {
                id: format!("{side_key}:{}", hunks.len()),
                side,
                header: String::from_utf8_lossy(line)
                    .trim_end_matches(['\r', '\n'])
                    .into(),
                range: offset..patch.len(),
            });
        }
        offset += line.len();
    }
    hunks
}

struct FileSnapshot {
    review: FileReview,
    diff: Vec<u8>,
    staged: Vec<u8>,
    special_mode: bool,
}

fn validate_review_path(path: &str) -> io::Result<()> {
    if path.len() > 4096 || !path.split('/').all(legal_component) {
        return Err(invalid("Select a single checkout-relative file"));
    }
    Ok(())
}

fn exact_paths(records: &[u8], entry: &FileStatus) -> io::Result<bool> {
    let mut special_mode = false;
    for record in records
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
    {
        let mut fields = record.splitn(2, |byte| *byte == b'\t');
        let metadata = fields.next().unwrap();
        let path = fields
            .next()
            .ok_or_else(|| invalid("Git returned an unexpected path record"))?;
        if path != entry.path.as_bytes()
            && entry
                .old_path
                .as_ref()
                .is_none_or(|old| path != old.as_bytes())
        {
            return Err(invalid(
                "This file path also selects tracked directory entries",
            ));
        }
        special_mode |= metadata.starts_with(b"120000 ") || metadata.starts_with(b"160000 ");
    }
    Ok(special_mode)
}

fn file_snapshot(root: &Root, base: &Path, path: &str) -> io::Result<FileSnapshot> {
    let raw = git_bytes(root, &[STATUS, &["-z"]].concat(), PREVIEW_BYTES, None)?;
    let mut entry = status_rows(&raw)?
        .into_iter()
        .find(|file| file.path == path)
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "File was not found in Git review")
        })?;
    let mut paths = vec![entry.path.as_str()];
    if let Some(old) = &entry.old_path {
        validate_review_path(old)?;
        checked_path(base, old)?;
        paths.push(old);
    }
    let index_args = [&["ls-files", "--stage", "-z", "--"][..], &paths].concat();
    let index = git_bytes(root, &index_args, PREVIEW_BYTES, None)?;
    let head = git(root, &["rev-parse", "--verify", "HEAD"], 32768).unwrap_or_default();
    let tree = if head.is_empty() {
        Vec::new()
    } else {
        let tree_args = [&["ls-tree", "-r", "-z", head.trim(), "--"][..], &paths].concat();
        git_bytes(root, &tree_args, PREVIEW_BYTES, None)?
    };
    let special_mode = exact_paths(&index, &entry)? | exact_paths(&tree, &entry)?;
    let mut digest = digest_fields(&[
        root.id.as_bytes(),
        base.as_os_str().as_encoded_bytes(),
        entry.path.as_bytes(),
        entry.old_path.as_deref().unwrap_or_default().as_bytes(),
        &[entry.index as u8, entry.worktree as u8],
        &index,
        &tree,
    ]);
    let mut budget = 128 * 1024 * 1024;
    fingerprint(base, &entry.path, &mut budget, &mut digest)?;
    if entry.worktree == 'R'
        && let Some(old) = &entry.old_path
    {
        fingerprint(base, old, &mut budget, &mut digest)?;
    }
    let mut truncated = false;
    let diff = bounded_patch(root, Side::Worktree, Some(&entry), &mut truncated)?;
    let staged = bounded_patch(root, Side::Index, Some(&entry), &mut truncated)?;
    entry.binary = if entry.index == '?' {
        let (file, _) = checked_path(base, &entry.path)?;
        untracked_binary(base, &file)
    } else {
        binary_paths(root, Some(&entry))?.contains(entry.path.as_bytes())
    };
    let hunks = if entry.binary || special_mode || conflicted(&entry) {
        Vec::new()
    } else {
        let mut hunks = hunk_ranges(&diff, Side::Worktree, entry.worktree);
        hunks.extend(hunk_ranges(&staged, Side::Index, entry.index));
        hunks
    };
    digest.update(digest_fields(&[&diff, &staged]).finalize());
    let review = FileReview {
        file: entry,
        token: format!("{:x}", digest.finalize()),
        diff: String::from_utf8_lossy(&diff).into_owned(),
        staged: String::from_utf8_lossy(&staged).into_owned(),
        hunks,
        truncated,
    };
    Ok(FileSnapshot {
        review,
        diff,
        staged,
        special_mode,
    })
}

pub fn review_file(root: &Root, path: &str) -> io::Result<FileReview> {
    let _guard = lock_review()?;
    let path = normalized_relative(root, path);
    validate_review_path(&path)?;
    let base = selected_base(root)?;
    checkout(root, &base)?;
    Ok(file_snapshot(root, &base, &path)?.review)
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewAction {
    Stage,
    Unstage,
    Discard,
}

fn stale() -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        "The checkout changed. Refresh review before retrying.",
    )
}

fn conflicted(entry: &FileStatus) -> bool {
    matches!(
        (entry.index, entry.worktree),
        ('D', 'D') | ('A', 'A') | ('U', _) | (_, 'U')
    )
}

pub fn change_review(
    root: &Root,
    path: &str,
    token: &str,
    action: ReviewAction,
    hunk: Option<&str>,
) -> io::Result<Review> {
    let _guard = lock_review()?;
    let path = normalized_relative(root, path);
    validate_review_path(&path)?;
    let base = selected_base(root)?;
    checkout(root, &base)?;
    let snapshot = file_snapshot(root, &base, &path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            stale()
        } else {
            error
        }
    })?;
    let current = &snapshot.review;
    if token.is_empty()
        || current.token != token
            && (hunk.is_some()
                || action == ReviewAction::Discard
                || review_unlocked(root)?.token != token)
    {
        return Err(stale());
    }
    let entry = &current.file;
    let side = if action == ReviewAction::Unstage {
        Side::Index
    } else {
        Side::Worktree
    };
    let code = if side == Side::Index {
        entry.index
    } else {
        entry.worktree
    };
    if conflicted(entry)
        || snapshot.special_mode
        || code == ' '
        || side == Side::Index && code == '?'
    {
        return Err(invalid(
            "This file has no supported change on the selected side",
        ));
    }
    if let Some(id) = hunk {
        let selected = current
            .hunks
            .iter()
            .filter(|hunk| hunk.side == side)
            .find(|hunk| hunk.id == id)
            .ok_or_else(|| invalid("Choose an available hunk from the selected side"))?;
        let first = current.hunks.iter().find(|hunk| hunk.side == side).unwrap();
        let patch = if side == Side::Index {
            &snapshot.staged
        } else {
            &snapshot.diff
        };
        let selected_patch = [&patch[..first.range.start], &patch[selected.range.clone()]].concat();
        apply(root, action, &selected_patch)?;
    } else if action == ReviewAction::Discard {
        if !matches!(code, 'M' | 'D' | 'T') {
            return Err(invalid(
                "Discard is available for tracked working-tree changes",
            ));
        }
        let patch = if entry.binary {
            let binary_patch = patch(root, side, Some(entry), true)?;
            fn index_line(patch: &[u8]) -> Option<&[u8]> {
                patch
                    .split(|byte| *byte == b'\n')
                    .find(|line| line.starts_with(b"index "))
            }
            if index_line(&binary_patch) != index_line(&snapshot.diff) {
                return Err(stale());
            }
            binary_patch
        } else {
            snapshot.diff
        };
        if patch.is_empty() {
            return Err(invalid("No working-tree patch is available to discard"));
        }
        apply(root, action, &patch)?;
    } else {
        let mut args = match action {
            ReviewAction::Stage => vec!["add", "--"],
            ReviewAction::Unstage
                if git(root, &["rev-parse", "--verify", "HEAD"], 32768).is_ok() =>
            {
                vec!["restore", "--staged", "--"]
            }
            ReviewAction::Unstage => vec!["rm", "--cached", "--force", "--"],
            ReviewAction::Discard => unreachable!(),
        };
        if code == 'R'
            && let Some(old) = &entry.old_path
        {
            validate_review_path(old)?;
            let (_, info) = checked_path(&base, old)?;
            if action == ReviewAction::Stage && info.is_some() {
                return Err(stale());
            }
            args.push(old);
        }
        args.push(&path);
        git(root, &args, 32768)?;
    }
    review_unlocked(root)
}

fn apply(root: &Root, action: ReviewAction, patch: &[u8]) -> io::Result<()> {
    let mut args = vec!["apply", "--whitespace=nowarn"];
    if action != ReviewAction::Stage {
        args.push("--reverse");
    }
    if action != ReviewAction::Discard {
        args.push("--cached");
    }
    args.push("-");
    git_bytes(root, &args, 32768, Some(patch))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_preview_cannot_traverse_to_parent() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            files(dir.path(), "../outside.txt").err().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::write(dir.path().join("notes.txt"), "hello").unwrap();
        let Files::Text { text, .. } = files(dir.path(), "notes.txt").unwrap() else {
            panic!("expected a text file")
        };
        assert_eq!(text, "hello");
    }
}
