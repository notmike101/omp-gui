# OMP GUI desktop

Build both siblings with the Windows Rust 1.96 toolchain.

```powershell
cargo build --locked --bin omp-gui --bin omp-host
.\target\debug\omp-gui.exe
```

The native window uses eframe 0.37 with Glow, AccessKit, Windows clipboard integration and external URL handling. egui provides selectable text and native input. The workbench uses pulldown-cmark to turn Markdown into native text runs, HTML parsing for supported OMP form fields, and vt100 for the terminal grid. The Windows build opted for eframe because its draw and input path can implement these surfaces directly without an embedded browser. The Windows build uses installed CJK fallback fonts when available. Keyboard zoom uses **Ctrl+Plus**, **Ctrl+Minus**, and **Ctrl+0**.

![Dark desktop workbench with a file watcher discussion and a draft](images/desktop-conversation.png)

## Desktop workflow

The first session opens with Projects and the conversation visible. **Settings** at the bottom of Projects opens a separate area for OMP configuration, appearance, and host and provider controls. When Projects is hidden, choose **Settings** from the header. **Back to workbench** returns to the same session and draft. The **Commands** row opens the command palette. With Projects hidden, use the search icon in the header or press **Ctrl+K**. The project rail runs the full height of the window. The header above the conversation identifies the checkout and session. Focus or hover over the title for the full path, or activate it to copy the path. Select **Review**, **Files**, or **Terminal** in the header to open that tool. Select the active tool again to return to the conversation.

At 980 logical pixels and above, drag the divider to size a docked tool, or choose **Expand** to use the window. At narrower widths the tool uses the main area automatically. **Back to conversation** returns to the draft. Existing saved pane and theme choices take precedence over fresh-install defaults.

- **Projects** groups sessions by workspace and root. Use **Manage → Add workspace** and enter one absolute root path per line. Hover or keyboard-focus a session to reveal its actions, or right-click it. Open **Edit workspace** from the workspace row menu to rename, reorder, relocate, add or remove references. New sessions accept an optional `provider/id` model selector, an OMP history path, and compatible context roots. Returning to a root restores its last session, side tab, file preview, and review view. Transcript and event scroll positions are saved by session.
- Open an older session from the command palette after removing or relocating its root reference. The original directory remains visible, and **Browse saved transcript** opens its saved conversation. With a relocated root, **Open registered checkout** switches files and review to the new directory. Start a new session there, or restore the original registration to continue in the old session. If a context root moved, restore its original registration before continuing the session.
- Enter a prompt and click **Send** or press **Ctrl+Enter**. The composer supports text, images, prompt, steer and follow-up. Text drafts synchronize through the host and keep conflicting local edits for review. Use **Ctrl+K** for workspaces, sessions and commands, and **Ctrl+F** to search the loaded transcript. The model menu beside **Send** holds delivery mode and thinking effort. During an active run, **Stop** appears beside the send action. The **Session** menu exposes canonical history actions, compaction and engine detachment. **Session → Events** shows the recent upstream frames for the open session.
- **Switch model** in the composer and **Alt+P** open OMP's ranked model picker. Search by name, use `provider/` to narrow to a provider, or press **Ctrl+P** for quick roles. The selected row shows the model's available thinking levels and any context-window conflict.
- **Session → Clear conversation** starts with empty context in the current settled OMP session. Its identity, model, and saved history stay associated with the conversation. The GUI clears the visible messages only after OMP confirms the reset.
- **Review** shows staged and unstaged changes, per-file actions and unified or split diffs. File and hunk operations use the selected file’s revision. Discard requires confirmation. **Files** searches registered roots and groups copy, reference, and review commands under **File actions**. Use **Open in editor** to open the selected file and line in a VS Code-compatible executable configured by `OMP_GUI_EDITOR`. **Settings → Host & providers → Worktrees** creates an isolated checkout for the selected Windows root and labels the environment during creation and cleanup.
- **Terminal** opens PowerShell for the selected Windows root. Saved WSL roots remain visible as unavailable references in this Windows build. Both clients show the environment and working directory of the running process. Use **Expand** for more columns. Click the terminal grid to type, scroll to see history, and use **More → Copy screen** to copy the visible cells as text. Use the shell's exit command to leave it, then remove the exited terminal. For a separate OMP session, choose **More → OMP CLI** from an empty pane or **+ New → OMP CLI** beside the shell selector. For the same saved history, detach the engine, then choose **Session → Open same saved history in OMP TUI**. Exit OMP and remove that terminal before choosing **Reattach in workbench**. Browser handoff requires both Terminal and Session actions permissions.
- **Settings → Host & providers → Manage OMP** shows the discovered binary, pin, upstream release check and rollback target for Windows. Install, rollback and custom path changes each require a confirmation. Rollback can restore the default OMP from PATH. **Settings → Host & providers → Providers** lists model selectors and manages the GUI-owned custom provider in the selected OMP environment. The API key is masked in the desktop form. **Settings → OMP configuration** inspects and edits scoped OMP resources and settings. [Desktop management](desktop-management.md)
- **Settings → Host & providers → Provider sign-in** runs upstream `omp login` for the selected root and environment. OMP loads that environment’s provider extensions and may open a browser on the workstation. Browser sign-in requires both Admin and Terminal permissions.
- **More → Stop terminal** confirms the target and stops that process. Output and exit status remain visible until **Remove**. **Ctrl+C** sends an interrupt to the terminal instead.
- **New session** shows the selected execution environment and directory before starting OMP. Both clients identify when an existing session uses that directory. Use **Worktrees** to register an isolated Git checkout and select its root for the session.
- **Settings → Host & providers → Shut down host** first retrieves the affected sessions and terminals. The confirmation sends the displayed session and terminal IDs. Closing the GUI window leaves the host running.
- **Settings → Host & providers → Pair a device** presents a one-time QR URL, local code verification, permissions and revocation when the [HTTPS listener](remote.md) is configured. **Settings → Appearance** follows the system or selects light or dark. **High contrast** and **Reduce motion** can be enabled independently and also follow Windows accessibility settings. Reduced motion disables workbench animations, kinetic and animated scrolling, and the blinking text cursor.

