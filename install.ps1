# music-cli installer for Windows (PowerShell)
# Usage: irm https://raw.githubusercontent.com/scitchy/music-cli/yandex-music/install.ps1 | iex

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Owner = "scitchy"
$Repo = "music-cli"
$BinDir = Join-Path $env:LOCALAPPDATA "music-cli"
$ExePath = Join-Path $BinDir "music.exe"
$DownloadUrl = "https://github.com/$Owner/$Repo/releases/latest/download/music.exe"

Write-Host "Installing music-cli..." -ForegroundColor Cyan

$Running = Get-Process -Name "music" -ErrorAction SilentlyContinue
if ($Running) {
    Write-Host "music-cli is running. Close it and run the installer again." -ForegroundColor Yellow
    exit 1
}

New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

Write-Host "Downloading latest music.exe from GitHub Releases..." -ForegroundColor DarkGray
$TempExe = Join-Path $BinDir "music.exe.download"
try {
    Invoke-WebRequest -Uri $DownloadUrl -OutFile $TempExe -UseBasicParsing
    Move-Item -Path $TempExe -Destination $ExePath -Force
} finally {
    Remove-Item -Path $TempExe -Force -ErrorAction SilentlyContinue
}

$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ([string]::IsNullOrWhiteSpace($UserPath)) {
    [Environment]::SetEnvironmentVariable("Path", $BinDir, "User")
} elseif ($UserPath -notlike "*$BinDir*") {
    [Environment]::SetEnvironmentVariable("Path", "$UserPath;$BinDir", "User")
}

if ($env:Path -notlike "*$BinDir*") {
    $env:Path = "$env:Path;$BinDir"
}

Write-Host ""
Write-Host "Done! music-cli installed to: $ExePath" -ForegroundColor Green
Write-Host "Open a new terminal (or run right now) and type: music" -ForegroundColor White
