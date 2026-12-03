# Host terminal

The host owns one `TerminalManager` and shares it across handlers. Each terminal runs in a Windows ConPTY, with its own input, output, dimensions, and child process. Cargo.lock pins `portable-pty` at `0.9.0`. Windows process termination uses the project's existing `windows-sys` dependency.

## Manager API

```rust
pub type TerminalId = u64;

pub enum TerminalShell {
    PowerShell,
    Wsl { distribution: Option<String> },
    Omp { executable: PathBuf },
}

pub struct SpawnRequest {
    pub cwd: PathBuf,
    pub shell: TerminalShell,
    pub cols: u16,
    pub rows: u16,
}

pub struct TerminalOutput {
    pub bytes: Vec<u8>,
    pub next_cursor: u64,
    pub dropped_bytes: u64,
    pub exit_code: Option<u32>,
    pub output_closed: bool,
}

TerminalManager::new() -> TerminalManager
spawn(&self, request: SpawnRequest) -> io::Result<TerminalId>
write(&self, id: TerminalId, bytes: &[u8]) -> io::Result<()>
resize(&self, id: TerminalId, cols: u16, rows: u16) -> io::Result<()>
output(&self, id: TerminalId, cursor: u64) -> io::Result<TerminalOutput>
kill(&self, id: TerminalId) -> io::Result<()>
remove(&self, id: TerminalId) -> io::Result<()>
```

- The host supplies an authorized, existing, absolute Windows workspace directory. Terminal dimensions are character cells in the range `1..=32767`.
- `PowerShell` starts Windows PowerShell without loading profiles. It sets the process cwd and passes the same path as an environment value to a fixed `Set-Location -LiteralPath` startup command. This preserves paths containing spaces, brackets, or shell metacharacters.
- `Wsl` starts the system `wsl.exe` with optional `--distribution` and a separate `--cd` path argument. It requires a distro that can access the Windows workspace path.
- `Omp` starts the host-selected absolute native `.exe` directly in the workspace for commands such as `/login` and extensions. A temporary `autoResume: false` overlay keeps the CLI separate even when the user's OMP profile enables automatic resume. WSL workspaces translate the same overlay and launch their distro-local CLI.
- When the selected session has a model and belongs to the selected root, **OMP CLI** requests that model for a separate terminal. Both clients display the request. OMP resolves its `--model` selector in that environment. The workbench disables the setup wizard only for that process. An OMP terminal without a selected model follows normal upstream setup.
- Start reading at cursor zero and keep each response's `next_cursor`. The cursor counts raw bytes. Each session keeps the newest 1 MiB. If the requested cursor predates retained output, `dropped_bytes` reports the gap and `bytes` starts at the oldest retained byte. A cursor ahead of output returns `InvalidInput`.
- Forward raw terminal bytes to a VT-capable widget. Forward keystrokes and terminal replies through `write` in order. ConPTY can begin by sending the cursor-position query `ESC [ 6 n`, which the widget answers with `ESC [ row ; col R`. Use a blocking worker for writes and other PTY calls from async handlers.
- `kill` requests process termination and preserves the session for final output. Poll until `exit_code` is available and `output_closed` is true. The exit status and end of output may arrive in either order. `remove` clears a completed entry and its scrollback, and returns `WouldBlock` while the child or reader is still active. The manager caps running and retained entries together at 16. Dropping the manager requests termination for its live children.

## Desktop controls

Choose **+ PowerShell** in an empty Terminal pane to start in the selected Windows root. Once a shell is open, the selector lists terminals for that root. The environment and working directory below the selector identify the active shell. **+ New** offers PowerShell and OMP CLI. To start OMP CLI as the first shell, choose **More → OMP CLI**.

**More** offers refresh, copy, and the actions available for the current process. **Ctrl+C** interrupts a running process. **Stop terminal** asks for confirmation on hosts that support termination. After exit, **Remove** releases the terminal and its retained output.

## Windows verification

Run `cargo test --locked --lib terminal::tests`. The synthetic Windows test opens a real ConPTY, answers the cursor query, sends PowerShell keystrokes, and verifies the literal cwd, resized console dimensions, normal exit status, forced termination, and cleanup on manager drop. Unit tests cover byte-cursor loss and the WSL and OMP launch argument structure.

In the desktop Terminal pane, **Read screen** opens a focused, read-only text snapshot of the visible terminal output. You can select and copy the text. Press Escape or choose **Close** to return keyboard focus to **Read screen**.

To verify the screen-reader path, run `Write-Output 'The silver lantern is ready.'` in a disposable PowerShell terminal and activate **Read screen**. Windows UI Automation exposes a focused read-only edit control with the phrase in its Value and Text patterns. Start Narrator before opening the snapshot and use **Narrator + Alt + X** to see what Narrator spoke. On Windows 11, Speech recap included the read-only control and the exact line from a real ConPTY. [Narrator reading commands](https://support.microsoft.com/en-us/accessibility/windows/narrator/appendix-b-narrator-keyboard-commands-and-touch-gestures)

The desktop terminal draws the IME’s in-progress text at the cursor and keeps it out of ConPTY input and the accessible screen snapshot. A commit sends the resulting UTF-8 text. Enter outside composition sends the terminal’s normal carriage return. With Japanese Basic typing installed, focus a disposable terminal, choose the Japanese Microsoft IME, and type `nihongo` in Hiragana mode. Check that the underlined composition appears, Space converts it, and the first Enter commits `日本語` to the line. A second Enter submits the line. [Microsoft Japanese IME](https://support.microsoft.com/en-us/windows/hardware/input-devices/microsoft-japanese-ime)

For mouse input, open a WSL terminal in a disposable workspace and run `python3 /path/to/tests/fixtures/terminal_mouse.py` using the file’s Linux path. After `MOUSE ready`, click or drag on the terminal grid and scroll over it. The fixture prints the events it receives with one-based column and row numbers and exits after a press, a release, and a wheel event. The headless WSL session fixture also verifies mode changes and exact byte delivery through ConPTY. [XTerm mouse tracking modes](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html#h2-Mouse-Tracking)

On Windows 11 Pro x64 build 26300 with a disposable Alpine WSL2 guest, the native portable window delivered a press and release at column 22, row 10, drag motion and release at column 28, row 13, and a wheel event at column 28, row 13. The guest process reported the cells through ConPTY and returned to the shell. The tested portable ZIP SHA-256 was `be523b38fc3a0126aafd41fc463cf7b95e28c45f67f110842d41d44e311df7a9`.

## Saved OMP history in the terminal

On a phone, use **Terminal line** and **Send line** to enter a command with the device keyboard. **Send text** transmits the exact text without Enter, for example a single key requested by an OMP extension. The terminal surface also accepts direct keystrokes. The buttons below it send Escape, Tab, Ctrl+C, Up, and Down to the running process.

The host can open a saved, detached session in the interactive OMP TUI using its canonical history, primary root, recorded model and context roots. This gives extension workflows that require the TUI access to the same saved work. A fresh OMP terminal still opens an independent session.

Detach a settled engine first. The host checks the OMP session lease before launching the TUI and reserves that history while the terminal is registered. Exit OMP and remove the exited terminal before reopening the session in the workbench. Opening saved history does not request a new turn. The real Windows fixture checks that the saved exchange appears in the TUI and that a second writer is refused.

The same fixture opens a synthetic extension’s `ctx.ui.custom` control, sends a key to that control, and changes the OMP title through the TUI. It checks the change in the original history file. The CLI owns the widget and receives the terminal’s input directly.
