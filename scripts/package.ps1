[CmdletBinding()]
param(
    [string]$BinDir,
    [string]$OutputDir = (Join-Path $PSScriptRoot '../dist'),
    [string]$MakeNsis = 'makensis.exe',
    [ValidatePattern('^[0-9a-fA-F]{40}$')][string]$SigningThumbprint,
    [string]$SignTool = 'signtool.exe',
    [ValidatePattern('^(https://[a-zA-Z0-9.-]+(?::[0-9]+)?(?:/[a-zA-Z0-9./_-]*)?)?$')]
    [string]$TimestampUrl = 'https://timestamp.digicert.com'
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

$signer = $null
$timestampArgs = @()
if ($SigningThumbprint) {
    $certificate = Get-Item -LiteralPath "Cert:\CurrentUser\My\$SigningThumbprint" -ErrorAction SilentlyContinue
    if (!$certificate -or !$certificate.HasPrivateKey) {
        throw 'The selected signing certificate must have a private key in Cert:\CurrentUser\My.'
    }
    $signer = Get-Command $SignTool -CommandType Application -ErrorAction SilentlyContinue
    if (!$signer -and $SignTool -eq 'signtool.exe') {
        $sdk = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/bin'
        $signer = Get-Item "$sdk/*/x64/signtool.exe" -ErrorAction SilentlyContinue |
            Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1 |
            ForEach-Object { Get-Command $_.FullName -CommandType Application }
    }
    if (!$signer) { throw 'Install Windows SDK SignTool or pass its path with -SignTool.' }
    if ($signer.Source -match '[%!`$"&|<>\r\n]') { throw 'SignTool path contains unsupported command characters.' }
    if ($TimestampUrl) { $timestampArgs = @('/tr', $TimestampUrl, '/td', 'SHA256') }
}

function Invoke-Sign([string[]]$Files) {
    & $signer.Source sign /s My /sha1 $SigningThumbprint /fd SHA256 @timestampArgs @Files
    if ($LASTEXITCODE -ne 0) { throw "SignTool returned exit code $LASTEXITCODE." }
}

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
$signedFiles = @()
try {
    $signingDefines = @()
    if ($signer) {
        $signedFiles = @($payload | ForEach-Object { Join-Path $work (Split-Path -Leaf $_) })
        Copy-Item -LiteralPath $payload -Destination $work
        Invoke-Sign $signedFiles
        $payload = $signedFiles
        $BinDir = $work
        $signingDefines = @("/DSIGNTOOL=$($signer.Source)", "/DSIGNING_THUMBPRINT=$SigningThumbprint",
            "/DSIGNING_TIMESTAMP_ARGS=$($timestampArgs -join ' ')")
    }
    & $compiler.Source /WX "/DAPP_VERSION=$version" "/DBIN_DIR=$BinDir" "/DINSTALL_DOC=$guide" "/DOUTPUT_FILE=$installer" @signingDefines (Join-Path $repo 'packaging/installer.nsi')
    if ($LASTEXITCODE -ne 0) { throw "NSIS failed with exit code $LASTEXITCODE." }
    if ($signer) {
        Invoke-Sign @($installer)
        foreach ($file in $signedFiles + $installer) {
            $signature = Get-AuthenticodeSignature -LiteralPath $file
            if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $SigningThumbprint -or
                ($TimestampUrl -and !$signature.TimeStamperCertificate)) {
                throw "Invalid Authenticode signature in $(Split-Path -Leaf $file): $($signature.Status)."
            }
        }
    }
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
    Remove-Item -LiteralPath (@($installer, $zip, $checksums) + $signedFiles) -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $work
}
