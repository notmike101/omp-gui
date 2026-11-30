use serde::Serialize;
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

pub fn files(root: &Path, relative: &str) -> io::Result<Files> {
    let relative_path = Path::new(relative);
    if relative_path
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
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

pub fn git(root: &Path, args: &[&str], limit: u64) -> io::Result<String> {
    let mut command = Command::new("git");
    let mut child = hidden(&mut command)
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(["--no-pager", "-c", "core.quotePath=false"])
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

pub fn review(root: &Path) -> io::Result<Review> {
    let top = git(root, &["rev-parse", "--show-toplevel"], 32768)?;
    if canonical_dir(Path::new(top.trim_end()))? != canonical_dir(root)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Select the Git checkout root to review it",
        ));
    }
    let branch = git(root, &["rev-parse", "--abbrev-ref", "HEAD"], 32768)
        .or_else(|_| git(root, &["symbolic-ref", "--short", "HEAD"], 32768))?;
    let status = git(
        root,
        &["status", "--porcelain=v1", "--untracked-files=normal"],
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
    Ok(Review {
        branch: branch.trim().into(),
        status,
        diff,
        staged,
    })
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
