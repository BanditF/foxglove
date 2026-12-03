# Counts the live-region announcements an ALREADY RUNNING Foxglove or Hideout window raises
# through UI Automation (#1376, #1050), for a bounded time. ATTACH ONLY: this script never starts
# any program. Windows PowerShell 5.1.
#
#   uia_events.ps1 -ProcessId 1234 [-Title Foxglove] [-ProcessName hideout] [-Seconds 15]
#                  [-Invoke 'Button:Start'] [-GapMs 3000]
#                  [-Count '1=^Scene started: ','0=ends in \d+ min'] [-Once] [-OutFile events.json]
#   uia_events.ps1 -SelfTest        (pure parts only: parsing, counting; no UIA, no window)
#
# It subscribes to UIA_LiveRegionChangedEventId on the window and everything under it, then (with
# -Invoke) presses the named elements through their UIA pattern, one -GapMs apart, and records
# every event until -Seconds (1 to 300) are over. Then it unsubscribes and ends. Nothing is
# polled: events arrive, and the script waits on one handle for the rest of its time. A hard
# limit (-Seconds and 30 s more) ends the process if a window stops answering: armed before the
# process and window are looked up, and again when listening starts. A press that ends after the
# listening time is refused, not recorded.
#
# What a count means: it is what the program TOLD UI Automation (the event, and the name the node
# had when it was read on arrival). It is not what a screen reader said aloud. Foxglove and
# Hideout raise no UIA notification events, so live regions are the only announcements there are
# to count. An event with no name (a region blanked before it repeats a text) is recorded but
# never counted.
#
# -Count items are N=regex or A-B=regex: that many events (exactly N, or A to B) whose name
# matches the .NET regex, case-sensitive. -Once: at least one named event, and no name twice.
# -Invoke items are Role:Name, as uia_tree.ps1 -Expect names them. Arrays do not bind through
# `powershell -File`: call the script from PowerShell (quiet-launch's -Run text does).
#
# On a hidden lab desktop only (a name quiet-launch gives, ql-...): it refuses anywhere else, because
# -Invoke acts and a subscription there would record the user's own app. Run it with
# quiet-launch.ps1 -Desktop <lab desktop> -Run. Needs FOXGLOVE_APP_OK=1 and the same attach rules
# as uia_tree.ps1 (exact process name, your user, your session). Open the page first with
# uia_tree.ps1 -Page.
#
# Exit codes: 0 all counts met (or none given), 2 a count or -Once is not met, 3 refused, window
# or -Invoke target not found, or the subscription failed, 4 timed out (the hard limit).
param(
    [int]$ProcessId = 0,
    [string]$Title = 'Foxglove',
    [ValidateSet('foxglove', 'hideout')][string]$ProcessName = 'foxglove',
    [ValidateRange(1, 300)][int]$Seconds = 15,
    [string[]]$Invoke = @(),
    [ValidateRange(200, 60000)][int]$GapMs = 3000,
    [string[]]$Count = @(),
    [switch]$Once,
    [string]$OutFile = '',
    [switch]$SelfTest
)
$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch { }
$OutputEncoding = New-Object System.Text.UTF8Encoding($false)

# ---- pure parts (tested by -SelfTest) --------------------------------------------------------

# "1=^Scene started" or "0-2=Round" -> @{ Min; Max; Pattern; Text }.
function ConvertTo-CountRule([string]$text) {
    if ($text -notmatch '^(\d{1,4})(?:-(\d{1,4}))?=(.+)$') { throw "bad -Count '$text' (want N=regex or A-B=regex)" }
    $min = [int]$Matches[1]
    $max = $min
    if ($Matches[2]) { $max = [int]$Matches[2] }
    $pattern = $Matches[3]
    if ($max -lt $min) { throw "bad -Count '$text' (the range runs backwards)" }
    try { [void](New-Object System.Text.RegularExpressions.Regex($pattern)) }
    catch { throw "bad -Count '$text' (not a regex)" }
    [pscustomobject]@{ Min = $min; Max = $max; Pattern = $pattern; Text = $text }
}

