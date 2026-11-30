use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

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
    Directory { entries: Vec<FileEntry> },
    Text { path: String, text: String },
}

#[derive(Serialize)]
pub struct Review {
    branch: String,
    status: String,
    diff: String,
    staged: String,
    token: String,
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
    let resolved = path.canonicalize()?;
    #[cfg(windows)]
    {
        let name = resolved.to_string_lossy();
        if let Some(drive) = name.strip_prefix(r"\\?\") {
            if drive.as_bytes().get(1) == Some(&b':') {
                return Ok(PathBuf::from(drive));
            }
            if let Some(unc) = drive.strip_prefix(r"UNC\") {
                return Ok(PathBuf::from(format!(r"\\{unc}")));
            }
        }
    }
    Ok(resolved)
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
    if !candidate.starts_with(&base) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Path escapes the selected root",
        ));
    }
    Ok(candidate)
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
    File::open(candidate)?
        .take(512 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 512 * 1024 || bytes.contains(&0) {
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
    })
}

fn git(root: &Root, args: &[&str], limit: u64) -> io::Result<String> {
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
        .env("GIT_OPTIONAL_LOCKS", "0")
        .arg("--literal-pathspecs")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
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
    if !child.wait()?.success() {
        return Err(io::Error::other("Git could not read the selected checkout"));
    }
    Ok(String::from_utf8_lossy(&output).into_owned())
}

pub fn review(root: &Root) -> io::Result<Review> {
    let top = git(root, &["rev-parse", "--show-toplevel"], 32768)?;
    let same = if root.environment == "windows" {
        canonical_dir(Path::new(top.trim_end()))? == canonical_dir(&root.path)?
    } else {
        Path::new(top.trim_end()) == root.path
    };
    if !same {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Select the Git checkout root to review it",
        ));
    }
    let branch = git(root, &["rev-parse", "--abbrev-ref", "HEAD"], 32768)
        .or_else(|_| git(root, &["symbolic-ref", "--short", "HEAD"], 32768))?;
    let status = git(
        root,
        &["status", "--porcelain=v1", "--untracked-files=all"],
        512 * 1024,
    )?;
    let args = [
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--find-renames",
    ];
    let diff = git(root, &args, 1024 * 1024)?;
    let mut staged_args = args.to_vec();
    staged_args.push("--cached");
    let staged = git(root, &staged_args, 1024 * 1024)?;
    let mut digest = Sha256::new();
    for part in [&branch, &status, &diff, &staged] {
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part);
    }
    Ok(Review {
        branch: branch.trim().into(),
        status,
        diff,
        staged,
        token: format!("{:x}", digest.finalize()),
    })
}

pub fn change_index(root: &Root, path: &str, token: &str, stage: bool) -> io::Result<Review> {
    let relative = Path::new(path);
    if relative.as_os_str().is_empty()
        || relative.components().any(
            |part| !matches!(part, Component::Normal(name) if !name.eq_ignore_ascii_case(".git")),
        )
        || root.visible_path()?.join(relative).is_dir()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Select a single checkout-relative file",
        ));
    }
    let before = review(root)?;
    if before.token != token {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "The checkout changed. Refresh review before retrying.",
        ));
    }
    if stage {
        git(root, &["add", "--", path], 32768)?;
    } else if git(root, &["rev-parse", "--verify", "HEAD"], 32768).is_ok() {
        git(root, &["restore", "--staged", "--", path], 32768)?;
    } else {
        git(root, &["rm", "--cached", "--", path], 32768)?;
    }
    review(root)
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
