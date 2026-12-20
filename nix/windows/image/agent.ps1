# Ferrex's job agent in the Windows test VM (nix/windows/image; scripts/qa/windows_vm.py).
# It starts at sign-in, in the interactive session and elevated, and serves one host over COM1:
# one JSON object per line in each direction. A job is job.ps1 on the disc the host inserts,
# copied to C:\ferrex\jobs\ID and dot-sourced here with the helpers below, so the programs it
# starts run on this desktop. The host takes the screenshots, of the screen as Windows composed it.
#
# Host -> agent: {"op":"hello","time":ISO} | {"op":"run","id","label"} | {"op":"ack","name"}
#                | {"op":"get","path"} | {"op":"abort"}
# Agent -> host: ready, hello, log, checkpoint, done, file, error events ({"event":...}).
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class FerrexWin32 {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct DEVMODE {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmDeviceName;
        public short dmSpecVersion, dmDriverVersion, dmSize, dmDriverExtra;
        public int dmFields, dmPositionX, dmPositionY, dmDisplayOrientation, dmDisplayFixedOutput;
        public short dmColor, dmDuplex, dmYResolution, dmTTOption, dmCollate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmFormName;
        public short dmLogPixels;
        public int dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency;
        public int dmICMMethod, dmICMIntent, dmMediaType, dmDitherType, dmReserved1, dmReserved2;
        public int dmPanningWidth, dmPanningHeight;
    }

    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out RECT rect);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr window, out RECT rect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr window, ref POINT point);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int index);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr context);
    [DllImport("kernel32.dll")] public static extern uint SetErrorMode(uint mode);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr window, int attribute, out RECT rect, int size);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern bool EnumDisplaySettings(string device, int mode, ref DEVMODE devMode);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int ChangeDisplaySettings(ref DEVMODE devMode, int flags);

    // Window, DWM frame and client rectangles in screen pixels: left, top, right, bottom each.
    public static int[] Rects(IntPtr window) {
        RECT outer, frame, client;
        GetWindowRect(window, out outer);
        if (DwmGetWindowAttribute(window, 9, out frame, Marshal.SizeOf(typeof(RECT))) != 0) frame = outer;
        GetClientRect(window, out client);
        POINT origin = new POINT();
        ClientToScreen(window, ref origin);
        return new int[] { outer.Left, outer.Top, outer.Right, outer.Bottom, frame.Left, frame.Top, frame.Right,
                           frame.Bottom, origin.X, origin.Y, origin.X + client.Right, origin.Y + client.Bottom };
    }

    public static int SetResolution(int width, int height) {
        DEVMODE mode = new DEVMODE();
        mode.dmSize = (short)Marshal.SizeOf(typeof(DEVMODE));
        if (!EnumDisplaySettings(null, -1, ref mode)) return -100;
        mode.dmPelsWidth = width;
        mode.dmPelsHeight = height;
        mode.dmFields = 0x80000 | 0x100000;
        return ChangeDisplaySettings(ref mode, 0);
    }
}
'@

# Physical pixels everywhere, whatever the display scale.
[FerrexWin32]::SetProcessDpiAwarenessContext([IntPtr]::new(-4)) | Out-Null
# No dialog for a DLL that will not load or a fault: the programs a job starts inherit this, so
# a broken start ends the program instead of waiting for a click nobody gives.
[FerrexWin32]::SetErrorMode(0x8003) | Out-Null

$script:Port = $null
while (-not $script:Port) {
    try {
        $port = New-Object System.IO.Ports.SerialPort 'COM1', 115200, 'None', 8, 'One'
        $port.Encoding = [System.Text.Encoding]::UTF8
        $port.NewLine = "`n"
        $port.ReadTimeout = -1
        $port.WriteTimeout = 30000
        $port.Open()
        $script:Port = $port
    } catch {
        Start-Sleep -Seconds 2
    }
}

function Send($object) { $script:Port.WriteLine(($object | ConvertTo-Json -Compress -Depth 6)) }

