[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$PackageDir,
    [Parameter(Mandatory)][string]$BinDir,
    [switch]$InstallerLifecycle,
    [switch]$ManagedOnboarding,
    [string]$PreviousInstaller,
    [string]$EnginePath,
    [switch]$DesktopAutoStart,
    [ValidatePattern('^[0-9a-fA-F]{40}$')][string]$SigningThumbprint
)

$ErrorActionPreference = 'Stop'
if ($DesktopAutoStart -and !$EnginePath) { throw '-DesktopAutoStart requires -EnginePath.' }
if ($ManagedOnboarding -and !$InstallerLifecycle) { throw '-ManagedOnboarding requires -InstallerLifecycle.' }
if ($EnginePath) { $EnginePath = (Resolve-Path -LiteralPath $EnginePath).Path }
$PackageDir = (Resolve-Path -LiteralPath $PackageDir).Path
$BinDir = (Resolve-Path -LiteralPath $BinDir).Path
$manifest = Get-Content -LiteralPath (Join-Path $PSScriptRoot '../Cargo.toml') -Raw
if ($manifest -notmatch '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"') { throw 'Missing numeric package version.' }
$version = $Matches[1]
$setup = Join-Path $PackageDir "omp-gui-$version-windows-x64-setup.exe"
$archive = Join-Path $PackageDir "omp-gui-$version-windows-x64-portable.zip"
$checksums = @(Get-Content -LiteralPath (Join-Path $PackageDir 'SHA256SUMS.txt'))
if ($checksums.Count -ne 2) { throw 'SHA256SUMS.txt must contain the installer and portable ZIP digests.' }
$index = 0
foreach ($package in $setup, $archive) {
    $name = Split-Path -Leaf $package
    $digest = (Get-FileHash -Algorithm SHA256 -LiteralPath $package).Hash.ToLowerInvariant()
    if ($checksums[$index] -cne "$digest  $name") {
        throw "SHA-256 checksum mismatch for $name."
    }
    $index++
}
Write-Host 'Windows installer and portable ZIP match SHA256SUMS.txt.'
$checksums | Write-Host
$appFiles = @('omp-gui.exe', 'omp-host.exe', 'install.md')
$scratch = Join-Path ([IO.Path]::GetTempPath()) "omp-gui-smoke-$([guid]::NewGuid())"
$portable = Join-Path $scratch 'Portable OMP GUI'

function Assert-Signature([string]$File) {
    $signature = Get-AuthenticodeSignature -LiteralPath $File
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $SigningThumbprint) {
        throw "Expected a valid signature from the selected certificate on $File."
    }
}

function Assert-Payload([string]$Directory) {
    foreach ($name in $appFiles) {
        $file = Join-Path $Directory $name
        $source = if ($name -eq 'install.md') {
            Join-Path $PSScriptRoot '../docs/install.md'
        } elseif ($SigningThumbprint) {
            Assert-Signature $file
            Join-Path $portable $name
        } else {
            Join-Path $BinDir $name
        }
        if ($file -ne $source -and (Get-FileHash -LiteralPath $file).Hash -ne (Get-FileHash -LiteralPath $source).Hash) {
            throw "Packaged file differs from source: $name"
        }
    }
}

function Invoke-Installer([string]$Exe, [string]$Arguments) {
    $process = Start-Process -FilePath $Exe -ArgumentList $Arguments -WindowStyle Hidden -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "$Exe exited with code $($process.ExitCode)." }
}

