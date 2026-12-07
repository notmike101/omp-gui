param([string]$Output = (Join-Path (Split-Path $PSScriptRoot) 'artifacts/scoped-settings/omp-mcp.exe'))

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$Output = [IO.Path]::GetFullPath($Output)
$scratch = Join-Path ([IO.Path]::GetTempPath()) ("omp-mcp-build-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $scratch | Out-Null
Write-Host "Build workspace: $scratch"

function Confirm-Archive($Path, $Sha256) {
    if ((Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $Sha256) {
        throw "Checksum mismatch: $Path"
    }
}

$sourceArchive = Join-Path $scratch 'v19.3.0.tar.gz'
curl.exe --fail --silent --show-error --location 'https://codeload.github.com/can1357/oh-my-pi/tar.gz/refs/tags/v19.3.0' -o $sourceArchive
Confirm-Archive $sourceArchive 'BD0549AD3D6BE4617EA125E7931DC93141663223505B0E12128C3201D3882CF6'
tar.exe -xf $sourceArchive -C $scratch

$source = Join-Path $scratch 'oh-my-pi-19.3.0'
$patch = Join-Path $PSScriptRoot 'omp-rpc-mcp-19.3.0.patch'
git -C $source apply --check -- $patch
git -C $source apply -- $patch

$env:npm_config_cache = Join-Path $scratch 'npm-cache'
$env:BUN_INSTALL_CACHE_DIR = Join-Path $scratch 'bun-cache'
$toolchain = Join-Path $scratch 'toolchain'
npm install --prefix $toolchain --no-audit --no-fund --no-save bun@1.4.5
$bun = Join-Path $toolchain 'node_modules/bun/bin/bun.exe'
if ((& $bun --version) -ne '1.4.5') { throw 'Bun version mismatch' }
$env:Path = "$(Split-Path $bun);$env:Path"

$native = npm pack '@oh-my-pi/pi-natives-win32-x64@19.3.0' --pack-destination $scratch --silent
$nativeArchive = Join-Path $scratch $native
Confirm-Archive $nativeArchive '7E9F8FA7E3797D531A642AC08EB56B24050C1B9291301FAA78027CCE7BF3B64E'
tar.exe -xf $nativeArchive -C $scratch
Get-ChildItem (Join-Path $scratch 'package') -Recurse -Filter '*.node' |
    Copy-Item -Destination (Join-Path $source 'packages/natives/native')

Push-Location $source
try { & $bun install --frozen-lockfile --ignore-scripts } finally { Pop-Location }
Push-Location (Join-Path $source 'packages/coding-agent')
try {
    & $bun scripts/build-binary.ts
    $result = Join-Path $PWD 'dist/omp.exe'
    if ((& $result --version) -ne 'omp/19.3.0') { throw 'OMP version mismatch' }
    New-Item -ItemType Directory -Force -Path (Split-Path $Output) | Out-Null
    Copy-Item -LiteralPath $result -Destination $Output
} finally { Pop-Location }
Get-FileHash -LiteralPath $Output