function Receive {
    while ($true) {
        $line = $script:Port.ReadLine().Trim()
        if (-not $line) { continue }
        try { return $line | ConvertFrom-Json } catch { Send @{ event = 'error'; error = "not JSON: $line" } }
    }
}

function Get-Screen {
    @{ width = [FerrexWin32]::GetSystemMetrics(0); height = [FerrexWin32]::GetSystemMetrics(1) }
}

# --- Helpers for job scripts -------------------------------------------------------------

function Log([string]$text) { Send @{ event = 'log'; text = $text } }

function Save-Text([string]$name, [string]$text) {
    Set-Content -LiteralPath (Join-Path $Out $name) -Value $text -Encoding UTF8
}

function Get-WindowInfo($process) {
    $process.Refresh()
    $handle = $process.MainWindowHandle
    if ($process.HasExited -or $handle -eq [IntPtr]::Zero) {
        return @{ alive = -not $process.HasExited; window = $null }
    }
    $rects = [FerrexWin32]::Rects($handle)
    @{
        alive = $true
        title = $process.MainWindowTitle
        window = @($rects[0..3]); frame = @($rects[4..7]); client = @($rects[8..11])
        dpi = [FerrexWin32]::GetDpiForWindow($handle)
        foreground = ([FerrexWin32]::GetForegroundWindow() -eq $handle)
        minimized = [FerrexWin32]::IsIconic($handle)
    }
}

# Ask the host to look now: it takes a screenshot (cropped to `process`'s window when given),
# may send input, and answers with an ack before the job goes on.
function Checkpoint([string]$name, $process = $null) {
    $window = if ($process) { Get-WindowInfo $process } else { $null }
    Send @{ event = 'checkpoint'; name = $name; window = $window; screen = (Get-Screen) }
    while ($true) {
        $message = Receive
        if ($message.op -eq 'ack' -and $message.name -eq $name) { return $message }
        if ($message.op -eq 'abort') { throw 'the host stopped the job' }
    }
}

function Quote([string]$argument) {
    if ($argument -notmatch '[\s"]') { return $argument }
    '"' + ($argument -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
}

# Start `file` with `arguments` and extra environment variables; its output goes to NAME.*.log.
function Start-Program([string]$name, [string]$file, [string[]]$arguments = @(), [hashtable]$environment = @{}) {
    $saved = @{}
    foreach ($key in $environment.Keys) {
        $saved[$key] = [Environment]::GetEnvironmentVariable($key)
        [Environment]::SetEnvironmentVariable($key, [string]$environment[$key])
    }
    try {
        $options = @{
            FilePath = $file; WorkingDirectory = (Split-Path -Parent $file); PassThru = $true
            RedirectStandardOutput = (Join-Path $Out "$name.stdout.log")
            RedirectStandardError = (Join-Path $Out "$name.stderr.log")
        }
        if ($arguments.Count) { $options.ArgumentList = ($arguments | ForEach-Object { Quote $_ }) -join ' ' }
        $process = Start-Process @options
        $null = $process.Handle   # keeps the exit code readable after exit
    } finally {
        foreach ($key in $saved.Keys) { [Environment]::SetEnvironmentVariable($key, $saved[$key]) }
    }
    Log "started $name, pid $($process.Id)"
    return $process
}

function Wait-MainWindow($process, [int]$seconds = 60) {
    $deadline = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $deadline) {
        if ($process.HasExited) { throw "$($process.ProcessName) exited ($($process.ExitCode)) before it showed a window" }
        $process.Refresh()
        if ($process.MainWindowHandle -ne [IntPtr]::Zero) {
            [FerrexWin32]::SetForegroundWindow($process.MainWindowHandle) | Out-Null
            return $process.MainWindowHandle
        }
        Start-Sleep -Milliseconds 250
    }
    throw "$($process.ProcessName) showed no window within $seconds s"
}

function Stop-Program($process, [int]$seconds = 10) {
    if (-not $process.HasExited) {
        $null = $process.CloseMainWindow()
        if (-not $process.WaitForExit($seconds * 1000)) {
            $process.Kill()
            $null = $process.WaitForExit(5000)
        }
    }
    Log "$($process.ProcessName) ended with $($process.ExitCode)"
    return $process.ExitCode
}

