# OMP GUI desktop

Build both siblings with the Windows Rust 1.96 toolchain.

```powershell
cargo build --locked --bin omp-gui --bin omp-host
.\target\debug\omp-gui.exe
```

The native window uses eframe 0.37 with Glow, AccessKit, Windows clipboard integration and external URL handling. egui provides selectable text and native input. The workbench uses pulldown-cmark to turn Markdown into native text runs, HTML parsing for supported OMP form fields, and vt100 for the terminal grid. The Windows build opted for eframe because its draw and input path can implement these surfaces directly without an embedded browser. A screen reader, CJK IME and large-transcript performance still need separate acceptance checks.

## Desktop workflow

- **Projects** groups sessions by workspace and root. Add one absolute root path per line. Use **Edit workspace** to rename, reorder, relocate, add or remove references. New sessions accept an optional `provider/id` model selector, an OMP history path, and compatible context roots.
- Enter a prompt and click **Send** or press **Ctrl+Enter**. The composer offers prompt, steer, follow-up, stop, model, thinking effort, and command controls. The **Session** menu has rename, compact, transcript refresh, and engine detach. The **Events** view exposes recent raw OMP frames for the open session.
- **Review** shows branch, status, staged diff, and unstaged diff. Open **Stage or unstage a file** and enter its exact repository-relative path. **Files** can fill that field or open a selected file and line in a VS Code-compatible executable configured by `OMP_GUI_EDITOR`. Refresh the review if the host rejects a stale token. **Host → Worktrees** creates an isolated checkout and previews cleanup.
- **Terminal** opens a PowerShell or standalone OMP CLI session using the selected root. Use **Expand** for more columns. Click the terminal grid to type, scroll to see history, and use **Copy screen** to copy the visible cells as text. Use the shell's exit command to leave it, then remove the exited terminal. The OMP CLI is a separate session for operations such as `/login` and catalog inspection.
- **Host → Manage OMP** shows the discovered binary, pin, and rollback target. Install, rollback, and custom path changes each require a confirmation. **Host → Providers** lists model selectors and manages the GUI-owned custom provider for the selected root's OMP configuration. The API key is masked in the desktop form.
- **Host → Shut down host** first retrieves the affected sessions and terminals. The confirmation sends the displayed session and terminal IDs. Closing the GUI window leaves the host running.
- **Host → Pair a device** presents a one-time QR URL, local code verification, permissions and revocation when the [HTTPS listener](remote.md) is configured. **Theme** follows the system or selects light or dark.

## Host connection

The desktop reads `%LOCALAPPDATA%\OMP GUI\host.json`, or `host.json` under `OMP_GUI_DATA_DIR` when set. The descriptor supplies a loopback HTTP origin and bearer token. If no compatible host is available, the desktop launches the sibling `omp-host.exe --host` and waits for its descriptor and v1 hello. Host calls run off the UI thread. Requests carry the bearer directly with redirects and proxy discovery disabled. The descriptor and token stay local.

Event polling carries the most recent cursor and host epoch. The desktop requests OMP history when a replay gap is reported and uses the host's pending extension requests as the current dialog list.

## Scope

- The Markdown renderer supports selectable paragraphs, headings, lists, inline and fenced code, quotes, and HTTP(S) links. Images and diagrams appear as text or code. Code files use a monospaced preview.
- The terminal supports an ANSI/VT grid, colors, cursor movement, alternate screens through the parser, Unicode input, basic keyboard controls, paste, resize, and local scrollback. The terminal answers ConPTY cursor-position requests. Mouse reporting and other terminal device-response queries are outside this slice.
- Native dialogs cover confirm, select, input, editor, structured ask and supported form fields. Use the separate OMP CLI for custom controls that require its TUI. Unsupported form controls offer cancellation.

Compared with the November 29, 2026 reference review, the desktop keeps a stacked navigator, a quiet conversation column, a separate review pane and an anchored composer. The default pane widths are 230 and 370 logical pixels, with 8–18 px panel padding, 8 px card corners and Segoe UI/Consolas where available. OMP GUI uses its own purple selection and Windows chrome. ZCode uses broader project navigation and a centered empty-task composer. Below 980 logical pixels, the desktop opens one side pane at a time. [Official ZCode ADE reference](https://zcode.z.ai/en/docs/ADE-tools) · [Workspace imagery](https://zcode.z.ai/content/docs/v2/screenshots/remote-control-entry-20260611-en.png)
