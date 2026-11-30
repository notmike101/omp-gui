# Verification record

Run on November 29, 2026 on Windows 11 Pro x64, build 26300, Intel Core i9-12900KF, Rust 1.96.0 MSVC. The checked OMP release was 19.3.0, tag `v19.3.0`, upstream commit `828ffec8b1250c7da95df78d6ce27857ae9a8df7`. The GUI is version 0.1.0.

| Check | Observed result |
| --- | --- |
| Native Windows RPC and host recovery | [Real OMP harness](../tests/host_e2e.py) with a disposable upstream profile and a deterministic loopback model. Observed an actual OMP ask-tool execution, a single accepted answer in a race, prompt completion and settlement, CLI reopening the canonical transcript after detaching, host interruption and retained history without resending the mutation. |
| Windows Git and file target isolation | [Checkout harness](../tests/checkouts_e2e.py) used two checkouts with the same basename, a non-Git directory and an app-owned worktree. Verified staged/unstaged review, stale token rejection, literal file stage/unstage, missing folder errors, dirty cleanup denial and clean removal, workspace relocation and retained files on removal, and an editor probe receiving the selected spaced path and line as one argument. |
| ConPTY and Linux execution | Tests ran input, resize, output, exit and termination on Windows. A disposable Alpine WSL2 distro ran native OMP 19.3.0 behind the same Windows host and exhibited successful state correlation, Linux Git review, UNC preview and interactive terminal input. WSL inference and resume were outside that test. |
| Managed engine | Downloaded the official x64 binary, verified its published SHA-256 and size, probed it, activated it across restart and rolled back to the existing executable. Validation also covered a failed synthetic installation candidate. |
| Native desktop | Synthetic Windows UI QA exercised a prompt round trip, staging views and selectable diff text, PowerShell through the real host, and shutdown preview with active objects. The visual pass captured a normal layout, an 833 px compact layout and a 1383 px light layout and compared the pane hierarchy to the official ZCode workspace imagery. The screenshots are local artifacts, outside Git. |
| Remote browser | Edge at compact and wide widths passed device invitation, approval, cookie and revocation checks, synthetic OMP conversation and ConPTY via HTTPS with certificate verification bypassed for the test. Trusted Android Chrome and an actual Tailscale tailnet are unverified. |
| Packages | NSIS 3.12 built a per-user installer and a portable x64 ZIP. The local package harness passed installation, version registration, upgrade from a synthetic 0.0.9 package, locked-uninstall refusal, data preservation, sibling host auto-start and window detachment. The upgrade fixture used the current application payload. No signing identity was used. |

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
./scripts/package.ps1 -MakeNsis C:/path/to/makensis.exe
$engine = (Get-Command omp.exe).Source
$bins = 'target/x86_64-pc-windows-msvc/release'
py -3 tests/host_e2e.py "$bins/omp-host.exe" $engine
py -3 tests/checkouts_e2e.py "$bins/omp-host.exe"
./packaging/test-package.ps1 -PackageDir dist -BinDir $bins -EnginePath $engine -InstallerLifecycle -DesktopAutoStart
```

The tests use generated files and a synthetic model. They establish the OMP integration boundary and local host lifecycle. Cloud provider sign-in, production endpoint behavior, a separate clean Windows OS profile, screen-reader and CJK IME checks, transcript benchmarks, and the complete parity scenarios remain open. See [capabilities](capabilities.md) for individual surfaces.
