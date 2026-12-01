//! Side-by-side installation of the pinned native OMP engine.

pub(crate) mod wsl;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub const PINNED_VERSION: &str = "19.3.0";
const EXE: &str = "omp.exe";
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ReleaseMetadata {
    pub version: &'static str,
    pub tag: &'static str,
    pub asset: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// Persist this record in the host DB as the active or previous managed selection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedCandidate {
    pub version: String,
    pub path: PathBuf,
    pub size: u64,
    pub sha256: String,
}

pub fn pinned_release() -> Result<ReleaseMetadata, String> {
    let (asset, url, size, sha256) = match (env::consts::OS, env::consts::ARCH) {
        ("windows", "x86_64") => (
            "omp-windows-x64.exe",
            "https://github.com/can1357/oh-my-pi/releases/download/v19.3.0/omp-windows-x64.exe",
            267_431_936,
            "b8361858a0232c01dd852e51ed2be313990b6b68cdf8253760cb9a78cd0c4931",
        ),
        ("windows", "aarch64") => (
            "omp-windows-arm64.exe",
            "https://github.com/can1357/oh-my-pi/releases/download/v19.3.0/omp-windows-arm64.exe",
            249_509_376,
            "99dab6672eacae43dbd8d37e47ec6ea424abf821a76b824995630fed6cf5b02f",
        ),
        _ => return Err("Managed OMP requires Windows x64 or ARM64".into()),
    };
    Ok(ReleaseMetadata {
        version: PINNED_VERSION,
        tag: "v19.3.0",
        asset,
        url,
        size,
        sha256,
    })
}

pub fn managed_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("managed-omp")
}

/// Enumerate local executables in priority order. The caller selects which to probe.
pub fn discover_candidates(data_dir: &Path, installed_path: Option<&Path>) -> Vec<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let paths = installed_path
        .map(Path::to_path_buf)
        .into_iter()
        .chain([data_dir.join(EXE)])
        .chain(env::var_os("PI_INSTALL_DIR").map(|dir| PathBuf::from(dir).join(EXE)))
        .chain(env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("omp").join(EXE)))
        .chain(
            env::split_paths(&path)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(EXE)),
        )
        .chain(
            env::var_os("USERPROFILE")
                .map(|dir| PathBuf::from(dir).join(".bun").join("bin").join(EXE)),
        );
    let mut candidates = Vec::new();
    for path in paths {
        if let Ok(path) = path.canonicalize()
            && is_executable_path(&path)
            && !candidates.contains(&path)
        {
            candidates.push(path);
        }
    }
    candidates
}

fn is_executable_path(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

/// Runs an explicitly trusted local executable and requires the exact pinned version.
pub fn probe_engine(path: &Path) -> Result<String, String> {
    probe_version(path, PINNED_VERSION)?;
    Ok(PINNED_VERSION.to_string())
}

fn probe_version(path: &Path, expected: &str) -> Result<(), String> {
    let version = read_version(path)?;
    if version != expected {
        return Err(format!("Expected OMP {expected}, got {version:?}"));
    }
    Ok(())
}

pub(crate) fn read_version(path: &Path) -> Result<String, String> {
    let path = path
        .canonicalize()
        .map_err(|err| format!("{}: {err}", path.display()))?;
    if !is_executable_path(&path) {
        return Err(format!(
            "Expected a native executable at {}",
            path.display()
        ));
    }
    let mut command = Command::new(&path);
    crate::workspace::hidden(&mut command)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|err| format!("{}: {err}", path.display()))?;
    let stdout = child.stdout.take().expect("piped stdout");
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout.take(4097).read_to_end(&mut bytes).map(|_| bytes);
        let _ = send.send(result);
    });

    let deadline = Instant::now() + PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(status)) => return Err(format!("OMP --version exited with {status}")),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match result {
                    Err(err) => format!("Could not wait for OMP --version: {err}"),
                    _ => "OMP --version timed out".into(),
                });
            }
        }
    }
    let bytes = receive
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|err| format!("Could not receive OMP version output: {err}"))?
        .map_err(|err| format!("Could not read OMP version output: {err}"))?;
    let version = std::str::from_utf8(&bytes)
        .map_err(|err| format!("OMP version was not UTF-8: {err}"))?
        .trim();
    let version = version.strip_prefix("omp/").unwrap_or(version);
    if version.len() > 64 || version.is_empty() || version.chars().any(char::is_control) {
        return Err("OMP reported an invalid version".into());
    }
    Ok(version.into())
}

/// Downloads, verifies and probes a release before publishing its versioned path.
pub fn install_pinned(data_dir: &Path) -> Result<ManagedCandidate, String> {
    let release = pinned_release()?;
    stage(
        data_dir,
        release,
        || download_release(release),
        probe_version,
    )
}

