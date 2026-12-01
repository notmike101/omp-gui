# Managed OMP updates

OMP GUI pins new engine installations to Oh My Pi **19.3.0**. The host selects the native Windows asset for its build architecture or the Linux asset for the selected WSL distro’s architecture and libc. SHA-256 digests and exact byte counts are embedded in the installer. The pins match the official release manifest and GitHub asset metadata. [Upstream release](https://github.com/can1357/oh-my-pi/releases/tag/v19.3.0) · [Official SHA256SUMS.txt](https://github.com/can1357/oh-my-pi/releases/download/v19.3.0/SHA256SUMS.txt) · [Release asset metadata](https://api.github.com/repos/can1357/oh-my-pi/releases/tags/v19.3.0)

| Native build | Asset | Bytes | SHA-256 |
| --- | --- | ---: | --- |
| Windows x64 | `omp-windows-x64.exe` | 267,431,936 | `b8361858a0232c01dd852e51ed2be313990b6b68cdf8253760cb9a78cd0c4931` |
| Windows ARM64 | `omp-windows-arm64.exe` | 249,509,376 | `99dab6672eacae43dbd8d37e47ec6ea424abf821a76b824995630fed6cf5b02f` |
| Linux x64 glibc | `omp-linux-x64` | 309,758,128 | `426c08121237d300912ae86359bc3d5c56feb52e0b8b2159d7ec782468faed96` |
| Linux ARM64 glibc | `omp-linux-arm64` | 259,771,384 | `4cd48a025a55673ea93d9d041697eed52d8805822a856b50b8e7d0261ed8a7a5` |
| Linux x64 musl | `omp-linux-musl-x64` | 256,185,880 | `878931d964aeb3282750ebb255eb50e0c931ea4711dc9a0d038b24757684c2a8` |
| Linux ARM64 musl | `omp-linux-musl-arm64` | 252,124,376 | `a8e67992b57f91b6fd4fa0ae6d356dc72ff80bbcca3f2637fb3bbed6bb154538` |

## Host integration

- `pinned_release()` returns the version, tag, asset, URL, size and SHA-256 for update status.
- `managed_dir(data_dir)` returns `<data_dir>\managed-omp`. `install_pinned(data_dir)` streams the download into a temporary sibling directory, checks its size and hash, and requires `omp.exe --version` to report the pinned version. It publishes `v<version>-<sha256>\omp.exe` with a same-volume directory rename and returns a serializable `ManagedCandidate` with `version`, `path`, `size` and `sha256`. A retry reuses a published release after rechecking its bytes and version.
- `discover_candidates(data_dir, installed_path)` returns existing native executable paths in order. It checks the configured path, `<data_dir>\omp.exe`, the upstream `PI_INSTALL_DIR` and `%LOCALAPPDATA%\omp` locations, absolute `PATH` directories, and the default Bun user bin. `probe_engine(path)` runs a trusted host-local executable with `--version` and requires exactly `19.3.0`, accepting the upstream `omp/` prefix.
- `probe_managed(data_dir, candidate)` checks the path, size, SHA-256 and recorded version of a managed record from the host DB. This supports a retained release after the built-in pin changes. Read candidate metadata from the host DB or the installer result.

`GET /v1/engine` reports the current selection, the pinned release and any previous managed selection. `POST /v1/engine/install` with `{"confirmed":true}` stages the release on a blocking worker. The host serializes selection changes and saves the active and previous metadata together in one SQLite statement. A retry of the active release preserves the previous selection. The committed path is used for new engine processes, and running sessions retain their executable.

The engine panel on either client shows the host's latest installation, repair, selection, rollback, or Bun update, including its target and outcome. If the connection drops after confirmation, reopen the engine panel and check that report and the selected executable. The host continues the confirmed change after a client disconnect and refuses concurrent installation changes.

The host shutdown preview identifies any active engine change. Confirmed shutdown is refused while that work is running, so the host can publish the verified selection or record the manager's result. Refresh the preview after it finishes. Closing the desktop window still detaches immediately. The packaged Windows host refused a shutdown confirmation during a real WSL executable probe and finished that selection after its initiating connection closed. The compact Chrome fixture showed the running update in the preview and made confirmation available after refreshing the completed outcome.

On Windows 11 Pro x64 with OMP 19.3.0, the packaged host completed a WSL path selection after the initiating HTTP socket closed. It rejected a competing retry while the operation ran. After another selection changed the active path, replaying the original request ID returned its saved response and preserved the newer path. A compact desktop Chrome fixture recovered the simulated WSL Bun update after losing the POST response and refreshed the selected version from host status. [WSL fixture](../tests/wsl_session_e2e.py) · [Chrome fixture](../tests/mobile_transcript_e2e.cjs)

**Check OMP version and releases** (`GET /v1/engine/releases`) probes the selected external executable with `--version` and compares the observed version with the app pin and latest stable GitHub release. Pass `workspace_id` and `root_id` together for a named distro. `available.compatible` means the latest stable is the exact supported pin. `release_error` describes an upstream lookup failure and `probe_error` describes an unavailable or incompatible selected engine. [GitHub Releases API](https://docs.github.com/en/rest/releases/releases#get-the-latest-release)

The `external_installation` object carries the resolved executable path, owner evidence, and remediation. The owner comes from the installation's `manager.json`, a Windows Bun launcher sidecar, or a WSL path inside the Nix store when present. Selection source and ownership are different fields. OMP 19.3.0 resolves its updater target through PATH and its update command selects a channel. New external Windows RPC and OMP terminal launches recheck the selected executable's version. [OMP updater implementation](https://github.com/can1357/oh-my-pi/blob/v19.3.0/packages/coding-agent/src/cli/update-cli.ts#L970)

**Update through Bun** appears after a release check for an older OMP in a verified Windows x64 Bun installation. The preview identifies the launcher, Bun executable and version, OMP version change and public npm registry. A confirmed update rechecks the launcher sidecar, Bun's global bin directory and installed packages, then uses Bun to install the exact 19.3.0 coding agent, native package and Windows x64 native package together. A temporary Bun configuration pins the OMP scope to the reviewed registry. The host checks that the override resolves the same global bin and package listing before installing. Detach Windows OMP sessions and remove their OMP terminals first. Close any independently launched OMP CLI in that installation before confirming. The host verifies the resulting launcher version and retains the existing OMP config and session data. If the manager cannot be verified, use the original manager or install the workbench-managed pin side by side. [Tagged Bun update arguments](https://github.com/can1357/oh-my-pi/blob/v19.3.0/packages/coding-agent/src/cli/update-cli.ts#L1260)

The preview includes the exact package directory. The host follows the Windows Bun shim to the coding agent entry point in that directory and verifies all three installed package versions after the update. If an update is interrupted or cannot be verified, the installation requires verification across host restarts. Repair it through the original Bun manager and run the release check again, or select the app-managed pin. [Bun's Windows shim format](https://github.com/oven-sh/bun/blob/bun-v1.4.4/src/install/windows-shim/BinLinkingShim.rs#L3-L12)

`POST /v1/engine/rollback` with `{"confirmed":true}` revalidates the retained managed selection, or probes the configured or discovered local engine when no previous managed release is recorded. The host saves the rollback only after a successful probe. `POST /v1/engine/path` takes an absolute executable path and `confirmed:true`. Paired devices need both Admin and Terminal for path selection. This build accepts the exact pinned version.

Use **Install or repair pinned release** on either client if the active managed binary is missing or its integrity check fails. The host downloads, verifies and probes a replacement before atomically publishing it at the same release path. The existing rollback selection is retained. If Windows denies replacement because a process still holds the executable, close that process and retry. An interrupted download may leave an unreferenced `.stage-*` directory. Remove old staging directories while the host is stopped.

## WSL installation and selection

Pass `workspace_id` and `root_id` together as query parameters to `GET /v1/engine` and `GET /v1/engine/releases`, or as fields in the JSON body for install, rollback, or path selection. Omit both to target the native Windows engine. A registered Windows root also targets the native engine. For example, install for a registered WSL root with:

    {"workspace_id":"…","root_id":"…","confirmed":true}

On WSL, the host probes the architecture and libc under the distro’s default user. It streams the official asset through standard input to a private sibling staging directory, verifies the exact size and SHA-256, and runs `omp --version` before publishing:

    $HOME/.local/share/omp-gui/managed-omp/v<version>-<sha256>/omp

The managed directory and executable must resolve to the distro user’s real paths. Install may start the selected distro. It needs the distro’s standard command-line utilities and the Linux runtime libraries required by the release. It does not use package managers or edit a startup file, shell PATH, or system OMP installation.

Selections are shared between roots in the same registered distro. Status returns the target’s `engine.path` as a Linux path or `omp`, the guest release metadata when detected, and `rollback_available`. `POST /v1/engine/path` accepts an absolute Linux path for a WSL target. Install and path selection retain the prior selection, including the initial distro PATH executable. A retry of the same release keeps that prior selection. Rollback requires the pinned version and revalidates the retained managed bytes or previous external executable before saving the selection. The new selection applies to newly started engines, interactive OMP terminals, history operations, provider setup and OMP resource management.

For an older Bun-managed OMP in a glibc x64 or ARM64 WSL distro, **Check OMP version and releases** offers **Update through Bun** when Bun 1.4.4 or later owns the launcher. Both clients show the named environment, resolved executable, package tree, registry, and three exact package versions before confirmation. The host rechecks the same root, launcher, Bun runtime and global installation, then invokes Bun in the distro as its default user. Detach the distro's OMP engines and remove their OMP terminals first. Close independent OMP CLI instances using that install before confirming.

The host records an in-progress update before changing the package tree. The Linux updater uses a guest-side advisory lock and a bounded execution time so another host attempt cannot race a Bun process left behind after a host interruption. This flow needs `flock` and `timeout` in the distro. After a failure or interruption it requires verification of the original installation before new external OMP launches in that distro. Repair the original install through Bun and use **Check OMP version and releases** to verify the three packages, or select the verified app-managed pin. The native Linux npm add-on requires glibc, so the musl remediation points to the app-managed musl build. Installations under the Nix store identify the original flake input or profile as the place to update. [Pinned OMP updater](https://github.com/can1357/oh-my-pi/blob/v19.3.0/packages/coding-agent/src/cli/update-cli.ts) · [Bun global installation settings](https://bun.com/docs/runtime/bunfig#install-globaldir)

Use **Install or repair pinned release** with the affected WSL root selected to replace a missing or damaged pinned binary. A damaged directory layout, a symlink, or a path owned by a different guest user requires resolving that path in the distro or selecting a working engine. An interrupted transfer may leave an unreferenced `.stage-*` directory inside the managed directory. Clear such directories only after the corresponding installer has stopped.

## Verification

```powershell
cargo test --lib install::tests
cargo test --lib install::tests::official_release_installs_and_probes -- --ignored --exact
```

The opt-in test downloads and runs the official native asset in a temporary directory. Allow about 270 MB of temporary disk space.

On Windows x64, `py -3 tests/bun_manager_e2e.py <bun.exe> --host <omp-host.exe>` exercises the confirmed host workflow with Bun 1.4.4 or newer. It isolates the global package and bin directories, cache, registry configuration and OMP profile. It installs OMP 19.2.0, rejects stale and repeated host confirmations, upgrades the three packages to 19.3.0, checks an unavailable version through Bun, and rolls back through Bun to 19.2.0. [Bun global installation settings](https://bun.com/docs/runtime/bunfig#install-globaldir) · [OMP 19.3.0 runtime requirements](https://github.com/can1357/oh-my-pi/blob/v19.3.0/packages/coding-agent/package.json#L573)

For a disposable WSL distro with the required runtime libraries installed, set `OMP_GUI_INSTALL_TEST_WSL_DISTRO` to its registered name and run:

    cargo test --lib install::wsl::tests::official_linux_release_installs_and_reuses -- --ignored --exact

This test checks the official Linux asset through installation, an independent probe, and reuse of the verified copy. In a separate temporary guest home, it rejects a damaged download, repairs corrupt and missing copies at the same path, and refuses to replace a symlink. The first published copy remains in the disposable distro.

The live WSL session harness also covers side-by-side activation from an external 19.2.0 to managed 19.3.0. It checks a new RPC process against the managed binary, leaves the old executable on PATH for standalone use, and verifies that rollback to the incompatible version is rejected. See the `--upgrade-from-19-2` instructions in [WSL acceptance](wsl.md).

The Bun fixture uses a disposable glibc x64 WSL distro with no OMP or Bun on PATH and a verified Linux glibc Bun 1.4.4 binary. It exercises the host-confirmed original-manager update, rejects confirmations for the wrong root or already used, and checks the three installed packages and the preserved synthetic profile. A fixture-controlled installer failure verifies the durable repair state across a host restart and recovery through the original manager. [Bun 1.4.4 release](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.4)

```powershell
py -3 -B tests/wsl_bun_e2e.py <omp-host.exe> <linux-bun> <disposable-distro>
```

The Android fixture exercises the same update through the paired browser over trusted LAN HTTPS. [Android WSL update acceptance](remote-acceptance.md#android-wsl-bun-update)
