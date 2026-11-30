use serde_json::Value;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::thread;
use std::time::Duration;
use uuid::Uuid;

const MAX_FRAME_BYTES: usize = 1024 * 1024;
const QUEUE_CAPACITY: usize = 8;
const PROCESS_POLL: Duration = Duration::from_millis(25);

#[derive(Debug)]
pub enum EngineEvent {
    Frame(Value),
    Exited,
    ProtocolError(String),
}

pub struct Engine {
    commands: SyncSender<Vec<u8>>,
    stop: Sender<()>,
    running: Arc<AtomicBool>,
}

impl Engine {
    /// Launches the supplied OMP executable and delivers stdout events in wire order.
    pub fn spawn(
        path: &Path,
        cwd: &Path,
        resume: Option<&str>,
        contexts: &[PathBuf],
        callback: impl Fn(EngineEvent) + Send + 'static,
    ) -> io::Result<Self> {
        Self::spawn_model(path, cwd, resume, contexts, None, callback)
    }

    pub fn spawn_model(
        path: &Path,
        cwd: &Path,
        resume: Option<&str>,
        contexts: &[PathBuf],
        model: Option<&str>,
        callback: impl Fn(EngineEvent) + Send + 'static,
    ) -> io::Result<Self> {
        let path = path.canonicalize()?;
        #[cfg(windows)]
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "OMP requires a native executable",
            ));
        }

        let mut command = Command::new(path);
        command.current_dir(cwd);
        Self::spawn_target(
            command,
            resume,
            contexts,
            model,
            |path| Ok(path.to_path_buf()),
            callback,
        )
    }

    pub(crate) fn close(&self) -> io::Result<()> {
        let _ = self.stop.send(());
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while self.running.load(Ordering::Acquire) {
            if std::time::Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "OMP did not release its session in time",
                ));
            }
            thread::sleep(PROCESS_POLL);
        }
        Ok(())
    }

    pub(crate) fn spawn_target(
        mut command: Command,
        resume: Option<&str>,
        contexts: &[PathBuf],
        model: Option<&str>,
        config_path: impl FnOnce(&Path) -> io::Result<PathBuf>,
        callback: impl Fn(EngineEvent) + Send + 'static,
    ) -> io::Result<Self> {
        if resume == Some("") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "empty OMP session reference",
            ));
        }
        command
            .args(["--mode", "rpc-ui"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if let Some(resume) = resume {
            command.arg(format!("--session={resume}"));
        }
        if let Some(model) = model {
            command.arg(format!("--model={model}"));
        }
        let fresh_config = if resume.is_none() {
            let config = FreshConfig::new()?;
            command.arg("--config").arg(config_path(&config.0)?);
            Some(config)
        } else {
            None
        };
        for context in contexts {
            let mut arg = OsString::from("--add-dir=");
            arg.push(context);
            command.arg(arg);
        }
        #[cfg(windows)]
        let job = {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

            command.creation_flags(CREATE_NO_WINDOW);
            windows_job::Job::new()?
        };

        let mut process = Process {
            child: command.spawn()?,
            _fresh_config: fresh_config,
            #[cfg(windows)]
            job,
        };
        #[cfg(windows)]
        process.job.assign(&process.child)?;

        let (stop, cancel) = mpsc::channel();
        let (finished, termination) = mpsc::channel();
        let (commands, queued) = mpsc::sync_channel::<Vec<u8>>(QUEUE_CAPACITY);
        let mut stdin = process.child.stdin.take().expect("piped OMP stdin");
        let stdout = process.child.stdout.take().expect("piped OMP stdout");
        let running = Arc::new(AtomicBool::new(true));

        let process_running = running.clone();
        thread::Builder::new()
            .name("omp-process".into())
            .spawn(move || {
                let result = loop {
                    match process.child.try_wait() {
                        Ok(None) => {}
                        done => break done.map(|_| ()),
                    }
                    match cancel.recv_timeout(PROCESS_POLL) {
                        Err(RecvTimeoutError::Timeout) => {}
                        _ => {
                            let _ = process.child.kill();
                            break process.child.wait().map(|_| ());
                        }
                    }
                };
                // Closing the Windows job frees pipes still held by descendants.
                drop(process);
                process_running.store(false, Ordering::Release);
                let _ = finished.send(result);
            })?;

        let reader_stop = stop.clone();
        let writer_stop = stop.clone();
        let writer_running = running.clone();
        let engine = Self {
            commands,
            stop,
            running,
        };
        let writer =
            thread::Builder::new()
                .name("omp-stdin".into())
                .spawn(move || -> io::Result<()> {
                    while writer_running.load(Ordering::Acquire) {
                        let frame = match queued.recv_timeout(PROCESS_POLL) {
                            Ok(frame) if writer_running.load(Ordering::Acquire) => frame,
                            Err(RecvTimeoutError::Timeout) => continue,
                            _ => break,
                        };
                        if let Err(err) = stdin.write_all(&frame) {
                            writer_running.store(false, Ordering::Release);
                            let _ = writer_stop.send(());
                            return Err(err);
                        }
                    }
                    Ok(())
                })?;
        thread::Builder::new()
            .name("omp-stdout".into())
            .spawn(move || {
                if let Err(err) = read_frames(BufReader::new(stdout), &callback) {
                    let _ = reader_stop.send(());
                    protocol_error(&callback, format!("OMP stdout read failed: {err}"));
                }
                let terminated = termination.recv();
                match writer.join() {
                    Ok(Ok(())) => {}
                    Ok(Err(err)) => {
                        protocol_error(&callback, format!("OMP stdin write failed: {err}"));
                    }
                    Err(_) => protocol_error(&callback, "OMP stdin writer stopped"),
                }
                match terminated {
                    Ok(Ok(())) => callback(EngineEvent::Exited),
                    Ok(Err(err)) => {
                        protocol_error(&callback, format!("OMP process wait failed: {err}"))
                    }
                    Err(_) => protocol_error(&callback, "OMP process supervisor stopped"),
                }
            })?;
        Ok(engine)
    }

    /// Enqueues one frame without waiting for pipe I/O. A full queue returns WouldBlock.
    pub fn send(&mut self, command: &Value) -> io::Result<()> {
        if !self.running.load(Ordering::Acquire) {
            return Err(closed_command_stream());
        }
        if !command.is_object() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "OMP command must be a JSON object",
            ));
        }

        let mut frame = CommandFrame(Vec::new());
        serde_json::to_writer(&mut frame, command)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
        frame.0.push(b'\n');
        match self.commands.try_send(frame.0) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "OMP command queue is full",
            )),
            Err(TrySendError::Disconnected(_)) => Err(closed_command_stream()),
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        let _ = self.stop.send(());
    }
}