fn download_release(release: ReleaseMetadata) -> Result<Box<dyn Read + Send + Sync>, String> {
    let response = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(45))
        .timeout(Duration::from_secs(600))
        .build()
        .get(release.url)
        .call()
        .map_err(|err| format!("Could not download {}: {err}", release.asset))?;
    Ok(response.into_reader())
}

/// Validate a record previously persisted by the host and probe its exact recorded version.
pub fn probe_managed(data_dir: &Path, candidate: &ManagedCandidate) -> Result<String, String> {
    validate_managed(data_dir, candidate)?;
    probe_version(&candidate.path, &candidate.version)?;
    Ok(candidate.version.clone())
}

fn release_dir(root: &Path, version: &str, sha256: &str) -> PathBuf {
    root.join(format!("v{version}-{sha256}"))
}

pub(crate) fn valid_version(version: &str) -> bool {
    let mut parts = version.split('.');
    version.len() <= 32
        && (0..3).all(|_| {
            parts.next().is_some_and(|part| {
                !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
            })
        })
        && parts.next().is_none()
}

fn validate_managed(data_dir: &Path, candidate: &ManagedCandidate) -> Result<(), String> {
    if !valid_version(&candidate.version)
        || candidate.sha256.len() != 64
        || !candidate
            .sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("Invalid managed OMP release metadata".into());
    }
    let root = managed_dir(data_dir)
        .canonicalize()
        .map_err(|err| err.to_string())?;
    let expected = release_dir(&root, &candidate.version, &candidate.sha256).join(EXE);
    if candidate.path != expected
        || candidate
            .path
            .canonicalize()
            .map_err(|err| err.to_string())?
            != expected
    {
        return Err("Managed OMP path does not match its release metadata".into());
    }
    verify_binary(&candidate.path, candidate.size, &candidate.sha256)
}

fn verify_binary(path: &Path, size: u64, sha256: &str) -> Result<(), String> {
    let file = fs::File::open(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let mut hash = Sha256::new();
    let length = io::copy(&mut file.take(size.saturating_add(1)), &mut hash)
        .map_err(|err| format!("Could not hash {}: {err}", path.display()))?;
    if length != size || format!("{:x}", hash.finalize()) != sha256 {
        return Err(format!(
            "OMP size or SHA-256 mismatch for {}",
            path.display()
        ));
    }
    Ok(())
}

fn managed_entry(path: &Path, directory: bool) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata)
            if (if directory {
                metadata.is_dir()
            } else {
                metadata.is_file()
            }) && path.canonicalize().as_deref().ok() == Some(path) =>
        {
            Ok(true)
        }
        Ok(_) => Err(format!("Unexpected managed OMP path: {}", path.display())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(format!("{}: {err}", path.display())),
    }
}

