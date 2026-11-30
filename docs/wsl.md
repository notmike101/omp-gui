# Windows Subsystem for Linux

`wsl::discover()` uses the quiet WSL lists for registered and running distributions. It handles UTF-16LE and UTF-8 output and avoids parsing localized headers or status labels. Each entry includes the registered name and whether it was running when queried. Listing does not start a distro. Run discovery separately from any health probe, and make the user choose a distro before starting it.

## Host integration

Construct a target from the selected registered name, the absolute Linux workspace path, and the execution user. `WslUser::Default` uses the distro's configured user. An explicit `WslUser::Root` passes `--user root` to launch as Linux UID 0 inside the selected distro.

```rust
let target = WslTarget::new(distro, linux_cwd, WslUser::Root)?;
let version = target.omp_version(linux_omp)?;
let config = target.translate_windows_path(windows_overlay)?;
let mut command = target.command(linux_omp)?;
command.args(["--mode", "rpc-ui"]).arg("--config").arg(config);
```

The engine can accept a prepared `std::process::Command` and own the RPC pipes and lifecycle. Use Linux paths for `--config`, file-based `--session` values, and each `--add-dir`. For a fresh-session overlay created on Windows, `translate_windows_path` runs `wslpath -a -u` under the selected distro and user. Pass the resulting Linux path to OMP and keep the Windows file alive while OMP needs it. Use `real_directory` to resolve workspace aliases with `pwd -P`. An absolute executable path is useful when OMP was installed under a home directory or a shell profile normally adds it to `PATH`. `omp_version` runs under the same user and directory as the engine and strips the optional `omp/` prefix from the version. It checks executable startup and returns the version for the host to compare with its pin.

WSL can fall back to `/` when `--cd` fails. The command uses `--distribution … --cd … --exec /bin/sh` with a fixed script that checks the directory and then calls `exec`. The directory, program, and program arguments are individual arguments to the script. A failed directory check prevents the program from running. For paths containing a quote or backslash, the command starts with `--cd /` and lets the script enter the requested directory, avoiding ambiguity in the WSL option parser. Discovery and version probing are synchronous. Treat a version probe as a launch because it can start a stopped distro.

## Git and files

Use `target.git_command()?` for review operations in the Linux checkout. It uses the same Linux identity and working directory as OMP, disables optional Git locks and the configured fsmonitor hook, and invokes Git without a pager. The host selects the read-only subcommands and applies its usual output limits.

Use `target.unc_path()?` as the selected root for the existing Windows file browser. It maps representable paths to `\\wsl.localhost\<distro>\...`. Keep the browser's canonical containment checks on every relative request. The share serves files using the distro's default user, including when OMP runs as root. Root-only preview would need a Linux-side reader with equivalent containment and size checks. Live access to the share can start the selected distro.

## Verification

Run `rustc --edition 2024 --test src/wsl.rs -o <temporary-path>\wsl-tests.exe` from the repository and run the binary. To test WSL without using an existing distro, import a verified root filesystem under a unique disposable name with `wsl --import <name> <directory> <tar> --version 2`. Give the disposable distro a non-root default user to test both identities. Verify that a root command prints `0` with `id -u`, a default command reports the non-root user, a missing directory fails, and Linux OMP reports its version under both users. Translate a Windows overlay with spaces in its name and open it from Linux. Point the target at a symlink and verify that `real_directory` returns the directory the symlink resolves to. Clean up the disposable distro by its exact name with `wsl --unregister <name>`.

[Microsoft WSL commands](https://learn.microsoft.com/en-us/windows/wsl/basic-commands) · [Microsoft WSL file permissions](https://learn.microsoft.com/en-us/windows/wsl/file-permissions)
