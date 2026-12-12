# Install OMP GUI on Windows

OMP GUI targets Windows x64 and **Oh My Pi (OMP) 19.3.0**. The packages contain the GUI and host. On first run, choose **Host → Manage OMP** to install the app-managed runtime, set a trusted executable path, or review the detected installation. The managed installer downloads and checks the pinned native release. [Runtime updates and rollback](updates.md)

## Installer

Run `omp-gui-0.1.0-windows-x64-setup.exe`. It installs for the current user under `%LOCALAPPDATA%\Programs\OMP GUI` and adds an **OMP GUI** Start Menu shortcut. Launch OMP GUI from that shortcut. The desktop starts its local host automatically when needed. Advanced users can start the same host explicitly with `omp-host.exe`.

## Portable ZIP

Extract `omp-gui-0.1.0-windows-x64-portable.zip` into its own directory and run `omp-gui.exe`. Keep `omp-host.exe` beside it. Both distributions use the current Windows user's app data. `%LOCALAPPDATA%\OMP GUI\host.json` contains the local endpoint and its bearer token.

## Uninstall

In OMP GUI, open **Host → Shut down host**, review affected engines and terminals, and confirm. Close the desktop window. In **Settings → Apps → Installed apps**, select **OMP GUI → Uninstall**. For the portable distribution, delete the extracted application files after closing the desktop and its host.

The uninstaller removes its executables, install guide, Start Menu shortcut, and Installed Apps entry. It preserves app data under `%LOCALAPPDATA%\OMP GUI`, workspace files, OMP data, and the external OMP executable.

## Build and verify

Install Rust 1.96.0, the MSVC C++ build tools and Windows SDK, PowerShell 7, and [NSIS 3.12](https://nsis.sourceforge.io/Download). From the repository root, run:

```powershell
./scripts/package.ps1
```

Both packages and `SHA256SUMS.txt` land in `dist`. Use `-MakeNsis C:\path\to\makensis.exe` for a standalone NSIS copy, `-OutputDir` to redirect the packages, or `-BinDir` to package already-built x64 executables. The default build links the MSVC runtime statically. Both packages are unsigned.

```powershell
./packaging/test-package.ps1 -PackageDir dist -BinDir target/x86_64-pc-windows-msvc/release
```

The verification script checks and prints both SHA-256 digests before it extracts or runs either package. Add `-EnginePath C:\path\to\omp.exe` to exercise the packaged host entry points and their authenticated API against temporary profiles and a synthetic workspace. Use `-DesktopAutoStart` with that engine path on an interactive Windows desktop to verify that launching the GUI starts the host. Add `-InstallerLifecycle` in a clean Windows account to verify installation, Installed Apps and Start Menu registration, and data preservation after uninstall. Add `-ManagedOnboarding` to run the installed host against an empty OMP profile, verify the official managed download, complete a real OMP turn with the synthetic provider, and check that the transcript survives repair and uninstall. The Windows workflow runs the installer lifecycle with managed onboarding and retains both packages and `SHA256SUMS.txt` in its artifact.