While Windows contrast is on, the desktop uses the Windows window, text, link and highlight colors. Terminal text uses the Windows foreground and background in this mode, including output that asks for low-contrast ANSI colors. The **Appearance** menu labels controls supplied by Windows. When Windows contrast is turned off, the app returns to its selected theme and accessibility preferences. [Windows system colors](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getsyscolor#windows-1011-system-colors)

At 820 × 700 the selected change gets the full window. The same draft is ready when you choose **Back to conversation**.

![Compact Review with file and hunk staging beside the selected change](images/desktop-review-compact.png)

[Offline visual checks and capture sizes](visual-acceptance.md)

## Host connection

The desktop reads `%LOCALAPPDATA%\OMP GUI\host.json`, or `host.json` under `OMP_GUI_DATA_DIR` when set. The descriptor supplies a loopback HTTP origin and bearer token. If no compatible host is available, the desktop launches the sibling `omp-host.exe --host` and waits for its descriptor and v1 hello. Host calls run off the UI thread. Requests carry the bearer directly with redirects and proxy discovery disabled. The descriptor and token stay local.

Event polling carries the most recent cursor and host epoch. The desktop requests OMP history when a replay gap is reported and uses the host's pending extension requests as the current dialog list.

## Scope

- The Markdown renderer supports selectable paragraphs, headings, lists, inline and fenced code, quotes, and HTTP(S) links. Images and diagrams appear as text or code. Code files use a monospaced preview.
- The terminal supports an ANSI/VT grid, colors, cursor movement, alternate screens, Unicode input, keyboard controls, paste, resize, and local scrollback. It answers ConPTY cursor-position requests. When a program enables xterm mouse tracking, the terminal reports the requested clicks, motion, and wheel input. Hold **Shift** while scrolling to browse local scrollback. [Terminal verification](terminal.md#windows-verification)
- Native dialogs cover confirm, select, input, editor, structured ask and supported form fields. Use the separate OMP CLI for custom controls that require its TUI. Unsupported form controls offer cancellation.

The desktop uses Segoe UI for the interface and Consolas for code when available. The conversation and composer share a centered reading column. User prompts sit on the right and assistant replies start on the left. Dark mode uses neutral charcoal and light mode uses white with a pale gray project list. The circular Send button uses the foreground color. Blue marks keyboard focus, links, and the open tool. Diff lines retain their addition and deletion markers in both themes and in Windows contrast mode.

The November 30 reference check compared ZCode’s remote handoff and the Codex app’s per-task choice of local checkout or worktree. OMP GUI keeps the selected project, workspace, root and OMP session visible through the desktop/mobile handoff. An isolated worktree becomes a named root in the project, and cleanup follows a preview of the exact checkout. [ZCode welcome](https://zcode.z.ai/en/docs/welcome) · [ZCode remote control](https://zcode.z.ai/en/docs/remote-control) · [Codex worktrees](https://learn.chatgpt.com/docs/environments/git-worktrees) · [Codex project and mobile thread workflows](https://developers.openai.com/blog/mastering-codex-remote-for-engineering)
