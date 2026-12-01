use crate::engine::FreshConfig;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, BorrowedHandle, OwnedHandle};
use std::{
    collections::{HashMap, VecDeque},
    io::{self, Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
};

const MAX_SESSIONS: usize = 16;
const SCROLLBACK_BYTES: usize = 1024 * 1024;

pub type TerminalId = u64;

#[derive(Clone, Debug)]
pub enum TerminalShell {
    PowerShell,
    Wsl {
        distribution: Option<String>,
    },
    Omp {
        executable: PathBuf,
    },
    WslWorkspace {
        target: crate::wsl::WslTarget,
        executable: Option<String>,
    },
}

#[derive(Clone, Debug)]
pub struct SpawnRequest {
    pub cwd: PathBuf,
    pub shell: TerminalShell,
    pub purpose: TerminalPurpose,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Clone, Debug, Default)]
pub enum TerminalPurpose {
    #[default]
    Normal,
    FreshWithModel(String),
    Resume(OmpResume),
    ProviderLogin(Option<String>),
}

impl TerminalPurpose {
    fn configure(&self, command: &mut CommandBuilder) {
        match self {
            Self::Normal => {}
            Self::FreshWithModel(model) => command.arg(format!("--model={model}")),
            Self::Resume(resume) => resume.configure(command),
            Self::ProviderLogin(provider) => {
                command.arg("login");
                if let Some(provider) = provider {
                    command.arg(provider);
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct OmpResume {
    pub path: String,
    pub contexts: Vec<PathBuf>,
}

impl OmpResume {
    fn configure(&self, command: &mut CommandBuilder) {
        command.arg(format!("--session={}", self.path));
        for root in &self.contexts {
            let mut arg = std::ffi::OsString::from("--add-dir=");
            arg.push(root);
            command.arg(arg);
        }
    }
}

#[derive(Debug)]
pub struct TerminalOutput {
    pub bytes: Vec<u8>,
    pub next_cursor: u64,
    pub dropped_bytes: u64,
    pub exit_code: Option<u32>,
    pub output_closed: bool,
}

#[derive(Default)]
pub struct TerminalManager {
    sessions: Mutex<Sessions>,
}

#[derive(Default)]
struct Sessions {
    next_id: TerminalId,
    entries: HashMap<TerminalId, Arc<Session>>,
}

struct Session {
    live: Mutex<Option<Live>>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    output: Arc<Mutex<Scrollback>>,
}

struct Live {
    master: Box<dyn MasterPty + Send>,
    killer: Option<ProcessKiller>,
    _omp_config: Option<FreshConfig>,
}

#[derive(Default)]
struct Scrollback {
    bytes: VecDeque<u8>,
    end: u64,
    exit: Option<io::Result<u32>>,
    closed: bool,
}

impl TerminalManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spawn(&self, request: SpawnRequest) -> io::Result<TerminalId> {
        let size = pty_size(request.cols, request.rows)?;
        let is_omp = matches!(
            &request.shell,
            TerminalShell::Omp { .. }
                | TerminalShell::WslWorkspace {
                    executable: Some(_),
                    ..
                }
        );
        if !matches!(request.purpose, TerminalPurpose::Normal) && !is_omp {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This terminal action requires OMP",
            ));
        }
        let omp_config = match &request.purpose {
            TerminalPurpose::Normal if is_omp => Some(FreshConfig::new(false)?),
            TerminalPurpose::FreshWithModel(_) => Some(FreshConfig::new(true)?),
            _ => None,
        };
        let command = shell_command(request, omp_config.as_ref())?;
        let mut sessions = self.sessions.lock().unwrap();
        if sessions.entries.len() >= MAX_SESSIONS {
            return Err(io::Error::other("Terminal limit reached"));
        }
        let id = sessions.next_id;
        sessions.next_id = id
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Terminal IDs exhausted"))?;
        let pair = native_pty_system()
            .openpty(size)
            .map_err(io::Error::other)?;
        let reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let writer = pair.master.take_writer().map_err(io::Error::other)?;
        let output = Arc::new(Mutex::new(Scrollback::default()));
        let read_output = Arc::clone(&output);
        thread::Builder::new()
            .name(format!("terminal-{id}-read"))
            .spawn(move || read_pty(reader, &read_output))?;

        let mut child = pair
            .slave
            .spawn_command(command)
            .map_err(io::Error::other)?;
        drop(pair.slave);
        let killer = ProcessKiller::new(&*child).inspect_err(|_| {
            let _ = child.kill();
        })?;
        let session = Arc::new(Session {
            live: Mutex::new(Some(Live {
                master: pair.master,
                killer: Some(killer),
                _omp_config: omp_config,
            })),
            writer: Mutex::new(Some(writer)),
            output,
        });
        let waiting = Arc::clone(&session);
        if let Err(error) = thread::Builder::new()
            .name(format!("terminal-{id}-wait"))
            .spawn(move || {
                let exit = child.wait().map(|status| status.exit_code());
                waiting.close_pty();
                waiting.output.lock().unwrap().exit = Some(exit);
            })
        {
            let _ = session.kill();
            session.close_pty();
            return Err(error);
        }

        sessions.entries.insert(id, session);
        Ok(id)
    }

    pub fn write(&self, id: TerminalId, bytes: &[u8]) -> io::Result<()> {
        let session = self.session(id)?;
        let mut writer = session.writer.lock().unwrap();
        let writer = writer.as_mut().ok_or_else(terminal_closed)?;
        writer.write_all(bytes)?;
        writer.flush()
    }

    pub fn resize(&self, id: TerminalId, cols: u16, rows: u16) -> io::Result<()> {
        let size = pty_size(cols, rows)?;
        let session = self.session(id)?;
        let live = session.live.lock().unwrap();
        live.as_ref()
            .ok_or_else(terminal_closed)?
            .master
            .resize(size)
            .map_err(io::Error::other)
    }

    pub fn output(&self, id: TerminalId, cursor: u64) -> io::Result<TerminalOutput> {
        self.session(id)?.output.lock().unwrap().snapshot(cursor)
    }

    pub fn kill(&self, id: TerminalId) -> io::Result<()> {
        self.session(id)?.kill()
    }

    pub fn remove(&self, id: TerminalId) -> io::Result<()> {
        let mut sessions = self.sessions.lock().unwrap();
        let session = sessions.entries.get(&id).ok_or_else(unknown_terminal)?;
        let output = session.output.lock().unwrap();
        if output.exit.is_none() || !output.closed {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Terminal is still closing or running",
            ));
        }
        drop(output);
        sessions.entries.remove(&id);
        Ok(())
    }