fn stage<R: Read>(
    data_dir: &Path,
    release: ReleaseMetadata,
    download: impl FnOnce() -> Result<R, String>,
    probe: impl Fn(&Path, &str) -> Result<(), String>,
) -> Result<ManagedCandidate, String> {
    let root = managed_dir(data_dir);
    fs::create_dir_all(&root).map_err(|err| format!("{}: {err}", root.display()))?;
    let root = root.canonicalize().map_err(|err| err.to_string())?;
    let published = release_dir(&root, release.version, release.sha256);
    let candidate = ManagedCandidate {
        path: published.join(EXE),
        version: release.version.into(),
        size: release.size,
        sha256: release.sha256.into(),
    };
    let reuse = || {
        validate_managed(data_dir, &candidate)?;
        probe(&candidate.path, &candidate.version)?;
        Ok(candidate.clone())
    };
    let repair = managed_entry(&published, true)?;
    if repair
        && managed_entry(&candidate.path, false)?
        && verify_binary(&candidate.path, candidate.size, &candidate.sha256).is_ok()
    {
        probe(&candidate.path, &candidate.version)?;
        return Ok(candidate);
    }

    let staging = root.join(format!(".stage-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&staging).map_err(|err| format!("{}: {err}", staging.display()))?;
    let executable = staging.join(EXE);
    let result = (|| {
        let mut source = download()?.take(release.size + 1);
        let mut file = fs::File::create_new(&executable).map_err(|err| err.to_string())?;
        io::copy(&mut source, &mut file).map_err(|err| format!("Could not stage OMP: {err}"))?;
        file.sync_all()
            .map_err(|err| format!("Could not sync staged OMP: {err}"))?;
        drop(file);
        verify_binary(&executable, release.size, release.sha256)?;
        probe(&executable, release.version)?;

        if repair {
            // Replace only the byte-identical release after the replacement has been verified.
            if !managed_entry(&published, true)? {
                return Err(
                    "The managed OMP directory disappeared during repair. Retry the installation."
                        .into(),
                );
            }
            managed_entry(&candidate.path, false)?;
            fs::rename(&executable, &candidate.path).map_err(|err| {
                format!(
                    "Could not repair OMP at {}: {err}. Close processes using that executable, then retry.",
                    candidate.path.display()
                )
            })?;
            return Ok(candidate.clone());
        }
        match fs::rename(&staging, &published) {
            Ok(()) => Ok(candidate.clone()),
            Err(_) if published.exists() => reuse(),
            Err(err) => Err(format!(
                "Could not publish OMP at {}: {err}",
                published.display()
            )),
        }
    })();
    let _ = fs::remove_file(&executable);
    let _ = fs::remove_dir(&staging);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_only_verified_and_probed_bytes() {
        let data = tempfile::tempdir().unwrap();
        let bytes = b"candidate";
        let release = ReleaseMetadata {
            version: PINNED_VERSION,
            tag: "v19.3.0",
            asset: "fixture.exe",
            url: "",
            size: bytes.len() as u64,
            sha256: "dda18a0e21ae47c53b4309434cbc02ae8bf764fa83a6defbb719431242722aa7",
        };
        let root = managed_dir(data.path());
        let previous = stage(
            data.path(),
            ReleaseMetadata {
                version: "19.2.1",
                ..release
            },
            || Ok(&bytes[..]),
            |_, _| Ok(()),
        )
        .unwrap();

        let bad = stage(
            data.path(),
            release,
            || Ok(&b"corrupted"[..]),
            |_, _| panic!("unverified bytes reached the probe"),
        );
        assert!(bad.unwrap_err().contains("SHA-256"));
        let failed = stage(
            data.path(),
            release,
            || Ok(&bytes[..]),
            |_, _| Err("probe rejected".to_string()),
        );
        assert_eq!(failed.unwrap_err(), "probe rejected");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);

        let candidate = stage(
            data.path(),
            release,
            || Ok(&bytes[..]),
            |path, version| {
                assert_eq!(version, PINNED_VERSION);
                assert_eq!(fs::read(path).unwrap(), bytes);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(fs::read(&candidate.path).unwrap(), bytes);
        assert_ne!(candidate.path, previous.path);
        let saved = serde_json::to_string(&previous).unwrap();
        let previous = serde_json::from_str::<ManagedCandidate>(&saved).unwrap();
        validate_managed(data.path(), &previous).unwrap();
        let reused = stage(
            data.path(),
            release,
            || -> Result<&[u8], String> { panic!("an existing verified release should be reused") },
            |_, _| Ok(()),
        )
        .unwrap();
        assert_eq!(reused, candidate);
        fs::write(&candidate.path, b"corrupted").unwrap();
        assert!(
            validate_managed(data.path(), &candidate)
                .unwrap_err()
                .contains("SHA-256")
        );
        let offline = stage(
            data.path(),
            release,
            || -> Result<&[u8], String> { Err("offline".into()) },
            |_, _| panic!("corrupt release reached the probe"),
        );
        assert_eq!(offline.unwrap_err(), "offline");
        assert_eq!(fs::read(&candidate.path).unwrap(), b"corrupted");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
        let repair = || stage(data.path(), release, || Ok(&bytes[..]), |_, _| Ok(()));
        assert_eq!(repair().unwrap(), candidate);
        validate_managed(data.path(), &candidate).unwrap();
        fs::remove_file(&candidate.path).unwrap();
        assert_eq!(repair().unwrap(), candidate);
        validate_managed(data.path(), &candidate).unwrap();
        fs::remove_file(&candidate.path).unwrap();
        fs::create_dir(&candidate.path).unwrap();
        assert!(
            repair()
                .unwrap_err()
                .contains("Unexpected managed OMP path")
        );
        assert!(candidate.path.is_dir());
        validate_managed(data.path(), &previous).unwrap();
    }

    #[test]
    fn discovers_data_directory_candidate_without_running_it() {
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join("omp.exe");
        fs::write(&path, b"fixture").unwrap();
        assert_eq!(
            discover_candidates(data.path(), None)[0],
            path.canonicalize().unwrap()
        );
    }

    #[test]
    #[ignore = "downloads and executes the official native Windows release in a temporary directory"]
    fn official_release_installs_and_probes() {
        let data = tempfile::tempdir().unwrap();
        let candidate = install_pinned(data.path()).unwrap();
        assert_eq!(candidate.version, PINNED_VERSION);
        probe_managed(data.path(), &candidate).unwrap();
        assert_eq!(probe_engine(&candidate.path).unwrap(), PINNED_VERSION);
        assert!(probe_version(&candidate.path, "19.2.1").is_err());
    }
}
