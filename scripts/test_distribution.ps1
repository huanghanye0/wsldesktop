[CmdletBinding()]
param(
    [string]$ArtifactsDirectory,
    [string]$Version,
    [switch]$TestDataPurge,
    [switch]$KeepSandbox
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repositoryRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrEmpty($ArtifactsDirectory)) { $ArtifactsDirectory = Join-Path $repositoryRoot 'dist' }
$artifacts = (Resolve-Path -LiteralPath $ArtifactsDirectory).Path
if ([string]::IsNullOrEmpty($Version)) { $Version = (& python (Join-Path $PSScriptRoot 'package_release.py') --print-version).Trim() }
$installer = Join-Path $artifacts ('WSLDesktop-' + $Version + '-x64-setup.exe')
$portable = Join-Path $artifacts ('WSLDesktop-' + $Version + '-x64-portable.zip')
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{C1AA5232-0C1D-556A-85CF-81CA0BCE49F9}_is1'
$standardData = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'WSLDesktop'
$temporaryRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\')
$sandbox = Join-Path $temporaryRoot ('wsldesktop-packaging-' + [Guid]::NewGuid().ToString('N'))
$nonce = [Guid]::NewGuid().ToString('N')
$appDirectory = Join-Path $sandbox 'app'
$portableDirectory = Join-Path $sandbox 'portable'
$runtimePid = $null
$helperProcess = $null
$createdStandardData = $false
$sandboxSucceeded = $false
$foreignRun = '"C:\Other\WSLDesktop\wsldesktop.exe" --autostart'
$environmentNames = @('WSLDESKTOP_PACKAGING_SANDBOX','WSLDESKTOP_PACKAGING_ROOT','WSLDESKTOP_PACKAGING_MODE','WSLDESKTOP_PACKAGING_EXECUTABLE','WSLDESKTOP_DATA_DIR')
$originalEnvironment = @{}
foreach ($name in $environmentNames) { $originalEnvironment[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }

if (-not ('WSLDesktopPackagingProbe' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.IO.Pipes;
using System.Diagnostics;
using System.Security.Principal;
using System.Runtime.InteropServices;
public static class WSLDesktopPackagingProbe {
    [DllImport("kernel32.dll", SetLastError=true)]
    private static extern bool GetNamedPipeServerProcessId(IntPtr pipe, out uint pid);
    public static uint PrimaryPid() {
        var name = "WSLDesktop.SingleInstance.v1." + Process.GetCurrentProcess().SessionId + "." + WindowsIdentity.GetCurrent().User.Value;
        try {
            using (var client = new NamedPipeClientStream(".", name, PipeDirection.InOut)) {
                client.Connect(150);
                uint pid;
                if (!GetNamedPipeServerProcessId(client.SafePipeHandle.DangerousGetHandle(), out pid))
                    throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
                return pid;
            }
        } catch (TimeoutException) { return 0; }
          catch (IOException) { return 0; }
    }
}
'@
}

function Read-RunCommand {
    if (-not (Test-Path -LiteralPath $runKey)) { return $null }
    $key = Get-Item -LiteralPath $runKey
    return $key.GetValue('WSLDesktop', $null)
}

function Invoke-Program([string]$Executable, [string[]]$Arguments) {
    $quoted = foreach ($argument in $Arguments) {
        if ($argument.Contains('"') -or $argument.Contains("`n")) { throw 'Unsafe native argument.' }
        '"' + $argument + '"'
    }
    $process = Start-Process -FilePath $Executable -ArgumentList ($quoted -join ' ') -WindowStyle Hidden -Wait -PassThru
    return $process.ExitCode
}

function Assert-Condition([bool]$Condition, [string]$Message) { if (-not $Condition) { throw $Message } }

function Host-Fingerprints {
    $result = @{}
    foreach ($path in @((Join-Path $env:USERPROFILE '.wslconfig'), (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'wslc\settings.yaml'), (Join-Path $standardData 'settings.json'), (Join-Path $standardData 'window-state.json'), (Join-Path $standardData 'tasks-history.json'))) {
        $result[$path] = if (Test-Path -LiteralPath $path -PathType Leaf) { (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash } else { $null }
    }
    return $result
}

function Start-Helper([string]$Mode, [string]$Executable = '') {
    foreach ($file in @('ready.pid','stop','shutdown.outcome','app.exit','app.stderr')) {
        $path = Join-Path $sandbox $file
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Force }
    }
    $env:WSLDESKTOP_PACKAGING_SANDBOX = '1'
    $env:WSLDESKTOP_PACKAGING_ROOT = $sandbox
    $env:WSLDESKTOP_PACKAGING_MODE = $Mode
    $env:WSLDESKTOP_PACKAGING_EXECUTABLE = $Executable
    Remove-Item Env:WSLDESKTOP_DATA_DIR -ErrorAction SilentlyContinue
    $script:helperProcess = Start-Process -FilePath $helperExecutable -ArgumentList @('--exact','packaging_host','--ignored','--nocapture') -WindowStyle Hidden -PassThru -RedirectStandardOutput (Join-Path $sandbox 'helper.stdout') -RedirectStandardError (Join-Path $sandbox 'helper.stderr')
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while (-not (Test-Path -LiteralPath (Join-Path $sandbox 'ready.pid'))) {
        $script:helperProcess.Refresh()
        if ($script:helperProcess.HasExited) { throw ('Packaging helper failed: ' + (Get-Content -LiteralPath (Join-Path $sandbox 'helper.stderr') -Raw)) }
        Assert-Condition ([DateTime]::UtcNow -lt $deadline) 'Packaging helper did not become ready.'
        Start-Sleep -Milliseconds 50
    }
    return [uint32](Get-Content -LiteralPath (Join-Path $sandbox 'ready.pid') -Raw)
}

function Stop-Helper {
    if ($null -eq $script:helperProcess) { return }
    [IO.File]::WriteAllText((Join-Path $sandbox 'stop'), 'stop')
    Assert-Condition ($script:helperProcess.WaitForExit(10000)) 'Packaging helper did not exit after its stop signal.'
    $script:helperProcess = $null
}

function Wait-Primary([uint32]$ExpectedPid) {
    $deadline = [DateTime]::UtcNow.AddSeconds(20)
    do {
        $process = Get-Process -Id $ExpectedPid -ErrorAction SilentlyContinue
        if ($null -eq $process) {
            $details = @()
            $exitPath = Join-Path $sandbox 'app.exit'
            if (Test-Path -LiteralPath $exitPath -PathType Leaf) {
                $details += ('exit=' + (Get-Content -LiteralPath $exitPath -Raw).Trim())
            }
            $stderrPath = Join-Path $sandbox 'app.stderr'
            if (Test-Path -LiteralPath $stderrPath -PathType Leaf) {
                $stderrText = (Get-Content -LiteralPath $stderrPath -Raw)
                if (-not [string]::IsNullOrWhiteSpace($stderrText)) {
                    $details += ('stderr=' + $stderrText.Trim())
                }
            }
            $suffix = if ($details.Count -gt 0) { ' (' + ($details -join '; ') + ')' } else { '' }
            throw ('The isolated application exited before binding IPC.' + $suffix)
        }
        if ([WSLDesktopPackagingProbe]::PrimaryPid() -eq $ExpectedPid) { return }
        Assert-Condition ([DateTime]::UtcNow -lt $deadline) 'The isolated application did not bind IPC.'
        Start-Sleep -Milliseconds 100
    } while ($true)
}

function Assert-IsolatedExited([uint32]$ExpectedPid) {
    $process = Get-Process -Id $ExpectedPid -ErrorAction SilentlyContinue
    if ($null -ne $process) { Assert-Condition ($process.WaitForExit(10000)) 'Isolated primary remained running after shutdown negotiation.' }
}

function Assert-ShutdownOutcome([int]$ExpectedCode) {
    $path = Join-Path $sandbox 'shutdown.outcome'
    Assert-Condition (Test-Path -LiteralPath $path -PathType Leaf) 'The installer did not reach the isolated shutdown IPC handler.'
    Assert-Condition ([IO.File]::ReadAllText($path) -eq $ExpectedCode.ToString()) 'The installer did not negotiate the expected typed shutdown outcome.'
}

function Shutdown-Isolated([string]$Executable, [uint32]$ExpectedPid) {
    Assert-Condition ([WSLDesktopPackagingProbe]::PrimaryPid() -eq $ExpectedPid) 'Refusing to shut down an unexpected primary instance.'
    Assert-Condition ((Invoke-Program $Executable @('--shutdown-running')) -eq 0) 'Idle shutdown negotiation failed.'
    Assert-IsolatedExited $ExpectedPid
}

$existingLease = $null
$existingInstance = [Threading.Mutex]::TryOpenExisting('Local\WSLDesktop.SingleInstance.v1', [ref]$existingLease)
if ($null -ne $existingLease) { $existingLease.Dispose() }
Assert-Condition (-not $existingInstance) 'Close the existing WSLDesktop instance before running the isolated sandbox.'
Assert-Condition (-not (Test-Path -LiteralPath $uninstallKey)) 'An existing WSLDesktop installation must not be replaced by the sandbox.'
$originalRun = Read-RunCommand
if ($null -ne $originalRun) { throw 'The sandbox requires an unused WSLDesktop Run value so startup reconciliation cannot alter user settings.' }
if ($TestDataPurge) { Assert-Condition (-not (Test-Path -LiteralPath $standardData)) 'The purge sandbox requires an unused standard data directory.' }
$beforeHost = Host-Fingerprints

Push-Location -LiteralPath $repositoryRoot
try {
    New-Item -ItemType Directory -Path $sandbox -Force | Out-Null
    [IO.File]::WriteAllText((Join-Path $sandbox '.owned'), $nonce)
    $compiled = & cargo test -p wsldesktop-adapters --test packaging_host --no-run --locked --message-format=json
    if ($LASTEXITCODE -ne 0) { throw 'Could not compile the packaging helper.' }
    $helperExecutable = $null
    foreach ($line in $compiled) {
        $record = $line | ConvertFrom-Json
        if ($record.reason -eq 'compiler-artifact' -and $record.target.name -eq 'packaging_host') { $helperExecutable = $record.executable }
    }
    Assert-Condition (-not [string]::IsNullOrEmpty($helperExecutable)) 'The packaging helper executable was not produced.'
    $groupArgument = '/GROUP=WSLDesktop Contract ' + $nonce
    $installArguments = @('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/SP-',('/DIR=' + $appDirectory),$groupArgument,'/CURRENTUSER')
    $blockerPid = Start-Helper 'noninterruptible'
    Wait-Primary $blockerPid
    Assert-Condition ((Invoke-Program $installer $installArguments) -ne 0) 'A noninterruptible task must block installation.'
    Assert-ShutdownOutcome 2
    Assert-Condition (-not (Test-Path -LiteralPath (Join-Path $appDirectory 'wsldesktop.exe'))) 'Blocked installation wrote the application binary.'
    Stop-Helper
    $idlePid = Start-Helper 'completed'
    Wait-Primary $idlePid
    Assert-Condition ([WSLDesktopPackagingProbe]::PrimaryPid() -eq $idlePid) 'Refusing to install with an unexpected primary instance.'
    Assert-Condition ((Invoke-Program $installer $installArguments) -eq 0) 'Silent per-user installation did not shut down its idle primary.'
    Assert-ShutdownOutcome 0
    Assert-IsolatedExited $idlePid
    Stop-Helper
    $installed = Join-Path $appDirectory 'wsldesktop.exe'
    Assert-Condition (Test-Path -LiteralPath $installed) 'Installed application binary is missing.'
    Assert-Condition (-not (Test-Path -LiteralPath (Join-Path $appDirectory 'portable.flag'))) 'The installer created a portable marker.'
    Assert-Condition (Test-Path -LiteralPath $uninstallKey) 'The installation was not registered.'
    New-Item -ItemType Directory -Path (Join-Path $sandbox 'data') -Force | Out-Null
    [IO.File]::WriteAllText((Join-Path $sandbox 'data\settings.json'), '{"schema_version":1,"update_check_enabled":false,"autostart_start_minimized":true}')
    $runtimePid = Start-Helper 'launch-standard' $installed
    Wait-Primary $runtimePid
    Assert-Condition ([WSLDesktopPackagingProbe]::PrimaryPid() -eq $runtimePid) 'Refusing to upgrade with an unexpected primary instance.'
    $upgradeLog = Join-Path $sandbox 'upgrade.log'
    $upgradeExit = Invoke-Program $installer ($installArguments + ('/LOG=' + $upgradeLog))
    if ($upgradeExit -ne 0) {
        $details = @("installerExit=$upgradeExit")
        $stillAlive = $null -ne (Get-Process -Id $runtimePid -ErrorAction SilentlyContinue)
        $details += "appAlive=$stillAlive"
        $exitPath = Join-Path $sandbox 'app.exit'
        if (Test-Path -LiteralPath $exitPath -PathType Leaf) { $details += ('appExit=' + (Get-Content -LiteralPath $exitPath -Raw).Trim()) }
        $stderrPath = Join-Path $sandbox 'app.stderr'
        if (Test-Path -LiteralPath $stderrPath -PathType Leaf) {
            $stderrText = Get-Content -LiteralPath $stderrPath -Raw
            if (-not [string]::IsNullOrWhiteSpace($stderrText)) { $details += ('appStderr=' + $stderrText.Trim()) }
        }
        $logFiles = Get-ChildItem -LiteralPath (Join-Path $sandbox 'data\logs') -Filter '*.log' -ErrorAction SilentlyContinue
        foreach ($lf in $logFiles) {
            $details += ('log[' + $lf.Name + ']=' + ((Get-Content -LiteralPath $lf.FullName -Tail 20) -join ' | '))
        }
        if (Test-Path -LiteralPath $upgradeLog -PathType Leaf) {
            $details += ('innoLog=' + ((Get-Content -LiteralPath $upgradeLog -Tail 25) -join ' | '))
        }
        throw ('An idle running application must permit a negotiated upgrade. (' + ($details -join '; ') + ')')
    }
    Assert-IsolatedExited $runtimePid
    $runtimePid = $null
    Stop-Helper
    $binaryHash = (Get-FileHash -LiteralPath $installed).Hash
    $blockerPid = Start-Helper 'dirty-draft'
    Wait-Primary $blockerPid
    Assert-Condition ((Invoke-Program $installer $installArguments) -ne 0) 'A dirty draft must block an upgrade.'
    Assert-ShutdownOutcome 3
    Assert-Condition ((Get-FileHash -LiteralPath $installed).Hash -eq $binaryHash) 'Blocked upgrade changed the installed binary.'
    $uninstaller = Join-Path $appDirectory 'unins000.exe'
    Remove-Item -LiteralPath (Join-Path $sandbox 'shutdown.outcome')
    Assert-Condition ((Invoke-Program $uninstaller @('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART')) -ne 0) 'A dirty draft must block uninstall.'
    Assert-ShutdownOutcome 3
    Assert-Condition (Test-Path -LiteralPath $installed) 'Blocked uninstall removed the application.'
    Stop-Helper
    New-Item -ItemType Directory -Path (Join-Path $sandbox 'workloads') -Force | Out-Null
    [IO.File]::WriteAllText((Join-Path $sandbox 'workloads\user.vhdx'), 'preserve workload data')
    New-Item -Path $runKey -Force | Out-Null
    New-ItemProperty -LiteralPath $runKey -Name WSLDesktop -Value $foreignRun -PropertyType String -Force | Out-Null
    Assert-Condition ((Invoke-Program $uninstaller @('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART')) -eq 0) 'Silent uninstall failed.'
    Assert-Condition (-not (Test-Path -LiteralPath $installed)) 'Uninstall left the application binary.'
    Assert-Condition (-not (Test-Path -LiteralPath $uninstallKey)) 'Uninstall registration remained.'
    Assert-Condition ((Read-RunCommand) -eq $foreignRun) 'Uninstall removed another installation startup entry.'
    Remove-ItemProperty -LiteralPath $runKey -Name WSLDesktop
    Assert-Condition ((Invoke-Program $installer $installArguments) -eq 0) 'Reinstallation failed.'
    New-ItemProperty -LiteralPath $runKey -Name WSLDesktop -Value ('"' + $installed + '" --autostart') -PropertyType String -Force | Out-Null
    if ($TestDataPurge) {
        New-Item -ItemType Directory -Path $standardData -Force | Out-Null
        [IO.File]::WriteAllText((Join-Path $standardData '.owned'), $nonce)
        [IO.File]::WriteAllText((Join-Path $standardData 'settings.json'), '{"schema_version":1}')
        [IO.File]::WriteAllText((Join-Path $standardData 'user.vhdx'), 'preserve workload data')
        $createdStandardData = $true
    }
    $uninstallArguments = @('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART')
    if ($TestDataPurge) { $uninstallArguments += '/PURGEDATA' }
    Assert-Condition ((Invoke-Program $uninstaller $uninstallArguments) -eq 0) 'Owned startup-entry uninstall failed.'
    Assert-Condition ($null -eq (Read-RunCommand)) 'Uninstall left its own startup entry.'
    Assert-Condition ([IO.File]::ReadAllText((Join-Path $sandbox 'workloads\user.vhdx')) -eq 'preserve workload data') 'Uninstall touched workload data.'
    if ($TestDataPurge) {
        Assert-Condition (-not (Test-Path -LiteralPath (Join-Path $standardData 'settings.json'))) 'Explicit purge kept owned settings.'
        Assert-Condition ([IO.File]::ReadAllText((Join-Path $standardData 'user.vhdx')) -eq 'preserve workload data') 'Explicit purge touched a workload file.'
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead($portable)
    try { Assert-Condition ((($archive.Entries.FullName | Sort-Object) -join ',') -eq 'LICENSE,portable.flag,wsldesktop.exe') 'Portable package contains unexpected entries.' } finally { $archive.Dispose() }
    Expand-Archive -LiteralPath $portable -DestinationPath $portableDirectory
    New-Item -ItemType Directory -Path (Join-Path $portableDirectory 'data') -Force | Out-Null
    [IO.File]::WriteAllText((Join-Path $portableDirectory 'data\settings.json'), '{"schema_version":1,"update_check_enabled":false,"autostart_start_minimized":true}')
    $portableExe = Join-Path $portableDirectory 'wsldesktop.exe'
    $runtimePid = Start-Helper 'launch-portable' $portableExe
    Wait-Primary $runtimePid
    Shutdown-Isolated $portableExe $runtimePid
    $runtimePid = $null
    Stop-Helper
    Assert-Condition (Test-Path -LiteralPath (Join-Path $portableDirectory 'data\tasks-history.json')) 'Portable runtime did not use its own data directory.'
    $afterHost = Host-Fingerprints
    foreach ($path in $beforeHost.Keys) { Assert-Condition ($beforeHost[$path] -eq $afterHost[$path]) 'Installer sandbox changed existing host configuration or app data.' }
    $sandboxSucceeded = $true
    Write-Output 'Distribution sandbox passed: install, idle shutdown, blocked upgrade/uninstall, startup ownership, data preservation and Portable isolation.'
} finally {
    try {
    if ($null -ne $runtimePid -and [WSLDesktopPackagingProbe]::PrimaryPid() -eq $runtimePid) {
        $candidate = Get-Process -Id $runtimePid -ErrorAction SilentlyContinue
        if ($null -ne $candidate -and $candidate.Path.StartsWith($sandbox + '\', [StringComparison]::OrdinalIgnoreCase)) {
            [void](Invoke-Program $candidate.Path @('--shutdown-running'))
        }
    }
    Stop-Helper
    if (Test-Path -LiteralPath $uninstallKey) {
        $registration = Get-ItemProperty -LiteralPath $uninstallKey
        Assert-Condition ($registration.InstallLocation.TrimEnd('\') -eq $appDirectory) 'Refusing to clean another installation registration.'
        Assert-Condition ([WSLDesktopPackagingProbe]::PrimaryPid() -eq 0) 'Refusing cleanup while an unexpected primary instance is running.'
        $ownedUninstaller = Join-Path $appDirectory 'unins000.exe'
        Assert-Condition (Test-Path -LiteralPath $ownedUninstaller) 'The owned sandbox uninstaller is missing; keep the sandbox for recovery.'
        Assert-Condition ((Invoke-Program $ownedUninstaller @('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART')) -eq 0) 'Owned sandbox cleanup failed.'
    }
    $leftoverRun = Read-RunCommand
    if ($null -ne $leftoverRun -and $leftoverRun -in @($foreignRun, ('"' + (Join-Path $appDirectory 'wsldesktop.exe') + '" --autostart'))) {
        Remove-ItemProperty -LiteralPath $runKey -Name WSLDesktop
    }
    if ($createdStandardData -and (Test-Path -LiteralPath $standardData)) {
        Assert-Condition ([IO.File]::ReadAllText((Join-Path $standardData '.owned')) -eq $nonce) 'Refusing to clean an unowned standard-data directory.'
        Assert-Condition (((Get-ChildItem -LiteralPath $standardData -Force | ForEach-Object Name | Sort-Object) -join ',') -eq '.owned,user.vhdx') 'Refusing to delete unexpected standard data.'
        Assert-Condition ([IO.Path]::GetFullPath($standardData) -eq (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'WSLDesktop')) 'Standard-data cleanup escaped its intended directory.'
        Remove-Item -LiteralPath $standardData -Recurse -Force
    }
    if (-not $sandboxSucceeded) {
        [IO.File]::WriteAllText((Join-Path $repositoryRoot 'target\packaging-last-sandbox.txt'), $sandbox)
    }
    if ($sandboxSucceeded -and -not $KeepSandbox -and (Test-Path -LiteralPath $sandbox)) {
        Assert-Condition ([IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($sandbox)) -eq $temporaryRoot) 'Sandbox cleanup escaped its temporary root.'
        Assert-Condition ([IO.File]::ReadAllText((Join-Path $sandbox '.owned')) -eq $nonce) 'Refusing to clean an unowned sandbox.'
        Remove-Item -LiteralPath $sandbox -Recurse -Force
    }
    } finally {
        foreach ($name in $environmentNames) {
            if ($null -eq $originalEnvironment[$name]) {
                Remove-Item -LiteralPath ('Env:' + $name) -ErrorAction SilentlyContinue
            } else {
                [Environment]::SetEnvironmentVariable($name, $originalEnvironment[$name], 'Process')
            }
        }
        Pop-Location
    }
}
