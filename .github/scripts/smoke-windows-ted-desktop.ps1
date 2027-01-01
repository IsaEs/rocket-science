param(
    [Parameter(Mandatory)] [string] $Exe,
    [string] $PerformanceResult = '',
    [ValidateSet(500,2000)] [int] $IssueCount = 2000,
    [ValidateRange(5,120)] [int] $IdleSeconds = 60,
    [ValidateRange(5,1800)] [int] $SoakSeconds = 60
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# A real, isolated WebView2 window and an owned localhost daemon, never a
# corporate configuration. The Windows build is the primary desktop target.
Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class TedWindow {
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool IsWindowVisible(IntPtr hWnd);
    private delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);
    [DllImport("user32.dll")]
    private static extern bool EnumWindows(EnumProc callback, IntPtr lParam);
    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint processId);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetWindowText(IntPtr hWnd, StringBuilder caption, int count);
    [DllImport("user32.dll", SetLastError = true)]
    public static extern bool PostMessage(IntPtr hWnd, uint msg, UIntPtr wParam, IntPtr lParam);

    // Process.MainWindowHandle may be a transient or different top-level
    // window. Test the actual titled TED window belonging to the exact PID.
    public static IntPtr VisibleTedWindow(uint pid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((hwnd, _) => {
            uint owner;
            GetWindowThreadProcessId(hwnd, out owner);
            if (owner != pid || !IsWindowVisible(hwnd)) return true;
            var caption = new StringBuilder(256);
            GetWindowText(hwnd, caption, caption.Capacity);
            // Accept the pre-rename caption: the native-performance job also runs a reference build.
            if (!caption.ToString().StartsWith("Hangar · Rocket Science", StringComparison.Ordinal) &&
                !caption.ToString().StartsWith("TED · Rocket Science", StringComparison.Ordinal))
                return true;
            found = hwnd;
            return false;
        }, IntPtr.Zero);
        return found;
    }
    public static int VisibleTerminalWindows(uint pid) {
        int count = 0;
        EnumWindows((hwnd, _) => {
            uint owner;
            GetWindowThreadProcessId(hwnd, out owner);
            if (owner != pid || !IsWindowVisible(hwnd)) return true;
            var caption = new StringBuilder(256);
            GetWindowText(hwnd, caption, caption.Capacity);
            if (caption.ToString().StartsWith("TED · Ajan", StringComparison.Ordinal))
                count++;
            return true;
        }, IntPtr.Zero);
        return count;
    }

}
'@

