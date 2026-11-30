# Install OMP GUI on Windows

OMP GUI requires Windows 10 or 11 x64 and an external copy of **Oh My Pi (OMP) 19.3.0**. Download `omp-windows-x64.exe` from the [Oh My Pi v19.3.0 release](https://github.com/can1357/oh-my-pi/releases/tag/v19.3.0), verify its SHA-256 against the release's `SHA256SUMS.txt`, and save it as `omp.exe` in a directory on your user `PATH`. Open a new terminal and run `omp --version` to verify that Windows finds version `19.3.0`. Reopen OMP GUI after changing `PATH`.

## Installer

Run `omp-gui-0.1.0-windows-x64-setup.exe`. It installs for the current user under `%LOCALAPPDATA%\Programs\OMP GUI` and adds an **OMP GUI** Start Menu shortcut. Launch OMP GUI from that shortcut. The desktop starts its local host automatically when needed. Advanced users can start the same host explicitly with `omp-host.exe`.

## Portable ZIP

Extract `omp-gui-0.1.0-windows-x64-portable.zip` into its own directory and run `omp-gui.exe`. Keep `omp-host.exe` beside it. Both distributions use the current Windows user's app data. `%LOCALAPPDATA%\OMP GUI\host.json` contains the local endpoint and its bearer token.

## Uninstall

Wait for active sessions to finish, then close OMP GUI. If its background host is still running, use Task Manager's **Details** tab to end the `omp-host.exe` process or the `omp-gui.exe` process with `--host` in its command line. In **Settings → Apps → Installed apps**, select **OMP GUI → Uninstall**. For the portable distribution, delete the extracted application files after closing the desktop and its host.

The uninstaller removes its executables, install guide, Start Menu shortcut, and Installed Apps entry. It preserves app data under `%LOCALAPPDATA%\OMP GUI`, workspace files, OMP data, and the external OMP executable.

## Build and verify

Install Rust 1.96.0, the MSVC C++ build tools and Windows SDK, PowerShell 7, and [NSIS 3.12](https://nsis.sourceforge.io/Download). From the repository root, run:

```powershell
./scripts/package.ps1
```

Both packages land in `dist`. Use `-MakeNsis C:\path\to\makensis.exe` for a standalone NSIS copy, `-OutputDir` to redirect the packages, or `-BinDir` to package already-built x64 executables. The default build links the MSVC runtime statically. Both packages are unsigned.

```powershell
./packaging/test-package.ps1 -PackageDir dist -BinDir target/x86_64-pc-windows-msvc/release
```

Add `-EnginePath C:\path\to\omp.exe` to exercise the packaged host entry points and their authenticated API against temporary profiles and a synthetic workspace. Use `-DesktopAutoStart` with that engine path on an interactive Windows desktop to verify that launching the GUI starts the host. Add `-InstallerLifecycle` in a clean Windows account to verify installation, Installed Apps and Start Menu registration, and data preservation after uninstall. The Windows workflow runs the host entry point and installer lifecycle checks and retains the installer and ZIP as workflow artifacts.
