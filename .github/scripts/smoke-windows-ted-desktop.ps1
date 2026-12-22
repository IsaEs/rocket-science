param([Parameter(Mandatory)] [string] $Exe)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# A real, isolated WebView2 window and an owned localhost daemon, never a
# corporate configuration. The Windows build is the primary desktop target.
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class TedWindow {
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool IsWindowVisible(IntPtr hWnd);
}
'@

$root = Join-Path ([IO.Path]::GetTempPath()) ("ted-desktop-smoke-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $root | Out-Null
$binary = Join-Path $root 'ted.exe'
Copy-Item -LiteralPath $Exe -Destination $binary
$config = Join-Path $root 'ted.toml'
$state = Join-Path $root 'state'
$listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$listener.Start()
$port = $listener.LocalEndpoint.Port
$listener.Stop()
$homeDir = Join-Path $root 'home'
New-Item -ItemType Directory -Path $homeDir | Out-Null
$fake = (Join-Path $root 'nonexistent-radar.exe').Replace('\', '/')
@"
version = 1
[radar]
executable = '$fake'
[workflows]
directory = 'workflows'
[daemon]
port = $port
state_dir = 'state'
[worklog]
auto_send = false
notify = false
[deploy]
enabled = false
[pr_gate]
enabled = false
[jenkins]
enabled = false
[update]
enabled = false
"@ | Set-Content -LiteralPath $config -Encoding utf8NoBOM

function Start-Ted([string[]] $Flags) {
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $binary
    $start.WorkingDirectory = $root
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    foreach ($arg in @('desktop', '--config', $config, '--cwd', $root)) {
        $start.ArgumentList.Add($arg)
    }
    foreach ($flag in $Flags) { $start.ArgumentList.Add($flag) }
    $start.Environment.Clear()
    foreach ($key in @('SystemRoot', 'WINDIR', 'COMSPEC', 'SystemDrive', 'ProgramData', 'ProgramFiles', 'ProgramFiles(x86)', 'ProgramW6432', 'OS')) {
        $value = [Environment]::GetEnvironmentVariable($key)
        if ($value) { $start.Environment[$key] = $value }
    }
    $start.Environment['PATH'] = Join-Path $env:SystemRoot 'System32'
    foreach ($key in @('HOME', 'USERPROFILE', 'LOCALAPPDATA', 'APPDATA', 'XDG_CONFIG_HOME', 'TMP', 'TEMP')) {
        $start.Environment[$key] = $homeDir
    }
    $start.Environment['WEBVIEW2_USER_DATA_FOLDER'] = Join-Path $root 'webview'
    return [Diagnostics.Process]::Start($start)
}

function Wait-Until([scriptblock] $Condition, [string] $What) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        if (& $Condition) { return }
        Start-Sleep -Milliseconds 250
    } while ($timer.Elapsed.TotalSeconds -lt 30)
    throw "Timed out waiting for $What."
}
function Request-Desktop([string[]] $Flags) {
    $request = Start-Ted $Flags
    try {
        if (-not $request.WaitForExit(15000)) {
            $request.Kill($true)
            throw 'Duplicate desktop request failed to exit.'
        }
        if ($request.ExitCode -ne 0) { throw 'Desktop control request failed.' }
    }
    finally { $request.Dispose() }
}

$desktop = $null
try {
    $desktop = Start-Ted @('--hidden')
    $urlFile = Join-Path $state 'daemon.url'
    Wait-Until { Test-Path -LiteralPath $urlFile } 'daemon readiness'
    $url = (Get-Content -LiteralPath $urlFile -Raw).Trim()
    $match = [regex]::Match($url, '^http://127\.0\.0\.1:\d+/#token=([a-f0-9]{48})$')
    if (-not $match.Success) { throw 'Unexpected daemon readiness format.' }
    $headers = @{ 'X-Ted-Token' = $match.Groups[1].Value }
    function Backend-Ready {
        try {
            $result = Invoke-WebRequest -Uri "http://127.0.0.1:$port/api/settings" -Headers $headers -TimeoutSec 2 -NoProxy
            return ($result.StatusCode -eq 200)
        }
        catch { return $false }
    }
    Wait-Until { Backend-Ready } 'authenticated backend'
    Request-Desktop @()
    Wait-Until {
        $desktop.Refresh()
        if ($desktop.HasExited) { throw 'Desktop exited before becoming visible.' }
        $desktop.MainWindowHandle -ne [IntPtr]::Zero
    } 'desktop window after second launch'
    $hwnd = $desktop.MainWindowHandle
    if (-not [TedWindow]::IsWindowVisible($hwnd)) { throw 'Desktop window not visible.' }
    if (-not $desktop.CloseMainWindow()) { throw 'Could not close TED window.' }
    Wait-Until { -not [TedWindow]::IsWindowVisible($hwnd) } 'window hiding into tray'
    if ($desktop.HasExited -or -not (Backend-Ready)) {
        throw 'Closing the window unexpectedly stopped background monitoring.'
    }
    Request-Desktop @()
    Wait-Until { [TedWindow]::IsWindowVisible($hwnd) } 'same window reopening'
    Request-Desktop @('--quit')
    if (-not $desktop.WaitForExit(30000) -or $desktop.ExitCode -ne 0) {
        throw 'Desktop did not quit cleanly.'
    }
    if (Backend-Ready) { throw 'Background daemon was orphaned after explicit quit.' }
    Write-Host 'Verified Windows TED WebView2, single instance, hide/reopen, and clean daemon shutdown.'
}
finally {
    if ($null -ne $desktop) {
        if (-not $desktop.HasExited) {
            $desktop.Kill($true)
            $desktop.WaitForExit()
        }
        $desktop.Dispose()
    }
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
