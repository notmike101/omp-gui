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

### Release host acceptance test, 2026-11-29

Tested a copy of `target/release/omp-host.exe` with SHA-256 `BB548F0338447ECB742655510A5C56F05B7B0793FCD0BB974A406C6523C399B6`. The host used a fresh `OMP_GUI_DATA_DIR` and a temporary Windows profile. The selected distro was a disposable Alpine 3.23.8 WSL2 import with the verified x64 musl OMP 19.3.0 release, Git 2.52.1, and `libstdc++`. The only Git writes were to seed the disposable guest checkout.

| Host operation | Verified result |
| --- | --- |
| `GET /v1/environments` and `POST /v1/workspaces` | Discovery returned the test distro. Posting a root with environment `wsl:<test-distro>` preserved the Linux directory `/opt/omp-host-e2e/work tree`. |
| Root `/files?path=marker.txt` and `/review` | UNC preview returned the changed text. Linux Git reported branch `fixture`, an unstaged change to `marker.txt`, and a diff replacing `baseline fixture` with `changed fixture`. The staged diff was empty. |
| `POST /v1/sessions`, session `/actions` and `/events` | A fresh session with model `fixture/fixture-model` returned a successful, correlated real OMP `get_state` response, followed by successful detach. The model was declared in the guest's `~/.omp/agent/models.yml` with a fixture API key and a loopback URL. This test sent no model prompt. |
| `POST /v1/terminals`, terminal `/input`, poll and delete | A WSL terminal accepted input and printed the selected Linux working directory. The headless client answered ConPTY's `ESC [ 6 n` cursor query with `ESC [ 1 ; 1 R` before sending shell input. The shell returned exit code 0, output drained, and the terminal record was removed. |
| `POST /v1/shutdown` | The isolated host exited with code 0 after a shutdown preview and confirmation. |

The disposable distro was unregistered after the test. Both Rancher distributions stayed stopped.

### Reproduce a real prompt and resume in WSL

Run the fixture with a built Windows host, a **named disposable WSL distro**, and an absolute path to real Linux OMP 19.3.0 in that distro. The distro’s default user needs Git, Python 3, and the Linux OMP runtime dependencies. The fixture does not install software.

```powershell
py -3 tests/wsl_session_e2e.py --check
py -3 tests/wsl_session_e2e.py <host.exe> <disposable-distro> --linux-omp /usr/local/bin/omp --terminal
```

`--check` validates argument preparation and exercises the existing synthetic model’s form and answer responses on local loopback without invoking WSL. The live run starts the same model on `127.0.0.1` inside the named distro. It uses a temporary Linux OMP profile and Git checkout and temporary Windows host data. By default it deliberately configures an unavailable Windows OMP path to prove the Linux selection is independent. Add `--windows-omp <omp.exe>` to verify a separate pinned native executable as well. The Linux launcher delegates to the supplied executable and records the RPC launch arguments.

The host verifies the exact Linux engine version, canonicalizes a workspace alias, and fetches the native per-file Git patch. It then previews the file over UNC and launches a disposable Windows editor probe. The probe must receive the WSL file and line in one argument. The fixture needs the repository's pinned Rust toolchain to build the probe. It submits a real OMP prompt, answers the fixture form, and waits for correlated completion, settlement, and saved history. After a graceful host restart it compares the OMP session ID, canonical Linux JSONL path, transcript, and resume argument. The model request log must stay unchanged during reattachment. With `--terminal`, the fixture also sends input through ConPTY and checks the canonical Linux working directory, the exit status, and terminal removal.

The fixture stops on a failed or timed-out WSL preflight. A successful local `--check` covers only preparation and the synthetic model.

Add `--mcp-oauth` to exercise the protected HTTP MCP lifecycle in a saved OMP terminal. A guest loopback issuer and an isolated browser stand-in run authorization discovery, redirect, code exchange and PKCE against the pinned OMP binary. The fixture rotates the grant with `/mcp reauth`, verifies authenticated tool discovery, clears the stored grant with `/mcp unauth`, and expects HTTP 401 on the next MCP connection. It checks the project definition across reauthorization and checks that the user MCP config stays untouched. It uses no external account or workstation browser.

Run `py -3 tests/wsl_session_e2e.py <host.exe> <disposable-distro> --provider-oauth` for the separate provider sign-in test. It selects a provider extension from the actual `omp login` chooser in the host's WSL terminal. The guest-only browser stand-in follows a loopback redirect, and the issuer verifies PKCE. The test closes the terminal, launches a second OMP process in the same project and profile, and checks that the model endpoint accepts the saved bearer credential. It signs out through `/logout` in a separate host-owned OMP terminal and confirms the credential is gone from the guest profile. It signs in again directly with the provider ID, checks the saved credential through OMP RPC, rejects unconfirmed removal and a changed root, and verifies no account remains after removal or a retry. Production issuers and native browser handoff still need live acceptance.

