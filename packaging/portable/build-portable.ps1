# Build SeeYouMail思邮 Portable Edition (开发者便携版)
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

Write-Host "==> 4/4 Packaging portable ZIP..." -ForegroundColor Cyan
$OutDir = Join-Path $Root "packaging\output"
$StageDir = Join-Path $OutDir "SeeYouMail-Portable"
if (-not (Test-Path $StageDir)) { New-Item -ItemType Directory -Force -Path $StageDir | Out-Null }

Copy-Item -Force (Join-Path $Root "target\release\seeyoumail-daemon.exe") $StageDir
Copy-Item -Force (Join-Path $Root "target\release\seeyoumail-ui.exe") $StageDir
Copy-Item -Force (Join-Path $Root "assets\icons\seeyoumail.ico") (Join-Path $StageDir "icon.ico")
Copy-Item -Force (Join-Path $Root "LICENSE") $StageDir
Copy-Item -Force (Join-Path $Root "NOTICE") $StageDir
Copy-Item -Force (Join-Path $Root "README.md") $StageDir
if (-not (Test-Path (Join-Path $StageDir "portable.flag"))) {
    New-Item -ItemType File -Force -Path (Join-Path $StageDir "portable.flag") | Out-Null
}

$ZipPath = Join-Path $OutDir "SeeYouMail思邮-1.0.0-windows-x64-developer-portable.zip"
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Get-ChildItem -Path $StageDir -Exclude "data" | Compress-Archive -DestinationPath $ZipPath -CompressionLevel Optimal

Write-Host "Developer portable package ready: $ZipPath" -ForegroundColor Green
