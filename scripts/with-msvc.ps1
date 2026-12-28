# Helper to run Cargo commands with the local MSVC 14.44 & Windows 10 SDK environment
$ErrorActionPreference = "Stop"
$MsvcVer = "14.44.35207"
$SdkVer = "10.0.26100.0"
$MsvcRoot = "D:\Microsoft Visual Studio\VC\Tools\MSVC\$MsvcVer"
$SdkRoot = "D:\Windows Kits\10"

if (Test-Path $MsvcRoot) {
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$MsvcRoot\bin\Hostx64\x64;$SdkRoot\bin\$SdkVer\x64;$env:PATH"
    $env:INCLUDE = "$MsvcRoot\include;$SdkRoot\Include\$SdkVer\ucrt;$SdkRoot\Include\$SdkVer\um;$SdkRoot\Include\$SdkVer\shared;$SdkRoot\Include\$SdkVer\winrt"
    $env:LIB = "$MsvcRoot\lib\x64;$SdkRoot\Lib\$SdkVer\ucrt\x64;$SdkRoot\Lib\$SdkVer\um\x64"
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = "$MsvcRoot\bin\Hostx64\x64\link.exe"
    $env:CC_x86_64_pc_windows_msvc = "$MsvcRoot\bin\Hostx64\x64\cl.exe"
} else {
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
}

& cargo @args
exit $LASTEXITCODE