# "Button:Start" -> @{ Role; Name }.
function ConvertTo-Target([string]$text) {
    $parts = $text.Split([char[]]':', 2)
    if ($parts.Count -ne 2 -or -not $parts[0] -or -not $parts[1]) { throw "bad -Invoke '$text' (want Role:Name)" }
    [pscustomobject]@{ Role = $parts[0]; Name = $parts[1] }
}

# One line per rule the recorded events (objects with a name) do not meet; empty = all met.
function Find-Failures($events, [string[]]$rules, [bool]$onlyOnce) {
    $names = @($events | ForEach-Object { [string]$_.name } | Where-Object { $_ -ne '' })
    foreach ($r in $rules) {
        $rule = ConvertTo-CountRule $r
        $n = @($names | Where-Object { $_ -cmatch $rule.Pattern }).Count
        if ($n -lt $rule.Min -or $n -gt $rule.Max) { "count '$($rule.Text)' not met: $n event(s) match" }
    }
    if ($onlyOnce) {
        if ($names.Count -eq 0) { 'once not met: no named live-region event arrived (nothing was announced, or this desktop delivers no events)' }
        $seen = New-Object 'System.Collections.Generic.Dictionary[string,int]' ([StringComparer]::Ordinal)
        foreach ($name in $names) { $k = 0; [void]$seen.TryGetValue($name, [ref]$k); $seen[$name] = $k + 1 }
        foreach ($pair in $seen.GetEnumerator()) {
            if ($pair.Value -gt 1) { "once not met: '$($pair.Key)' was announced $($pair.Value) times" }
        }
    }
}

# Does the time asked hold every press, with a gap after the last for what it says?
function Test-Fits([int]$presses, [int]$gapMs, [int]$seconds) { ($presses + 1) * [long]$gapMs -le [long]$seconds * 1000 }

# quiet-launch's desktops are named ql-...: nothing here runs on any other (the user's is Default).
function Test-LabDesktop([string]$name) { $name -clike 'ql-*' }

