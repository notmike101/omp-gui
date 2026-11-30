use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Distro {
    pub name: String,
    pub running: bool,
}

/// Lists registered distros and their observed running state without starting them.
pub fn discover() -> io::Result<Vec<Distro>> {
    let all = names(&capture(wsl()?.args(["--list", "--quiet"]), "WSL list")?)?;
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let running = names(&capture(
        wsl()?.args(["--list", "--running", "--quiet"]),
        "WSL running list",
    )?)?;
    Ok(all
        .into_iter()
        .map(|name| Distro {
            running: running.contains(&name),
            name,
        })
        .collect())
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WslUser {
    #[default]
    Default,
    Root,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WslTarget {
    distribution: String,
    directory: String,
    user: WslUser,
}

pub(crate) struct ExternalOmp {
    pub launcher: String,
    pub resolved: String,
    pub manifest: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BunOwnership {
    pub manager: String,
    pub manager_digest: String,
    pub modules: String,
    pub manager_version: String,
    pub version: String,
    pub listing_digest: String,
}

impl WslTarget {
    pub fn new(distribution: &str, directory: &str, user: WslUser) -> io::Result<Self> {
        if distribution.starts_with('-')
            || distribution != distribution.trim()
            || !unc_component(distribution)
        {
            return Err(invalid("Invalid WSL distribution name"));
        }
        if !linux_absolute(directory) {
            return Err(invalid("WSL requires an absolute Linux working directory"));
        }
        Ok(Self {
            distribution: distribution.into(),
            directory: directory.into(),
            user,
        })
    }

    /// Builds a Linux invocation. Append Linux arguments with Command::args.
    pub fn command(&self, program: &str) -> io::Result<Command> {
        let bare_program = !program.is_empty()
            && !program.starts_with('-')
            && !matches!(program, "." | "..")
            && !program.contains(['/', '\\', ':'])
            && !program.chars().any(char::is_control);
        if !(bare_program || program != "/" && linux_absolute(program)) {
            return Err(invalid("Choose a Linux executable name or absolute path"));
        }
        let mut command = wsl()?;
        command.args(["--distribution", &self.distribution]);
        if self.user == WslUser::Root {
            command.args(["--user", "root"]);
        }
        // WSL's --cd parser can split a Linux path containing an escaped quote.
        let initial_directory = if self.directory.contains(['"', '\\']) {
            "/"
        } else {
            &self.directory
        };
        // WSL can launch from / after a failed --cd, so require the directory before exec.
        command.args([
            "--cd",
            initial_directory,
            "--exec",
            "/bin/sh",
            "-c",
            r#"cd "$1" || exit; shift; exec "$@""#,
            "omp-gui",
            &self.directory,
            program,
        ]);
        Ok(command)
    }

    /// Runs the configured Linux OMP executable as the same user as an engine launch.
    pub fn omp_version(&self, executable: &str) -> io::Result<String> {
        let stdout = capture(
            self.command(executable)?.arg("--version"),
            "Linux OMP version probe",
        )?;
        let stdout = decode(&stdout)?;
        let version = stdout.trim();
        let version = version.strip_prefix("omp/").unwrap_or(version);
        if version.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "OMP returned no version",
            ));
        }
        Ok(version.to_owned())
    }

    pub(crate) fn external_installation(
        &self,
        executable: &str,
        manifest_limit: u64,
    ) -> io::Result<ExternalOmp> {
        let script = r#"
            launcher=$1
            if [ "$launcher" = omp ]; then launcher=$(command -v omp) || exit 1; fi
            dir=$(readlink -f -- "$(dirname -- "$launcher")") || exit 1
            launcher=$dir/$(basename -- "$launcher")
            resolved=$(readlink -f -- "$launcher") || exit 1
            [ -f "$resolved" ] || exit 1
            printf '%s\0%s\0' "$launcher" "$resolved"
            manifest=$(dirname -- "$(dirname -- "$resolved")")/manager.json
            if [ -f "$manifest" ]; then head -c "$2" -- "$manifest" || :; fi
        "#;
        let output = capture(
            self.command("/bin/sh")?
                .args(["-c", script, "omp-gui", executable])
                .arg((manifest_limit + 1).to_string()),
            "WSL external OMP ownership probe",
        )?;
        let mut fields = output.splitn(3, |byte| *byte == 0);
        let (Some(launcher), Some(resolved), Some(manifest)) =
            (fields.next(), fields.next(), fields.next())
        else {
            return Err(invalid(
                "WSL did not return the OMP launcher and resolved path",
            ));
        };
        Ok(ExternalOmp {
            launcher: linux_path_output(launcher)?,
            resolved: linux_path_output(resolved)?,
            manifest: manifest.to_vec(),
        })
    }

    pub(crate) fn bun_installation(&self, omp: &ExternalOmp) -> io::Result<BunOwnership> {
        let script = r#"
            bun=$(command -v bun) || exit 1
            case "$bun" in /*) ;; *) exit 1 ;; esac
            bin=$("$bun" pm bin -g) || exit 1
            bin=$(readlink -f -- "$bin") || exit 1
            [ "$1" = "$bin/omp" ] && [ -L "$1" ] || exit 1
            listing=$("$bun" pm ls -g) || exit 1
            first=$(printf '%s\n' "$listing" | head -n 1)
            case "$first" in /*" node_modules ("*" installed)") ;; *) exit 1 ;; esac
            global=${first%" node_modules ("*}
            case "$global" in /*) ;; *) exit 1 ;; esac
            modules=$(readlink -f -- "$global/node_modules") || exit 1
            package=$(readlink -f -- "$modules/@oh-my-pi/pi-coding-agent") || exit 1
            [ -f "$package/package.json" ] || exit 1
            manager=$(readlink -f -- "$bun") || exit 1
            version=$("$bun" --version) || exit 1
            digest=$(printf '%s' "$listing" | sha256sum) || exit 1
            manager_digest=$(sha256sum < "$manager") || exit 1
            printf '%s\0%s\0%s\0%s\0%s\0%s\0' "$manager" "$modules" "$package" "$version" "${digest%% *}" "${manager_digest%% *}"
            head -c 65537 -- "$package/package.json"
        "#;
        let output = capture(
            self.command("/bin/sh")?
                .args(["-c", script, "omp-gui", &omp.launcher]),
            "WSL Bun ownership probe",
        )?;
        let fields: Vec<_> = output.splitn(7, |byte| *byte == 0).collect();
        let [
            manager,
            modules,
            package,
            manager_version,
            listing_digest,
            manager_digest,
            manifest,
        ] = fields.as_slice()
        else {
            return Err(invalid("WSL Bun did not identify the package"));
        };
        let package = linux_path_output(package)?;
        let metadata: serde_json::Value = serde_json::from_slice(manifest)
            .map_err(|_| invalid("The WSL OMP package manifest is invalid"))?;
        let entry = omp
            .resolved
            .strip_prefix(&package)
            .and_then(|path| path.strip_prefix('/'));
        if manifest.len() > 65536
            || metadata["name"] != "@oh-my-pi/pi-coding-agent"
            || entry.is_none()
            || metadata["bin"]["omp"].as_str() != entry
        {
            return Err(invalid(
                "The WSL Bun global package does not own the selected OMP entry",
            ));
        }
        let version = metadata["version"]
            .as_str()
            .ok_or_else(|| invalid("WSL OMP package has no version"))?;
        Ok(BunOwnership {
            manager: linux_path_output(manager)?,
            manager_digest: decode(manager_digest)?,
            modules: linux_path_output(modules)?,
            manager_version: decode(manager_version)?,
            version: version.into(),
            listing_digest: decode(listing_digest)?,
        })
    }

    pub(crate) fn guest_output(
        &self,
        program: &str,
        args: &[&str],
        operation: &str,
        timeout: Duration,
    ) -> io::Result<Vec<u8>> {
        capture_for(self.command(program)?.args(args), operation, timeout)
    }

    /// Translates a Windows path in this distro. The returned PathBuf represents a Linux path.
    pub fn translate_windows_path(&self, path: &Path) -> io::Result<PathBuf> {
        if !path.is_absolute() {
            return Err(invalid("Choose an absolute Windows path to translate"));
        }
        let stdout = capture(
            self.command("wslpath")?.args(["-a", "-u"]).arg(path),
            "WSL path translation",
        )?;
        linux_path_output(&stdout).map(PathBuf::from)
    }

    /// Resolves the workspace directory as the selected Linux user.
    pub fn real_directory(&self) -> io::Result<String> {
        let stdout = capture(self.command("pwd")?.arg("-P"), "WSL physical directory")?;
        linux_path_output(&stdout)
    }

    /// Builds Linux Git for host-selected review subcommands.
    pub fn git_command(&self) -> io::Result<Command> {
        let mut command = self.command("git")?;
        command.args([
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=false",
        ]);
        Ok(command)
    }

    /// Maps a Linux path to the Windows share, which uses the distro's default user.
    pub fn unc_path(&self) -> io::Result<PathBuf> {
        let parts = self.directory.split('/').filter(|part| !part.is_empty());
        let mut path = format!(r"\\wsl.localhost\{}", self.distribution);
        for part in parts {
            if !unc_component(part) {
                return Err(invalid(
                    "Linux path cannot be represented as a Windows UNC path",
                ));
            }
            path.push('\\');
            path.push_str(part);
        }
        Ok(PathBuf::from(path))
    }
}

fn linux_absolute(path: &str) -> bool {
    path.starts_with('/')
        && !path.starts_with("//")
        && !path.chars().any(char::is_control)
        && !path.split('/').any(|part| matches!(part, "." | ".."))
}

fn linux_path_output(bytes: &[u8]) -> io::Result<String> {
    let text = decode(bytes)?;
    let path = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(&text);
    if !linux_absolute(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "WSL did not return an absolute Linux path",
        ));
    }
    Ok(path.to_owned())
}

fn unc_component(part: &str) -> bool {
    !part.is_empty()
        && !part.ends_with(['.', ' '])
        && !part.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && !part.chars().any(char::is_control)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn wsl() -> io::Result<Command> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        let root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "Windows SystemRoot is unavailable")
            })?;
        let mut command = Command::new(root.join("System32").join("wsl.exe"));
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        Ok(command)
    }
    #[cfg(not(windows))]
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "WSL requires a Windows host",
    ))
}

fn capture(command: &mut Command, operation: &str) -> io::Result<Vec<u8>> {
    capture_for(command, operation, Duration::from_secs(10))
}

fn capture_for(command: &mut Command, operation: &str, timeout: Duration) -> io::Result<Vec<u8>> {
    const OUTPUT_LIMIT: u64 = 256 * 1024;
    fn collect(pipe: impl Read + Send + 'static) -> mpsc::Receiver<io::Result<Vec<u8>>> {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let result = pipe
                .take(OUTPUT_LIMIT + 1)
                .read_to_end(&mut bytes)
                .and_then(|_| {
                    if bytes.len() as u64 > OUTPUT_LIMIT {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "WSL probe output exceeded its limit",
                        ));
                    }
                    Ok(bytes)
                });
            let _ = sender.send(result);
        });
        receiver
    }

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = collect(child.stdout.take().expect("piped stdout"));
    let stderr = collect(child.stderr.take().expect("piped stderr"));
    let deadline = Instant::now() + timeout;
    let timed_out = || {
        io::Error::new(
            io::ErrorKind::TimedOut,
            format!("{operation} timed out. Check WSL health and retry."),
        )
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(result.err().unwrap_or_else(timed_out));
            }
        }
    };
    let receive = |pipe: mpsc::Receiver<io::Result<Vec<u8>>>| {
        pipe.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| timed_out())?
    };
    let (stdout, stderr) = (receive(stdout)?, receive(stderr)?);
    if status.success() {
        return Ok(stdout);
    }
    let diagnostic = if stderr.is_empty() { &stdout } else { &stderr };
    let diagnostic =
        decode(diagnostic).unwrap_or_else(|_| String::from_utf8_lossy(diagnostic).into_owned());
    Err(io::Error::other(format!(
        "{operation} failed ({status}): {}",
        diagnostic.trim()
    )))
}

fn names(bytes: &[u8]) -> io::Result<Vec<String>> {
    Ok(decode(bytes)?
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

fn decode(bytes: &[u8]) -> io::Result<String> {
    let bad_encoding = || io::Error::new(io::ErrorKind::InvalidData, "Invalid WSL output encoding");
    type DecodeWord = fn([u8; 2]) -> u16;
    let (bytes, endian): (&[u8], DecodeWord) = if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe])
    {
        (rest, u16::from_le_bytes)
    } else if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        (rest, u16::from_be_bytes)
    } else if bytes.contains(&0) {
        (bytes, u16::from_le_bytes)
    } else {
        let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
        return String::from_utf8(bytes.to_vec()).map_err(|_| bad_encoding());
    };
    let (units, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(bad_encoding());
    }
    let units: Vec<_> = units.iter().copied().map(endian).collect();
    String::from_utf16(&units)
        .map(|text| text.trim_end_matches('\0').to_owned())
        .map_err(|_| bad_encoding())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_stalled_wsl_probe_returns_a_bounded_error() {
        let mut command = Command::new("powershell.exe");
        command.args(["-NoProfile", "-Command", "Start-Sleep -Seconds 10"]);
        let start = Instant::now();
        let error =
            capture_for(&mut command, "fixture probe", Duration::from_millis(100)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn discovers_names_from_utf16le_without_confusing_unicode_names() {
        let listing = "Ubuntu Dev\r\n開発\r\n";
        let utf16: Vec<_> = listing.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(names(&utf16).unwrap(), ["Ubuntu Dev", "開発"]);
        assert_eq!(names(listing.as_bytes()).unwrap(), ["Ubuntu Dev", "開発"]);
        assert!(names(&[]).unwrap().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn root_launch_keeps_user_path_and_arguments_separate() {
        let target = WslTarget::new("Ubuntu Dev", "/tmp/a & b", WslUser::Root).unwrap();
        let mut command = target.command("omp").unwrap();
        command.args(["--mode", "rpc-ui", "--add-dir=/tmp/one two"]);
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--distribution",
                "Ubuntu Dev",
                "--user",
                "root",
                "--cd",
                "/tmp/a & b",
                "--exec",
                "/bin/sh",
                "-c",
                r#"cd "$1" || exit; shift; exec "$@""#,
                "omp-gui",
                "/tmp/a & b",
                "omp",
                "--mode",
                "rpc-ui",
                "--add-dir=/tmp/one two",
            ]
        );
        let target = WslTarget::new("Ubuntu Dev", "/tmp/a & b", WslUser::Default).unwrap();
        assert!(
            !target
                .command("omp")
                .unwrap()
                .get_args()
                .any(|arg| arg == "--user")
        );
        assert_eq!(
            target.unc_path().unwrap(),
            PathBuf::from(r"\\wsl.localhost\Ubuntu Dev\tmp\a & b")
        );
    }

    #[test]
    fn path_output_preserves_spaces_and_rejects_non_paths() {
        assert_eq!(linux_path_output(b"/tmp/a \r\n").unwrap(), "/tmp/a ");
        assert!(linux_path_output(b"relative\n").is_err());
        assert!(linux_path_output(b"/tmp/a\nextra\n").is_err());
        let target = WslTarget::new("Ubuntu", "/", WslUser::Default).unwrap();
        assert!(
            target
                .translate_windows_path(Path::new("relative"))
                .is_err()
        );
    }

    #[test]
    fn rejects_ambiguous_windows_paths_and_unsafe_unc_components() {
        for bad in ["--system", "a\\b", "a/b", "..", "a:stream"] {
            assert!(WslTarget::new(bad, "/", WslUser::Default).is_err());
        }
        for bad in [
            "C:/repo",
            "repo",
            "//server/share",
            "/tmp/../repo",
            "/tmp/with\0nul",
        ] {
            assert!(WslTarget::new("Ubuntu", bad, WslUser::Default).is_err());
        }
        let target = WslTarget::new("Ubuntu", "/tmp/a\\b", WslUser::Default).unwrap();
        assert!(target.unc_path().is_err());
        #[cfg(windows)]
        assert!(target.command("omp").is_ok());
    }
}
