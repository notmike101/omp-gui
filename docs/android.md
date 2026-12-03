# Native Android client

Install the test APK with `adb install -r omp-debug.apk` or open the transferred APK on Android 9 or newer. Verify the SHA-256 against the build handoff. Gradle signs this debuggable build with the builder's Android debug certificate. Updating in place requires the same signer.

## Connect on a private LAN

1. Follow [Windows LAN HTTPS setup](remote.md) for the separate remote listener and reverse proxy. Set the origin to the Windows LAN address or DNS name and HTTPS port. The certificate SAN must cover that exact address. Keep the desktop Bearer listener on loopback.
2. Use a system-trusted certificate or copy **only the public CA certificate** to the phone. Compare its SHA-256 fingerprint with the workstation copy over a trusted channel. In Android Settings, search for **Install a certificate**, choose **CA certificate**, and select the verified file. This adds trust for other apps that accept user CAs too. Remove disposable CAs after testing.
3. On the same Wi-Fi, open **Settings → Host & providers → Pair a device** on Windows. Scan the QR in OMP GUI or paste its invitation. Check the address and tap **Connect**. Compare the eight-character code and enter it on Windows. Grant View to browse, Session Actions to send, and only the additional scopes needed. Terminal allows commands under the Windows account.
4. Choose the project/workspace and root, then the session. Tap the title to review the full host, workspace, root and session. **Sessions**, **Chat** and **Files** are in the navigation bar. **More** opens the other tools. The chat overflow menu includes History, Controls and Stop during an active turn. The plus button in the composer opens attachments and turn modes. **Device** shows the lease and permissions and can sign out. Approval and permission grants are desktop-only.

Android uses normal certificate and hostname checks with system and user trust anchors. It follows no redirects. Only the origin, pairing/lease cookie, selection IDs and unresolved action fingerprints/UUIDs go into AES-GCM encrypted preferences under an Android Keystore key. Transcript, attachments and unsaved text are transient. Use **Controls → Save draft** for an explicit revision-checked host copy. HTML export writes to a document you select. The terminal uses the repository's bundled xterm renderer in a network-blocked local WebView. All host calls and controls run in Kotlin.

The host enforces single-use invitations, local approval, five-minute challenges and twelve-hour leases. A host restart requires pairing again. Opening a session reads its event feed and live or saved OMP history. An explicit action can attach OMP. A gap, changed epoch or attachment change triggers a fresh history read. Check canonical history after an uncertain delivery. An identical session action retries with its saved UUID. A changed body is a new request. Terminal input and other non-journaled writes require manual verification after connection loss.

## Build and verify

Use Temurin 21.0.11+10, Gradle 8.14.3 and Android SDK platform 35 with Build Tools 35.0.0. Set ANDROID_HOME. From the repository root run

```powershell
gradle -p android assembleDebug lintDebug testDebugUnitTest
adb install -r android/build/outputs/apk/debug/omp-debug.apk
cargo build --locked --bins
```

The Android workflow builds, lints and runs invitation tests. The LAN check also requires Windows, pinned OMP 19.3.0, Python with cryptography and psutil, and one disposable Android Studio emulator. Use a fresh app installation and a 720 × 1440 portrait display at 300 dpi with the software keyboard on. This harness switches emulator connectivity and rotation, closes and reopens the fixture desktop, and removes one synthetic credential. Use only a disposable profile. The fixture stops after ten minutes or when its stop file appears.

```powershell
# Substitute your private Ethernet or Wi-Fi address and a new scratch directory.
py tests/remote_lan_fixture.py target/debug (Get-Command omp).Source 192.168.1.25 C:/Temp/omp-lan-test
# In a second terminal, install the printed CA on the AVD as above.
node D:/github-agent/identity.mjs git init C:/Temp/omp-lan-test/workspace
py tests/native_android.py C:/Temp/omp-lan-test
New-Item C:/Temp/omp-lan-test/stop
```

To include the negative trust test, run another fixture in a separate scratch directory with `--no-desktop` and a fresh CA. Leave that CA uninstalled. Pass the second directory after the first one to `tests/native_android.py`. This also checks session creation and a project template. The harness injects a lost acknowledgement and a stale epoch at the disposable proxy. The host itself accepts the prompt, journals its ID and reports the replay gap.

## Parity and integration record

