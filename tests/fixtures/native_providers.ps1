param([long]$Window, [string]$BaseUrl, [string]$AccountLabel, [string]$OutputFile)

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
    $node = Find-Control $Name
    $pattern = $node.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
    if ($pattern.Current.ToggleState -ne [System.Windows.Automation.ToggleState]::On) { $pattern.Toggle() }
}

function Write-Field([string]$Name, [string]$Value) {
    $node = Find-Control $Name Edit
    $node.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($Value)
}

try {
    Invoke-Button 'Host'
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
    'PASS native discovery, connection check, and stored credential removal' | Set-Content -Encoding UTF8 -LiteralPath $OutputFile
} catch {
    $_ | Out-String | Set-Content -Encoding UTF8 -LiteralPath $OutputFile
    exit 1
}
