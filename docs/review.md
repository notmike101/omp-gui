# Git review and workspace search

Use the registered workspace and root IDs in `/v1/workspaces/{workspace}/roots/{root}`. Git review requires the root of a checkout. Search also works in registered non-Git folders. A WSL root uses Git in its selected distribution and reads files through that distribution’s Windows share as the default Linux user.

## Review API

| Request | Response |
| --- | --- |
| `GET /review` | `branch`, legacy Git `status`, working-tree `diff`, `staged`, `token`, typed `files`, and `truncated`. |
| `GET /review/file?path=…` | Selected `file`, file-specific `token`, working-tree `diff`, `staged`, `hunks`, and `truncated`. URL-encode the path. |
| `POST /review` | Accepts `kind`, `path`, `token`, optional `hunk`, and optional `confirmed`. Returns the refreshed `GET /review` shape. |

A file row has a checkout-relative `path` with forward slashes, a nullable `old_path` for rename/copy records, the one-character Git porcelain `index` and `worktree` codes, and a `binary` flag. A space means that side has no change. Untracked files use `?` for both codes. A hunk has an opaque `id`, a native Git `header`, and a `side` of `index` or `worktree`. Keep the ID and token from the same file response.

- `stage` reads the selected working-tree change. `unstage` removes the selected index change. Whole-file stage and unstage also accept the aggregate token for existing clients. An index rename is unstaged using both rename paths.
- For a hunk action, send its `id` as `hunk` and use the file token. Stage uses a working-tree hunk and unstage uses an index hunk. Hunk actions are available for ordinary tracked text modifications.
- `discard` requires a file token and `confirmed: true`. The whole-file action reverses the selected tracked working-tree patch. Supplying a working-tree hunk ID reverses that hunk. Both forms preserve staged changes. Untracked files remain on disk.
- A stale token returns HTTP 409. Fetch a fresh file review and ask the user to review the new change before retrying. A missing discard confirmation returns HTTP 400. An unsupported operation or selection returns HTTP 422.

Each patch view is capped at 1 MiB per side. A response with `truncated: true` has at least one omitted patch. Aggregate patches are omitted if a tracked change traverses a link or junction. Whole-file stage and unstage can still use a valid file token for a verified path. Token generation reads up to 128 MiB of working-tree contents. An empty aggregate token means the client needs a file token. Conflict resolution, symlink and submodule actions, and file paths that would select tracked child paths require Git directly. Host review operations are serialized and recheck the token before invoking Git. External editors and Git clients operate independently.

## Search API

`GET /search?q=…&path=…` performs a case-sensitive literal search through UTF-8 text. Supply a root-relative directory in `path` or omit it to search the selected root. Results have `path`, a one-based `line`, and a `text` snippet. Search skips Git metadata, symlinks, Windows reparse points, special files, binary files, and files over 512 KiB.

The walk caps output at 200 matching lines, each excerpt at 512 characters, and traversal at 10,000 entries, 32 levels, 1,024 UTF-8 path bytes, 16 MiB of reads, and five seconds checked between directory entries. An individual filesystem call can take longer. `truncated` indicates that a traversal or result limit was hit or some entries could not be read.

## Fixture checks

Run `py -3 tests/review_e2e.py target/debug/omp-host.exe` with Git for Windows on `PATH`. The script creates a temporary home and checkout, checks exact file and hunk effects against Git, and verifies search isolation across roots, symlinks and junctions. An optional second argument names a disposable WSL distribution with Git installed. The existing checkout and editor smoke remains available through `py -3 tests/checkouts_e2e.py target/debug/omp-host.exe`.
