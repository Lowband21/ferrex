# Provisions Ferrex's Windows test VM at its first sign-in (autounattend.xml), from the
# provisioning disc nix/windows/image builds, then shuts it down. Progress goes to COM1, which
# the image build reads. Each step keeps the VM quiet, so a test run measures the app alone.
$ErrorActionPreference = 'Stop'
$media = Split-Path -Parent $MyInvocation.MyCommand.Path

function Say([string]$text) {
    try {
        $port = New-Object System.IO.Ports.SerialPort 'COM1', 115200, 'None', 8, 'One'
        $port.Open()
        $port.WriteLine("FERREX-PROVISION $text")
        $port.Close()
    } catch { }
}

function Set-Value([string]$key, [string]$name, $value, [string]$type = 'DWord') {
    if (-not (Test-Path $key)) { New-Item -Path $key -Force | Out-Null }
    New-ItemProperty -Path $key -Name $name -Value $value -PropertyType $type -Force | Out-Null
}

try {
    Say "start $((Get-CimInstance Win32_OperatingSystem).Caption) $([Environment]::OSVersion.Version)"

    # Display: the VirtIO GPU display-only driver, so a run can set any resolution. Direct3D
    # then renders through WARP, Windows' software rasterizer.
    pnputil /add-driver "$media\drivers\viogpudo\*.inf" /install | Out-Null
    Say 'display driver'

    # Vulkan: the Khronos loader on PATH, as a GPU driver would install it, and Mesa's software
    # drivers (lavapipe, dozen) beside it. A run picks one with VK_DRIVER_FILES; without it there
    # is no Vulkan driver, as on a machine whose GPU has none.
    foreach ($dir in 'C:\ferrex\vulkan', 'C:\ferrex\mesa', 'C:\ferrex\agent', 'C:\ferrex\jobs', 'C:\ferrex\dumps') {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
    }
    Copy-Item "$media\vulkan\*" 'C:\ferrex\vulkan\' -Recurse -Force
    Copy-Item "$media\mesa\*" 'C:\ferrex\mesa\' -Recurse -Force
    $path = [Environment]::GetEnvironmentVariable('Path', 'Machine')
    [Environment]::SetEnvironmentVariable('Path', "$path;C:\ferrex\vulkan", 'Machine')
    Say 'vulkan'

    # Quiet: no updates, indexing, prefetching, telemetry, maintenance or notifications.
    Set-Value 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU' 'NoAutoUpdate' 1
    Set-Value 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection' 'AllowTelemetry' 0
    Set-Value 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Schedule\Maintenance' 'MaintenanceDisabled' 1
    Set-Value 'HKCU:\Software\Microsoft\Windows\CurrentVersion\PushNotifications' 'ToastEnabled' 0
    Set-Value 'HKCU:\Software\Policies\Microsoft\Windows\Explorer' 'DisableNotificationCenter' 1
    Set-Value 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\CloudContent' 'DisableWindowsConsumerFeatures' 1
    Set-Value 'HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager' 'SubscribedContentEnabled' 0
    foreach ($service in 'wuauserv', 'UsoSvc', 'WSearch', 'SysMain', 'DiagTrack', 'dmwappushservice', 'MapsBroker') {
        Stop-Service -Name $service -Force -ErrorAction SilentlyContinue
        Set-Service -Name $service -StartupType Disabled -ErrorAction SilentlyContinue
    }
    Get-ScheduledTask -TaskPath '\Microsoft\Windows\UpdateOrchestrator\' -ErrorAction SilentlyContinue |
        Disable-ScheduledTask -ErrorAction SilentlyContinue | Out-Null
    Add-MpPreference -ExclusionPath 'C:\ferrex' -ErrorAction SilentlyContinue
    Set-MpPreference -DisableRealtimeMonitoring $true -ErrorAction SilentlyContinue
    Say 'quiet'

    # A crash leaves a dump for the run to collect, and no dialog that waits for a click.
    Set-Value 'HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting' 'DontShowUI' 1
    Set-Value 'HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps' 'DumpFolder' 'C:\ferrex\dumps' 'ExpandString'
    Set-Value 'HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps' 'DumpType' 1
    Set-Value 'HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps' 'DumpCount' 4

    # The screen stays on and unlocked, with no animations and a plain background, so a
    # screenshot shows the app as it drew itself.
    powercfg /change monitor-timeout-ac 0
    powercfg /change standby-timeout-ac 0
    powercfg /change hibernate-timeout-ac 0
    Set-Value 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Personalization' 'NoLockScreen' 1
    Set-Value 'HKCU:\Control Panel\Desktop' 'ScreenSaveActive' '0' 'String'
    Set-Value 'HKCU:\Control Panel\Desktop\WindowMetrics' 'MinAnimate' '0' 'String'
    Set-Value 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize' 'EnableTransparency' 0
    Set-Value 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\VisualEffects' 'VisualFXSetting' 2
    Set-Value 'HKCU:\Control Panel\Desktop' 'Wallpaper' '' 'String'
    Set-Value 'HKCU:\Control Panel\Colors' 'Background' '32 32 32' 'String'
    Say 'desktop'

    # The job agent: starts at each sign-in, in this interactive session, elevated.
    Copy-Item "$media\agent.ps1" 'C:\ferrex\agent\agent.ps1' -Force
    $action = New-ScheduledTaskAction -Execute 'powershell.exe' `
        -Argument '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File C:\ferrex\agent\agent.ps1'
    $trigger = New-ScheduledTaskTrigger -AtLogOn -User 'ferrex'
    $principal = New-ScheduledTaskPrincipal -UserId 'ferrex' -LogonType Interactive -RunLevel Highest
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries `
        -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew
    Register-ScheduledTask -TaskName 'FerrexAgent' -Action $action -Trigger $trigger -Principal $principal `
        -Settings $settings -Force | Out-Null
    Say 'agent'

    Say 'done'
} catch {
    Say "failed $($_.Exception.Message)"
}
Stop-Computer -Force
