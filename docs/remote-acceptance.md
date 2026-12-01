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

## Trusted Android Chrome over LAN

### Stored provider account removal

The Android Studio API 37 emulator used Chrome over trusted private Ethernet HTTPS with no VPN. After approved pairing, **Providers → Stored OMP accounts** listed a disposable OMP API key by label, confirmed removal at the selected Windows root, and returned an empty account list on a fresh query. The test drove Android touch input and verified Chrome's normal TLS trust checks. The fixture seeded the key using upstream `omp auth import` in its own profile. The browser never received the key value. [Android fixture](../tests/android_lan_admin_e2e.cjs)

On the same emulator setup, **Discover sign-in providers → Sign in to selected provider** opened the native Windows OMP terminal for the selected disposable provider. Chrome submitted a synthetic answer to OMP's terminal prompt. The host verified that OMP stored the credential for that provider and returned account metadata without its key value. This fixture uses a prompt-based provider extension. [Android fixture](../tests/android_lan_admin_e2e.cjs)

### Packaged file references on Android

Android Studio's API 37 emulator used Chrome 145.0.7632.218 with Windows x64 portable build `a32bfd22d76e209a3206f75fadb3f689e7350934`. The ZIP SHA-256 was `497a66a24c2d4f65158e6a9caae7ad76bb1812fd4c6e3cb1115a590d4b54e6ea`. Over private Ethernet HTTPS without a VPN, Chrome reported a secure connection using the disposable CA and paired with host approval of the verification code.

In the synthetic session, **Files → Reference in prompt** inserted the quoted path for `Android ref Ω.txt` and focused the unsent draft. After **Send**, Chrome showed the **Referenced files** row. A real OMP 19.3.0 event contained the selected file's synthetic content, and the Android browser answered the fixture form and displayed the final reply. After detaching the engine and reloading Chrome with View-only session access, **Session history → Load saved transcript** showed the path again. The host still reported the session detached. Device revocation returned Chrome to pairing. The temporary CA, its Downloads copy, the fixture private key and the listeners were removed.

### Saved history after peer detachment

On portable build `ca6ea885d4b907f40d05b8c156e7881929afd2e3`, the Android Studio API 37 emulator ran Chrome 145.0.7632.218 over trusted Ethernet HTTPS without a VPN. A writable tab opened a new session before its canonical history existed. A local client completed a real OMP 19.3.0 turn and detached the engine. Without a reload, Android showed **Session history → Load saved transcript** and displayed the final reply. The host still reported the session detached. The browser then opened the same history in the OMP terminal, operated the fixture extension, and returned the history to the workbench. The same harness passed in portrait and at 731 × 331 CSS pixels in landscape. It also verified a provider credential rotation and a PowerShell terminal with exit code 7. The device scopes were revoked, the Android certificate and Downloads copy were removed, and the test listeners and leaf key were cleared.

### Packaged revision f8d2303 on the Android Studio emulator

Android 17 API 37 on the disposable Android Studio AVD used Chrome 145.0.7632.218 and the Windows x64 portable build from `f8d2303564d72cbf43289678a1dbbac0b657ab9c`. The ZIP SHA-256 was `231a3114b628022c787b072031cd2cc2870f9dd6e2d580574e481c2f68b0b721`. Chrome reported a secure connection to the workstation's private Ethernet address with the disposable CA installed. The browser used its normal trust checks and no VPN or debugging port. The host approved the named device using the one-time verification code shown in Chrome.

Android created a session and prompted real OMP 19.3.0 with the synthetic model. With the OMP ask form pending, the desktop window closed and the host epoch stayed the same. The emulator entered airplane mode and a TCP probe from Android failed while the form remained pending. After connectivity returned, the existing Chrome page submitted the answer without a reload. The host recorded one completed turn and the canonical file held the answer and final reply. Reopening the desktop displayed that reply. Local device revocation returned Chrome to pairing and cleared the conversation. The fixture CA was removed from the emulator, its download and the temporary leaf key were removed, and the fixture listeners stopped.

### November 30, 2026 result

Android Emulator 36.6.11.0 ran the disposable `OmpGuiAcceptance` AVD with the Android 17 Google Play x86_64 image, API 37. Chrome 145.0.7632.218 connected to the workstation's private Ethernet IPv4 address without a VPN. The portable Windows desktop and host were built at `4447f7b703a52bd07ce4f2b18da308e434567e67` and ran real OMP 19.3.0, with the fixture's synthetic model.

