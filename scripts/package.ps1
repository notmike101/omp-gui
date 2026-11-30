[CmdletBinding()]
param(
    [string]$BinDir,
    [string]$OutputDir = (Join-Path $PSScriptRoot '../dist'),
    [string]$MakeNsis = 'makensis.exe'
)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$target = 'x86_64-pc-windows-msvc'
$manifest = Get-Content -LiteralPath (Join-Path $repo 'Cargo.toml') -Raw
if ($manifest -notmatch '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"') {
    throw 'Cargo.toml must declare a numeric package version.'
}
$version = $Matches[1]
$compiler = Get-Command $MakeNsis -CommandType Application -ErrorAction SilentlyContinue
if (!$compiler -and $MakeNsis -eq 'makensis.exe') {
    $compiler = Get-Command "${env:ProgramFiles(x86)}\NSIS\makensis.exe" -CommandType Application -ErrorAction SilentlyContinue
}
if (!$compiler) { throw 'Install NSIS or pass its makensis.exe path with -MakeNsis.' }

if (!$BinDir) {
    Push-Location $repo
    try {
        $targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'target' }
        $targetDir = [IO.Path]::GetFullPath($targetDir, $repo)
        $staticCrt = 'target.x86_64-pc-windows-msvc.rustflags=["-C","target-feature=+crt-static"]'
        & cargo --config $staticCrt build --locked --release --target $target --target-dir $targetDir --bin omp-gui --bin omp-host
        if ($LASTEXITCODE -ne 0) { throw "Cargo build failed with exit code $LASTEXITCODE." }
        $BinDir = Join-Path $targetDir "$target/release"
    } finally {
        Pop-Location
    }
}

$BinDir = (Resolve-Path -LiteralPath $BinDir).Path
$guide = Join-Path $repo 'docs/install.md'
$payload = @('omp-gui.exe', 'omp-host.exe') | ForEach-Object {
    $path = Join-Path $BinDir $_
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($path))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw "Expected an x64 Windows executable: $path" }
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw "Expected an x64 Windows executable: $path"
        }
    } finally {
        $reader.Dispose()
    }
    $path
}
$output = [IO.Directory]::CreateDirectory($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDir)).FullName
$work = [IO.Directory]::CreateDirectory((Join-Path $output ".package-$([guid]::NewGuid())")).FullName
$installer = Join-Path $work "omp-gui-$version-windows-x64-setup.exe"
$zip = Join-Path $work "omp-gui-$version-windows-x64-portable.zip"
$checksums = Join-Path $work 'SHA256SUMS.txt'
try {
    & $compiler.Source /WX "/DAPP_VERSION=$version" "/DBIN_DIR=$BinDir" "/DINSTALL_DOC=$guide" "/DOUTPUT_FILE=$installer" (Join-Path $repo 'packaging/installer.nsi')
    if ($LASTEXITCODE -ne 0) { throw "NSIS failed with exit code $LASTEXITCODE." }
    Compress-Archive -LiteralPath ($payload + $guide) -DestinationPath $zip
    $records = foreach ($package in $installer, $zip) {
        $digest = (Get-FileHash -Algorithm SHA256 -LiteralPath $package).Hash.ToLowerInvariant()
        "$digest  $(Split-Path -Leaf $package)"
    }
    $records | Set-Content -LiteralPath $checksums -Encoding ascii
    Move-Item -LiteralPath $installer, $zip, $checksums -Destination $output -Force
    $installer, $zip, $checksums | ForEach-Object {
        Get-Item -LiteralPath (Join-Path $output (Split-Path -Leaf $_))
    }
} finally {
    Remove-Item -LiteralPath $installer, $zip, $checksums -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $work
}