function Test-Host([string]$Name, [string]$Exe, [string]$Arguments, [switch]$ExpectChild, [switch]$WithoutEngine) {
    $profile = Join-Path $scratch $Name
    $localData = Join-Path $profile 'Local'
    $roaming = Join-Path $profile 'Roaming'
    $project = Join-Path $profile 'Example workspace'
    New-Item -ItemType Directory -Path $localData, $roaming, $project | Out-Null
    $dataDir = Join-Path $localData 'OMP GUI'
    $discoveryFile = Join-Path $dataDir 'host.json'

    $start = [Diagnostics.ProcessStartInfo]::new($Exe, $Arguments)
    $start.WorkingDirectory = $project
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden
    $start.EnvironmentVariables.Clear()
    $start.EnvironmentVariables['SystemRoot'] = $env:SystemRoot
    $start.EnvironmentVariables['WINDIR'] = $env:WINDIR
    $start.EnvironmentVariables['ComSpec'] = "$env:SystemRoot\System32\cmd.exe"
    $start.EnvironmentVariables['PATH'] = "$env:SystemRoot\System32"
    if (!$WithoutEngine) { $start.EnvironmentVariables['OMP_GUI_OMP'] = $EnginePath }
    $start.EnvironmentVariables['USERPROFILE'] = $profile
    $start.EnvironmentVariables['HOME'] = $profile
    $start.EnvironmentVariables['LOCALAPPDATA'] = $localData
    $start.EnvironmentVariables['APPDATA'] = $roaming
    $start.EnvironmentVariables['OMP_GUI_DATA_DIR'] = $dataDir
    $start.EnvironmentVariables['TEMP'] = $profile
    $start.EnvironmentVariables['TMP'] = $profile
    $readyTimer = [Diagnostics.Stopwatch]::StartNew()
    $hostProcess = [Diagnostics.Process]::Start($start)
    $servedProcess = $null
    try {
        $deadline = [DateTime]::UtcNow.AddSeconds(30)
        do {
            if ($hostProcess.HasExited) { throw "$Name exited with code $($hostProcess.ExitCode)." }
            if (Test-Path -LiteralPath $discoveryFile) { break }
            Start-Sleep -Milliseconds 100
        } while ([DateTime]::UtcNow -lt $deadline)
        if (!(Test-Path -LiteralPath $discoveryFile)) { throw "$Name did not write host.json." }

        $discovery = Get-Content -LiteralPath $discoveryFile -Raw | ConvertFrom-Json
        $url = [uri]$discovery.url
        if ($url.Scheme -ne 'http' -or !$url.IsLoopback -or !$discovery.token) {
            throw "$Name returned invalid host discovery data."
        }
        $listener = Get-NetTCPConnection -LocalAddress $url.Host -LocalPort $url.Port -State Listen
        if ($ExpectChild) {
            $child = Get-CimInstance Win32_Process -Filter "ProcessId = $($listener.OwningProcess)"
            $expectedHost = Join-Path (Split-Path -Parent $Exe) 'omp-host.exe'
            if ($child.ParentProcessId -ne $hostProcess.Id -or $child.ExecutablePath -ne $expectedHost) {
                throw 'Desktop did not launch its packaged sibling host.'
            }
            $servedProcess = [Diagnostics.Process]::GetProcessById($listener.OwningProcess)
        } elseif ($listener.OwningProcess -ne $hostProcess.Id) {
            throw "$Name did not serve the API directly."
        }
        $headers = @{ Authorization = "Bearer $($discovery.token)" }
        $base = $url.AbsoluteUri.TrimEnd('/')
        $hello = Invoke-RestMethod "$base/v1/hello" -Headers $headers -TimeoutSec 15
        $readyTimer.Stop()
        if ($hello.version -ne 1) { throw "$Name did not report API v1." }
        if ($WithoutEngine) {
            if ($hello.engine.source -ne 'none' -or $hello.engine.path -or $hello.engine.version) {
                throw "$Name detected an unexpected engine in its clean profile."
            }
        } elseif ($hello.engine.version -ne '19.3.0' -or $hello.engine.error) {
            throw "$Name did not report API v1 and OMP 19.3.0."
        }
        try {
            Invoke-RestMethod "$base/v1/workspaces" -TimeoutSec 15 | Out-Null
            throw 'Unauthenticated workspace request unexpectedly succeeded.'
        } catch {
            if ([int]$_.Exception.Response.StatusCode -ne 401) { throw }
        }
        $body = @{ project = 'Example project'; name = 'Smoke workspace'; paths = @($project) } | ConvertTo-Json -Compress
        $workspace = Invoke-RestMethod "$base/v1/workspaces" -Method Post -Headers $headers -ContentType 'application/json' -Body $body -TimeoutSec 15
        $workspaces = Invoke-RestMethod "$base/v1/workspaces" -Headers $headers -TimeoutSec 15
        if (!$workspace.id -or $workspace.roots.Count -ne 1 -or @($workspaces.id) -notcontains $workspace.id) {
            throw "$Name failed the synthetic workspace round trip."
        }
        if (!(Test-Path -LiteralPath (Join-Path $dataDir 'workbench.db') -PathType Leaf)) {
            throw "$Name did not use the synthetic data directory."
        }
        if ($ExpectChild) {
            $hostProcess.Refresh()
            if (!$hostProcess.CloseMainWindow() -or !$hostProcess.WaitForExit(10000)) {
                throw 'Could not close the portable desktop window.'
            }
            if ((Invoke-RestMethod "$base/v1/workspaces" -Headers $headers -TimeoutSec 15).id -notcontains $workspace.id) {
                throw 'Closing the desktop detached the background host.'
            }
        }
        $body = '{"confirmed":true,"sessions":[],"terminals":[]}'
        $shutdown = Invoke-RestMethod "$base/v1/shutdown" -Method Post -Headers $headers -ContentType 'application/json' -Body $body -TimeoutSec 15
        $owned = if ($ExpectChild) { $servedProcess } else { $hostProcess }
        if (!$shutdown.stopping -or !$owned.WaitForExit(10000) -or $owned.ExitCode) {
            throw "$Name did not shut down cleanly."
        }
        Write-Host "$Name passed the API v1 and workspace checks. Launch to authenticated host ready $($readyTimer.ElapsedMilliseconds) ms."
    } finally {
        if ($servedProcess) {
            if (!$servedProcess.HasExited) { $servedProcess.Kill($true); $servedProcess.WaitForExit() }
            $servedProcess.Dispose()
        }
        if (!$hostProcess.HasExited) {
            $hostProcess.Kill($true)
            $hostProcess.WaitForExit()
        }
        $hostProcess.Dispose()
    }
}

