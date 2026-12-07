param([long]$Window, [string]$BaseUrl, [string]$AccountLabel, [string]$ReviewFile, [string]$OutputFile, [switch]$TranscriptOnly, [switch]$ReconnectOnly)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$root = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$Window)

function Find-Control([string]$Name, [string]$Type) {
    $deadline = [DateTime]::UtcNow.AddSeconds(20)
    do {
        $nodes = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants,
            [System.Windows.Automation.Condition]::TrueCondition)
        foreach ($node in $nodes) {
            try {
                $view = $node.Current
                if ($view.Name -ceq $Name -and $view.IsEnabled -and
                    (!$Type -or $view.ControlType.ProgrammaticName -eq "ControlType.$Type")) {
                    return $node
                }
            } catch [System.Windows.Automation.ElementNotAvailableException] { }
        }
        Start-Sleep -Milliseconds 125
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Could not find an enabled $Type control named '$Name'"
}

function Invoke-Button([string]$Name) {
    $node = Find-Control $Name Button
    try { $node.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke() } catch {
        throw "Could not invoke '$Name'. Patterns: $($node.GetSupportedPatterns().ProgrammaticName -join ', '). $_"
    }
}

function Enable-Check([string]$Name) {
    $deadline = [DateTime]::UtcNow.AddSeconds(20)
    do {
        try {
            $node = Find-Control $Name
            $pattern = $node.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
            if ($pattern.Current.ToggleState -ne [System.Windows.Automation.ToggleState]::On) { $pattern.Toggle() }
            return
        } catch [System.Windows.Automation.ElementNotAvailableException] {
            # A completed Git operation can replace a row between lookup and activation.
            Start-Sleep -Milliseconds 125
        }
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "The toggle '$Name' did not remain available"
}

function Write-Field([string]$Name, [string]$Value) {
    $node = Find-Control $Name Edit
    $node.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($Value)
}

function Set-Disclosure([string]$Name, [bool]$Open) {
    $patternId = [System.Windows.Automation.ExpandCollapsePattern]::Pattern
    $pattern = (Find-Control $Name Button).GetCurrentPattern($patternId)
    $expected = if ($Open) { 'Expanded' } else { 'Collapsed' }
    if ($pattern.Current.ExpandCollapseState.ToString() -ne $expected) {
        if ($Open) { $pattern.Expand() } else { $pattern.Collapse() }
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(8)
    do {
        $pattern = (Find-Control $Name Button).GetCurrentPattern($patternId)
        if ($pattern.Current.ExpandCollapseState.ToString() -eq $expected) { return }
        Start-Sleep -Milliseconds 125
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "The '$Name' disclosure did not become $expected"
}

function Wait-Index([bool]$Staged) {
    $deadline = [DateTime]::UtcNow.AddSeconds(12)
    do {
        $changes = @(git --no-optional-locks diff --cached --name-only -- $ReviewFile)
        if ($LASTEXITCODE) { throw 'Could not inspect the disposable Git index' }
        if (($changes -contains $ReviewFile) -eq $Staged) { return }
        Start-Sleep -Milliseconds 125
    } while ([DateTime]::UtcNow -lt $deadline)
    $status = git status --porcelain -- $ReviewFile
    throw "Expected staged=$Staged for '$ReviewFile'. Git status: $status"
}

try {
    if ($ReconnectOnly) {
        Find-Control 'Disconnected' Text | Out-Null
        Invoke-Button 'Reconnect'
        Invoke-Button 'Settings'
        Invoke-Button 'Host & providers'
        Find-Control '19.3.0' Text | Out-Null
        'PASS reconnected the native desktop to the restarted host' | Set-Content -Encoding UTF8 -LiteralPath $OutputFile
        exit 0
    }
    if ($TranscriptOnly) {
        Set-Disclosure 'MCP connection check' $false
        Set-Disclosure 'OMP command output' $false
        Set-Disclosure 'MCP connection check' $true
        Set-Disclosure 'OMP command output' $true
        Set-Disclosure 'View shared draft' $true
        Find-Control 'Synthetic peer draft' Text | Out-Null
        Set-Disclosure 'View shared draft' $false
        Invoke-Button 'Use shared draft'
        Invoke-Button 'Send'
        Write-Field 'Fixture answer' 'Native desktop acceptance'
        Invoke-Button 'Submit'
        'PASS native MCP and command disclosures, shared draft resolution, prompt submission and agent form' | Set-Content -Encoding UTF8 -LiteralPath $OutputFile
        exit 0
    }
    Set-Disclosure 'Synthetic workspace' $false
    Set-Disclosure 'Synthetic workspace' $true
    Enable-Check 'Files'
    Find-Control 'Root' Text | Out-Null
    Enable-Check 'Terminal'
    Find-Control '+ PowerShell' Button | Out-Null
    Enable-Check 'Review'
    Enable-Check $ReviewFile
    Invoke-Button 'File actions'
    Invoke-Button ("Discard file changes" + [char]0x2026)
    Find-Control 'Discard working-tree changes?' Text | Out-Null
    Invoke-Button 'Cancel'
    Invoke-Button 'Stage file'
    Wait-Index $true
    Enable-Check 'Staged'
    Invoke-Button 'Unstage file'
    Wait-Index $false
    Invoke-Button 'Settings'
    Invoke-Button 'Host & providers'
    Invoke-Button 'Providers'
    Write-Field 'Base URL' $BaseUrl
    Enable-Check 'Discover additional models from the API endpoint'
    Enable-Check 'Endpoint requires no API key'
    Enable-Check 'Confirm changes to this OMP user configuration'
    Invoke-Button 'Save provider'
    Enable-Check 'omp-gui-custom / fixture-model'
    Enable-Check 'Send a small model request, which may incur charges'
    Invoke-Button 'Check selected model'
    Find-Control 'OMP received a response from omp-gui-custom/fixture-model' Text | Out-Null

    Enable-Check 'Stored OMP accounts'
    Write-Field 'Provider ID' 'fixture-native-account'
    Invoke-Button 'List stored accounts'
    Enable-Check $AccountLabel
    Enable-Check 'Remove this credential and disconnect the provider where supported'
    Invoke-Button 'Remove selected credential'
    Find-Control 'OMP removed the stored credential. Refresh the account and model lists.' Text | Out-Null
    'PASS native tool switching, discard cancellation, Git stage and unstage, workspace disclosure and providers' | Set-Content -Encoding UTF8 -LiteralPath $OutputFile
} catch {
    $failure = $_ | Out-String
    $nodes = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants,
        [System.Windows.Automation.Condition]::TrueCondition)
    $labels = foreach ($node in $nodes) {
        try { $node.Current.Name } catch [System.Windows.Automation.ElementNotAvailableException] { }
    }
    ($failure + ($labels -join "`n")) | Set-Content -Encoding UTF8 -LiteralPath $OutputFile
    exit 1
}
