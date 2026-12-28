# Build SeeYouMail (思邮) Portable Edition (.zip)
$ErrorActionPreference = "Stop"
$Root = Resolve-Path (Join-Path $PSScriptRoot "..\..")
Set-Location $Root

Write-Host "==> 1/4 Building seeyoumail-daemon.exe (Release)..." -ForegroundColor Cyan
cargo build --release -p seeyoumail-daemon

Write-Host "==> 2/4 Building frontend assets..." -ForegroundColor Cyan
pnpm --filter @seeyoumail/desktop-ui build

Write-Host "==> 3/4 Building seeyoumail-ui.exe (Release)..." -ForegroundColor Cyan
cargo build --release -p seeyoumail-ui

Write-Host "==> 4/4 Packaging portable ZIP..." -ForegroundColor Cyan
$OutDir = Join-Path $Root "packaging\output"
$StageDir = Join-Path $OutDir "SeeYouMail-Portable"
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

Copy-Item (Join-Path $Root "target\release\seeyoumail-daemon.exe") $StageDir
Copy-Item (Join-Path $Root "target\release\seeyoumail-ui.exe") $StageDir
Copy-Item (Join-Path $Root "assets\icons\seeyoumail.ico") (Join-Path $StageDir "icon.ico")
Copy-Item (Join-Path $Root "LICENSE") $StageDir
Copy-Item (Join-Path $Root "NOTICE") $StageDir
Copy-Item (Join-Path $Root "README.md") $StageDir
New-Item -ItemType File -Force -Path (Join-Path $StageDir "portable.flag") | Out-Null

$ZipPath = Join-Path $OutDir "SeeYouMail-1.0.0-windows-x64-portable.zip"
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal

Write-Host "Portable package ready: $ZipPath" -ForegroundColor Green