    fn session(&self, id: TerminalId) -> io::Result<Arc<Session>> {
        self.sessions
            .lock()
            .unwrap()
            .entries
            .get(&id)
            .cloned()
            .ok_or_else(unknown_terminal)
    }
}

impl Drop for TerminalManager {
    fn drop(&mut self) {
        for session in self.sessions.get_mut().unwrap().entries.values() {
            let _ = session.kill();
        }
    }
}

impl Session {
    fn kill(&self) -> io::Result<()> {
        let mut live = self.live.lock().unwrap();
        if let Some(live) = live.as_mut()
            && let Some(killer) = live.killer.as_mut()
        {
            killer.kill()?;
            live.killer = None;
        }
        Ok(())
    }

    fn close_pty(&self) {
        let live = self.live.lock().unwrap().take();
        // ConPTY can flush output while closing. Leave the reader running.
        drop(live);
        self.writer.lock().unwrap().take();
    }
}

#[cfg(windows)]
struct ProcessKiller(OwnedHandle);

#[cfg(windows)]
impl ProcessKiller {
    fn new(child: &dyn Child) -> io::Result<Self> {
        let raw = child
            .as_raw_handle()
            .ok_or_else(|| io::Error::other("ConPTY child has no process handle"))?;
        // SAFETY: The child owns this process handle for the duration of the duplication.
        let handle = unsafe { BorrowedHandle::borrow_raw(raw) };
        handle.try_clone_to_owned().map(Self)
    }

    fn kill(&mut self) -> io::Result<()> {
        use windows_sys::Win32::{
            Foundation::WAIT_OBJECT_0,
            System::Threading::{TerminateProcess, WaitForSingleObject},
        };

        // portable-pty 0.9.0's Windows killer reverses the TerminateProcess result.
        let handle = self.0.as_raw_handle();
        // SAFETY: The owned process handle stays valid for both calls.
        if unsafe { TerminateProcess(handle, 1) } != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0 {
            return Ok(());
        }
        Err(error)
    }
}

#[cfg(not(windows))]
struct ProcessKiller(Box<dyn portable_pty::ChildKiller + Send + Sync>);

#[cfg(not(windows))]
impl ProcessKiller {
    fn new(child: &dyn Child) -> io::Result<Self> {
        Ok(Self(child.clone_killer()))
    }

    fn kill(&mut self) -> io::Result<()> {
        self.0.kill()
    }
}

impl Scrollback {
    fn append(&mut self, bytes: &[u8]) {
        self.end += bytes.len() as u64;
        let bytes = &bytes[bytes.len().saturating_sub(SCROLLBACK_BYTES)..];
        let discard = (self.bytes.len() + bytes.len()).saturating_sub(SCROLLBACK_BYTES);
        self.bytes.drain(..discard);
        self.bytes.extend(bytes);
    }

