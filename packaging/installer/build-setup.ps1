# Build SeeYouMail思邮 User Installer (.exe) without requiring NSIS
$ErrorActionPreference = "Stop"
$Root = Resolve-Path (Join-Path $PSScriptRoot "..\..")
Set-Location $Root

$OutDir = Join-Path $Root "packaging\output"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$StageDir = Join-Path $env:TEMP "SeeYouMailSetupStage"
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

$PayloadZip = Join-Path $env:TEMP "SeeYouMailPayload.zip"
if (Test-Path $PayloadZip) { Remove-Item -Force $PayloadZip }

Copy-Item -Force (Join-Path $Root "target\release\seeyoumail-ui.exe") (Join-Path $StageDir "seeyoumail-ui.exe")
Copy-Item -Force (Join-Path $Root "target\release\seeyoumail-daemon.exe") (Join-Path $StageDir "seeyoumail-daemon.exe")
Copy-Item -Force (Join-Path $Root "assets\icons\seeyoumail.ico") (Join-Path $StageDir "icon.ico")
Copy-Item -Force (Join-Path $Root "LICENSE") (Join-Path $StageDir "LICENSE")
Copy-Item -Force (Join-Path $Root "NOTICE") (Join-Path $StageDir "NOTICE")

Write-Host "==> Packing payload.zip..." -ForegroundColor Cyan
Compress-Archive -Path "$StageDir\*" -DestinationPath $PayloadZip -CompressionLevel Optimal

$Csc = Get-ChildItem "$env:WINDIR\Microsoft.NET\Framework64\v4.*\csc.exe" | Select-Object -First 1 -ExpandProperty FullName
if (-not $Csc) { throw "未找到 .NET Framework csc.exe 编译器" }

$SetupExe = Join-Path $OutDir "SeeYouMail思邮-1.0.0-windows-x64-setup.exe"
$SetupCs = Join-Path $PSScriptRoot "Setup.cs"
$IconPath = Join-Path $Root "assets\icons\seeyoumail.ico"

Write-Host "==> Compiling user installer exe..." -ForegroundColor Cyan
& $Csc /nologo /target:winexe /platform:x64 /optimize+ `
    "/out:$SetupExe" `
    "/win32icon:$IconPath" `
    "/resource:$PayloadZip,payload.zip" `
    /r:System.dll `
    /r:System.Drawing.dll `
    /r:System.Windows.Forms.dll `
    /r:System.IO.Compression.dll `
    /r:System.IO.Compression.FileSystem.dll `
    $SetupCs

if ($LASTEXITCODE -ne 0) { throw "csc.exe 编译安装程序失败 (exit $LASTEXITCODE)" }

Remove-Item -Recurse -Force $StageDir
Remove-Item -Force $PayloadZip

Write-Host "User installer ready: $SetupExe" -ForegroundColor Green
Get-Item $SetupExe | Select-Object Name, Length, LastWriteTime | Format-Table -AutoSize
