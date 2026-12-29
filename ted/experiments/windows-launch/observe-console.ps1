# Report-only native observation. Double-click the precreated pilot link in
# Explorer yourself while this runs. No click, launch, kill or settings change.
param(
    [Parameter(Mandatory)]
    [ValidateSet('normal','minimized','headless-experimental','create-no-window-control','bare-exe')]
    [string] $Case,
    [Parameter(Mandatory)] [ValidateRange(1,100)] [int] $Trial,
    [ValidateRange(5,60)] [int] $Seconds = 20,
    [Parameter(Mandatory)] [switch] $DisposableOfflineTestVM
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $DisposableOfflineTestVM -or $env:OS -ne 'Windows_NT') { throw 'Disposable offline Windows VM only.' }

# Runs entirely in the observer process, not a shipped or installed executable.
# A SHOW notification is evidence even if the callback runs after the window was
# hidden. A missing notification is NOT proof of no flash; record video too.
if ('TedLaunchObserver' -as [type]) { throw 'Run the observer in a fresh PowerShell process for each trial.' }
Add-Type @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
public static class TedLaunchObserver {
    private const uint Show = 0x8002, Hide = 0x8003;
    private delegate void WinEventProc(IntPtr hook, uint evt, IntPtr hwnd,
        int idObject, int idChild, uint eventThread, uint eventTime);
    [StructLayout(LayoutKind.Sequential)]
    private struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)]
    private struct MSG {
        public IntPtr hwnd; public uint message;
        public UIntPtr wParam; public IntPtr lParam;
        public uint time; public POINT pt; public uint lPrivate;
    }
    [DllImport("user32.dll", SetLastError=true)]
    private static extern IntPtr SetWinEventHook(uint min, uint max, IntPtr module,
        WinEventProc cb, uint process, uint thread, uint flags);
    [DllImport("user32.dll")]
    private static extern bool UnhookWinEvent(IntPtr hook);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    private static extern int GetClassName(IntPtr hwnd, StringBuilder name, int count);
    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")]
    private static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")]
    private static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")]
    private static extern bool PeekMessage(out MSG msg, IntPtr parent, uint min, uint max, uint remove);
    [DllImport("user32.dll")]
    private static extern bool TranslateMessage(ref MSG msg);
    [DllImport("user32.dll")]
    private static extern IntPtr DispatchMessage(ref MSG msg);
    public sealed class Observation {
        public string Kind { get; set; }
        public string WindowClass { get; set; }
        public long RelativeMs { get; set; }
        public uint WindowOwnerPid { get; set; }
        public bool VisibleAtCallback { get; set; }
        public bool MinimizedAtCallback { get; set; }
    }
    public sealed class Result {
        public Observation[] Events { get; set; }
        public int UnresolvedClassEvents { get; set; }
        public int OverflowEvents { get; set; }
        public int CallbackErrors { get; set; }
        public long ActualDurationMs { get; set; }
    }
    public static Result Measure(int seconds) {
        if (seconds < 5 || seconds > 60) throw new ArgumentOutOfRangeException("seconds");
        List<Observation> events = new List<Observation>();
        int unresolved = 0, overflow = 0, errors = 0;
        uint startTick = unchecked((uint)Environment.TickCount);
        WinEventProc cb = delegate(IntPtr hook, uint evt, IntPtr hwnd,
            int objectId, int childId, uint thread, uint eventTime) {
            if (hwnd == IntPtr.Zero || objectId != 0 || childId != 0) return;
            try {
                StringBuilder name = new StringBuilder(256);
                if (GetClassName(hwnd, name, name.Capacity) == 0) {
                    unresolved++;
                    return;
                }
                string cls = name.ToString();
                // Known classic console and Windows Terminal host classes only.
                // Never capture unrelated window titles, text, pixels, command lines.
                if (cls != "ConsoleWindowClass" && cls != "CASCADIA_HOSTING_WINDOW_CLASS" &&
                    cls != "PseudoConsoleWindow") return;
                if (events.Count == 512) { overflow++; return; }
                uint pid;
                GetWindowThreadProcessId(hwnd, out pid);
                events.Add(new Observation {
                    Kind = evt == Show ? "show" : "hide",
                    WindowClass = cls,
                    RelativeMs = unchecked((int)(eventTime - startTick)),
                    WindowOwnerPid = pid,
                    VisibleAtCallback = IsWindowVisible(hwnd),
                    MinimizedAtCallback = IsIconic(hwnd)
                });
            } catch { errors++; }
        };
        IntPtr handle = SetWinEventHook(Show, Hide, IntPtr.Zero, cb, 0, 0, 2);
        if (handle == IntPtr.Zero) throw new InvalidOperationException("Could not register event hook");
        Stopwatch timer = Stopwatch.StartNew();
        try {
            MSG msg;
            while (timer.Elapsed.TotalSeconds < seconds) {
                // WinEvent OUTOFCONTEXT requires a message loop on the installing thread.
                // Deadline remains checked even if another application floods the queue.
                while (timer.Elapsed.TotalSeconds < seconds &&
                    PeekMessage(out msg, IntPtr.Zero, 0, 0, 1)) {
                    TranslateMessage(ref msg);
                    DispatchMessage(ref msg);
                }
                Thread.Sleep(1);
            }
        } finally {
            bool removed = UnhookWinEvent(handle);
            GC.KeepAlive(cb);
            if (!removed) throw new InvalidOperationException("Could not remove event hook");
        }
        return new Result { Events = events.ToArray(), UnresolvedClassEvents = unresolved,
            OverflowEvents = overflow, CallbackErrors = errors, ActualDurationMs = timer.ElapsedMilliseconds };
    }
}
'@
Write-Host "Observer active for $Seconds seconds. Perform trial $Trial ($Case) in Explorer."
$r = [TedLaunchObserver]::Measure($Seconds)
[ordered]@{
    schema = 'ted.windows-launch-pilot.console-events.v1'
    case = $Case
    trial = $Trial
    requested_seconds = $Seconds
    actual_duration_ms = $r.ActualDurationMs
    unresolved_class_events = $r.UnresolvedClassEvents
    overflow_events = $r.OverflowEvents
    callback_errors = $r.CallbackErrors
    events = @($r.Events)
    # Host-class events only; no automatic no-flash verdict based on silence.
    verdict = 'requires_video_and_desktop_validation'
} | ConvertTo-Json -Depth 6