    fn snapshot(&self, cursor: u64) -> io::Result<TerminalOutput> {
        if cursor > self.end {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Terminal cursor is ahead of output",
            ));
        }
        let start = self.end - self.bytes.len() as u64;
        let offset = cursor.saturating_sub(start) as usize;
        let exit_code = match &self.exit {
            Some(Ok(code)) => Some(*code),
            Some(Err(error)) if self.closed && cursor == self.end => {
                return Err(io::Error::new(error.kind(), error.to_string()));
            }
            _ => None,
        };
        Ok(TerminalOutput {
            bytes: self.bytes.range(offset..).copied().collect(),
            next_cursor: self.end,
            dropped_bytes: start.saturating_sub(cursor),
            exit_code,
            output_closed: self.closed,
        })
    }
}

fn read_pty(mut reader: impl Read, output: &Mutex<Scrollback>) {
    let mut buffer = [0; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => output.lock().unwrap().append(&buffer[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    output.lock().unwrap().closed = true;
}

fn shell_command(
    request: SpawnRequest,
    omp_config: Option<&FreshConfig>,
) -> io::Result<CommandBuilder> {
    if let TerminalShell::WslWorkspace { target, executable } = &request.shell {
        let child = target.command(executable.as_deref().unwrap_or("/bin/sh"))?;
        let mut command = CommandBuilder::new(child.get_program());
        command.args(child.get_args());
        if let Some(config) = omp_config {
            command.arg("--config");
            command.arg(target.translate_windows_path(config.path())?);
        } else if executable.is_none() {
            command.arg("-il");
        }
        request.purpose.configure(&mut command);
        return Ok(command);
    }
    if !request.cwd.is_absolute() || !request.cwd.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Terminal cwd must be an existing absolute directory",
        ));
    }
    let system32 = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "Windows SystemRoot is unavailable")
        })?
        .join("System32");
    let mut command = match request.shell {
        TerminalShell::PowerShell => {
            let mut command =
                CommandBuilder::new(system32.join("WindowsPowerShell/v1.0/powershell.exe"));
            // Windows PowerShell can fall back to its install directory for a cwd containing wildcards.
            command.env("OMP_GUI_TERMINAL_CWD", &request.cwd);
            command.args([
                "-NoLogo",
                "-NoProfile",
                "-NoExit",
                "-Command",
                "try { Set-Location -LiteralPath $env:OMP_GUI_TERMINAL_CWD -ErrorAction Stop } catch { Write-Error $_; exit 1 } finally { Remove-Item Env:OMP_GUI_TERMINAL_CWD }",
            ]);
            command
        }
        TerminalShell::Wsl { distribution } => {
            let mut command = CommandBuilder::new(system32.join("wsl.exe"));
            if let Some(name) = distribution {
                if name.trim().is_empty()
                    || name.starts_with('-')
                    || name.chars().any(char::is_control)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Invalid WSL distribution name",
                    ));
                }
                command.arg("--distribution");
                command.arg(name);
            }
            command.arg("--cd");
            command.arg(&request.cwd);
            command
        }
        TerminalShell::Omp { executable } => {
            if !executable.is_absolute()
                || !executable.is_file()
                || !executable
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "OMP requires an absolute path to a native .exe",
                ));
            }
            CommandBuilder::new(executable)
        }
        TerminalShell::WslWorkspace { .. } => {
            unreachable!("configured before native cwd validation")
        }
    };
    if let Some(config) = omp_config {
        command.arg("--config");
        command.arg(config.path());
    }
    request.purpose.configure(&mut command);
    command.cwd(request.cwd);
    Ok(command)
}

fn pty_size(cols: u16, rows: u16) -> io::Result<PtySize> {
    let max = i16::MAX as u16;
    if !(1..=max).contains(&cols) || !(1..=max).contains(&rows) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Terminal size must be between 1 and 32767 per dimension",
        ));
    }
    Ok(PtySize {
        cols,
        rows,
        pixel_width: 0,
        pixel_height: 0,
    })
}

fn unknown_terminal() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "Unknown terminal")
}