function Assert-Registration([string]$Directory, [string]$Key, [string]$Shortcut) {
    Assert-Payload $Directory
    $registration = Get-ItemProperty -LiteralPath $Key
    if ($registration.InstallLocation -ne $Directory -or $registration.DisplayVersion -ne $version -or !(Test-Path -LiteralPath $Shortcut)) {
        throw 'Missing or incorrect installer registration or Start Menu shortcut.'
    }
}

function Assert-Uninstalled([string]$Directory, [string]$Key, [string]$Shortcut) {
    foreach ($path in (@($appFiles + 'uninstall.exe' | ForEach-Object { Join-Path $Directory $_ }) + $Shortcut + $Key)) {
        if (Test-Path -LiteralPath $path) { throw "Uninstall left an installer-owned item: $path" }
    }
}

try {
    if (!(Test-Path -LiteralPath $setup -PathType Leaf)) { throw "Missing installer: $setup" }
    Expand-Archive -LiteralPath $archive -DestinationPath $portable
    Assert-Payload $portable
    if (Compare-Object ($appFiles | Sort-Object) @(Get-ChildItem -LiteralPath $portable -Force -Name | Sort-Object)) {
        throw 'Unexpected portable ZIP contents.'
    }
    if ($SigningThumbprint) {
        Assert-Signature $setup
        Write-Host 'Installer and portable executables have valid Authenticode signatures from the selected certificate.'
    } else {
        Write-Host 'Portable ZIP contents match the source files.'
    }

    if ($InstallerLifecycle) {
        # NSIS uses the current account's HKCU and Start Menu.
        $uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OMP GUI'
        $shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'OMP GUI.lnk'
        $dataDir = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'OMP GUI'
        if ((Test-Path -LiteralPath $uninstallKey) -or (Test-Path -LiteralPath $shortcut) -or (Test-Path -LiteralPath $dataDir)) {
            throw 'OMP GUI installation or data already exists in this account.'
        }
        $installDir = Join-Path $scratch 'Installed OMP GUI'
        $uninstaller = Join-Path $installDir 'uninstall.exe'
        $installedHost = Join-Path $installDir 'omp-host.exe'
        $dataFile = Join-Path $dataDir 'workspace.txt'
        $onboardingProfile = Join-Path $dataDir 'Installed clean onboarding'
        $transcript = $null
        try {
            Invoke-Installer $setup "/S /D=$installDir"
            Assert-Registration $installDir $uninstallKey $shortcut
            if ($SigningThumbprint) { Assert-Signature $uninstaller }
            if (Test-Path -LiteralPath $dataDir) { throw 'Fresh installation created unexpected app data.' }
            Test-Host 'Fresh installed host without OMP' $installedHost '' -WithoutEngine
            if ($DesktopAutoStart) {
                Test-Host 'Fresh installed desktop without OMP' (Join-Path $installDir 'omp-gui.exe') '' -ExpectChild -WithoutEngine
            }
            if ($ManagedOnboarding) {
                New-Item -ItemType Directory -Path $dataDir | Out-Null
                $fixture = Join-Path $PSScriptRoot '../tests/managed_onboarding_e2e.py'
                $launcher = Get-Command py.exe -CommandType Application -ErrorAction SilentlyContinue
                if ($launcher) {
                    & $launcher.Source -3 -B $fixture $installedHost --fixture-root $onboardingProfile
                } else {
                    & python -B $fixture $installedHost --fixture-root $onboardingProfile
                }
                if ($LASTEXITCODE -ne 0) { throw 'Fresh installed host failed managed engine onboarding.' }
                $transcript = Get-ChildItem -LiteralPath (Join-Path $onboardingProfile 'home') -Recurse -File -Filter '*.jsonl' |
                    Where-Object { Select-String -LiteralPath $_.FullName -SimpleMatch 'Managed onboarding fixture answer' -Quiet } |
                    Select-Object -First 1
                if (!$transcript) { throw 'Fresh onboarding left no canonical fixture transcript.' }
                $transcriptHash = (Get-FileHash -LiteralPath $transcript.FullName).Hash
            }
            if ($PreviousInstaller) {
                Invoke-Installer $uninstaller '/S'
                Assert-Uninstalled $installDir $uninstallKey $shortcut
                $previous = (Resolve-Path -LiteralPath $PreviousInstaller).Path
                Invoke-Installer $previous "/S /D=$installDir"
                $old = Get-ItemProperty -LiteralPath $uninstallKey
                if ($old.DisplayVersion -eq $version -or $old.InstallLocation -ne $installDir) {
                    throw 'The upgrade fixture did not register a different version.'
                }
            }
            if (!(Test-Path -LiteralPath $dataDir)) { New-Item -ItemType Directory -Path $dataDir | Out-Null }
            Set-Content -LiteralPath $dataFile -Value 'synthetic app data'
            if ($PreviousInstaller) {
                $lockedShortcut = [IO.File]::Open($shortcut, 'Open', 'Read', 'Read')
                try {
                    Invoke-Installer $setup "/S /D=$installDir"
                } finally {
                    $lockedShortcut.Dispose()
                }
                Assert-Registration $installDir $uninstallKey $shortcut
                if ((Get-Content -LiteralPath $dataFile) -ne 'synthetic app data') { throw 'Installation changed user data.' }
                Write-Host 'Upgrade replaced the registered version and preserved the open shortcut and synthetic app data.'
            }
            if ($EnginePath) { Test-Host 'Installed host' $installedHost '' }
            if ($DesktopAutoStart) { Test-Host 'Installed desktop auto-start' (Join-Path $installDir 'omp-gui.exe') '' -ExpectChild }
            $keepFile = Join-Path $installDir 'keep.txt'
            Set-Content -LiteralPath $keepFile -Value 'synthetic user file'
            $lockedHost = [IO.File]::Open((Join-Path $installDir 'omp-host.exe'), 'Open', 'Read', 'Read')
            try {
                $uninstallCopy = Join-Path $scratch 'check-uninstall.exe'
                Copy-Item -LiteralPath $uninstaller -Destination $uninstallCopy
                $blocked = Start-Process -FilePath $uninstallCopy -ArgumentList "/S _?=$installDir" -WindowStyle Hidden -Wait -PassThru
                if ($blocked.ExitCode -ne 1 -or !(Test-Path -LiteralPath $uninstallKey)) {
                    throw 'Uninstall did not reject a locked host installation.'
                }
                Assert-Payload $installDir
            } finally {
                $lockedHost.Dispose()
            }
            Invoke-Installer $uninstaller '/S'
            Assert-Uninstalled $installDir $uninstallKey $shortcut
            if ((Get-Content -LiteralPath $keepFile) -ne 'synthetic user file' -or (Get-Content -LiteralPath $dataFile) -ne 'synthetic app data') {
                throw 'Uninstall changed user data.'
            }
            if ($transcript) {
                if ((Get-FileHash -LiteralPath $transcript.FullName).Hash -ne $transcriptHash) {
                    throw 'Installer lifecycle changed the canonical onboarding transcript.'
                }
                Write-Host 'Managed onboarding transcript survived the installer lifecycle byte for byte.'
            }
            Write-Host 'Installer and uninstaller preserved synthetic user data.'
        } finally {
            if (Test-Path -LiteralPath $uninstaller) { Invoke-Installer $uninstaller '/S' }
            if (Test-Path -LiteralPath $dataFile) { Remove-Item -LiteralPath $dataFile }
            if ($ManagedOnboarding -and (Test-Path -LiteralPath $onboardingProfile)) {
                $profileDirectory = Get-Item -LiteralPath $onboardingProfile
                if ($profileDirectory.FullName -ne $onboardingProfile -or $profileDirectory.LinkType -or
                    $profileDirectory.Parent.FullName -ne $dataDir -or $profileDirectory.Parent.LinkType) {
                    throw "Unexpected onboarding fixture directory: $($profileDirectory.FullName)"
                }
                Remove-Item -LiteralPath $profileDirectory.FullName -Recurse -Force
            }
            if ((Test-Path -LiteralPath $dataDir) -and !(Get-ChildItem -LiteralPath $dataDir -Force)) {
                [IO.Directory]::Delete($dataDir)
            }
        }
    }

    if ($EnginePath) {
        $desktopExe = Join-Path $portable 'omp-gui.exe'
        Test-Host 'Standalone host' (Join-Path $portable 'omp-host.exe') ''
        if ($DesktopAutoStart) { Test-Host 'Desktop auto-start' $desktopExe '' -ExpectChild }
    }
} finally {
    # The only recursive deletion is the GUID child created under the resolved temporary directory.
    if (Test-Path -LiteralPath $scratch) {
        $resolvedScratch = (Resolve-Path -LiteralPath $scratch).Path
        if ($resolvedScratch -ne $scratch) { throw "Unexpected smoke directory: $resolvedScratch" }
        Remove-Item -LiteralPath $resolvedScratch -Recurse -Force
    }
}