The same fixture also switches the selected launcher to a second disposable OMP profile with identical account metadata and credential ID. The original review must be refused in the second profile. After restoring the first profile, removal succeeds there.

Add `--managed` to test confirmed host activation of the pinned Linux release and rollback to the fixture's external executable. The check rejects a missing executable and confirms that the existing OMP turn keeps its pending form through selection changes. It also holds a version probe open, verifies that a competing engine change is refused, moves the workspace root during the probe, and confirms that the stale request cannot change the saved distro selection. Allow room in the disposable distro for a managed copy.

Add `--upgrade-from-19-2` with official OMP 19.2.0 on the disposable distro's PATH and pass a separate pinned 19.3.0 executable via `--linux-omp`. The fixture uses a private guest profile through WSLENV. It activates the managed pin, verifies the executable of a live RPC process, checks that the external 19.2.0 remains on PATH, and confirms that rollback to the incompatible release leaves the managed selection and its attached session intact. [OMP 19.2.0 release](https://github.com/can1357/oh-my-pi/releases/tag/v19.2.0)

## November 30, 2026 acceptance

The Windows WSL service initially timed out on distro discovery, guest launch, and shutdown. After an administrator tried to restart the service, it came back under a new process and the registered test distro started. The guest was disposable Alpine 3.22.2, x86_64, running as its default root user with Git 2.49.1, Python 3.12.16, and the official OMP 19.3.0 musl binary. The tested Windows portable host was built at `4447f7b703a52bd07ce4f2b18da308e434567e67`.

- The live prompt-and-resume fixture passed exact WSL engine selection independent of Windows, a spaced Linux path with a symlink alias, native Git diff, UNC preview, the Windows editor argument, a real OMP tool and answer, canonical history resume without replay, and WSL terminal input and exit.
- The packaged host created and rotated a synthetic credential in the selected guest profile, completed the OMP connection check through the guest's loopback provider, and removed the custom provider. The original guest catalog returned and the responses omitted both credentials.
- In the guest project, management created and read a template, rejected a stale edit, and removed the template with its current revision. It added a project-scoped MCP server, verified that inspection started no process, and connected to the real guest stdio server through OMP. After disablement and a host restart, the server stayed stopped while the conversation resumed, and removal cleared it from management inventory.
- The Windows portable host at `a377059` passed the opt-in MCP OAuth test with actual OMP 19.3.0. OMP discovered the loopback issuer, exchanged the code with PKCE, and connected with each of two issued credentials. After `/mcp unauth`, `/mcp test` received HTTP 401 again. External OAuth issuers and the workstation browser handoff still need live acceptance.
- The management API registered a disposable local marketplace in the guest profile, installed its extension in project scope, disabled and re-enabled it, and confirmed that a real OMP session discovered the extension command. After uninstalling it and removing the marketplace, a fresh OMP process resumed the same history without the extension command.
- The native desktop's Resources dialog saved a project skill that `omp skill list --json` discovered as `native:project` at the selected Linux path. Android Chrome created, read, revised and removed a project template over trusted private-LAN HTTPS. The mobile check verified the reviewed workspace and distro in the confirmation and checked the real guest file for each change. [Android WSL fixture](remote-acceptance.md#android-wsl-management)
- The live worktree fixture passed WSL ownership, cleanup protection, and merged removal. [Worktree fixture](worktrees.md)
- The opt-in managed install test passed verified official musl installation, probing and reuse. The packaged host rejected a missing executable, activated the managed pin and rolled back to an external executable at the same pin with a live turn attached. A later live test passed side-by-side activation from the official 19.2.0 musl binary to 19.3.0 with the expected refusal to roll back to 19.2.0. [Engine update fixture](updates.md)
- On a separate Debian 13 x64 WSL2 fixture, the release check verified the actual Bun global launcher and rejected a mismatched global package tree. A host-confirmed update upgraded the original installation from OMP 19.2.0 to 19.3.0, refused a wrong-root or reused confirmation, and preserved synthetic OMP profile data. An installer failure required verification after a host restart, and an original-manager repair cleared that state. On Alpine the published 19.3.0 Bun packages installed but OMP rejected their glibc-linked add-on at startup. [Original-manager fixture](updates.md#verification)