fn closed_command_stream() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "OMP command stream is closed")
}

struct Process {
    child: Child,
    _fresh_config: Option<FreshConfig>,
    #[cfg(windows)]
    job: windows_job::Job,
}

impl Drop for Process {
    fn drop(&mut self) {
        // Also covers failure during job assignment or thread creation.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) struct FreshConfig(PathBuf);

impl FreshConfig {
    pub(crate) fn new() -> io::Result<Self> {
        let path = std::env::temp_dir().join(format!("omp-gui-{}.yml", Uuid::new_v4()));
        let mut file = File::create_new(&path)?;
        let config = Self(path);
        let written = file.write_all(b"autoResume: false\n");
        drop(file);
        written?;
        Ok(config)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for FreshConfig {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct CommandFrame(Vec<u8>);

impl Write for CommandFrame {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() >= MAX_FRAME_BYTES - self.0.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "OMP command exceeds 1 MiB frame limit",
            ));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn read_frames(mut input: impl BufRead, callback: &impl Fn(EngineEvent)) -> io::Result<()> {
    let mut line = Vec::new();
    let mut oversized = false;
    loop {
        let buf = match input.fill_buf() {
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if buf.is_empty() {
            if !line.is_empty() {
                protocol_error(callback, "OMP stdout ended with an incomplete frame");
            }
            return Ok(());
        }

        let end = buf.iter().position(|&b| b == b'\n');
        let bytes = &buf[..end.unwrap_or(buf.len())];
        if !oversized {
            if bytes.len() >= MAX_FRAME_BYTES - line.len() {
                protocol_error(callback, "OMP stdout frame exceeds 1 MiB");
                oversized = true;
                line.clear();
            } else {
                line.extend_from_slice(bytes);
            }
        }

        let consumed = bytes.len() + usize::from(end.is_some());
        input.consume(consumed);
        if end.is_some() {
            if !oversized && !line.iter().all(u8::is_ascii_whitespace) {
                match serde_json::from_slice::<Value>(&line) {
                    Ok(value) if value.is_object() => callback(EngineEvent::Frame(value)),
                    _ => protocol_error(callback, "OMP stdout frame is not a JSON object"),
                }
            }
            line.clear();
            oversized = false;
        }
    }
}

fn protocol_error(callback: &impl Fn(EngineEvent), message: impl Into<String>) {
    callback(EngineEvent::ProtocolError(message.into()));
}

#[cfg(windows)]
mod windows_job {
    use std::io;
    use std::mem::{size_of_val, zeroed};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::process::Child;
    use std::ptr::null;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    pub(super) struct Job(OwnedHandle);

    impl Job {
        pub(super) fn new() -> io::Result<Self> {
            // SAFETY: null security attributes and name create a private non-inheritable job.
            let raw = unsafe { CreateJobObjectW(null(), null()) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: CreateJobObjectW returned a new handle; all-zero limits are valid.
            let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: job and matching information buffer remain live for the duration of the call.
            let result = unsafe {
                SetInformationJobObject(
                    handle.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                )
            };
            if result == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(handle))
        }

        pub(super) fn assign(&self, child: &Child) -> io::Result<()> {
            // SAFETY: both arguments are borrowed live handles of the required types.
            if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle()) }
                == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }
}