function Set-Resolution([int]$width, [int]$height) {
    $result = [FerrexWin32]::SetResolution($width, $height)
    if ($result -ne 0) { throw "ChangeDisplaySettings($width x $height) returned $result" }
}

# --- Requests from the host --------------------------------------------------------------

function Invoke-HostJob($message) {
    $deadline = (Get-Date).AddSeconds(60)
    $volume = $null
    while (-not $volume -and (Get-Date) -lt $deadline) {
        $volume = Get-Volume -ErrorAction SilentlyContinue |
            Where-Object { $_.FileSystemLabel -eq $message.label -and $_.DriveLetter } | Select-Object -First 1
        if (-not $volume) { Start-Sleep -Milliseconds 300 }
    }
    if (-not $volume) { throw "no disc labelled $($message.label) appeared" }
    $script:Job = "C:\ferrex\jobs\$($message.id)"
    $script:Out = "$script:Job\out"
    New-Item -ItemType Directory -Force -Path $script:Out | Out-Null
    Copy-Item "$($volume.DriveLetter):\*" $script:Job -Recurse -Force
    Log "job $($message.id) copied from $($volume.DriveLetter):"
    $ok, $failure = $true, $null
    try {
        . (Join-Path $script:Job 'job.ps1')
    } catch {
        $ok, $failure = $false, "$($_.Exception.Message) $($_.InvocationInfo.PositionMessage)"
    }
    Get-ChildItem 'C:\ferrex\dumps' -Filter '*.dmp' -ErrorAction SilentlyContinue |
        Move-Item -Destination $script:Out -ErrorAction SilentlyContinue
    $files = @(Get-ChildItem $script:Out -File -Recurse | ForEach-Object {
        @{ path = $_.FullName.Substring($script:Out.Length + 1); size = $_.Length }
    })
    Send @{ event = 'done'; id = $message.id; ok = $ok; error = $failure; out = $script:Out; files = $files }
}

function Send-File([string]$path) {
    $bytes = [System.IO.File]::ReadAllBytes($path)
    $size = 3072
    $count = [Math]::Max(1, [int][Math]::Ceiling($bytes.Length / $size))
    for ($index = 0; $index -lt $count; $index++) {
        $length = [Math]::Max(0, [Math]::Min($size, $bytes.Length - $index * $size))
        Send @{ event = 'file'; path = $path; seq = $index; last = ($index -eq $count - 1)
                data = [Convert]::ToBase64String($bytes, $index * $size, $length) }
    }
}

# Before saying ready, let sign-in finish: the desktop is up and the processor quiet for 30 s.
$deadline = (Get-Date).AddMinutes(10)
while (-not (Get-Process explorer -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) { Start-Sleep 1 }
$quiet = 0
while ($quiet -lt 15 -and (Get-Date) -lt $deadline) {
    $load = (Get-CimInstance Win32_Processor | Measure-Object LoadPercentage -Average).Average
    if ($load -lt 10) { $quiet++ } else { $quiet = 0 }
    Start-Sleep -Seconds 2
}
$os = Get-CimInstance Win32_OperatingSystem
Send @{ event = 'ready'; os = $os.Caption; build = $os.BuildNumber; screen = (Get-Screen) }

while ($true) {
    $message = Receive
    try {
        switch ($message.op) {
            'hello' {
                if ($message.time) { Set-Date -Date ([DateTime]::Parse($message.time).ToLocalTime()) | Out-Null }
                $adapters = @(Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name })
                Send @{ event = 'hello'; os = $os.Caption; build = $os.BuildNumber; screen = (Get-Screen); adapters = $adapters }
            }
            'run' { Invoke-HostJob $message }
            'get' { Send-File $message.path }
            'ack' { }
            default { Send @{ event = 'error'; error = "unknown op $($message.op)" } }
        }
    } catch {
        Send @{ event = 'error'; error = $_.Exception.Message }
    }
}
