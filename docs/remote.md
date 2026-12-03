# Remote access

OMP GUI serves the mobile workbench through an HTTPS reverse proxy. The Windows host uses a separate IPv4 loopback listener for mobile web assets, pairing, and the scoped v1 API. The desktop listener uses its own Bearer credential from `%LOCALAPPDATA%\OMP GUI\host.json`.

## Private LAN with Caddy

Use the workstation’s address on a private Ethernet or Wi-Fi network. Replace the example `192.168.1.25` with that address. Keep the endpoint on the LAN and reserve the address in DHCP or update the origin and certificate when it changes.

1. Save the following as `Caddyfile` outside the repository. Run `caddy run --config .\Caddyfile --adapter caddyfile` in its directory. If prompted by Windows Firewall, allow Caddy on the Private network profile. On managed networks, ask the administrator to allow TCP 8443 to this address from the phone’s subnet.

   ```caddyfile
   {
       admin off
       skip_install_trust
       auto_https disable_redirects
   }

   https://192.168.1.25:8443 {
       bind 192.168.1.25
       tls internal
       reverse_proxy 127.0.0.1:31844
   }
   ```

2. Run `caddy environ` to find `caddy.AppDataDir`. Copy only `pki\authorities\local\root.crt` from that directory to the Android device. Follow Android’s **Encryption & credentials → Install a certificate → CA certificate** flow and verify the certificate fingerprint before installing. The private key stays on the workstation. A certificate already trusted by the phone can be supplied via Caddy’s `tls <cert_file> <key_file>` directive instead, with a matching address or hostname in its subject alternative names. [Caddy installation](https://caddyserver.com/docs/install) · [Caddy TLS and proxy configuration](https://caddyserver.com/docs/caddyfile/directives/tls) · [Android certificate settings](https://support.google.com/pixelphone/answer/2844832)

3. Shut down the old OMP host from the desktop. Set the external HTTPS origin and start OMP GUI as the workstation user.

   ```powershell
   $env:OMP_REMOTE_ORIGIN = 'https://192.168.1.25:8443'
   $env:OMP_REMOTE_PORT = '31844'
   & 'C:\path\to\omp-gui.exe'
   ```

4. On Android, open the configured origin in Chrome and use **Settings → Host & providers → Pair a device** in the Windows window to issue and approve an invitation. Chrome should load with a verified certificate before you pair. For Android Studio, enter the same LAN address in the emulator. The certificate must cover the address typed into Chrome. [Android Emulator networking](https://developer.android.com/studio/run/emulator-networking)

5. To disable LAN access, stop Caddy and revoke devices in **Settings → Host & providers → Pair a device**. Remove `OMP_REMOTE_ORIGIN` and `OMP_REMOTE_PORT` and restart the host to remove its secondary listener. Remove the LAN CA from Android if it is no longer needed.

## Existing Tailscale VPN

1. Install Tailscale on the PC and phone and connect both to the tailnet. Grant network access to the PC's HTTPS Serve endpoint only to tailnet members who should be able to request pairing.
2. In a Windows administrator terminal, run these commands. Follow the Tailscale prompt if it needs to enable HTTPS certificates.

   ```powershell
   tailscale serve --bg --https=443 http://127.0.0.1:31844
   tailscale serve status
   ```

3. Shut down the existing OMP host from the desktop before configuring remote access. In a PowerShell session running as the same Windows user as the desktop app, set the origin to the exact HTTPS URL printed by Serve, with the trailing slash removed. Start OMP GUI from that session so the host inherits both environment variables. `OMP_REMOTE_PORT` must match the proxy target.

   ```powershell
   $env:OMP_REMOTE_ORIGIN = 'https://workstation.example.ts.net'
   $env:OMP_REMOTE_PORT = '31844'
   & 'C:\path\to\omp-gui.exe'
   ```

4. Open the Serve HTTPS URL on the phone or scan a desktop QR invitation. Enter a device name and request pairing. On the host PC, locate the pending request by name, compare the eight-character code displayed on the phone, and enter that code while approving the request. Select scopes for the device.
5. Revoke the device from the local desktop API to remove its access. To stop serving the URL, run `tailscale serve --https=443 off` in the administrator terminal. To turn off the host's remote listener, remove both environment variables and restart the host.

Use Tailscale **Serve** to keep the URL inside the tailnet. Point either proxy at the dedicated port from `OMP_REMOTE_PORT`. The remote listener checks the exact configured Host and requires `X-Forwarded-Proto: https`. Requests that modify state must also carry the exact HTTPS Origin. A plain HTTP connection to the loopback port receives 403.

[Tailscale Serve CLI reference](https://tailscale.com/docs/reference/tailscale-cli/serve) · [Windows Serve setup examples](https://tailscale.com/docs/reference/examples/serve)

## Device scopes

Reloading a paired browser tab restores its selected workspace, root, session, and view if its lease still has access. The tab saves only the device and selection identifiers and the view name. It reloads drafts, transcripts, and pending questions from the host. A reload leaves detached OMP engines stopped. Signing out or losing the lease clears the tab’s saved selection.

| Scope | Access |
| --- | --- |
| `view` | Read host status, Windows environment availability, workspace and root metadata, session metadata, raw events, and paged transcript history. The browser offers saved conversation pages for detached or archived Windows OMP v3 sessions. History reads never start an engine or grant session actions. |
| `create_workspaces` | Register roots by host path. This can include directories outside existing workspaces. |
| `create_sessions` | Create, resume, and add context roots to a session. Grant `view` as well to select workspace, root, and session from the browser. |
| `session_actions` | Send OMP RPC actions and detach settled engines. Treat this as permission to operate OMP under the host Windows account, including any filesystem and command access OMP has. |
| `review` | Read Git branch, status, staged diff, and unstaged diff in registered roots. |
| `review_write` | Stage, unstage, or explicitly discard a literal repo-relative path or supported hunk using the current review token. The browser needs `review` to obtain that token. |
| `files` | List and preview text in registered roots. Review this carefully alongside `create_workspaces`. |
| `admin` | Check upstream engine releases, install the pin, roll back, manage providers and OMP resources, and open a root-relative path in the workstation’s configured editor. Engine path selection, host shutdown and dedicated provider sign-in also require Terminal. |
| `terminal` | Open, read, resize, send input to, stop, and remove PowerShell and OMP CLI processes. Opening saved OMP history also requires Session Actions. Listing or using a dedicated provider sign-in terminal also requires Admin. Treat Terminal as permission to run arbitrary commands with the host Windows user's access. |

The scopes apply to the host's workspaces and sessions as a whole. A device can hold any combination. Responses and assets are marked `no-store`. Pairing and device credentials are held in memory, so a host restart requires re-pairing. Challenges expire after five minutes and are claimable once by the requesting browser. A device lease expires after twelve hours. Revocation blocks subsequent API requests. Already accepted OMP work and open terminal processes can continue on the host.

Clients poll for events, terminal output and lease status over HTTPS. The proxy entry rejects protocol upgrades.

## Local desktop API

Use the desktop listener, the host file's Bearer token, and the local loopback Host. Omit the browser Origin header.

| Method and path | Request and result |
| --- | --- |
| `GET /v1/remote` | Returns `{origin, bind, scopes, pairings, devices}`. Pairings contain `{id,name,status,expires_in}`. Devices contain `{id,name,scopes,expires_in}`. Remaining lifetimes are in seconds. |
| `POST /v1/remote/invites` | Issues a five-minute, one-time QR invitation. Response is `201 {url}`. Encode the full URL in the QR. The challenge is carried only in its fragment. |
| `POST /v1/remote/pairings/{id}/approve` | Takes `{code,scopes}`, where `code` is entered from the phone and `scopes` is a nonempty list. Returns `{status:"approved"}`. |
| `POST /v1/remote/pairings/{id}/deny` | Denies a pending or approved but unclaimed request. Returns `{status:"denied"}`. |
| `DELETE /v1/remote/devices/{id}` | Revokes the device. Returns `{status:"revoked"}`. |
| `DELETE /v1/remote/devices/{id}/scopes/{scope}` | Removes one permission while leaving the device’s other permissions active. Returns updated device metadata. |

## Host integration

Call `Remote::from_env()` once at startup. If both settings are absent, it returns `None`. If one setting is absent or invalid, startup reports the configuration error. Use `remote.bind_addr()` for the additional listener. Merge `remote.local_routes()` into the initialized desktop router before applying desktop authentication. Pass the shared v1 router to `remote.public_routes(api)` before applying desktop authentication. The browser allowlist enforces Admin and Terminal together for executable paths and shutdown.

The browser calls `GET /v1/remote/me` for its own device record and `DELETE /v1/remote/me` to sign out and revoke its lease. `POST /v1/remote/pairing` takes `{name,challenge?}` and sets an HTTP-only cookie. When the phone opens an invitation, the browser reads the `#pair=…` fragment and the host consumes that value atomically on successful submission. A used or expired invitation returns 410. QR pairing still requires an approved verification code. `GET /v1/remote/pairing` resumes a pending request. `POST /v1/remote/pairing/claim` exchanges an approved challenge for the session cookie. Both cookies are Secure, host-only, and SameSite Strict. The remote router checks the cookie and scope against an explicit v1 method and path allowlist before passing the request to the shared API router.

## Browser terminal dependencies

The host embeds the published browser builds of xterm.js 6.0.0 and FitAddon 0.11.0, with their MIT notices. They load from the same origin when the Terminal tab first opens. Browser builds are stored under `mobile/vendor/`. The xterm DOM renderer applies dynamic styles and scripts remain restricted to same-origin assets.

[xterm.js 6.0.0 source and license](https://github.com/xtermjs/xterm.js/tree/6.0.0) · [FitAddon package](https://www.npmjs.com/package/@xterm/addon-fit/v/0.11.0)

The browser renders named extension form inputs, textareas, and selects as native controls. For an extension form that needs a custom widget, settle or cancel any pending RPC turn, detach the engine, then open the saved history in the OMP terminal using the Session view. Once the TUI exits, remove its terminal and reattach to continue in the browser.

## Browser Markdown

The browser renders completed assistant messages with the published markdown-it 15.0.3 browser bundle, embedded in the host and served from the paired origin. Raw HTML is escaped, images show their alternate text, and absolute HTTP(S) links open in a separate tab. Streaming text stays selectable. Formatting waits until existing selections in that message clear. Messages over 128 Ki UTF-16 code units remain in plain text.

The vendored bundle is `dist/browser/markdown-it.umd.min.js` from `markdown-it-15.0.3.tgz`. Its SHA-256 is `391f2aa638e75e6c7859d0a5c5650ef0956722a45998f17e05b83bc655778e1e`. The host includes the notices for the bundle and its bundled dependencies. [Published package](https://www.npmjs.com/package/markdown-it/v/15.0.3) · [Parser security options](https://github.com/markdown-it/markdown-it/blob/15.0.3/docs/safety.md)
