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

### November 30, 2026 result

**Blocked before Chrome navigation.** Android Emulator 36.6.11.0 booted the disposable `OmpGuiAcceptance` AVD with the Android 37 Google Play x86_64 image. A dedicated desktop and host started with the synthetic workspace and model. The HTTPS proxy listened on the physical Ethernet address on an ephemeral port. The host's remote listener remained on IPv4 loopback. An offline certificate check verified the leaf's signature, the CA basic constraint, and the IPv4 subject alternative name.

The execution tool rejected the combined Android CA transfer, Settings launch, and initial HTTPS probe with `rejected: blocked by policy`. There was no successful certificate installation or Chrome navigation. Chrome trust, pairing, network-loss recovery, and revocation over LAN remain unverified. The test processes and listeners were stopped. The Windows certificate stores and firewall were left untouched. The prior loopback results above still apply.

A separate Windows client reached the actual LAN listener with full chain and IP name verification using only the disposable CA for that request. The proxy returned the mobile page with `Cache-Control: no-store` and rejected an unpaired API request with 401. Android Chrome validation still needs the manual certificate step.

The manual handoff fixture started the visible AVD, opened the dedicated desktop and verified the disposable certificate’s signature and IP name. The fixture listeners have stopped. A new run still needs Android user CA installation and the Chrome security-panel check.

### Read-only check for an existing Android-trusted LAN certificate

No usable alternate certificate and LAN origin were found. The Windows personal and web-hosting certificate stores and HTTP TLS bindings provided no candidate for the LAN address or a hostname mapped to it. The earlier emulator certificates cover only the emulator's host-loopback alias or localhost. The current fixture certificate covers the physical LAN IP and chains to its disposable private CA. Android trust in that issuer has not been established. No candidate service or trust store was modified.

The Windows HTTPS client also passed the full remote API exercise through the private LAN listener with chain and IP validation enabled. It paired through one approved invitation, closed the native desktop during an OMP turn, dropped and reconnected a TLS client, raced two answers, revoked the device, and completed accepted work locally. Trusted Android Chrome navigation and its browser acceptance scenarios remain unverified.

A failed revocation run returned a fixture-generated 502. Instrumenting the proxy reproduced Windows error 10053 while reading the host response headers. The fixture now buffers its bounded upstream request headers and body together. Twelve runs passed with that change under concurrent load. The revocation checks require HTTP 403 and report the scope and actual status on failure.

The disposable Android Studio AVD reached the same workstation LAN address with a TCP connection to the running fixture. The check used Android Toybox with a three-second connection timeout and sent no application data. Reproduce it against the one private listener started by the fixture:

```powershell
adb -s <disposable-emulator-id> shell toybox nc -4 -n -z -w 3 <fixture-LAN-IPv4> <fixture-port>
```

A successful TCP probe confirms the AVD can reach the LAN listener. Chrome TLS trust, pairing, and in-browser recovery must still pass on Android.

### Android 17 certificate setup

An Android Studio AVD running Android 17 installed the private LAN fixture CA through **Settings → Security & privacy → More security & privacy → Encryption & credentials → Install a certificate → CA certificate**. Only the public DER certificate was copied. The SHA-256 hash matched on Windows and Android, and Android listed the installed CA under **Trusted credentials → User**. Execution policy denied an ADB command to open Chrome at the LAN HTTPS URL, so Chrome navigation and pairing remain unverified. The test CA was uninstalled, its Downloads copy removed, and the fixture listener stopped.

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

3. Drag only `OMP-LAN-acceptance-CA.crt` from the printed fixture directory onto the visible AVD window. It appears in Android Downloads. On Android, open **Settings → Security & privacy → More security settings → Encryption & credentials → Install a certificate → CA certificate**, select the file, and confirm. Keep the private leaf key and desktop authorization files on the workstation. Use normal Chrome navigation and certificate validation. [Emulator file transfer](https://developer.android.com/studio/run/emulator-install-add-files?hl=en), [Android certificate settings](https://support.google.com/pixelphone/answer/2844832)
4. Open the printed HTTPS origin in Android Chrome. Check that the site security panel reports a secure connection. Record the Android, Chrome, GUI, and OMP versions. Use the desktop's pairing invitation and compare the code displayed in Chrome. Approve only `view`, `create_sessions`, and `session_actions`. Confirm that the workbench opens, a reload retains the lease, a withheld scope is refused, and the invitation cannot be reused. Keep codes, invitation fragments, cookies, and credentials out of the record.
5. Create a fixture session in Chrome. Send `Show the fixture form using the ask tool, then answer.` Wait for the form, close the native desktop window normally, and confirm that its process exits. In Chrome, complete the form and observe the fixture's final response. With a second form pending, race a Chrome answer with an authorized local answer. Record one HTTP 200, one HTTP 409, and one completed turn.
6. With another form pending, take the AVD offline using its network controls. Verify an actual Chrome API request fails while the host retains the form. Restore connectivity and verify that the same lease and session recover. Complete the form and verify one settled turn. Record whether recovery required a reload.
7. Reopen the desktop with the same disposable app data directory or use the local API to revoke the Chrome lease while a form is pending. Look for HTTP 401 on the next authenticated Chrome request, a return to pairing, and cleared workspace content. Complete the outstanding turn through the authorized local client.
8. Stop the fixture with Ctrl+C. Remove the test CA from the disposable AVD's user credentials, close the emulator, and discard the fixture directory after retaining any sanitized evidence.
