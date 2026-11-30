# Managed Git worktrees

Select the backend from the source root’s registered environment. The synchronous functions can run in `spawn_blocking`. Pass the host’s absolute app data directory, the exact checkout root from host storage, and a host-generated UUID.

```rust
let backend = worktrees::Backend::for_environment(&source.environment)?;
let record = worktrees::create(backend, &data_dir, &source.path, id)?;
// Persist the full record in host-owned storage.
let preview = worktrees::preview_cleanup(backend, &data_dir, &source.path, &record, is_open)?;
// Keep the preview on the host. After explicit user confirmation, look up the
// record again and recompute is_open while holding the host's operation guard.
worktrees::cleanup(backend, &data_dir, &source.path, &record, is_open, &preview)?;
// Remove the host registration only after successful cleanup.
```

`Registration` persists the checkout’s environment and, for WSL, the Linux UID. Existing records without those fields load as native Windows records. The host returns `environment` with each worktree and stores the same environment on the managed root. Resolve the registration by ID and verify its source workspace before preview or cleanup. Show the registered path, branch, and merge ref in the confirmation UI. Cache the opaque `CleanupPreview` server-side, bind it to the confirmation, and hold the host guard from the final session and terminal checks through removal. Identical paths in different distributions refer to separate checkouts.

Windows creation uses `<app data>/worktrees/<uuid>`. WSL creation uses `$HOME/.omp-gui-worktrees/<app-data hash>/<uuid>` in the selected distribution under its default Linux user. The two storage directories must be physically located beneath the resolved home, owned by that UID, and mode `0700`. Git runs in the selected distribution with Linux paths passed as arguments. Worktree creation and removal check that the current Linux UID matches the selected or registered UID.

Each worktree uses branch `omp-gui/<uuid>` from the current commit of the source checkout’s local branch. Cleanup checks ancestry against the recorded base branch even if the source checkout has switched branches. Squash merges and rebases can leave the worktree tip unreachable. Cleanup uses Git’s ordinary unforced removal and keeps the local branch.

Preview and cleanup verify the repository and checkout roots, storage containment, the Git worktree registration, its expected branch, and the absence of locks, operations in progress, or tracked, untracked, ignored, and index-hidden changes. Cleanup repeats the checks and compares both branch tips with the confirmed preview. Each Git command retains at most 1 MiB of stdout, plus one byte to detect overflow. Git stderr is discarded. WSL worktree commands have a per-command timeout. After a timeout, inspect the checkout and Git registration before retrying.

Use this feature with trusted local repositories and a trusted Git executable on the host's PATH. Git can run locally configured checkout filters. The host guard coordinates app activity. External tools can still modify files and refs during cleanup, and Git's own unforced checks apply at removal. If Git fails during creation or removal, inspect potentially partial state before retrying. Keep any existing host registration on failure.

The unit tests and Windows checkout smoke use disposable repositories and a synthetic commit identity. The optional WSL smoke requires a named disposable distro with Git installed and a responsive WSL service.

```powershell
cargo test --lib worktrees::tests
py -3 tests/checkouts_e2e.py <host.exe>
py -3 tests/worktrees_wsl_e2e.py <host.exe> <disposable-distro>
```