December 2, 2026 · Android 17 emulator, API 37, x86-64, 16 KiB pages · Windows host from `2e798d1` · real OMP 19.3.0 with a synthetic OpenAI-compatible provider. The desktop-side race used the local desktop API. The harness compared canonical OMP messages across a normal Windows window close and reopen. It did not inspect rendered desktop pixels.

The installed 0.3 APK and local handoff copy both hash to `3bd1f8b91668f0d97d5011400c838ba9d21181d10f758de811ded13abd3a2e19` (SHA-256). Android source revision `983798b`. APK v2 signature verified with the Android Debug certificate. Two local unit tests passed. Lint reported 0 errors and 14 warnings. The existing Windows LAN regression passed during the 0.1 handoff. No physical handset was connected.

| Area | Exercised on Android over LAN HTTPS | Other implemented controls, awaiting integration coverage |
| --- | --- | --- |
| Access | Invitation, local approval, trusted user CA, unknown CA refusal, device revocation during a streamed turn, View-only access | Camera QR, sign-out, individual scope changes and lease timeout |
| Sessions | Select existing and create new, prompt, pending form reply, matching canonical history, detached saved history | Workspace registration/editing, multiple roots, CLI history import, pin/archive, explicit draft sync, HTML export, tree navigation and fork |
| Recovery | Portrait and landscape, software keyboard, airplane mode, process restart, stale epoch, lost acknowledgement, repeated taps, competing desktop answer | Long multi-page history during concurrent changes |
| Chat | Assistant text, OMP tool result, file mention and replay | Markdown/code selection, images, steer/follow-up, queue edits, stop/resume, model and thinking level, compaction, other dialog types |
| Files and Git | Preview, quoted reference, file diff and stage verified in Windows index | Search, open editor, hunk actions, unstage/discard, worktree creation and cleanup |
| Terminal | PowerShell input, output marker, exit and record removal | Reattach, terminate, OMP CLI, provider login, same-history terminal |
| Management | Remove synthetic stored account, create/read/delete a project template | Provider catalog/configuration/check, OMP release/install/rollback/path/Bun update, settings, skills, plugins, MCP, roles, subagent actions, diagnostics and shutdown |

### Remaining differences from the browser

- Session controls take explicit queue, entry and subagent identifiers. Results and management inventory use selectable structured text. Dedicated graphical history trees, automatic draft sync, subagent pagination and a separate event inspector are absent.
- HTML forms support named text fields, selections, checkboxes, radio buttons, read-only values, required fields and numeric bounds. Browser pattern/step validation, multiple-select form fields and custom HTML layout are absent.
- Images use the Android picker and a shared 680 KiB budget across up to four files. Oversize images convert to JPEG. Direct camera attachment and inline image previews are absent.
- Git uses unified diffs. The terminal fits its columns to the display and resizes the Windows PTY. Its display area is 246 dp high. Split diff and selecting a model when starting an OMP terminal are absent.
- The app keeps one paired host at a time. Unsent local text and attachments do not survive process death. A device needs View for workspace selection. Approval, granting scopes and revoking other devices remain desktop operations.

## Foreground review

Version 0.3 follows the Android system light or dark theme, including the terminal. Android 12+ uses dynamic system colors. Android 9–11 uses the Material 3 light and dark palettes. At 600 dp width the navigation bar becomes a rail. Switching system themes preserves the open conversation, pending answer and draft in memory. The Android 17 foreground check included both directions of a theme change, keyboard input and the offline terminal. The LAN harness toggles system night mode on the disposable emulator and verifies both the draft and answer.

The bundled Material Symbols Rounded are Android vector conversions of Google's 24 px symbols. The Apache 2.0 license is in `android/src/main/assets/material-symbols.LICENSE`. [Material 3 in Compose](https://developer.android.com/develop/ui/compose/designsystems/material3)

Version 0.2 was reviewed on a visible Android Studio emulator using disposable sessions. The review covered the software keyboard in both orientations, a pending reply, tool details, light and dark themes, file preview, Git review and actual PowerShell output. The terminal reported 14 rows and changed from 41 to 90 columns on rotation. The LAN harness also checks that PowerShell has more than five rows. The final run denied the website and all routes outside the v1 API at the disposable HTTPS proxy.

## Handset check

Pair by camera on Wi-Fi. Open the desktop session, send a prompt that requests input, close the desktop window and toggle Wi-Fi. Rotate, answer with the software keyboard and reopen Windows to compare history. Open a file and run `echo phone` followed by `exit` in a disposable terminal. Revoke the phone from Windows during the next turn and verify the pairing screen replaces the conversation.
