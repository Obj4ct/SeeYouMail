# Build SeeYouMail (思邮) NSIS Installer
$ErrorActionPreference = "Stop"
$Root = Resolve-Path (Join-Path $PSScriptRoot "..\..")
Set-Location $Root

cargo build --release -p seeyoumail-daemon
pnpm --filter @seeyoumail/desktop-ui build
cargo build --release -p seeyoumail-ui

$Makensis = Get-Command makensis -ErrorAction SilentlyContinue
if (-not $Makensis) {
    Write-Warning "makensis not found in PATH. Please install NSIS (https://nsis.sourceforge.io/) and re-run."
    exit 1
}

New-Item -ItemType Directory -Force -Path (Join-Path $Root "packaging\output") | Out-Null
& makensis (Join-Path $PSScriptRoot "seeyoumail.nsi")
Write-Host "NSIS installer build finished in packaging\output" -ForegroundColor Green
