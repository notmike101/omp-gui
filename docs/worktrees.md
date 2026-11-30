# Managed Git worktrees

Declare `mod worktrees;` in `src/lib.rs` and use `crate::worktrees` from the host. These synchronous functions can run in `spawn_blocking`. Pass the host's existing absolute app data directory, the exact local Git checkout root resolved from host storage, and a host-generated UUID.

```rust
let record = worktrees::create(&data_dir, &repo_root, id)?;
// Persist the full record in host-owned storage.
let preview = worktrees::preview_cleanup(&data_dir, &repo_root, &record, is_open)?;
// Keep the preview on the host. After explicit user confirmation, look up the
// record again and recompute is_open while holding the host's operation guard.
worktrees::cleanup(&data_dir, &repo_root, &record, is_open, &preview)?;
// Remove the host registration only after successful cleanup.
```

`Registration` supports Serde and exposes `id()`, `path()`, `branch()`, and `merge_ref()`. Resolve the registration from the host database by ID and verify it belongs to the selected workspace before calling preview or cleanup. Use the registered path, branch, and merge ref in the confirmation UI. Cache the opaque `CleanupPreview` server-side and bind it to that confirmation. Serialize worktree operations and session or terminal launches for the affected checkout. Hold the host guard from the final open-status check through cleanup and registration removal. The open status should include starting sessions or terminals as well as running ones.

Creation uses `<app data>/worktrees/<uuid>` and local branch `omp-gui/<uuid>` from the current commit of the source checkout's local branch. The registration records that base branch. Cleanup checks ancestry against the current tip of the recorded branch even if the source checkout has switched branches. Git ancestry requires the actual worktree tip to be reachable from the base. Squash merges and rebases can leave it unreachable. Cleanup removes the worktree with Git's ordinary unforced removal and keeps the local branch.

Preview and cleanup verify the repository and checkout roots, storage containment, the Git worktree registration, its expected branch, and the absence of locks, operations in progress, or tracked, untracked, ignored, and index-hidden changes. Cleanup repeats the checks and compares both branch tips with the confirmed preview. The host can display the static `Error` messages. Each Git command retains at most 1 MiB of stdout for inspection, plus one byte to detect overflow. Git stderr is discarded.

Use this feature with trusted local repositories and a trusted Git executable on the host's PATH. Git can run locally configured checkout filters. The host guard coordinates app activity. External tools can still modify files and refs during cleanup, and Git's own unforced checks apply at removal. If Git fails during creation or removal, inspect potentially partial state before retrying. Keep any existing host registration on failure.

The module's unit tests use disposable repositories, no remotes, and a process-local synthetic commit identity. Once the host declares the module, run `cargo test --lib worktrees::tests`.
