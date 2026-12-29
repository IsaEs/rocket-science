# Research only: creates synthetic test shortcuts under a NEW temporary directory.
# Never run on a company VDI or with a real TED account/profile/config.
# No shortcut is installed, launched, replaced, or placed on the Desktop.
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [ValidatePattern('^[a-fA-F0-9]{64}$')] [string] $ExpectedSha256,
    [Parameter(Mandatory)] [ValidatePattern('^[a-fA-F0-9]{40}$')] [string] $Commit,
    [Parameter(Mandatory)] [switch] $DisposableOfflineTestVM
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $DisposableOfflineTestVM) { throw 'An isolated disposable offline Windows test VM is mandatory.' }
if ($env:OS -ne 'Windows_NT') { throw 'Windows only.' }
$source = Get-Item -LiteralPath $Exe
if ($source.PSIsContainer -or $source.Extension -ne '.exe') { throw 'Expected regular Windows executable.' }
if (($source.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { throw 'Executable is a reparse point.' }
$expected = $ExpectedSha256.ToLowerInvariant()
if ((Get-FileHash -LiteralPath $source.FullName -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expected) {
    throw 'Input executable SHA-256 mismatch.'
}
# Fixed, new path per run; exercises spaces and a non-ASCII character in quoting.
$root = Join-Path ([IO.Path]::GetTempPath()) ('TED k' + [char]0x0131 + 'sayol pilot ' + [Guid]::NewGuid().ToString('N'))
if (Test-Path -LiteralPath $root) { throw 'Unexpected existing pilot root.' }
$null = [IO.Directory]::CreateDirectory($root)
# This is the OS system directory, not PATH lookup or an arbitrary launcher.
$systemConhost = Join-Path ([Environment]::SystemDirectory) 'conhost.exe'
$headlessAvailable = [IO.File]::Exists($systemConhost)
$shell = New-Object -ComObject WScript.Shell
$rows = [Collections.Generic.List[object]]::new()
function Quote-Path([string] $Path) {
    # All constructed paths are fully qualified, have no embedded quotes/newlines
    # and end in a filename or a GUID/case directory (no trailing backslash).
    if (-not [IO.Path]::IsPathRooted($Path) -or $Path -match '["\r\n]' -or $Path.EndsWith('\')) {
        throw 'Cannot safely encode shortcut path.'
    }
    return '"' + $Path + '"'
}
try {
    foreach ($case in @('normal', 'minimized', 'headless-experimental', 'create-no-window-control')) {
        $dir = Join-Path $root $case
        $null = [IO.Directory]::CreateDirectory($dir)
        $null = [IO.Directory]::CreateDirectory((Join-Path $dir 'workflows'))
        $null = [IO.Directory]::CreateDirectory((Join-Path $dir 'sessions'))
        $binary = Join-Path $dir 'ted.exe'
        [IO.File]::Copy($source.FullName, $binary, $false)
        if ((Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expected) {
            throw 'Staged executable SHA-256 mismatch.'
        }
        $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
        try {
            $listener.Start()
            $port = $listener.LocalEndpoint.Port
        } finally { $listener.Stop() }
        # No real Radar or user settings; nonexistent, absolute synthetic executable
        # prevents PATH fallback. No deploy/worklog/update/PR gate background work.
        $missingRadar = (Join-Path $dir 'no-radar-fixture.exe').Replace('\','/')
        $sessions = (Join-Path $dir 'sessions').Replace('\','/')
        $config = Join-Path $dir 'ted.toml'
        $toml = @"
version = 1
[radar]
executable = '$missingRadar'
[workflows]
directory = 'workflows'
[daemon]
port = $port
state_dir = 'state'
[agent]
session_root = '$sessions'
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
"@
        # TOML literal strings cannot escape apostrophes; do not write ambiguous
        # config on test hosts whose temporary path contains one.
        if ($dir.Contains("'")) { throw 'Pilot requires a temp directory without apostrophes.' }
        [IO.File]::WriteAllText($config, $toml, [Text.UTF8Encoding]::new($false))
        $desktopArgs = 'desktop --config ' + (Quote-Path $config) + ' --cwd ' + (Quote-Path $dir)
        $linkPath = $null
        $target = $binary
        $arguments = $desktopArgs
        $style = 1
        $skipped = $false
        if ($case -eq 'minimized') { $style = 7 } # IShellLink SW_SHOWMINNOACTIVE
        if ($case -eq 'headless-experimental') {
            # Undocumented conhost argument: research only, never installed or recommended.
            $target = $systemConhost
            $arguments = '--headless ' + (Quote-Path $binary) + ' ' + $desktopArgs
            $skipped = -not $headlessAvailable
        }
        if ($case -ne 'create-no-window-control' -and -not $skipped) {
            $linkPath = Join-Path $dir 'TED test only.lnk'
            if (Test-Path -LiteralPath $linkPath) { throw 'Refusing to replace an existing shortcut.' }
            $link = $shell.CreateShortcut($linkPath)
            $link.TargetPath = $target
            $link.Arguments = $arguments
            $link.WorkingDirectory = $dir
            $link.WindowStyle = $style
            $link.IconLocation = $binary + ',0'
            $link.Description = 'Disposable offline TED launch experiment (not an installation)'
            $link.Save()
            $readback = $shell.CreateShortcut($linkPath)
            if ($readback.TargetPath -ine $target -or $readback.Arguments -cne $arguments -or
                $readback.WorkingDirectory -ine $dir -or $readback.WindowStyle -ne $style) {
                throw 'Shortcut round-trip verification failed.'
            }
        }
        $rows.Add([ordered]@{
            case = $case
            directory = $dir
            executable = $binary
            executable_sha256 = $expected
            config = $config
            config_sha256 = (Get-FileHash -LiteralPath $config -Algorithm SHA256).Hash.ToLowerInvariant()
            port = $port
            shortcut = $linkPath
            target = $target
            arguments = $arguments
            window_style = $style
            skipped = $skipped
        })
    }
    $report = [ordered]@{
        schema = 'ted.windows-launch-pilot.setup.v1'
        commit_claimed = $Commit.ToLowerInvariant()
        executable_sha256_verified = $expected
        os_version = [Environment]::OSVersion.Version.ToString()
        conhost_sha256 = if ($headlessAvailable) { (Get-FileHash -LiteralPath $systemConhost -Algorithm SHA256).Hash.ToLowerInvariant() } else { $null }
        root = $root
        cases = $rows.ToArray()
        observation = 'not_run'
        decision = 'research_only'
    }
    $json = $report | ConvertTo-Json -Depth 6
    [IO.File]::WriteAllText((Join-Path $root 'setup.json'), $json, [Text.UTF8Encoding]::new($false))
    $json
} finally {
    if ($null -ne $shell) { $null = [Runtime.InteropServices.Marshal]::ReleaseComObject($shell) }
}
