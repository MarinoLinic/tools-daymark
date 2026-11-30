[CmdletBinding()]
param([string]$DaymarkDirectory = (Join-Path $env:LOCALAPPDATA 'Programs\Daymark'))
$ErrorActionPreference = 'Stop'
$hostPath = [IO.Path]::GetFullPath((Join-Path $DaymarkDirectory 'daymark-browser-host.exe'))
if (-not (Test-Path -LiteralPath $hostPath -PathType Leaf)) {
    throw 'Install the updated Daymark application before running setup.'
}
$native = Join-Path $env:LOCALAPPDATA 'Daymark\browser-bridge'
New-Item -ItemType Directory -Force -Path $native | Out-Null
$manifestPath = Join-Path $native 'com.marin.daymark_youtube.json'
$config = [ordered]@{
    name = 'com.marin.daymark_youtube'
    description = 'Daymark YouTube browser bridge'
    path = $hostPath
    type = 'stdio'
    allowed_origins = @('chrome-extension://jhlhnhfibcfakgbnhpmfpaabnofkliki/')
}
[IO.File]::WriteAllText($manifestPath, ($config | ConvertTo-Json), [Text.UTF8Encoding]::new($false))
# Register the same allowlisted host for each supported Windows browser.
$keys = @(
    'HKCU:\Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.marin.daymark_youtube',
    'HKCU:\Software\Google\Chrome\NativeMessagingHosts\com.marin.daymark_youtube',
    'HKCU:\Software\Microsoft\Edge\NativeMessagingHosts\com.marin.daymark_youtube',
    'HKCU:\Software\Chromium\NativeMessagingHosts\com.marin.daymark_youtube'
)
foreach ($key in $keys) {
    New-Item -Path $key -Force | Out-Null
    Set-Item -LiteralPath $key -Value $manifestPath
}
Write-Host 'Daymark browser bridge registered for Chrome, Edge, Brave, and Chromium.'
Write-Host "In your browser's extension manager, enable Developer mode and load unpacked: $PSScriptRoot"