$root = Join-Path ([IO.Path]::GetTempPath()) ("ted-desktop-smoke-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $root | Out-Null
# Unique executable name confines the hosted-runner WebView2 policy to this exact copy.
$binaryName = 'ted-smoke-' + [Guid]::NewGuid().ToString('N') + '.exe'
$binary = Join-Path $root $binaryName
Copy-Item -LiteralPath $Exe -Destination $binary
$config = Join-Path $root 'ted.toml'
$state = Join-Path $root 'state'
$sessionRoot = Join-Path $root 'copilot-analysis-workspace'
New-Item -ItemType Directory -Path (Join-Path $sessionRoot '.worktrees') -Force | Out-Null
$sessionRootToml = $sessionRoot.Replace('\', '/')
$listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$listener.Start()
$port = $listener.LocalEndpoint.Port
$listener.Stop()
$debugListener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$debugListener.Start()
$debugPort = $debugListener.LocalEndpoint.Port
$debugListener.Stop()
$homeDir = Join-Path $root 'home'
New-Item -ItemType Directory -Path $homeDir | Out-Null
$claudeDir = Join-Path $homeDir '.local/bin'
New-Item -ItemType Directory -Path $claudeDir -Force | Out-Null
& rustc --edition=2021 (Join-Path $PSScriptRoot '../../ted/tests/fixtures/fake-claude.rs') -o (Join-Path $claudeDir 'claude.exe')
if ($LASTEXITCODE -ne 0) { throw 'Claude fixture failed to build.' }
& rustc --edition=2021 (Join-Path $PSScriptRoot '../../ted/tests/fixtures/fake-copilot.rs') -o (Join-Path $claudeDir 'copilot.exe')
if ($LASTEXITCODE -ne 0) { throw 'Copilot fixture failed to build.' }

# Compile a console-subsystem Radar fixture. Its marker enables Win32
# GetConsoleProcessList and window visibility verification, not merely absence of a visible window when sampled.
$fakeBinary = Join-Path $root 'fake-radar.exe'
& rustc --edition=2021 (Join-Path $PSScriptRoot '../../ted/tests/fixtures/fake-radar.rs') -o $fakeBinary
if ($LASTEXITCODE -ne 0) { throw 'Console probe fixture failed to build.' }
$fake = $fakeBinary.Replace('\', '/')
New-Item -ItemType File -Path (Join-Path $root 'assert-console-less') | Out-Null
@"
version = 1
[radar]
executable = '$fake'
[workflows]
directory = 'workflows'
[daemon]
port = $port
state_dir = 'state'
[agent]
session_root = '$sessionRootToml'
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
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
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
    # Isolated smoke only, localhost, no corporate data or account credentials.
    $start.Environment['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'] = "--remote-debugging-port=$debugPort --remote-debugging-address=127.0.0.1"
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
    $out = $request.StandardOutput.ReadToEndAsync()
    $err = $request.StandardError.ReadToEndAsync()
    try {
        if (-not $request.WaitForExit(15000)) {
            $request.Kill($true)
            throw 'Duplicate desktop request failed to exit.'
        }
        if ($request.ExitCode -ne 0) {
            throw ("Desktop control request failed: " + $err.GetAwaiter().GetResult())
        }
        $null = $out.GetAwaiter().GetResult()
    }
    finally { $request.Dispose() }
}

$desktop = $null
$desktopOut = $null
$desktopErr = $null
$ciPolicy = $null
$ciProfile = $null
try {
    # Runtime 150+ ignores WEBVIEW2_* overrides on elevated Windows runners.
    # Use Microsoft's supported machine policy ONLY inside the disposable
    # GitHub-hosted VM, scoped to our randomly named fixture executable.
    # The shipped binary/config never enables a debug port. No wildcard policy.
    # https://github.com/MicrosoftEdge/WebView2Feedback/issues/5645
    if ($env:GITHUB_ACTIONS -eq 'true' -and $env:RUNNER_ENVIRONMENT -eq 'github-hosted') {
        $hklm = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)
        try {
            $ciPolicy = $hklm.CreateSubKey('SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments')
            $ciProfile = $hklm.CreateSubKey('SOFTWARE\Policies\Microsoft\Edge\WebView2\UserDataFolder')
            $ciPolicy.SetValue($binaryName, "--remote-debugging-port=$debugPort --remote-debugging-address=127.0.0.1", [Microsoft.Win32.RegistryValueKind]::String)
            $ciProfile.SetValue($binaryName, (Join-Path $root 'webview'), [Microsoft.Win32.RegistryValueKind]::String)
        } finally { $hklm.Dispose() }
    }
    if ($PerformanceResult) {
        # Same executable copy, unique profile, isolated environment and scoped
        # WebView2 policy as smoke; measure actual visible first launch.
        . (Join-Path $PSScriptRoot 'performance-native-processes.ps1')
        Set-Content -LiteralPath (Join-Path $root 'native-perf-issues') -Value $IssueCount -Encoding ascii
        $started = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        $desktop = Start-Ted @()
        $desktopOut = $desktop.StandardOutput.ReadToEndAsync()
        $desktopErr = $desktop.StandardError.ReadToEndAsync()
        $start = [Diagnostics.ProcessStartInfo]::new()
        $start.FileName = (Get-Command node -ErrorAction Stop).Source
        $start.UseShellExecute = $false
        $start.CreateNoWindow = $true
        $start.RedirectStandardOutput = $true
        $start.RedirectStandardError = $true
        foreach ($arg in @((Join-Path $PSScriptRoot 'performance-native.cjs'), $root, $port, $debugPort, $started, $IdleSeconds, $SoakSeconds, $IssueCount)) {
            $start.ArgumentList.Add([string]$arg)
        }
        $driver = [Diagnostics.Process]::Start($start)
        $driverOut = $driver.StandardOutput.ReadToEndAsync()
        $driverErr = $driver.StandardError.ReadToEndAsync()
        $samples = [Collections.Generic.List[object]]::new()
        $known = [Collections.Generic.HashSet[string]]::new()
        $visibleAt = $null
        $deadline = [DateTimeOffset]::UtcNow.AddSeconds($IdleSeconds + $SoakSeconds + 180)
        try {
            while (-not $driver.HasExited) {
                if ([DateTimeOffset]::UtcNow -gt $deadline) { throw 'Native benchmark driver exceeded its bounded deadline.' }
                if ($null -eq $visibleAt -and [TedWindow]::VisibleTedWindow($desktop.Id) -ne [IntPtr]::Zero) {
                    $visibleAt = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() - $started
                }
                $samples.Add((Get-NativePerfSample $desktop $known))
                Start-Sleep -Milliseconds 1000
            }
            if ($driver.ExitCode -ne 0) { throw ("Native benchmark failed: " + $driverErr.GetAwaiter().GetResult()) }
            if ($null -eq $visibleAt) { throw 'Owned real native desktop window never observed.' }
            $ui = $driverOut.GetAwaiter().GetResult() | ConvertFrom-Json -AsHashtable
            # Explicit quit, not killing an unrelated process by name.
            Request-Desktop @('--quit')
            if (-not $desktop.WaitForExit(30000) -or $desktop.ExitCode -ne 0) { throw 'Performance fixture failed to exit cleanly.' }
            $raw = [ordered]@{
                schema_version=1; started_epoch_ms=$started
                native_window_first_observed_ms=$visibleAt
                logical_processors=[Environment]::ProcessorCount
                binary_sha256=(Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash.ToLowerInvariant()
                windows_version=[Environment]::OSVersion.VersionString
                ui=$ui; samples=@($samples.ToArray())
            }
            $raw | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath $PerformanceResult -Encoding utf8NoBOM
        } finally {
            if (-not $driver.HasExited) { $driver.Kill($true); $driver.WaitForExit() }
            $driver.Dispose()
        }
        return
    }
    $desktop = Start-Ted @('--hidden')
    $desktopOut = $desktop.StandardOutput.ReadToEndAsync()
    $desktopErr = $desktop.StandardError.ReadToEndAsync()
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
        if ($desktop.HasExited) { throw 'Desktop exited before becoming visible.' }
        [TedWindow]::VisibleTedWindow($desktop.Id) -ne [IntPtr]::Zero
    } 'desktop window after second launch'
    # Exercise the actual packaged desktop's background service. Force fresh
    # Radar subprocess work and assert its stdout still supplies the issue list.
    $issues = Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/issues?refresh=true" -Headers $headers -TimeoutSec 20 -NoProxy
    if (-not $issues.tasks -or $issues.tasks.Count -eq 0) { throw 'TED background issue query returned no fixture tasks.' }
    $proof = Join-Path $root 'windowless-probe'
    if (-not (Test-Path -LiteralPath $proof) -or -not ((Get-Content -LiteralPath $proof -Raw).Contains('jira search'))) {
        throw 'No successful console-less Radar process was observed at desktop entry point.'
    }
    & node (Join-Path $PSScriptRoot 'smoke-ted-terminal.cjs') $root $port $debugPort $match.Groups[1].Value $desktop.Id
    if ($LASTEXITCODE -ne 0) { throw 'Native Claude terminal smoke failed.' }
    if ([TedWindow]::VisibleTerminalWindows($desktop.Id) -ne 0) { throw 'Terminal created a separate top-level desktop window.' }
    $hwnd = [TedWindow]::VisibleTedWindow($desktop.Id)
    if (-not [TedWindow]::PostMessage($hwnd, 0x0010, [UIntPtr]::Zero, [IntPtr]::Zero)) {
        throw 'Could not close the real TED window.'
    }
    Wait-Until { [TedWindow]::VisibleTedWindow($desktop.Id) -eq [IntPtr]::Zero } 'window hiding into tray'
    if ($desktop.HasExited -or -not (Backend-Ready)) {
        throw 'Closing the window unexpectedly stopped background monitoring.'
    }
    Request-Desktop @()
    Wait-Until {
        if ($desktop.HasExited) { throw 'Existing desktop exited on reopen.' }
        [TedWindow]::VisibleTedWindow($desktop.Id) -ne [IntPtr]::Zero
    } 'same desktop process reopening its TED window'
    Request-Desktop @('--quit')
    if (-not $desktop.WaitForExit(30000) -or $desktop.ExitCode -ne 0) {
        throw 'Desktop did not quit cleanly.'
    }
    if (Backend-Ready) { throw 'Background daemon was orphaned after explicit quit.' }
    if ($env:GITHUB_ACTIONS -eq 'true' -and $env:RUNNER_ENVIRONMENT -eq 'github-hosted') {
        $launchOutput = $desktopOut.GetAwaiter().GetResult()
        $accepted = [regex]::Matches($launchOutput, 'TED desktop: system browser request accepted').Count
        if ($accepted -ne 2) { throw "Expected two accepted OS browser requests (docked/detached), got $accepted." }
        Write-Host 'Default browser accepted two loopback external link requests; own TED token URL was denied.'
    }
    Write-Host 'Verified Windows TED WebView2, single instance, hide/reopen, console-less Radar background reads, and clean daemon shutdown.'
}
finally {
    if ($null -ne $desktop) {
        if (-not $desktop.HasExited) {
            $desktop.Kill($true)
            $desktop.WaitForExit()
        }
        if (-not $PerformanceResult -and $null -ne $desktopOut -and $desktopOut.IsCompleted) {
            Write-Host ("TED stdout: " + $desktopOut.GetAwaiter().GetResult())
        }
        if (-not $PerformanceResult -and $null -ne $desktopErr -and $desktopErr.IsCompleted) {
            Write-Host ("TED stderr: " + $desktopErr.GetAwaiter().GetResult())
        }
        $desktop.Dispose()
    }
    foreach ($policy in @($ciPolicy, $ciProfile)) {
        if ($null -ne $policy) {
            try { $policy.DeleteValue($binaryName, $false) }
            finally { $policy.Dispose() }
        }
    }
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