# The subscription, through COM UI Automation. A COM interface is called by position: the methods
# before the ones used only hold their place, in uiautomationclient.h's order (IUIAutomation:
# ElementFromHandle 4th, AddAutomationEventHandler 30th, RemoveAutomationEventHandler 31st;
# IUIAutomationElement: GetCurrentPropertyValue 8th). Nothing here sets, invokes or focuses.
$EventSource = @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace FoxgloveLabEvents {
    [ComImport, Guid("ff48dba4-60ef-4201-aa87-54103eef594e")]
    class CUIAutomation { }

    [ComImport, Guid("d22108aa-8ac5-49a5-837b-37bbb3d7591e"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomationElement {
        void _SetFocus();
        void _GetRuntimeId();
        void _FindFirst();
        void _FindAll();
        void _FindFirstBuildCache();
        void _FindAllBuildCache();
        void _BuildUpdatedCache();
        [PreserveSig] int GetCurrentPropertyValue(int propertyId, [MarshalAs(UnmanagedType.Struct)] out object value);
    }

    [ComImport, Guid("146c3c17-f12e-4e22-8c27-f894b9b79c69"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IUIAutomationEventHandler {
        void HandleAutomationEvent(IUIAutomationElement sender, int eventId);
    }

    [ComImport, Guid("30cbe57d-d9d0-452a-ab13-7ac5ac4825ee"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IUIAutomation {
        void _CompareElements();
        void _CompareRuntimeIds();
        void _GetRootElement();
        [PreserveSig] int ElementFromHandle(IntPtr hwnd, out IUIAutomationElement element);
        void _ElementFromPoint();
        void _GetFocusedElement();
        void _GetRootElementBuildCache();
        void _ElementFromHandleBuildCache();
        void _ElementFromPointBuildCache();
        void _GetFocusedElementBuildCache();
        void _CreateTreeWalker();
        void _get_ControlViewWalker();
        void _get_ContentViewWalker();
        void _get_RawViewWalker();
        void _get_RawViewCondition();
        void _get_ControlViewCondition();
        void _get_ContentViewCondition();
        void _CreateCacheRequest();
        void _CreateTrueCondition();
        void _CreateFalseCondition();
        void _CreatePropertyCondition();
        void _CreatePropertyConditionEx();
        void _CreateAndCondition();
        void _CreateAndConditionFromArray();
        void _CreateAndConditionFromNativeArray();
        void _CreateOrCondition();
        void _CreateOrConditionFromArray();
        void _CreateOrConditionFromNativeArray();
        void _CreateNotCondition();
        [PreserveSig] int AddAutomationEventHandler(int eventId, IUIAutomationElement element, int scope, IntPtr cacheRequest, IUIAutomationEventHandler handler);
        [PreserveSig] int RemoveAutomationEventHandler(int eventId, IUIAutomationElement element, IUIAutomationEventHandler handler);
    }

    public class Record {
        public long atMs;
        public int controlType;
        public string name;
    }

    // Subscribes on a thread of its own (MTA, as UI Automation asks of an event client), holds the
    // subscription for `seconds`, then removes it. Records what arrives.
    public class Listener : IUIAutomationEventHandler {
        public const int LiveRegionChangedEvent = 20024;  // UIA_LiveRegionChangedEventId
        const int NameProperty = 30005, ControlTypeProperty = 30003;
        const int Subtree = 7;                             // TreeScope_Subtree
        const int GraceMs = 30000;                         // past `seconds`: the hard limit

        readonly object gate = new object();
        readonly List<Record> records = new List<Record>();
        readonly Stopwatch clock = new Stopwatch();
        readonly ManualResetEvent ready = new ManualResetEvent(false);
        readonly ManualResetEvent done = new ManualResetEvent(false);
        readonly ManualResetEvent never = new ManualResetEvent(false);
        Timer limit;
        string error;

        public string Error { get { return error; } }
        public long NowMs { get { return clock.ElapsedMilliseconds; } }

        // The hard limit, from now: ends the process if a call to a window never returns.
        public void Arm(int seconds) {
            int ms = seconds * 1000 + GraceMs;
            if (limit == null) limit = new Timer(delegate { Environment.Exit(4); }, null, ms, Timeout.Infinite);
            else limit.Change(ms, Timeout.Infinite);
        }

        // True once subscribed; false with Error when it failed or did not answer in `waitMs`.
        public bool Start(IntPtr hwnd, int seconds, int waitMs) {
            Arm(seconds);
            Thread t = new Thread(delegate() { Hold(hwnd, seconds); });
            t.IsBackground = true;
            t.SetApartmentState(ApartmentState.MTA);
            t.Start();
            if (!ready.WaitOne(waitMs)) { error = "the subscription did not answer"; return false; }
            return error == null;
        }

        void Hold(IntPtr hwnd, int seconds) {
            try {
                IUIAutomation uia = (IUIAutomation)new CUIAutomation();
                IUIAutomationElement window;
                int hr = uia.ElementFromHandle(hwnd, out window);
                if (hr < 0 || window == null) throw new InvalidOperationException("ElementFromHandle failed: 0x" + hr.ToString("X8"));
                hr = uia.AddAutomationEventHandler(LiveRegionChangedEvent, window, Subtree, IntPtr.Zero, this);
                if (hr < 0) throw new InvalidOperationException("AddAutomationEventHandler failed: 0x" + hr.ToString("X8"));
                clock.Start();
                ready.Set();
                never.WaitOne(seconds * 1000);   // the listening time: one wait, events arrive by themselves
                hr = uia.RemoveAutomationEventHandler(LiveRegionChangedEvent, window, this);
                if (hr < 0) error = "RemoveAutomationEventHandler failed: 0x" + hr.ToString("X8");
            } catch (Exception e) {
                error = e.Message;
            } finally {
                ready.Set();
                done.Set();
            }
        }

        // Waits `ms`, or less if the listening time ends first.
        public void Pause(int ms) { done.WaitOne(ms); }

        // Waits for the listening time to end; the hard limit covers a hang.
        public void Finish() { done.WaitOne(); limit.Dispose(); }

        public Record[] Records() { lock (gate) { return records.ToArray(); } }

        // Called by UI Automation, on its threads. It never throws back into it.
        public void HandleAutomationEvent(IUIAutomationElement sender, int eventId) {
            if (eventId != LiveRegionChangedEvent) return;
            Record r = new Record();
            r.atMs = clock.ElapsedMilliseconds;
            r.name = "";
            try {
                object v;
                if (sender.GetCurrentPropertyValue(NameProperty, out v) >= 0 && v is string) r.name = (string)v;
                if (sender.GetCurrentPropertyValue(ControlTypeProperty, out v) >= 0 && v is int) r.controlType = (int)v;
            } catch (Exception) { }   // a node already gone: an event with no name
            lock (gate) { records.Add(r); }
        }
    }

    public static class Desktop {
        [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
        [DllImport("user32.dll")] static extern IntPtr GetThreadDesktop(uint threadId);
        [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "GetUserObjectInformationW")]
        static extern bool GetUserObjectInformation(IntPtr h, int index, StringBuilder info, int bytes, out int needed);

        // The name of the desktop this thread runs on; "" when Windows will not say. Reads only.
        public static string Name() {
            StringBuilder b = new StringBuilder(256);
            int needed;
            return GetUserObjectInformation(GetThreadDesktop(GetCurrentThreadId()), 2, b, 512, out needed) ? b.ToString() : "";
        }
    }
}
'@

if ($SelfTest) {
    $fail = @()
    function Check($ok, $what) { if (-not $ok) { $script:fail += $what } }
    $r = ConvertTo-CountRule '1=^Scene started: '
    Check ($r.Min -eq 1 -and $r.Max -eq 1 -and $r.Pattern -ceq '^Scene started: ') 'an exact count parses'
    $r = ConvertTo-CountRule '0-2=a=b-{1,3}'
    Check ($r.Min -eq 0 -and $r.Max -eq 2 -and $r.Pattern -ceq 'a=b-{1,3}') 'a range parses and the regex keeps its = and braces'
    foreach ($bad in '', 'x', '=a', '1=', 'one=a', '2-1=a', '1=(', '-1=a') {
        $threw = $false
        try { ConvertTo-CountRule $bad | Out-Null } catch { $threw = $true }
        Check $threw "bad count '$bad' is refused"
    }
    $t = ConvertTo-Target 'Button:Start round 2: now'
    Check ($t.Role -ceq 'Button' -and $t.Name -ceq 'Start round 2: now') 'a target splits at the first colon only'
    foreach ($bad in 'Start', ':Start', 'Button:') {
        $threw = $false
        try { ConvertTo-Target $bad | Out-Null } catch { $threw = $true }
        Check $threw "bad target '$bad' is refused"
    }
    function Said([string[]]$names) { $names | ForEach-Object { [pscustomobject]@{ name = $_ } } }
    $good = @(Said @('', 'Scene started: Evening', '', 'Round 1 was fine.'))
    Check (@(Find-Failures $good @('1=^Scene started: ', '0=ends in \d+ min', '1-3=Round') $true).Count -eq 0) 'met counts and once pass; blank events do not count'
    Check (@(Find-Failures $good @('2=^Scene started', '0=Round', '1=scene started') $false).Count -eq 3) 'a short count, an unwanted event and a wrong case fail'
    $twice = @(Find-Failures (Said @('A', '', 'A', 'B')) @() $true)
    Check ($twice.Count -eq 1 -and $twice[0] -match "'A' was announced 2 times") 'a name announced twice fails once'
    Check (@(Find-Failures (Said @('a', 'A')) @() $true).Count -eq 0) 'names are compared by case'
    Check (@(Find-Failures (Said @('', '')) @() $true).Count -eq 1) 'only blank events is not an announcement'
    Check (@(Find-Failures @() @('0=x') $false).Count -eq 0) 'no events meet a count of none'
    Check (@(Find-Failures @() @() $true).Count -eq 1) 'no events fail once'
    Check ((Test-Fits 1 3000 15) -and (Test-Fits 4 3000 15) -and -not (Test-Fits 5 3000 15) -and (Test-Fits 0 3000 3)) 'the presses must fit the time'
    Check ((Test-LabDesktop 'ql-abc123') -and -not (Test-LabDesktop 'Default') -and -not (Test-LabDesktop 'default') -and -not (Test-LabDesktop '') -and -not (Test-LabDesktop 'Winlogon')) 'any desktop but a lab one is refused'
    $compiled = $false
    try { Add-Type -TypeDefinition $EventSource; $compiled = $true } catch { $script:fail += "the COM event listener does not compile: $_" }
    if ($compiled) {
        Check ([FoxgloveLabEvents.Listener]::LiveRegionChangedEvent -eq 20024) 'the event is UIA_LiveRegionChangedEventId'
        Check ([FoxgloveLabEvents.Desktop]::Name() -ne '') 'the desktop name reads'
        # The handler with no live node behind it: it records an unnamed event and never throws.
        $l = New-Object FoxgloveLabEvents.Listener
        $l.HandleAutomationEvent($null, 20024)
        $l.HandleAutomationEvent($null, 1)
        $got = @($l.Records())
        Check ($got.Count -eq 1 -and $got[0].name -ceq '') 'only live-region events are recorded, and a gone node has no name'
    }
    $self = Get-Content -LiteralPath $PSCommandPath -Raw
    # Called by position: how many methods each interface declares, and the last ones' order.
    $methods = { param($name) ([regex]::Matches(([regex]::Match($EventSource, "(?s)interface $name \{(.*?)\n    \}")).Groups[1].Value, '(?m)^\s+(void |\[PreserveSig\])')).Count }
    Check ((& $methods 'IUIAutomationElement') -eq 8 -and (& $methods 'IUIAutomationEventHandler') -eq 1 -and (& $methods 'IUIAutomation') -eq 31) 'the COM interfaces declare every method up to the last one called'
    $at = @('void _GetRootElement();', 'int ElementFromHandle(IntPtr', 'void _CreateNotCondition();', 'int AddAutomationEventHandler(', 'int RemoveAutomationEventHandler(') | ForEach-Object { $EventSource.IndexOf($_) }
    Check (($at -notcontains -1) -and (($at | Sort-Object) -join ',') -eq ($at -join ',')) 'the COM methods keep their places'
    $armed = $self.IndexOf('$listener.Arm(' + '$Seconds)')
    $asks = @(('Get-Cim' + 'Instance Win32_Process'), ('RootElement.' + 'FindAll(')) | ForEach-Object { $self.IndexOf($_) }
    Check ($armed -ge 0 -and @($asks | Where-Object { $_ -le $armed }).Count -eq 0) 'the hard limit is armed before the first call that can hang'
    foreach ($w in ('Start' + '-Process'), ('Invoke' + '-Item'), ('Invoke' + '-Expression'), ('Process]::' + 'Start'), ('Start' + '-Sleep')) {
        Check (-not $self.Contains($w)) "the script never uses $w"
    }
    if ($fail.Count) { $fail | ForEach-Object { Write-Host "FAIL: $_" }; exit 1 }
    Write-Host 'uia_events self-test: ok'
    exit 0
}

# ---- attach and listen -----------------------------------------------------------------------

function Stop-Refused([string]$why) { Write-Host $why; exit 3 }

if ($env:FOXGLOVE_APP_OK -ne '1') {
    Stop-Refused 'BLOCKED: this reads and presses a running Foxglove; On-call runs it with FOXGLOVE_APP_OK=1'
}
try {
    $targets = @($Invoke | ForEach-Object { ConvertTo-Target $_ })
    $Count | ForEach-Object { ConvertTo-CountRule $_ | Out-Null }
} catch { Stop-Refused "$($_.Exception.Message)" }
if (-not (Test-Fits $targets.Count $GapMs $Seconds)) {
    Stop-Refused "bad times: $($targets.Count) presses $GapMs ms apart do not fit in $Seconds s"
}
if ($ProcessId -le 0) { Stop-Refused "give -ProcessId of a running $ProcessName" }
Add-Type -TypeDefinition $EventSource
$listener = New-Object FoxgloveLabEvents.Listener
$listener.Arm($Seconds)   # before the first call that asks another process anything
$proc = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
if (-not $proc -or $proc.ProcessName -cne $ProcessName) {
    Stop-Refused "refused: process $ProcessId is not a running process named exactly '$ProcessName'"
}
if ($proc.SessionId -ne (Get-Process -Id $PID).SessionId) { Stop-Refused "refused: process $ProcessId runs in another Windows session" }
try {
    $owner = Invoke-CimMethod -InputObject (Get-CimInstance Win32_Process -Filter "ProcessId = $ProcessId") -MethodName GetOwner
    if ($owner.ReturnValue -eq 0 -and ($owner.User -cne $env:USERNAME -or $owner.Domain -cne $env:USERDOMAIN)) {
        Stop-Refused "refused: process $ProcessId belongs to another user"
    }
} catch { }
$desktop = [FoxgloveLabEvents.Desktop]::Name()
if (-not (Test-LabDesktop $desktop)) {
    Stop-Refused "refused: this runs on a hidden lab desktop only (this one is '$desktop'); use quiet-launch.ps1 -Desktop <name> -Run"
}
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes

$cond = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::ProcessIdProperty), $ProcessId
$hits = @([System.Windows.Automation.AutomationElement]::RootElement.FindAll([System.Windows.Automation.TreeScope]::Children, $cond) |
    Where-Object { $_.Current.Name -ceq $Title })
if ($hits.Count -ne 1) { Stop-Refused "$($hits.Count) windows of the process are named '$Title' (want exactly 1)" }
$window = $hits[0]

if (-not $listener.Start([IntPtr][int]$window.Current.NativeWindowHandle, $Seconds, 20000)) {
    Stop-Refused "not subscribed: $($listener.Error)"
}

# Presses one element through its UIA pattern: no mouse, no keys, no focus change.
function Push-Target($target) {
    $nameCond = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), $target.Name
    foreach ($e in @($window.FindAll([System.Windows.Automation.TreeScope]::Descendants, $nameCond))) {
        if (($e.Current.ControlType.ProgrammaticName -replace '^ControlType\.', '') -cne $target.Role) { continue }
        if (-not $e.Current.IsEnabled) { continue }
        $pat = $null
        if ($e.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pat)) { $pat.Invoke(); return $true }
        if ($e.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pat)) { $pat.Select(); return $true }
        if ($e.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$pat)) { $pat.Toggle(); return $true }
    }
    return $false
}

$pressed = @()
foreach ($target in $targets) {
    $listener.Pause($GapMs)
    $at = $listener.NowMs
    if (-not (Push-Target $target)) { Stop-Refused "no enabled $($target.Role) named '$($target.Name)' that can be pressed" }
    if ($listener.NowMs -ge $Seconds * 1000) { Stop-Refused "the listening time ended before '$($target.Name)' was pressed" }
    $pressed += [ordered]@{ target = "$($target.Role):$($target.Name)"; atMs = $at }
    Write-Host "pressed +$at ms $($target.Role) '$($target.Name)'"
}
$listener.Finish()
if ($listener.Error) { Stop-Refused "the subscription failed: $($listener.Error)" }

$events = @($listener.Records())
foreach ($e in $events) { Write-Host "event +$($e.atMs) ms '$($e.name)'" }
Write-Host "$($events.Count) live-region event(s) in $Seconds s"
if ($OutFile) {
    $out = [ordered]@{
        seconds = $Seconds; pressed = @($pressed)
        events = @($events | ForEach-Object { [ordered]@{ atMs = $_.atMs; controlType = $_.controlType; name = $_.name } })
    }
    [System.IO.File]::WriteAllText($OutFile, ($out | ConvertTo-Json -Depth 5), (New-Object System.Text.UTF8Encoding($false)))
}
$failures = @(Find-Failures $events $Count ([bool]$Once))
if ($failures.Count) {
    $failures | ForEach-Object { Write-Host "NOT MET: $_" }
    exit 2
}
exit 0