fn terminal_closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "Terminal is closed")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use std::time::{Duration, Instant};

    #[test]
    fn scrollback_reports_exact_cursor_loss() {
        let mut output = Scrollback::default();
        output.append(&vec![b'a'; SCROLLBACK_BYTES]);
        output.append(b"end");
        let snapshot = output.snapshot(1).unwrap();
        assert_eq!(snapshot.dropped_bytes, 2);
        assert_eq!(snapshot.next_cursor, SCROLLBACK_BYTES as u64 + 3);
        assert_eq!(snapshot.bytes.len(), SCROLLBACK_BYTES);
        assert!(snapshot.bytes.ends_with(b"end"));
        assert!(
            output
                .snapshot(snapshot.next_cursor)
                .unwrap()
                .bytes
                .is_empty()
        );
        assert_eq!(
            output
                .snapshot(snapshot.next_cursor + 1)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[cfg(windows)]
    #[test]
    fn alternate_shells_use_structured_arguments() {
        use std::ffi::OsStr;

        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("cwd with spaces & brackets []");
        std::fs::create_dir(&cwd).unwrap();
        let request = |shell| SpawnRequest {
            cwd: cwd.clone(),
            shell,
            purpose: TerminalPurpose::Normal,
            cols: 80,
            rows: 24,
        };
        let exe = std::env::current_exe().unwrap();
        let config = FreshConfig::new(true).unwrap();
        let mut with_model = request(TerminalShell::Omp {
            executable: exe.clone(),
        });
        with_model.purpose = TerminalPurpose::FreshWithModel("fixture/fixture-model".into());
        let omp = shell_command(with_model, Some(&config)).unwrap();
        assert_eq!(
            omp.get_argv(),
            &[
                exe.into_os_string(),
                OsStr::new("--config").into(),
                config.path().as_os_str().into(),
                OsStr::new("--model=fixture/fixture-model").into()
            ]
        );
        assert_eq!(omp.get_cwd().unwrap(), cwd.as_os_str());
        assert_eq!(
            std::fs::read_to_string(config.path()).unwrap(),
            "autoResume: false\nstartup:\n  setupWizard: false\n"
        );

        let wsl = shell_command(
            request(TerminalShell::Wsl {
                distribution: Some("Local Dev".into()),
            }),
            None,
        )
        .unwrap();
        assert_eq!(
            &wsl.get_argv()[1..],
            [
                OsStr::new("--distribution"),
                OsStr::new("Local Dev"),
                OsStr::new("--cd"),
                cwd.as_os_str(),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn conpty_accepts_input_and_reports_resize_exit_and_kill() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("omp conpty [cwd] & test");
        std::fs::create_dir(&cwd).unwrap();
        let manager = TerminalManager::new();
        let request = || SpawnRequest {
            cwd: cwd.clone(),
            shell: TerminalShell::PowerShell,
            purpose: TerminalPurpose::Normal,
            cols: 80,
            rows: 24,
        };
        let mut cursor = 0;
        let mut bytes = Vec::new();
        let mut answered_cursor_query = false;
        let mut collect = |id, ready: fn(&TerminalOutput, &[u8]) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                let output = manager.output(id, cursor).unwrap();
                cursor = output.next_cursor;
                assert_eq!(output.dropped_bytes, 0);
                bytes.extend_from_slice(&output.bytes);
                if !answered_cursor_query && bytes.windows(4).any(|part| part == b"\x1b[6n") {
                    manager.write(id, b"\x1b[1;1R").unwrap();
                    answered_cursor_query = true;
                }
                if ready(&output, &bytes) {
                    return output;
                }
                assert!(
                    Instant::now() < deadline,
                    "terminal timed out: {output:?}, {}",
                    String::from_utf8_lossy(&bytes)
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let id = manager.spawn(request()).unwrap();
        collect(id, |_, bytes| {
            bytes.ends_with(b"> ") || bytes.windows(5).any(|part| part == b"> \x1b[")
        });
        manager.resize(id, 110, 40).unwrap();
        manager.write(id, b"[Console]::WriteLine((('OMP-' + 'PTY|{0}|{1}|{2}') -f (Get-Item -LiteralPath (Get-Location).Path).Name, [Console]::WindowWidth, [Console]::WindowHeight))\r").unwrap();
        collect(id, |_, bytes| {
            let expected = b"OMP-PTY|omp conpty [cwd] & test|110|40";
            bytes.windows(expected.len()).any(|part| part == expected)
        });
        manager.write(id, b"exit 37\r").unwrap();
        assert_eq!(
            collect(id, |output, _| output.output_closed
                && output.exit_code.is_some())
            .exit_code,
            Some(37)
        );
        manager.remove(id).unwrap();
        assert_eq!(
            manager.output(id, 0).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );

        let other = manager.spawn(request()).unwrap();
        manager.kill(other).unwrap();
        manager.kill(other).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let output = manager.output(other, 0).unwrap();
            if output.output_closed && output.exit_code.is_some() {
                assert_ne!(output.exit_code, Some(0));
                break;
            }
            assert!(Instant::now() < deadline, "kill timed out: {output:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
        manager.remove(other).unwrap();

        let last = manager.spawn(request()).unwrap();
        let session = manager.session(last).unwrap();
        drop(manager);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let output = session.output.lock().unwrap().snapshot(0).unwrap();
            if output.output_closed && output.exit_code.is_some() {
                assert_ne!(output.exit_code, Some(0));
                break;
            }
            assert!(
                Instant::now() < deadline,
                "manager drop timed out: {output:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
