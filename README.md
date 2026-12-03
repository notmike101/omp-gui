# OMP GUI

OMP GUI is a local Windows x64 workbench for [Oh My Pi](https://omp.sh). The native desktop window and responsive browser client connect to the same per-user Rust host. The host owns OMP children, terminal output, pending dialogs, and workspace associations. Closing the window leaves work on the host. OMP owns canonical conversation files.

This is the 0.1.0 preview. See [capabilities and acceptance](docs/capabilities.md) for the implementation boundary and the [OMP 19.3.0 adapter notes](docs/omp.md) for the exact upstream contract.

## Run

1. Run the Windows installer, or extract the portable ZIP and launch `omp-gui.exe` beside `omp-host.exe`. The local builds are unsigned.
2. Open **Settings → Host & providers → Manage OMP** to check your existing Windows installation, choose its executable, or install the verified 19.3.0 build.
3. Create a workspace with one or more roots. Select the working root before creating a session. Additional compatible roots are passed to OMP as `--add-dir` entries.
4. For an existing OMP profile, use its configured model or enter a `provider/model` selector. For first run, open **Settings → Host & providers → Providers** for a custom OpenAI-compatible endpoint or choose **Settings → Host & providers → Provider sign-in** to run upstream `omp login` in the selected environment. Credentials entered for a custom provider are saved in OMP's native user config. [Provider setup and storage](docs/providers.md)
5. Use **Settings → Host & providers → Shut down host** to see and confirm which sessions and terminals will stop. Use session **Detach engine** before opening that same OMP history in the CLI.

Remote access is opt-in. Pair the [native Android client](docs/android.md) or the browser over [HTTPS on a private LAN](docs/remote.md#private-lan-with-caddy). Both use the same desktop-approved permissions. [Browser acceptance record](docs/remote-acceptance.md)

This build runs OMP on Windows. Saved WSL roots and sessions appear as unavailable references. Their files and OMP histories stay on disk. The prior WSL-enabled preview is preserved on [archive/wsl](https://github.com/notmike101/omp-gui/tree/archive/wsl).

## Build and verify

Use Rust 1.96.0 with the MSVC Windows x64 toolchain. Git is needed for review and worktrees. Python 3 runs the synthetic OMP integration driver. NSIS 3.12 builds the installer.

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --bin omp-gui --bin omp-host
py -3 tests/host_e2e.py target/debug/omp-host.exe (Get-Command omp.exe).Source --terminal
./scripts/package.ps1 -MakeNsis C:/path/to/makensis.exe
```

Use the [installation and troubleshooting guide](docs/install.md) for package validation and uninstall details, [protocol v1](docs/protocol-v1.md) for client integration, and the [desktop notes](docs/desktop.md) for toolkit and visual decisions.

## Licensing

The repository has no selected license for original OMP GUI work. The vendored terminal components keep their upstream notices in `mobile/vendor`. OMP is a separately obtained runtime under its upstream terms.
