# OMP GUI desktop

Build both siblings with the Windows Rust 1.96 toolchain.

```powershell
cargo build --locked --bin omp-gui --bin omp-host
.\target\debug\omp-gui.exe
```

The native window uses eframe 0.37 with Glow, AccessKit, and default fonts. Enable the eframe `clipboard` and `links` features for the Windows clipboard and opening Markdown links. The desktop uses `ureq` 2 with JSON, Serde, `pulldown-cmark` 0.13, UUID v4, and `vt100` 0.16.

## Desktop workflow

- **Projects** groups sessions by workspace and root. Add one absolute root path per line. The workspace form lets you use Windows or one discovered WSL distribution for the roots in that submission. New sessions accept an optional `provider/id` model selector, an OMP history path, and other roots from the same workspace as context.
- Enter a prompt and click **Send** or press **Ctrl+Enter**. The composer offers prompt, steer, follow-up, stop, model, thinking effort, and command controls. The **Session** menu has rename, compact, transcript refresh, and engine detach. The **Events** view exposes recent raw OMP frames for the open session.
- **Review** shows branch, status, staged diff, and unstaged diff. Open **Stage or unstage a file** and enter its exact repository-relative path. **Files** can fill that field for an open file. Git changes require the current review token. Refresh the review if the host rejects a stale token. Markdown, fenced code, file text, and diff text can be selected.
- **Terminal** opens a PowerShell or standalone OMP CLI session using the selected root. Use **Expand** for more columns. Click the terminal grid to type, scroll to see history, and use **Copy screen** to copy the visible cells as text. Use the shell's exit command to leave it, then remove the exited terminal. The OMP CLI is a separate session for operations such as `/login` and catalog inspection.
- **Host → Manage OMP** shows the discovered binary, pin, and rollback target. Install, rollback, and custom path changes each require a confirmation. **Host → Providers** lists model selectors and manages the GUI-owned custom provider for the selected root's OMP configuration. The API key is masked in the desktop form.
- **Host → Shut down host** first retrieves the affected sessions and terminals. The confirmation sends the displayed session and terminal IDs. Closing the GUI window leaves the host running.

## Host connection

The desktop reads `%LOCALAPPDATA%\OMP GUI\host.json`, or `host.json` under `OMP_GUI_DATA_DIR` when set. The descriptor supplies a loopback HTTP origin and bearer token. If no compatible host is available, the desktop launches the sibling `omp-host.exe --host` and waits for its descriptor and v1 hello. Host calls run off the UI thread. Requests carry the bearer directly with redirects and proxy discovery disabled. The descriptor and token stay local.

Event polling carries the most recent cursor and host epoch. The desktop requests OMP history when a replay gap is reported and uses the host's pending extension requests as the current dialog list.

## Scope

- The Markdown renderer supports selectable paragraphs, headings, lists, inline and fenced code, quotes, and HTTP(S) links. Images and diagrams appear as text or code. Code files use a monospaced preview.
- The terminal supports an ANSI/VT grid, colors, cursor movement, alternate screens through the parser, Unicode input, basic keyboard controls, paste, resize, and local scrollback. The terminal answers ConPTY cursor-position requests. Mouse reporting and other terminal device-response queries are outside this slice.
- Extension confirm, select, input, and editor requests have native dialogs. Other request types can be cancelled.
- Existing workspace editing and native remote pairing controls are outside this desktop slice.

The pane structure and interaction density follow the [official ZCode ADE reference](https://zcode.z.ai/en/docs/ADE-tools). The implementation uses OMP-specific controls, original colors, and Windows UI fonts.
