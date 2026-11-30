param([string]$HostExe = "$PSScriptRoot/../target/debug/omp-host.exe")
$ErrorActionPreference = 'Stop'
$HostExe = (Resolve-Path -LiteralPath $HostExe).Path
$omp = (Get-Command omp.exe -CommandType Application).Source
$fixture = Join-Path ([IO.Path]::GetTempPath()) ("omp-gui-smoke-" + [Guid]::NewGuid())
$env:OMP_GUI_OMP = $omp
$env:HOME = Join-Path $fixture 'home'
$env:USERPROFILE = $env:HOME
$env:APPDATA = $env:HOME
$env:LOCALAPPDATA = $env:HOME
$env:OMP_GUI_DATA_DIR = Join-Path $fixture 'gui'
$env:PI_CONFIG_DIR = Join-Path $fixture 'omp'
$env:PI_CODING_AGENT_DIR = Join-Path $fixture 'omp/agent'
Remove-Item Env:OMP_PROFILE,Env:PI_PROFILE -ErrorAction SilentlyContinue
$root = Join-Path $fixture 'workspace with spaces Ω'
$null = New-Item -ItemType Directory -Path $root -Force
$null = New-Item -ItemType Directory -Path $env:PI_CODING_AGENT_DIR -Force
$null = New-Item -ItemType Directory -Path $env:HOME -Force
@'
providers:
  fixture:
    baseUrl: http://127.0.0.1:1/v1
    api: openai-completions
    apiKey: fixture-only
    models:
      - id: fixture-model
        name: Fixture Model
        contextWindow: 32768
        maxTokens: 1024
'@ | Set-Content -LiteralPath (Join-Path $env:PI_CODING_AGENT_DIR 'models.yml')
$cwd = Join-Path $env:OMP_GUI_DATA_DIR 'host.json'
$proc = Start-Process -FilePath $HostExe -WindowStyle Hidden -PassThru
function Call-Api($method, $path, $body = $null) {
    $arg = @{ Uri = $endpoint.url + $path; Method = $method; Headers = $headers; TimeoutSec = 8 }
    if ($null -ne $body) { $arg.Body = ConvertTo-Json -InputObject $body -Depth 20 -Compress; $arg.ContentType = 'application/json; charset=utf-8' }
    Invoke-RestMethod @arg
}
try {
    $deadline = [DateTime]::UtcNow.AddSeconds(30)
    while (!(Test-Path -LiteralPath $cwd)) {
        if ($proc.HasExited -or [DateTime]::UtcNow -gt $deadline) { throw 'Host did not announce its endpoint' }
        Start-Sleep -Milliseconds 100
    }
    $endpoint = Get-Content -LiteralPath $cwd -Raw | ConvertFrom-Json
    $headers = @{ Authorization = 'Bearer ' + $endpoint.token }
    $hello = Call-Api GET '/v1/hello'
    if ($hello.version -ne 1 -or $hello.engine.version -ne '19.3.0') { throw 'Pinned OMP unavailable' }
    $workspace = Call-Api POST '/v1/workspaces' @{ project = 'Synthetic'; name = 'Integration'; paths = @($root) }
    $session = Call-Api POST '/v1/sessions' @{ name = 'Smoke'; workspace_id = $workspace.id; root_id = $workspace.roots[0].id }
    $base = '/v1/sessions/' + $session.id
    $requestId = [Guid]::NewGuid().ToString()
    $request = @{ id = $requestId; action = 'get_state'; data = @{} }
    if (!(Call-Api POST "$base/actions" $request).accepted) { throw 'OMP state request was rejected' }
    do {
        if ([DateTime]::UtcNow -gt $deadline) {
            $observed = @($page.events | ForEach-Object { "$($_.event.type)/$($_.event.id)/$($_.event.success)" }) -join ', '
            throw "OMP state response timed out. Status $($page.status). Observed $observed"
        }
        Start-Sleep -Milliseconds 150
        $page = Call-Api GET "$base/events"
        $ready = $page.events.event | Where-Object { $_.type -eq 'ready' }
        $response = $page.events.event | Where-Object { $_.id -eq $requestId -and $_.success }
    } until ($ready -and $response)
    $messages = Call-Api POST "$base/actions" @{ id = [Guid]::NewGuid().ToString(); action = 'get_commands'; data = @{} }
    if (!$messages.accepted) { throw 'Command discovery was rejected' }
    $preview = Call-Api POST '/v1/shutdown' @{}
    if ($preview.stopping -or $preview.affected.id -notcontains $session.id) { throw 'Shutdown preview omitted the OMP engine' }
    if (!(Call-Api POST '/v1/shutdown' @{ confirmed = $true; sessions = @($session.id) }).stopping) { throw 'Host did not shut down' }
    if (!$proc.WaitForExit(10000) -or $proc.ExitCode -ne 0) { throw 'Host shutdown failed' }
    Write-Output 'Verified Windows host, native OMP ready/correlated state, Unicode workspace, and confirmed shutdown.'
} finally {
    if (!$proc.HasExited) { Stop-Process -Id $proc.Id -Force; $proc.WaitForExit(10000) | Out-Null }
    $resolved = (Resolve-Path -LiteralPath $fixture).Path
    if ($resolved -eq $fixture -and (Split-Path $resolved -Leaf) -like 'omp-gui-smoke-*') {
        try { Remove-Item -LiteralPath $resolved -Recurse -Force }
        catch { Write-Warning "Windows retained a fixture file under $resolved" }
    }
}
