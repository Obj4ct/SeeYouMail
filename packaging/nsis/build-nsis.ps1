# Build SeeYouMail思邮 NSIS Installer (用户版本)
$ErrorActionPreference = "Stop"
$Root = Resolve-Path (Join-Path $PSScriptRoot "..\..")
Set-Location $Root

$WithMsvc = Join-Path $Root "scripts\with-msvc.ps1"
Write-Host "==> 1/4 Building seeyoumail-daemon.exe (Release)..." -ForegroundColor Cyan
& $WithMsvc build --release -p seeyoumail-daemon

Write-Host "==> 2/4 Building frontend assets..." -ForegroundColor Cyan
Push-Location (Join-Path $Root "apps\desktop-ui")
& ".\node_modules\.bin\vite.cmd" build
$viteExit = $LASTEXITCODE
Pop-Location
if ($viteExit -ne 0) { exit $viteExit }

Write-Host "==> 3/4 Building seeyoumail-ui.exe (Release)..." -ForegroundColor Cyan
& $WithMsvc build --release -p seeyoumail-ui

Write-Host "==> 4/4 Packaging NSIS setup installer..." -ForegroundColor Cyan
$MakensisCmd = Get-Command makensis -ErrorAction SilentlyContinue
$Makensis = if ($MakensisCmd) {
    $MakensisCmd.Source
} elseif (Test-Path "C:\Program Files (x86)\NSIS\makensis.exe") {
    "C:\Program Files (x86)\NSIS\makensis.exe"
} elseif (Test-Path "C:\Program Files\NSIS\makensis.exe") {
    "C:\Program Files\NSIS\makensis.exe"
} else {
    $null
}

if (-not $Makensis) {
    Write-Warning "makensis not found. Install NSIS via 'winget install NSIS.NSIS' and re-run."
    exit 1
}

New-Item -ItemType Directory -Force -Path (Join-Path $Root "packaging\output") | Out-Null
& $Makensis (Join-Path $PSScriptRoot "seeyoumail.nsi")
Write-Host "NSIS installer build finished in packaging\output" -ForegroundColor Green
