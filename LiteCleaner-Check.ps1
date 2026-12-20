$ErrorActionPreference = 'Continue'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$reportPath = Join-Path $root 'LiteCleaner-Check-Results.txt'
$shotPath = Join-Path $root 'LiteCleaner-GUI-Check.png'
$lines = New-Object System.Collections.Generic.List[string]
$pass = 0; $warn = 0; $fail = 0

function Log([string]$msg) {
    $lines.Add($msg)
    Write-Host $msg
}

function Status([string]$level, [string]$area, [string]$detail) {
    switch ($level) {
        'PASS' { $script:pass++ }
        'WARN' { $script:warn++ }
        'FAIL' { $script:fail++ }
    }
    Log ("[{0}] {1}: {2}" -f $level, $area, $detail)
}

Log "============================================================"
Log "LiteCleaner Automated Diagnostic Report"
Log ("Timestamp: {0}" -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'))
Log "============================================================"
Log ""

# 1. Environment
Log "--- 1. ENVIRONMENT ---"
$os = Get-CimInstance Win32_OperatingSystem -ErrorAction SilentlyContinue
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
Log ("OS: {0} (Build {1})" -f $os.Caption, $os.BuildNumber)
Log ("PowerShell: {0}" -f $PSVersionTable.PSVersion)
Log ("Elevated (Admin): {0}" -f $isAdmin)
if (Test-Path "C:\Windows\System32\winsqlite3.dll") { Status 'PASS' 'winsqlite3.dll' 'Found' } else { Status 'FAIL' 'winsqlite3.dll' 'Missing (Compact Databases unavailable)' }
if (Test-Path "C:\Windows\regedit.exe") { Status 'PASS' 'regedit.exe' 'Found' } else { Status 'WARN' 'regedit.exe' 'Missing' }
Log ""

# 2. Binaries & Installer
Log "--- 2. BINARIES & INSTALLER ---"
$distExe = Join-Path $root 'dist\LiteCleaner.exe'
$distSetup = Join-Path $root 'dist\setup.exe'
$installedExe = @("$env:ProgramFiles\LiteCleaner\LiteCleaner.exe", "$env:LOCALAPPDATA\Programs\LiteCleaner\LiteCleaner.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1

foreach ($item in @(@('dist\LiteCleaner.exe', $distExe), @('dist\setup.exe', $distSetup))) {
    if (Test-Path $item[1]) {
        $fi = Get-Item $item[1]
        Status 'PASS' $item[0] ("Found ({0:N0} bytes, {1})" -f $fi.Length, $fi.LastWriteTime)
        Log ("   Version: Product='{0}' Desc='{1}' FileVer='{2}'" -f $fi.VersionInfo.ProductName, $fi.VersionInfo.FileDescription, $fi.VersionInfo.FileVersion)
    } else {
        Status 'FAIL' $item[0] 'Missing'
    }
}
if ($installedExe) {
    $ifi = Get-Item $installedExe
    Status 'PASS' 'Installed Copy' ("{0} ({1:N0} bytes, {2})" -f $installedExe, $ifi.Length, $ifi.LastWriteTime)
    if (Test-Path $distExe) {
        $h1 = (Get-FileHash $distExe -Algorithm SHA256).Hash
        $h2 = (Get-FileHash $installedExe -Algorithm SHA256).Hash
        if ($h1 -eq $h2) { Status 'PASS' 'Version Match' 'Installed exe matches dist\LiteCleaner.exe' }
        else { Status 'WARN' 'Version Match' 'Installed exe DIFFERS from dist\LiteCleaner.exe (re-run dist\setup.exe!)' }
    }
} else {
    Status 'WARN' 'Installed Copy' 'Not installed in Program Files or LocalAppData\Programs'
}
Log ""

# 3. Config file
Log "--- 3. CONFIG FILE ---"
$cfgPath = Join-Path $env:APPDATA 'LiteCleaner\config.json'
if (Test-Path $cfgPath) {
    try {
        $cfg = Get-Content $cfgPath -Raw | ConvertFrom-Json
        Status 'PASS' 'config.json' ("Valid JSON (version={0}, theme={1}, show_sys={2}, show_store={3}, secure_del={4})" -f $cfg.config_version, $cfg.theme_mode, $cfg.show_system_components, $cfg.show_store_apps, $cfg.secure_delete)
        Log ("   Selected clean rules: {0} | Reg categories: {1} | Exclusions: {2} | Custom paths: {3} | Keep cookies: {4}" -f $cfg.clean_selected.Count, $cfg.registry_categories.Count, $cfg.registry_exclusions.Count, $cfg.custom_paths.Count, $cfg.cookies_to_keep.Count)
    } catch {
        Status 'FAIL' 'config.json' ("Invalid JSON: {0}" -f $_.Exception.Message)
    }
} else {
    Status 'WARN' 'config.json' 'Not created yet (first launch will initialize it)'
}
Log ""

# 4. Uninstall: Show system components / updates
Log "--- 4. UNINSTALL: SYSTEM COMPONENTS / UPDATES ---"
$normal = 0; $sysComp = 0; $noUninst = 0
$samplesSys = New-Object System.Collections.Generic.List[string]
$samplesNoUninst = New-Object System.Collections.Generic.List[string]
foreach ($p in @(
    'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'
)) {
    Get-ItemProperty $p -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -and $_.DisplayName.Trim() -ne '' } | ForEach-Object {
        $isSys = ($_.SystemComponent -eq 1) -or ($_.ParentKeyName) -or ($_.ReleaseType -match 'update|hotfix|service pack')
        $hasCmd = ($_.UninstallString -and $_.UninstallString.Trim() -ne '') -or ($_.QuietUninstallString -and $_.QuietUninstallString.Trim() -ne '')
        if ($isSys) {
            $sysComp++
            if ($samplesSys.Count -lt 5) { $samplesSys.Add("   - [SYS] $($_.DisplayName) (HasUninstall=$hasCmd)") }
        } elseif (-not $hasCmd) {
            $noUninst++
            if ($samplesNoUninst.Count -lt 5) { $samplesNoUninst.Add("   - [NO-CMD] $($_.DisplayName)") }
        } else {
            $normal++
        }
    }
}
if ($normal -gt 0) {
    Status 'PASS' 'Normal Programs' ("{0} standard uninstallable program(s)" -f $normal)
} else {
    Status 'FAIL' 'Normal Programs' '0 programs found!'
}
if (($sysComp + $noUninst) -gt 0) {
    Status 'PASS' 'System/Updates Toggle' ("{0} extra entries revealed when checked ({1} sys/update, {2} without uninstall cmd)" -f ($sysComp + $noUninst), $sysComp, $noUninst)
    $samplesSys | ForEach-Object { Log $_ }
    $samplesNoUninst | ForEach-Object { Log $_ }
} else {
    Status 'WARN' 'System/Updates Toggle' '0 hidden system/update entries found on this PC'
}
Log ""

# 5. Uninstall: Microsoft Store apps (exact query LiteCleaner runs!)
Log "--- 5. UNINSTALL: MICROSOFT STORE APPS (APPX) ---"
$sw = [System.Diagnostics.Stopwatch]::StartNew()
$appxOut = & powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "Get-AppxPackage | Where-Object { -not `$_.IsFramework -and `$_.NonRemovable -ne `$true -and `$_.SignatureKind -ne 'System' } | Select-Object Name, Publisher, Version, PackageFullName, InstallLocation | ConvertTo-Json -Compress" 2>&1
$appxExit = $LASTEXITCODE
$sw.Stop()
$appxStr = ($appxOut | Out-String).Trim()
Log ("Command exit code: {0} | Elapsed: {1} ms | Output length: {2} chars" -f $appxExit, $sw.ElapsedMilliseconds, $appxStr.Length)
if ($appxExit -ne 0) {
    Status 'FAIL' 'Microsoft Store Apps' ("Get-AppxPackage failed: {0}" -f $appxStr)
} elseif ([string]::IsNullOrWhiteSpace($appxStr)) {
    Status 'WARN' 'Microsoft Store Apps' 'Returned empty output (no removable non-system Store apps)'
} else {
    try {
        $parsed = $appxStr | ConvertFrom-Json
        $arr = if ($parsed -is [array]) { $parsed } else { @($parsed) }
        Status 'PASS' 'Microsoft Store Apps' ("Returned valid JSON with {0} removable Store app(s)" -f $arr.Count)
        $arr | Select-Object -First 8 | ForEach-Object {
            Log ("   - {0} | Ver={1} | Pub={2}" -f $_.Name, $_.Version, $_.Publisher)
        }
        $badPub = ($arr | Where-Object { $_.Publisher -match '^CN=' } | Measure-Object).Count
        if ($badPub -gt 0) {
            Status 'WARN' 'Store Publisher Formatting' ("{0} app(s) have raw 'CN=...' Publisher strings" -f $badPub)
        }
    } catch {
        Status 'FAIL' 'Microsoft Store Apps' ("JSON parse failed: {0} | Raw preview: {1}" -f $_.Exception.Message, $appxStr.Substring(0, [Math]::Min(200, $appxStr.Length)))
    }
}
Log ""

# 6. Custom Clean targets & app detection
Log "--- 6. CUSTOM CLEAN PATHS & APP DETECTION ---"
$probePaths = [ordered]@{
    'User %TEMP%'        = $env:TEMP
    'Windows\Temp'       = "$env:SystemRoot\Temp"
    'Downloads'          = "$env:USERPROFILE\Downloads"
    'Chrome'             = "$env:ProgramFiles\Google\Chrome\Application\chrome.exe"
    'Edge'               = "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe"
    'Firefox'            = "$env:ProgramFiles\Mozilla Firefox\firefox.exe"
    'Brave'              = "$env:ProgramFiles\BraveSoftware\Brave-Browser\Application\brave.exe"
    'Opera'              = "$env:LOCALAPPDATA\Programs\Opera\opera.exe"
    'Discord'            = "$env:LOCALAPPDATA\Discord\Update.exe"
    'Steam'              = "${env:ProgramFiles(x86)}\Steam\steam.exe"
    'VS Code'            = "$env:LOCALAPPDATA\Programs\Microsoft VS Code\Code.exe"
    'VLC'                = "$env:ProgramFiles\VideoLAN\VLC\vlc.exe"
    'OneDrive'           = "$env:LOCALAPPDATA\Microsoft\OneDrive\OneDrive.exe"
    'Telegram'           = "$env:APPDATA\Telegram Desktop\Telegram.exe"
    'qBittorrent'        = "$env:ProgramFiles\qBittorrent\qbittorrent.exe"
    'Zoom'               = "$env:APPDATA\Zoom\bin\Zoom.exe"
    '7-Zip'              = "$env:ProgramFiles\7-Zip\7zFM.exe"
    'AnyDesk'            = "${env:ProgramFiles(x86)}\AnyDesk\AnyDesk.exe"
    'NVIDIA'             = "$env:ProgramFiles\NVIDIA Corporation"
}
foreach ($k in $probePaths.Keys) {
    $exists = Test-Path $probePaths[$k]
    Log ("   {0,-16}: {1} ({2})" -f $k, $(if ($exists) { 'FOUND' } else { 'absent' }), $probePaths[$k])
}
Log ""

# 7. Registry Cleaner read access
Log "--- 7. REGISTRY CLEANER ACCESS ---"
$regChecks = @(
    'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\SharedDLLs',
    'HKCR:\',
    'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths',
    'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts',
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run',
    'HKCU:\Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache',
    'HKCU:\AppEvents\Schemes\Apps',
    'HKLM:\SYSTEM\CurrentControlSet\Services'
)
New-PSDrive -Name HKCR -PSProvider Registry -Root HKEY_CLASSES_ROOT -ErrorAction SilentlyContinue | Out-Null
foreach ($rk in $regChecks) {
    if (Test-Path $rk) { Status 'PASS' 'Registry Read' $rk }
    else { Status 'WARN' 'Registry Read' ("Inaccessible or missing: {0}" -f $rk) }
}
Log ""

# 8. Live GUI Smoke Test
Log "--- 8. LIVE GUI SMOKE TEST ---"
$targetExe = if ($installedExe) { $installedExe } else { $distExe }
if (Test-Path $targetExe) {
    $alreadyRunning = Get-Process -Name 'LiteCleaner' -ErrorAction SilentlyContinue
    $startedProc = $null
    try {
        if (-not $alreadyRunning) {
            $startedProc = Start-Process -FilePath $targetExe -PassThru
            Start-Sleep -Milliseconds 3500
            $proc = Get-Process -Id $startedProc.Id -ErrorAction SilentlyContinue
        } else {
            $proc = $alreadyRunning | Select-Object -First 1
            Log "   Note: LiteCleaner was already running; inspecting existing instance."
        }

        if (-not $proc) {
            Status 'FAIL' 'GUI Launch' 'Process exited immediately / crashed!'
        } else {
            $title = $proc.MainWindowTitle
            $resp = $proc.Responding
            $memMb = [math]::Round($proc.WorkingSet64 / 1MB, 1)
            Log ("   PID={0} | Title='{1}' | Responding={2} | RAM={3} MB" -f $proc.Id, $title, $resp, $memMb)
            if ($resp) { Status 'PASS' 'GUI Responsiveness' ("Alive & responding ({0} MB RAM)" -f $memMb) }
            else { Status 'FAIL' 'GUI Responsiveness' 'Window not responding!' }
            if ($title -like '*LiteCleaner*') { Status 'PASS' 'GUI Window Title' ("'{0}'" -f $title) }
            else { Status 'WARN' 'GUI Window Title' ("Unexpected title '{0}'" -f $title) }

            # Capture screenshot of the main window if possible
            try {
                Add-Type -AssemblyName System.Windows.Forms, System.Drawing
                Add-Type @"
using System;
using System.Runtime.InteropServices;
public class WinRect {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
}
"@ -ErrorAction SilentlyContinue
                $hwnd = $proc.MainWindowHandle
                if ($hwnd -ne [IntPtr]::Zero) {
                    [WinRect]::SetForegroundWindow($hwnd) | Out-Null
                    Start-Sleep -Milliseconds 400
                    $rc = New-Object WinRect+RECT
                    if ([WinRect]::GetWindowRect($hwnd, [ref]$rc)) {
                        $w = $rc.Right - $rc.Left
                        $h = $rc.Bottom - $rc.Top
                        if ($w -gt 100 -and $h -gt 100) {
                            $bmp = New-Object System.Drawing.Bitmap($w, $h)
                            $g = [System.Drawing.Graphics]::FromImage($bmp)
                            $g.CopyFromScreen($rc.Left, $rc.Top, 0, 0, $bmp.Size)
                            $bmp.Save($shotPath, [System.Drawing.Imaging.ImageFormat]::Png)
                            $g.Dispose(); $bmp.Dispose()
                            Status 'PASS' 'GUI Screenshot' ("Saved {0}x{1} to LiteCleaner-GUI-Check.png" -f $w, $h)
                        }
                    }
                } else {
                    Status 'WARN' 'GUI Screenshot' 'MainWindowHandle was zero'
                }
            } catch {
                Status 'WARN' 'GUI Screenshot' ("Skipped: {0}" -f $_.Exception.Message)
            }
        }
    } finally {
        if ($startedProc -and -not $startedProc.HasExited) {
            Stop-Process -Id $startedProc.Id -Force -ErrorAction SilentlyContinue
        }
    }
} else {
    Status 'FAIL' 'GUI Launch' 'No LiteCleaner.exe found to launch'
}
Log ""

# 9. Summary
Log "============================================================"
Log ("SUMMARY: {0} PASS | {1} WARN | {2} FAIL" -f $pass, $warn, $fail)
Log "============================================================"

$lines | Set-Content -Path $reportPath -Encoding UTF8
Write-Host ""
Write-Host ("Report saved to: {0}" -f $reportPath)
