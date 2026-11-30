# Managed OMP updates

OMP GUI pins new engine installations to Oh My Pi **19.3.0**. The host downloads the native Windows asset for its build architecture. Both SHA-256 digests and exact byte counts are embedded in the installer. The pins match the official release manifest and GitHub asset metadata. [Upstream release](https://github.com/can1357/oh-my-pi/releases/tag/v19.3.0) · [Official SHA256SUMS.txt](https://github.com/can1357/oh-my-pi/releases/download/v19.3.0/SHA256SUMS.txt) · [Release asset metadata](https://api.github.com/repos/can1357/oh-my-pi/releases/tags/v19.3.0)

| Native build | Asset | Bytes | SHA-256 |
| --- | --- | ---: | --- |
| Windows x64 | `omp-windows-x64.exe` | 267,431,936 | `b8361858a0232c01dd852e51ed2be313990b6b68cdf8253760cb9a78cd0c4931` |
| Windows ARM64 | `omp-windows-arm64.exe` | 249,509,376 | `99dab6672eacae43dbd8d37e47ec6ea424abf821a76b824995630fed6cf5b02f` |

## Host integration

- `pinned_release()` returns the version, tag, asset, URL, size and SHA-256 for update status.
- `managed_dir(data_dir)` returns `<data_dir>\managed-omp`. `install_pinned(data_dir)` streams the download into a temporary sibling directory, checks its size and hash, and requires `omp.exe --version` to report the pinned version. It publishes `v<version>-<sha256>\omp.exe` with a same-volume directory rename and returns a serializable `ManagedCandidate` with `version`, `path`, `size` and `sha256`. A retry reuses a published release after rechecking its bytes and version.
- `discover_candidates(data_dir, installed_path)` returns existing native executable paths in order. It checks the configured path, `<data_dir>\omp.exe`, the upstream `PI_INSTALL_DIR` and `%LOCALAPPDATA%\omp` locations, absolute `PATH` directories, and the default Bun user bin. `probe_engine(path)` runs a trusted host-local executable with `--version` and requires exactly `19.3.0`, accepting the upstream `omp/` prefix.
- `probe_managed(data_dir, candidate)` checks the path, size, SHA-256 and recorded version of a managed record from the host DB. This supports a retained release after the built-in pin changes. Read candidate metadata from the host DB or the installer result.

`GET /v1/engine` reports the current selection, the pinned release and any previous managed selection. `POST /v1/engine/install` with `{"confirmed":true}` stages the release on a blocking worker. The host serializes selection changes and saves the active and previous metadata together in one SQLite statement. A retry of the active release preserves the previous selection. The committed path is used for new engine processes, and running sessions retain their executable.

`GET /v1/engine/releases` compares the current probe with the latest stable release on the official GitHub Releases endpoint. Pass `workspace_id` and `root_id` together to check a root’s named environment. Compare `installed` and `available.version` with `pinned`. `available.compatible` means the latest stable is the exact supported pin. `release_error` explains an unavailable update check while preserving the installed version and target. For an existing install, `external_check` gives the executable and `update --check` arguments to run in that installation’s environment. Use its original manager to update. App-managed mutation currently targets native Windows only. [GitHub Releases API](https://docs.github.com/en/rest/releases/releases#get-the-latest-release)

`POST /v1/engine/rollback` with `{"confirmed":true}` revalidates the retained managed selection, or probes the configured or discovered local engine when no previous managed release is recorded. The host saves the rollback only after a successful probe. `POST /v1/engine/path` lets the local host client select an absolute executable path with `{"path":"C:\\path\\to\\omp.exe","confirmed":true}`. Local engines must report the pinned version.

An interrupted download may leave an unreferenced `.stage-*` directory. Remove old staging directories while the host is stopped. If a published copy fails verification, take it out of use and move the damaged directory aside after its processes exit, then retry the install.

## Verification

```powershell
cargo test --lib install::tests
cargo test --lib install::tests::official_release_installs_and_probes -- --ignored --exact
```

The opt-in test downloads and runs the official native asset in a temporary directory. Allow about 270 MB of temporary disk space.