| Scenario | Observed on Android Chrome |
| --- | --- |
| Android trust and pairing | The public DER certificate matched its SHA-256 after transfer. The operator installed it in the emulator's user store and opened Chrome manually. Ordinary Chrome validation returned HTTP 200, reported the fixture CA as the certificate issuer, and exposed a secure context. Touch controls submitted a one-time invitation, and local approval of the code displayed in Chrome established the eight requested scopes. The browser lease survived reload. |
| Desktop close and network loss | Chrome started a real OMP turn. The native window closed normally with an OMP form pending. Emulated offline mode made an authenticated Chrome fetch fail while the host retained the form. Chrome reconnected without needing a reload during the outage, submitted the answer, and showed the result. |
| Competing answers | A reply from the Android browser raced an authenticated local client. One returned HTTP 200 and the other HTTP 409. The turn settled once. |
| Revocation and desktop reopen | Revocation returned Chrome to pairing and removed the transcript. The pending turn remained on the host and settled after a local answer. Reopening the native desktop on the same data and selecting the session showed all three completed responses. |

The fixture used an ephemeral private-LAN HTTPS listener and a separate IPv4 loopback backend. The temporary CA, its Downloads copy, the Chrome debugging port forward, the leaf private key and the listening processes were removed at the end. The Windows trust store and firewall required no changes.

