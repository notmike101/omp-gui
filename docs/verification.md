# Verification record

## Desktop layout and interaction

The [offline desktop fixture](visual-acceptance.md) renders the native workbench against in-memory data on an inactive Windows desktop. Use it to check the layout, keyboard workflow and visual changes without connecting to a host.

## Run without foreground interaction

These checks use background processes and a headless browser. `--no-desktop` covers the host and real OMP workflow without creating an OMP GUI window. Native window-close and keyboard interaction require the interactive fixture or a separate Windows desktop environment.

```powershell
$bins = 'target/x86_64-pc-windows-msvc/release'
$omp = (Get-Command omp.exe -CommandType Application).Source
py -3 -B tests/host_e2e.py "$bins/omp-host.exe" $omp --terminal
py -3 -B tests/remote_e2e.py $bins $omp --no-desktop
node tests/mobile_transcript_e2e.cjs
```

For HTTPS or an Android emulator, start `tests/remote_lan_fixture.py` with `--no-desktop`. `--exercise` runs the HTTPS API checks and stops the fixture when they finish. For an Android Studio AVD started with `emulator -avd <name> -no-window`, the host fixture only needs `omp-host.exe`; Android setup and Chrome navigation can run through ADB. The emulator must trust the test certificate through its normal certificate settings. [Android LAN instructions](remote-acceptance.md#reproduce-on-an-interactive-windows-desktop)

## Initial Windows verification

Run on November 29, 2026 on Windows 11 Pro x64, build 26300, Intel Core i9-12900KF, Rust 1.96.0 MSVC. The checked OMP release was 19.3.0, tag `v19.3.0`, upstream commit `828ffec8b1250c7da95df78d6ce27857ae9a8df7`. The GUI is version 0.1.0.

| Check | Observed result |
| --- | --- |
| Native Windows RPC and host recovery | [Real OMP harness](../tests/host_e2e.py) with a disposable upstream profile and a deterministic loopback model. Observed concurrent OMP ask-tool execution in two roots, independent dialogs, a single accepted answer in a race, prompt completion and settlement, CLI reopening the canonical transcript after detaching, host interruption and retained history without resending the mutation. |
| Windows Git and file target isolation | [Checkout harness](../tests/checkouts_e2e.py) used two checkouts with the same basename, a non-Git directory and an app-owned worktree. Verified staged/unstaged review, stale token rejection, literal file stage/unstage, missing folder errors, dirty cleanup denial and clean removal, workspace relocation and retained files on removal, and an editor probe receiving the selected spaced path and line as one argument. |
| ConPTY and Linux execution | Tests ran input, resize, output, exit and termination on Windows. The optional `--terminal` harness drove real OMP first-run provider picker navigation and used confirmed host shutdown for cleanup. Ctrl+C did not exit that picker in a separate headless probe. A disposable Alpine WSL2 distro verified OMP state correlation, Linux Git review, UNC preview and terminal input. WSL inference and resume were outside that test. |
| Managed engine | Downloaded the official x64 binary, verified its published SHA-256 and size, probed it, activated it across restart and rolled back to the existing executable. Validation also covered a failed synthetic installation candidate. |
| Native desktop | Synthetic Windows UI QA exercised a prompt round trip, staging views and selectable diff text, PowerShell through the real host, and shutdown preview with active objects. The visual pass captured a normal layout, an 833 px compact layout and a 1383 px light layout and compared the pane hierarchy to the official ZCode workspace imagery. The screenshots are local artifacts, outside Git. |
| Remote browser | Edge at compact and wide widths passed device invitation, approval, cookie and revocation checks, synthetic OMP conversation and ConPTY via HTTPS with certificate verification bypassed for this first test. The later [trusted Android Chrome run](remote-acceptance.md#trusted-android-chrome-over-lan) used private LAN HTTPS with normal certificate verification. An actual Tailscale tailnet remains unverified. |
| Packages | NSIS 3.12 built a per-user installer and a portable x64 ZIP. The local package harness passed installation, version registration, upgrade from a synthetic 0.0.9 package, locked-uninstall refusal, data preservation, sibling host auto-start and window detachment. The upgrade fixture used the current application payload. No signing identity was used. |

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
./scripts/package.ps1 -MakeNsis C:/path/to/makensis.exe
$engine = (Get-Command omp.exe).Source
$bins = 'target/x86_64-pc-windows-msvc/release'
py -3 tests/host_e2e.py "$bins/omp-host.exe" $engine
py -3 tests/checkouts_e2e.py "$bins/omp-host.exe"
./packaging/test-package.ps1 -PackageDir dist -BinDir $bins -EnginePath $engine -InstallerLifecycle -DesktopAutoStart
```

The tests use generated files and a synthetic model. They establish the OMP integration boundary and local host lifecycle. Cloud provider sign-in, production endpoint behavior, a separate clean Windows OS profile, screen-reader and CJK IME checks, and the complete parity scenarios remain open. See [capabilities](capabilities.md) for individual surfaces.

One local release-package smoke run measured 2,059 ms from standalone host launch to authenticated `hello`, and 1,406 ms from desktop launch to its sibling host's authenticated `hello`. Each run used new synthetic app data and the installed OMP 19.3.0 version probe. The measurements include polling and HTTP-client overhead. Windows file caches were neither cleared nor calibrated.

## November 30 integration

Verified with Windows 11 Pro x64 build 26300, Rust 1.96.0, OMP 19.3.0 and synthetic projects. The host and review harnesses passed with release-mode executables. The pinned engine came from the official Windows x64 distribution and OMP made real requests to a disposable OpenAI-compatible model server.

| Scenario | New observations |
| --- | --- |
| OMP history and transport | Negotiated stdio RPC v2. Paged canonical messages, forked a settled session, exported upstream HTML, removed an actual queued follow-up, and kept a shared host draft through a forced restart. The original canonical transcript remained readable by CLI after desktop detach. |
| Files, review and roots | Windows checkout tests verified same-basename isolation, fresh revision checks, a real editor argument with spaces, staged/unstaged and hunk changes, renames, binary patches, oversized diff truncation and search exclusion of out-of-root junctions. |
| Update and provider checks | The host's live GitHub Releases check reported installed and current stable OMP 19.3.0. The official asset verification-and-probe test passed after downloading the exact x64 executable. The real OMP provider fixture exercised custom credential create, replace and remove and a minimal connection check against synthetic success and failure responses. |
| Management | Real OMP fixture confirmed skill discovery, scoped settings and roles, resource write and revision handling, MCP config preservation and local marketplace package lifecycle. A second real OMP fixture verified MCP stdio initialization, tool discovery and execution, then disabled and removed the server across restarts. Interactive reconnect and managed OAuth still need acceptance. |
| Subagents | The real OMP task tool spawned an isolated test worker with a loopback model. The host observed the running registry, lifecycle and child stream, read the persisted child transcript with a byte cursor, and cancelled a second worker exactly once. Native Windows QA opened the roster, read messages, steered a real worker, observed cancellation, and displayed upstream context usage after settlement. Mobile controls passed a Chrome fixture for stale responses, cursor reset, steering and cancellation. |
| Native desktop | The Windows window restored two unsent drafts, active selection, theme, split review and virtual transcript position. A shared-draft collision preserved local text until explicitly resolved. Keyboard checks exercised the palette, transcript search, clipboard image and send. The 2,400-message synthetic transcript loaded 19 pages in 1.69 seconds from first to final page request. This measures history fetch, with separate observation of responsive scrolling and search. Compared native 1383 × 891 light and 823 × 891 dark captures against the workspace references. Screenshots are local, outside Git. |
| Browser | Desktop Chrome at mobile widths exercised the real host and OMP for scoped session actions, attached images, paged history, export, fork, resources, queue operations, a spaced editor path and custom provider operations. The model fixture received exactly one check request using the rotated credential. A browser fixture separately covered stale-token and discard UI; the Windows host verified real Git mutations. |
| Packaging | Local NSIS installer upgraded an older preview payload registered as 0.0.9, checked cross-version payloads, verified locked-uninstall protection and preserved synthetic files and data after uninstall. The portable ZIP passed real host, checkout, review and loopback remote tests. One run measured 2,594 ms to stand-alone authenticated host readiness and 2,116 ms through desktop auto-start. Both local packages are unsigned. |
| Remote and WSL | Real loopback host/desktop/OMP test passed detach, lost response and reconnect, racing answers, independent Admin and Terminal revocation, and device revocation. WSL discovery stalled at the OS boundary and the native host returned a deadline error. Android Studio booted the AVD and the LAN TLS proxy started. Execution review blocked the test CA transfer and Settings launch before Chrome navigation. [LAN and loopback acceptance](remote-acceptance.md) |

```powershell
$env:OMP_GUI_PROVIDER_TEST_OMP = (Get-Command omp.exe).Source
$env:OMP_GUI_MANAGEMENT_ENGINE = $env:OMP_GUI_PROVIDER_TEST_OMP
$env:OMP_GUI_MANAGEMENT_FIXTURES = '<writable disposable directory outside the personal user profile>'
cargo test --locked --all-targets
cargo test --locked --lib management::real_omp_management_fixture -- --ignored --exact
cargo test --locked --lib install::tests::official_release_installs_and_probes -- --ignored --exact
$bins = 'target/x86_64-pc-windows-msvc/release'
py -3 -B tests/review_e2e.py "$bins/omp-host.exe"
py -3 -B tests/mcp_e2e.py "$bins/omp-host.exe" $env:OMP_GUI_PROVIDER_TEST_OMP --fixture-parent $env:OMP_GUI_MANAGEMENT_FIXTURES
py -3 -B tests/subagents_e2e.py "$bins/omp-host.exe" $env:OMP_GUI_PROVIDER_TEST_OMP --fixture-parent $env:OMP_GUI_MANAGEMENT_FIXTURES
py -3 -B tests/remote_e2e.py $bins $env:OMP_GUI_PROVIDER_TEST_OMP
```

## Release acceptance follow-up

Windows 11 Pro x64 build 26300, Rust 1.96.0, OMP 19.3.0 and NSIS 3.12. All workspaces, providers, credentials and messages used by these fixtures were synthetic. Local packaging verified the actual extracted files and ran the installed executables before uninstall. The clean hosted Windows job runs the installer lifecycle under its disposable account and uploads both packages.

| Scenario | Observed result |
| --- | --- |
| Windows first run | The current installer registered a fresh copy and the installed host started with no OMP in its isolated profile. Running the managed onboarding check from that installed host fetched the official pin, verified its SHA-256 and size, configured a custom local provider, ran an actual OMP form tool and prompt, and reopened the same canonical history after restart. The canonical transcript survived the installer lifecycle byte for byte. The separate rollback fixture switched to a disposable external copy, reactivated the managed pin, and rolled back to the copy. |
| Canonical session continuity | Direct CLI created a saved transcript, the host discovered and imported it, and an actual OMP turn continued that history. After detaching, direct CLI wrote a further turn to the same file. The Windows TUI handoff also used the original file, enforced exclusive attachment, and exercised a real custom extension widget. |
| Workspace isolation | The host fixture used two workspaces in one durable project, two Git roots named `repo`, and a plain folder. Concurrent turns used independent roots and pending requests. The separate checkout fixture checked per-repo diffs, isolated worktree cleanup and the exact editor argument boundary. |
| MCP connection and runtime fallback | The real OMP fixture added, checked and removed a namespaced server. It opened one temporary connection, reported its tools, rejected an unknown name and called the stdio tool through the session connection. The native Windows controls showed the selected root, tool list and missing-server result against real OMP. Compact Chrome touch controls displayed the same result shapes from a browser fixture. The same-history OMP terminal listed configured servers, reconnected the fixture, reported a missing server, and reloaded. Disabling and removing the server stopped it from launching after restart. |
| Installed and portable launch | Both executables launched in the installed and portable layouts. The lifecycle test verified upgrade, locked-uninstall protection, and data preservation. In one run, installed desktop auto-start reached an authenticated host in 2,862 ms and portable desktop auto-start in 2,846 ms, with synthetic profiles and uncleared filesystem caches. |
| Native accessibility and layout | Synthetic visual QA inspected 1383 × 891 normal and 723 × 891 compact layouts. Both app high-contrast themes showed a visible search focus outline. In the packaged desktop, Windows UI Automation showed Ctrl+K focusing the command search, Tab and Enter opening New session with focus on Session name, and Tab reaching the history path, model and Create session controls in order. Enter created the disposable session. Live Windows contrast and animation changes were observed in the running package. Live CJK composition and per-monitor DPI remain open. |
| Android and LAN | Android Chrome on the Studio AVD exercised portrait and landscape and opened Android’s native Camera activity against a fixture. A later run passed trusted HTTPS over the private LAN without a VPN, device pairing, offline recovery, desktop detachment, competing replies, revocation and reopening the same history on desktop. [Remote evidence](remote-acceptance.md) |
| WSL | A disposable Alpine WSL2 distro passed real OMP prompt and resume, independent engine selection, Git diff, UNC preview and editor arguments, terminal input and exit, guarded worktree cleanup, and managed install, activation and rollback to an external executable at the same pinned version. Side-by-side upgrade from 19.2.0 to managed 19.3.0 passed. The host refused rollback to the incompatible version. [WSL evidence](wsl.md) |

```powershell
$engine = (Get-Command omp.exe).Source
$bins = 'target/x86_64-pc-windows-msvc/release'
py -3 -B tests/managed_onboarding_e2e.py "$bins/omp-host.exe" --rollback
py -3 -B tests/host_e2e.py "$bins/omp-host.exe" $engine --terminal
py -3 -B tests/wsl_session_e2e.py --check
```

To join the first-install, managed-onboarding, and uninstall checks, run the package harness below from a Windows account with no OMP GUI registration or app data. Python 3 and access to the official OMP release are required for `-ManagedOnboarding`. Add `-PreviousInstaller` with a synthetic prior-version installer to exercise upgrade in the same run. The package harness keeps the isolated onboarding profile long enough to compare the transcript hash after uninstall, then removes the fixture.

```powershell
./packaging/test-package.ps1 -PackageDir dist -BinDir $bins `
    -InstallerLifecycle -ManagedOnboarding -EnginePath $engine -DesktopAutoStart
```

The workbench keeps `interrupted` as the turn status and records a durable reason for confirmed host shutdown, unexpected host exit, Windows restart, or OMP exit. The recovery harnesses cover a forced host exit and confirmed shutdown. A simulated change to the stored Windows boot marker exercises reboot classification without restarting the test machine. A managed install can be changed and rolled back from either client. The confirmed Bun update passed on glibc x64 WSL. Production provider OAuth, a live Windows reboot, CJK IME behavior, and per-monitor DPI still need acceptance. [WSL Bun acceptance](wsl.md#november-30-2026-acceptance)

### Live Windows contrast and animation preferences

Windows 11 Pro x64 build 26300 was running a disposable portable desktop profile with a real PowerShell ConPTY. Windows contrast changed to the active system palette with a black window background, white text and a purple link color. The workbench followed those colors without restarting, and the **Theme** menu showed **High contrast (Windows)** and **Reduce motion (Windows)** as checked and controlled by Windows. A synthetic line printed with black text on a black background became readable in the live terminal. The original Windows settings were restored, and the running app returned to its normal palette, ANSI colors and editable local controls. [Win32 preference API](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow)

To reproduce, open the packaged desktop with a disposable project and open **Application → Appearance** and a synthetic terminal. Toggle a Windows contrast theme and animation effects in Windows Settings. Observe the active system colors and the Windows-controlled checkboxes in **Appearance**. Restore the previous Windows settings and check that both the app palette and the local controls return without a restart.

### Live Windows Narrator terminal check

On Windows 11 Pro x64 build 26300, Windows Narrator spoke the focused read-only terminal snapshot, including a synthetic sentence printed by real PowerShell through ConPTY. Narrator's Speech recap showed both the control name and the exact terminal output. After closing the snapshot, Windows UI Automation identified **Read screen** as the focused control. [Terminal reproduction](terminal.md#windows-verification)

### Japanese text and composition coverage

On Windows 11 Pro x64 build 26300, the packaged desktop rendered `日本語の作業` in a synthetic workspace, from real PowerShell ConPTY output, and in the read-only terminal snapshot. Entering the Unicode text `日本語` directly in the native command search returned the matching workspace. Deterministic egui input tests verified that the terminal draws preedit text without putting it into the screen buffer or sending it to the shell, sends the committed UTF-8 once, and accepts a separate Enter afterward. Windows Settings showed Japanese Basic typing as an uninstalled feature on this profile, so the OS candidate and conversion sequence remains unverified. The original English-only input settings were restored. [Terminal reproduction](terminal.md#windows-verification)

### Live scaling on one Windows display

The Windows 11 Pro x64 build 26300 test session exposed one 3840 × 2160 display. With the portable `f8d2303` desktop running, Windows Display settings changed scale from 150% to 200%. `GetDpiForWindow` returned 192 for that process's window. The three main panes remained visible, Ctrl+K opened the command palette, and UI Automation reported focus on its editable search field. After restoring 150%, the same process reported 144 DPI. This run covered a scale change on one display. Moving the window between displays with different scale factors remains unverified.

### Live OMP management and malformed configuration

The Windows test used OMP 19.3.0 and a disposable project under `C:\Users\Public`. The fixture verified project-over-user settings, native skill discovery, plugin enable and disable, and preserved unrelated user settings. With malformed project `mcp.json`, inspection reported the specific file, the edit failed, and the original malformed bytes stayed intact. Restoring the fixture file made the server visible on the next inspection. The fixture checks its parent directory before starting OMP because an input directory under the real user profile can inherit skills from its ancestors. [Management contract](management.md)

## Mobile transcript selection and responsiveness

The browser fixture restores 3,000 synthetic messages through 128-message pages after one simulated stale cursor. At 390 × 844 with touch enabled, Chrome 158.0.8127.37 mounted the last 150 messages. It retained selected text in an existing row when a new row arrived and in the active row when a streamed delta appended text. Revocation cleared the visible transcript. On Windows 11 Pro x64 build 26300, an i9-12900KF and 32 GiB RAM, one run observed the paged snapshot after 3,863 ms and the next row after 1,330 ms. These are loopback fixture publish-to-visible timings that include polling. The fixture uses installed desktop Chrome.

The compact Chrome fixture also changed branches from a simulated peer. Both writable and View-only tabs replaced the old transcript, and the writable observer's composer stayed empty when the navigation response included editor text. In the native long-history fixture, a second client used real OMP 19.3.0 to move from the end of an 8,192-message history to its second message. The running desktop automatically requested the resulting two-message transcript. The real host fixture separately verified that navigating to a user entry returns its prompt text and moves the leaf before that entry.

The Chrome fixture reloads a pending OMP extension form, checks that read-only controls keep their values and disabled controls and options cannot be submitted, and verifies text-pattern and numeric-bound validation. It submits a fractional value with the original read-only value to the same request.

The native client checks text patterns using OMP's anchored ECMAScript Unicode-set syntax. Pattern sources are limited to 512 UTF-8 bytes and matching has one 20 ms deadline per reply. If matching times out, the dialog stays open. For a field the native form cannot render, cancel the pending request before opening the OMP terminal to run the workflow there. To exercise the native form's actual reply path with real OMP without opening a desktop window, use the test executable printed by `cargo test --locked --bin omp-gui --no-run`.

```powershell
py -3 tests/fixtures/omp/probe.py $engine $desktopTestExe --test-name desktop::dialogs::tests::probe_pinned_omp_native_pattern
```

```powershell
$fixtureTools = Join-Path $env:TEMP 'omp-gui-browser-tools'
npm install --prefix $fixtureTools --ignore-scripts --no-audit --no-fund playwright@1.66.0-alpha-2026-11-18
$env:NODE_PATH = Join-Path $fixtureTools 'node_modules'
node tests/mobile_transcript_e2e.cjs
```

## Native UI Automation on an inactive desktop

`tests/native_providers_e2e.py` starts the packaged workbench on a new inactive Win32 desktop and operates it through Windows UI Automation. The harness leaves the current input desktop selected. It collapses and expands the workspace entry and opens Files, Terminal and Review from the header. It cancels a discard, stages and unstages the selected file, checks the Git index after each operation, and verifies the original working-tree edit survived. It then opens **Providers**, discovers a model with no fallback, checks that model through OMP, and removes a synthetic stored credential. [Windows desktop objects](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-createdesktopw)

```powershell
py -3 -m pip install pywin32==312
py -3 -B tests/native_providers_e2e.py <portable-omp-gui.exe> <pinned-omp.exe>
py -3 -B tests/native_providers_e2e.py <portable-omp-gui.exe> <pinned-omp.exe> --transcript
```

Run under a logged-in Windows user in a session that can create desktop objects and use UI Automation. The test uses the bundled Windows PowerShell, Git for Windows and a disposable OMP profile. It compares the input desktop name before and after. On Windows 11 Pro x64 build 26300 the fixture verified the native workspace and review disclosure actions and the Stored OMP accounts toggle.

The transcript run uses real OMP output from an MCP connection check and `/mcp help` in the same session. It exercises both disclosures independently, opens the peer's shared draft during a conflict, submits the peer's version from the composer, answers the agent's form, and reconnects the desktop after a host restart.

## Native large history

The native fixture opens an OMP session with 8,192 messages and observes the app’s paginated requests. The synthetic JSONL was 5,709,673 bytes in one Windows run. All 64 pages arrived in 7.36 seconds, including process startup and host polling. In a separate native reattach run with variable-height paragraphs and code, OMP returned one stale cursor. The client discarded the partial snapshot, restarted once, and loaded all 8,192 messages. The successful page sequence spanned 6.66 seconds. Native Find then showed all five synthetic anchors with no transport error. These are observed interaction timings, and include fixture overhead.

```powershell
$engine = (Get-Command omp.exe).Source
$bins = 'target/x86_64-pc-windows-msvc/release'
py -3 -B tests/long_history_e2e.py $bins $engine
```

## Windows x64 packages from `ca6ea88`

The installer and portable build from `ca6ea885d4b907f40d05b8c156e7881929afd2e3` use OMP 19.3.0. Both are unsigned. On Windows 11 Pro x64 build 26300, `scripts/package.ps1` used NSIS 3.12 and the pinned Rust toolchain. The artifacts are under `dist` with `SHA256SUMS.txt`.

| Artifact | SHA-256 |
| --- | --- |
| `omp-gui-0.1.0-windows-x64-setup.exe` | `f583de80ce44134a30493417c7caa8345b31b12553ae54a02ba0acec71dd0f9d` |
| `omp-gui-0.1.0-windows-x64-portable.zip` | `7128fa367e3afea46fee7568a79f98cb9e90f761d3245a2e8e0ed12e344fd7fa` |

- `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked --all-targets` passed. The Rust suite ran 85 tests and reported four ignored. The compact Chrome transcript regression also passed.
- `packaging/test-package.ps1` used the exact installer and unpacked ZIP with `-InstallerLifecycle -ManagedOnboarding -DesktopAutoStart` and a synthetic 0.0.9 installer. It verified first-run install with fresh app data, OMP download and repair, real prompt and persisted history, upgrade, portable launch, and uninstall with user data preserved. The Windows account was shared with the test harness.
- The unpacked host passed `host_e2e.py --terminal`, `remote_e2e.py`, `checkouts_e2e.py`, `review_e2e.py`, `mcp_e2e.py`, and `subagents_e2e.py`. `wsl_session_e2e.py --managed --terminal` passed on a disposable Alpine 3.22.2 WSL2 guest, including scoped provider operations, Git review, editor, terminal, OMP continuation, managed activation and rollback, and project plugin, template and MCP lifecycle.
- `android_lan_admin_e2e.cjs` passed with the unpacked binaries in both Android emulator orientations over trusted private LAN HTTPS. [Android saved-history acceptance](remote-acceptance.md#saved-history-after-peer-detachment)
