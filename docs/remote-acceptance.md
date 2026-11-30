# Remote acceptance

## Results on November 29, 2026

The [loopback harness](../tests/remote_e2e.py) passed with the existing Windows release binaries and with a local debug build from the integration working tree. The repository's branch tip was `9aceb0f` when testing began. The host reported OMP 19.3.0 and launched the installed engine against the repository's synthetic model fixture. Each run used a disposable workspace, OMP profile, and app data directory.

The four Rust remote library tests passed against the integration source. A later full rebuild of the changing integration tree stopped on a missing desktop history module and an unterminated character literal in desktop rendering. The results below are from the two binaries that ran.

| Scenario | Observed on Windows loopback |
| --- | --- |
| Pair and scope a device | The host rejected bare HTTP with 403 and an unpaired API request with 401. It accepted the invitation once, rejected reuse with 410, and blocked claim before approval with 409. The desktop API approved the matching code. A second claim returned 404. Both cookies carried `Secure`, `HttpOnly`, `SameSite=Strict`, and `Path=/`, with no Domain attribute. The scoped lease created a session, could not create a workspace, and had no shutdown route. |
| Keep real OMP running after desktop close | With an OMP extension form pending, the native desktop window closed normally and its process exited. The host reported the same epoch. The remote API returned new events and the same pending form, and the OMP turn settled with the fixture's final response. |
| Recover a dropped client connection | The client sent a prompt and discarded the HTTP response after the host accepted the action. A new connection with the same lease caught up from the saved cursor without a gap. Retrying the same action ID returned a duplicate acknowledgement. |
| Race two answers | Concurrent desktop API and scoped remote API submissions against the same form returned one 200 and one 409. The accepted answer let the turn settle. |
| Revoke during accepted work | The desktop API revoked the lease while another OMP form was pending. The old lease returned 401 for device status, event reads, and a new answer. The local API could still answer the pending form, and the original turn completed. |

The harness sends the expected Serve headers directly to the IPv4 loopback backend and handles fixture cookies itself. It exercises the actual host, desktop window, and OMP process. The Android browser, TLS trust, Tailscale forwarding, and device network-loss behavior remain open.

## Run the loopback check

From the repository root on an interactive Windows desktop, with the pinned `omp.exe` installed:

```powershell
cargo build --locked --bins
$engine = (Get-Command omp.exe).Source
py -3 -B tests/remote_e2e.py target/debug $engine
cargo test --locked --lib remote::tests
```

For the existing release build, pass `target/x86_64-pc-windows-msvc/release` in place of `target/debug`. The harness opens and closes a test desktop window. The model and host listeners are loopback-only.

## Trusted Android Chrome acceptance

**Blocked in this run.** An earlier execution review rejected inline host actions that would enable emulator access. The installed Android SDK contained an Android 37 Google Play system image. The emulator listed no AVD, and ADB listed no connected device. The Windows checks found no Tailscale executable on PATH or in the standard install directories, no Tailscale service, and no listener on port 443. The Android client needs an authorized, provisioned HTTPS origin. No host access settings or certificate stores were changed.

Run the following against an authorized test tailnet with an existing trusted [Serve HTTPS origin](remote.md), a disposable Android AVD, and a dedicated Windows host using the same synthetic model fixture and a workspace containing only generated data. Record the Android, Chrome, GUI, and OMP versions. Keep pairing codes, invitation fragments, and credentials out of the record.

1. Open the invitation URL in Android Chrome and confirm that Chrome accepts the certificate and marks the exact origin secure without a certificate exception. Request pairing, compare the displayed code on the PC, and approve only `view`, `create_sessions`, and `session_actions`. Confirm the browser enters the workbench, reloads under the lease, and cannot use a scope that was withheld. Confirm the invitation cannot be reused.
2. Open a fixture session and send a prompt that asks for the fixture form. Wait for the form, close the Windows desktop window normally, and confirm the desktop process exited. In Chrome, complete the form and observe the synthetic assistant response while the background host remains up.
3. With another form pending, race answers from Chrome and a second authorized client. Capture one HTTP 200, one HTTP 409, and one completed turn.
4. With a further form pending, disconnect the AVD from the test tailnet. Confirm a Chrome API request fails while the host retains the pending OMP form. Reconnect the AVD, then confirm the same lease and session recover and the form can be answered once. Verify there was no duplicate turn. Record whether recovery occurred automatically or required a browser action.
5. Revoke the lease from the desktop API while Chrome is connected and an OMP form is pending. Confirm the next authenticated API request returns 401, Chrome returns to pairing and clears the visible workspace content, and the host can complete the accepted turn through an authorized local client.
