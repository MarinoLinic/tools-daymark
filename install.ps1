param([switch]$SkipBuild)
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot
$env:PATH = "$env:USERPROFILE\.cargo\bin;" + $env:PATH
$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'Daymark-build'
if (-not $SkipBuild) {
    cargo build --locked --release
    if ($LASTEXITCODE -ne 0) { throw 'Build failed; the installed application was preserved.' }
}
$installPath = [IO.Path]::GetFullPath((Join-Path $env:LOCALAPPDATA 'Programs\Daymark'))
$dataRoot = [IO.Path]::GetFullPath((Join-Path $env:LOCALAPPDATA 'Daymark'))
$installedExe = Join-Path $installPath 'Daymark.exe'
$collectorExe = Join-Path $installPath 'daymark-collector.exe'
$sourceUi = Join-Path $env:CARGO_TARGET_DIR 'release\daymark.exe'
$sourceCollector = Join-Path $env:CARGO_TARGET_DIR 'release\daymark-collector.exe'
$sourceCli = Join-Path $env:CARGO_TARGET_DIR 'release\daymark-cli.exe'
$sourceBrowserHost = Join-Path $env:CARGO_TARGET_DIR 'release\daymark-browser-host.exe'
foreach ($source in @($sourceUi, $sourceCollector, $sourceBrowserHost, $sourceCli)) {
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { throw "Missing built executable: $source" }
}
function Stop-OwnedDaymark {
    if (Test-Path -LiteralPath $installedExe) {
        $request = Start-Process -FilePath $installedExe -ArgumentList '--quit' -WindowStyle Hidden -PassThru -Wait
    }
    $owned = Get-Process Daymark,daymark-collector -ErrorAction SilentlyContinue | Where-Object {
        $_.Path -and ($_.Path -eq $installedExe -or $_.Path -eq $collectorExe)
    }
    if ($owned) { $owned | Wait-Process -Timeout 15 }
}
Stop-OwnedDaymark
$stamp = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfffZ')
$backupParent = Join-Path $dataRoot 'install-backups'
$backupPath = [IO.Path]::GetFullPath((Join-Path $backupParent $stamp))
# Only the explicitly owned installation directory may move; activity/settings do not.
if ($installPath -ne (Join-Path $env:LOCALAPPDATA 'Programs\Daymark') -or
    -not $backupPath.StartsWith($backupParent + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'Unexpected installation/backup target.' }
if (Test-Path -LiteralPath $backupPath) { throw 'Backup destination already exists.' }
$hadPrevious = Test-Path -LiteralPath $installPath
if ($hadPrevious) {
    $sourceInfo = Get-Item -LiteralPath $installPath
    if ($sourceInfo.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Installation is a reparse point; refusing a directory move.' }
    New-Item -ItemType Directory -Path $backupParent -Force | Out-Null
    Write-Output "Preserving previous installation: $installPath -> $backupPath"
    Move-Item -LiteralPath $installPath -Destination $backupPath
}
try {
    New-Item -ItemType Directory -Path $installPath -Force | Out-Null
    Copy-Item -LiteralPath $sourceUi -Destination $installedExe
    Copy-Item -LiteralPath $sourceCollector -Destination $collectorExe
    Copy-Item -LiteralPath $sourceBrowserHost -Destination (Join-Path $installPath 'daymark-browser-host.exe')
    Copy-Item -LiteralPath $sourceCli -Destination (Join-Path $installPath 'daymark-cli.exe')
    $setup = Start-Process -FilePath $installedExe -ArgumentList '--install-shortcuts' -WindowStyle Hidden -PassThru -Wait
    if ($setup.ExitCode -ne 0) { throw 'Native shortcut setup failed.' }
    Start-Process -FilePath $collectorExe -ArgumentList '--background' -WindowStyle Hidden
    $verified = $false
    for ($attempt = 0; $attempt -lt 32; $attempt++) {
        Start-Sleep -Milliseconds 250
        $healthPath = Join-Path $dataRoot 'health.json'
        try {
            $health = Get-Content -LiteralPath $healthPath -Raw | ConvertFrom-Json
            $running = Get-Process -Id $health.ProcessId -ErrorAction SilentlyContinue
            if ($health.Version -eq '0.2.0' -and $running -and $running.Path -eq $collectorExe -and -not $health.Error) { $verified = $true; break }
        } catch { }
    }
    if (-not $verified) { throw 'The collector did not report a healthy startup.' }
    Write-Output "Installed Daymark: $installedExe"
    Write-Output "Running Daymark collector: $collectorExe"
    Write-Output "Data preserved: $dataRoot\data"
    Write-Output 'Desktop, Start menu and sign-in shortcuts updated. No runtime is required.'
} catch {
    $failure = $_
    Stop-OwnedDaymark
    if (Test-Path -LiteralPath $installPath) {
        $failedPath = [IO.Path]::GetFullPath((Join-Path $backupParent ($stamp + '-failed')))
        if (-not $failedPath.StartsWith($backupParent + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'Unexpected rollback path.' }
        New-Item -ItemType Directory -Path $backupParent -Force | Out-Null
        Move-Item -LiteralPath $installPath -Destination $failedPath
    }
    if ($hadPrevious -and (Test-Path -LiteralPath $backupPath)) {
        Move-Item -LiteralPath $backupPath -Destination $installPath
        Start-Process -FilePath $installedExe -ArgumentList '--background' -WindowStyle Hidden
    }
    throw $failure
}
$installedShortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Daymark.lnk'
if (Test-Path -LiteralPath $installedShortcut -PathType Leaf) {
    Copy-Item -LiteralPath $installedShortcut -Destination (Join-Path $PSScriptRoot 'Daymark.lnk') -Force
}
