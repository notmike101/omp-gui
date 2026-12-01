# OMP GUI desktop

Build both siblings with the Windows Rust 1.96 toolchain.

```powershell
cargo build --locked --bin omp-gui --bin omp-host
.\target\debug\omp-gui.exe
```

The native window uses eframe 0.37 with Glow, AccessKit, Windows clipboard integration and external URL handling. egui provides selectable text and native input. The workbench uses pulldown-cmark to turn Markdown into native text runs, HTML parsing for supported OMP form fields, and vt100 for the terminal grid. The Windows build opted for eframe because its draw and input path can implement these surfaces directly without an embedded browser. The Windows build uses installed CJK fallback fonts when available. Keyboard zoom uses **Ctrl+Plus**, **Ctrl+Minus**, and **Ctrl+0**.

## Desktop workflow

- **Projects** groups sessions by workspace and root. Add one absolute root path per line. Use **Edit workspace** to rename, reorder, relocate, add or remove references. New sessions accept an optional `provider/id` model selector, an OMP history path, and compatible context roots. Returning to a root restores its last session, side tab, file preview, and review view. Transcript and event scroll positions are saved by session.
- Enter a prompt and click **Send** or press **Ctrl+Enter**. The composer supports text, images, prompt, steer and follow-up. Text drafts synchronize through the host and keep conflicting local edits for review. Use **Ctrl+K** for workspaces, sessions and commands, and **Ctrl+F** to search the loaded transcript. The **Session** menu exposes canonical history actions, compaction and engine detachment. **Events** shows the recent upstream frames for the open session.
- **Review** shows staged and unstaged changes, per-file actions and unified or split diffs. File and hunk operations use the selected file’s revision. Discard requires confirmation. **Files** searches registered roots and can open a selected file and line in a VS Code-compatible executable configured by `OMP_GUI_EDITOR`. **Host → Worktrees** creates an isolated checkout for the selected Windows or WSL root and labels the environment during creation and cleanup.
- **Terminal** shows **PowerShell** for a Windows root and **WSL shell** for a Linux root. Both clients show the environment and working directory of the running process. Use **Expand** for more columns. Click the terminal grid to type, scroll to see history, and use **Copy screen** to copy the visible cells as text. Use the shell's exit command to leave it, then remove the exited terminal. The independent **+ OMP CLI** starts a separate session. For the same saved history, detach the engine, then choose **Session → Open same saved history in OMP TUI**. Exit OMP and remove that terminal before choosing **Reattach in workbench**. Browser handoff requires both Terminal and Session actions permissions.
- **Host → Manage OMP** shows the discovered binary, pin, upstream release check and rollback target for the selected Windows or WSL environment. Install, rollback and custom path changes each require a confirmation. For WSL, enter an absolute Linux executable path. Rollback can restore the default OMP from PATH. **Host → Providers** lists model selectors and manages the GUI-owned custom provider in the selected OMP environment. The API key is masked in the desktop form. **Host → OMP environment management** inspects and edits scoped OMP resources and settings. [Desktop management](desktop-management.md)
- **Host → Provider sign-in** runs upstream `omp login` for the selected root and environment. OMP loads that environment’s provider extensions and may open a browser on the workstation. Browser sign-in requires both Admin and Terminal permissions.
- **Stop terminal** confirms the target and stops that process. Output and exit status remain visible until **Remove**. **Ctrl+C** sends an interrupt to the terminal instead.
- **New session** shows the selected execution environment and directory before starting OMP. Both clients identify when an existing session uses that directory. Use **Worktrees** to register an isolated Git checkout and select its root for the session.
- **Host → Shut down host** first retrieves the affected sessions and terminals. The confirmation sends the displayed session and terminal IDs. Closing the GUI window leaves the host running.
- **Host → Pair a device** presents a one-time QR URL, local code verification, permissions and revocation when the [HTTPS listener](remote.md) is configured. **Theme** follows the system or selects light or dark. **High contrast** and **Reduce motion** can be enabled independently and also follow Windows accessibility settings. Reduced motion disables workbench animations, kinetic and animated scrolling, and the blinking text cursor.

While Windows contrast is on, the desktop uses the Windows window, text, link and highlight colors. Terminal text uses the Windows foreground and background in this mode, including output that asks for low-contrast ANSI colors. The **Theme** menu labels controls supplied by Windows. When Windows contrast is turned off, the app returns to its selected theme and accessibility preferences. [Windows system colors](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getsyscolor#windows-1011-system-colors)

## Host connection

The desktop reads `%LOCALAPPDATA%\OMP GUI\host.json`, or `host.json` under `OMP_GUI_DATA_DIR` when set. The descriptor supplies a loopback HTTP origin and bearer token. If no compatible host is available, the desktop launches the sibling `omp-host.exe --host` and waits for its descriptor and v1 hello. Host calls run off the UI thread. Requests carry the bearer directly with redirects and proxy discovery disabled. The descriptor and token stay local.

Event polling carries the most recent cursor and host epoch. The desktop requests OMP history when a replay gap is reported and uses the host's pending extension requests as the current dialog list.

## Scope

- The Markdown renderer supports selectable paragraphs, headings, lists, inline and fenced code, quotes, and HTTP(S) links. Images and diagrams appear as text or code. Code files use a monospaced preview.
- The terminal supports an ANSI/VT grid, colors, cursor movement, alternate screens, Unicode input, keyboard controls, paste, resize, and local scrollback. It answers ConPTY cursor-position requests. When a program enables xterm mouse tracking, the terminal reports the requested clicks, motion, and wheel input. Hold **Shift** while scrolling to browse local scrollback. [Terminal verification](terminal.md#windows-verification)
- Native dialogs cover confirm, select, input, editor, structured ask and supported form fields. Use the separate OMP CLI for custom controls that require its TUI. Unsupported form controls offer cancellation.

Compared with the November 29, 2026 reference review, the desktop keeps a stacked navigator, a quiet conversation column, a separate review pane and an anchored composer. The default pane widths are 230 and 370 logical pixels, with 8–18 px panel padding, 8 px card corners and Segoe UI/Consolas where available. OMP GUI uses its own purple selection and Windows chrome. ZCode uses broader project navigation and a centered empty-task composer. Below 980 logical pixels, the desktop opens one side pane at a time. [Official ZCode ADE reference](https://zcode.z.ai/en/docs/ADE-tools) · [Workspace imagery](https://zcode.z.ai/content/docs/v2/screenshots/remote-control-entry-20260611-en.png)

The November 30 reference check compared ZCode’s remote handoff and the Codex app’s per-task choice of local checkout or worktree. OMP GUI keeps the selected project, workspace, root and OMP session visible through the desktop/mobile handoff. An isolated worktree becomes a named root in the project, and cleanup follows a preview of the exact checkout. [ZCode welcome](https://zcode.z.ai/en/docs/welcome) · [ZCode remote control](https://zcode.z.ai/en/docs/remote-control) · [Codex worktrees](https://learn.chatgpt.com/docs/environments/git-worktrees) · [Codex project and mobile thread workflows](https://developers.openai.com/blog/mastering-codex-remote-for-engineering)