A separate Windows HTTPS client passed the full remote API exercise through the same fixture with chain and IP validation enabled. The proxy returned the mobile page with `Cache-Control: no-store` and rejected unpaired API requests with 401. A paired Admin created and rotated a synthetic provider credential, ran the real OMP connection check, and removed the provider. The original catalog returned, no response contained either key, and the device could no longer write provider configuration after Admin revocation. The [later Android run](#android-provider-and-terminal-controls) also exercised the browser form.

A failed revocation run returned a fixture-generated 502. Instrumenting the proxy reproduced Windows error 10053 while reading the host response headers. The fixture now buffers its bounded upstream request headers and body together. Twelve runs passed with that change under concurrent load. The revocation checks require HTTP 403 and report the scope and actual status on failure.

The disposable Android Studio AVD reached the same workstation LAN address with a TCP connection to the running fixture. The check used Android Toybox with a three-second connection timeout and sent no application data. Reproduce it against the one private listener started by the fixture:

```powershell
adb -s <disposable-emulator-id> shell toybox nc -4 -n -z -w 3 <fixture-LAN-IPv4> <fixture-port>
```

A successful TCP probe confirms that the AVD can reach the LAN listener. The browser checks above cover TLS trust and app behavior separately.

### Android provider and terminal controls

The same Android 17 AVD and Chrome 145 opened the packaged workbench over trusted private-LAN HTTPS. Using a scoped Admin and Terminal lease, it created a synthetic provider, rotated the credential, ran a real OMP connection check, and removed the custom provider. The API key field cleared after each save. The browser terminal opened and resized a real PowerShell ConPTY, sent a line and displayed its output, interrupted a long-running command with Ctrl+C, then reported exit code 7 and removed the terminal.

With Session Actions also granted, Android opened a detached saved conversation in the real OMP TUI and displayed the existing exchange. The workbench refused a second engine attachment while the terminal owned the session. Android loaded the disposable `ctx.ui.custom` extension, used **Send text** to deliver exactly `q`, and observed the extension's acknowledgement. After `/quit` and terminal removal, Android reattached the workbench to the same canonical file and observed the original transcript. Other custom TUI widgets may need separate verification.

Start a fresh fixture using the instructions below. Install its disposable CA and open that fixture URL in Android Chrome before connecting the optional harness. With the pinned Playwright installation described in [verification](verification.md), run:

```powershell
$debugPort = adb -s <disposable-emulator-id> forward tcp:0 localabstract:chrome_devtools_remote
node tests/android_lan_admin_e2e.cjs $scratch $debugPort
adb -s <disposable-emulator-id> forward --remove "tcp:$debugPort"
```

The harness controls the fixture tab through Android Chrome's debugging interface. It uses only the selected synthetic fixture and revokes its lease when it finishes.

### Android WSL management

On the same AVD, Android Chrome used the rebuilt portable release over private-LAN HTTPS with normal certificate validation. From **OMP management → Resources**, it selected a named Alpine WSL2 root, created a project template, searched for it in the environment inventory, reopened it, saved a revision, and deleted it with the current revision. Each confirmation showed the workspace, distro, and Linux path. The harness checked each write inside the guest and verified removal from both disk and the mobile inventory.

To run this check instead of the Windows provider and terminal smoke, pass a disposable distro with OMP 19.3.0 on PATH and a fresh guest directory to the same harness:

```powershell
$distro = '<disposable WSL distro>'
$guestRoot = (wsl --distribution $distro --exec mktemp -d /tmp/omp-android-XXXXXXXX).Trim()
node tests/android_lan_admin_e2e.cjs $scratch $debugPort $distro $guestRoot
```

### Android WSL Bun update

Android Chrome on the same AVD paired over trusted private-LAN HTTPS with View and Admin permissions. The packaged workbench at `afdcc42af97eb9e0dcb9fbe3a168705000851c62` offered an in-place upgrade for the disposable Debian 13 x64 WSL2 fixture. The confirmation displayed the named distro, Linux workspace, launcher, versions, and pinned native package. Android submitted the reviewed root and displayed OMP 19.3.0 after the host completed the upgrade. The guest manifests confirmed all three Bun packages at 19.3.0 and the synthetic OMP profile marker remained unchanged.

To reproduce, start the LAN fixture with `--wsl-bun` and the verified Linux x64 glibc Bun 1.4.4 executable. Use a disposable distro with root as the default user and no Bun or OMP on PATH. Run the usual Android harness with just the fixture directory and Chrome debug port. After it reports its result, create the fixture's `stop` file to stop both listeners and remove the guest installation. The fixture also stops after ten minutes. [Verified Bun source](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.4)

```powershell
# Fixture terminal
py -3 -B tests/remote_lan_fixture.py $bins $omp $lan $scratch --wsl-bun $distro $linuxBun

# After Android Chrome trusts the CA and opens the printed origin
node tests/android_lan_admin_e2e.cjs $scratch $debugPort
[IO.File]::WriteAllText((Join-Path $scratch 'stop'), '')
```

### Reproduce on an interactive Windows desktop

1. Identify the private IPv4 address of the physical LAN adapter with `Get-NetIPConfiguration`. Start a disposable Android Studio AVD with Chrome from Device Manager. The URL in this test uses the physical LAN address. Android's `10.0.2.2` address is a special alias for the host loopback interface. [Android Emulator network addresses](https://developer.android.com/studio/run/emulator-networking-address)
2. With the pinned OMP 19.3.0 engine, built Windows desktop and host binaries, and Python 3 with `cryptography` available, run the fixture below. It creates a new test directory with a disposable host profile, synthetic model and workspace, and private CA and leaf certificate. The proxy listens only on the chosen LAN IPv4 address. It forwards the configured `Host` and `X-Forwarded-Proto: https` to the host's remote listener on IPv4 loopback. The desktop bearer listener and synthetic model stay on loopback as well.

   ```powershell
   $lan = '<private IPv4 of the physical LAN adapter>'
   $scratch = Join-Path $env:TEMP ('omp-lan-' + [guid]::NewGuid().ToString('N'))
   $omp = (Get-Command omp.exe -CommandType Application).Source
   py -3 -B tests/remote_lan_fixture.py target/debug $omp $lan $scratch
   ```

   Add `--verify-tls` to run the Windows TLS and unpaired-access checks and exit. Add `--exercise` to run the full remote API scenario over the same verified LAN TLS endpoint. Run without either switch for the Android handoff.
   Use `--tls-from <earlier-disposable-fixture>` to test a new binary revision at the same LAN address with the existing test CA. The new fixture has its own host data and pairing lease.
   Add `--port <number>` to reuse an existing test origin after stopping its previous fixture.

3. Drag only `OMP-LAN-acceptance-CA.crt` from the printed fixture directory onto the visible AVD window. It appears in Android Downloads. On Android, open **Settings → Security & privacy → More security settings → Encryption & credentials → Install a certificate → CA certificate**, select the file, and confirm. Keep the private leaf key and desktop authorization files on the workstation. Use normal Chrome navigation and certificate validation. [Emulator file transfer](https://developer.android.com/studio/run/emulator-install-add-files?hl=en), [Android certificate settings](https://support.google.com/pixelphone/answer/2844832)
4. Open the printed HTTPS origin in Android Chrome. Check that the site security panel reports a secure connection. Record the Android, Chrome, GUI, and OMP versions. Use the desktop's pairing invitation and compare the code displayed in Chrome. Approve only `view`, `create_sessions`, and `session_actions`. Confirm that the workbench opens, a reload retains the lease, a withheld scope is refused, and the invitation cannot be reused. Keep codes, invitation fragments, cookies, and credentials out of the record.
5. Create a fixture session in Chrome. Send `Show the fixture form using the ask tool, then answer.` Wait for the form, close the native desktop window normally, and confirm that its process exits. In Chrome, complete the form and observe the fixture's final response. With a second form pending, race a Chrome answer with an authorized local answer. Record one HTTP 200, one HTTP 409, and one completed turn.
6. With another form pending, take the AVD offline using its network controls. Verify an actual Chrome API request fails while the host retains the form. Restore connectivity and verify that the same lease and session recover. Complete the form and verify one settled turn. Record whether recovery required a reload.
7. Reopen the desktop with the same disposable app data directory or use the local API to revoke the Chrome lease while a form is pending. Look for HTTP 401 on the next authenticated Chrome request, a return to pairing, and cleared workspace content. Complete the outstanding turn through the authorized local client.
8. Stop the fixture with Ctrl+C. Remove the test CA from the disposable AVD's user credentials, close the emulator, and discard the fixture directory after retaining any sanitized evidence.
