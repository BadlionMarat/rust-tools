param(
    [switch]$SkipTests,
    [string]$PortableToolchain = $(if ($env:RUST_TOOLS_PORTABLE_DIR) { $env:RUST_TOOLS_PORTABLE_DIR } else { "E:\language" })
)

$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$llvmBin = Join-Path $PortableToolchain "toolchain\llvm\bin"
$xwin    = Join-Path $PortableToolchain "toolchain\xwin"
$cargoBin = Join-Path $PortableToolchain "rust\cargo\bin"

$usePortable = (Test-Path (Join-Path $cargoBin "cargo.exe")) -and (Test-Path (Join-Path $llvmBin "lld-link.exe"))
$cargoArgs = @()

if ($usePortable) {
    $env:RUSTUP_HOME = Join-Path $PortableToolchain "rust\rustup"
    $env:CARGO_HOME  = Join-Path $PortableToolchain "rust\cargo"
    $env:PATH        = "$llvmBin;$cargoBin;$env:PATH"
    $env:LIB         = "$xwin\crt\lib\x64;$xwin\sdk\lib\um\x64;$xwin\sdk\lib\ucrt\x64"
    $env:INCLUDE     = "$xwin\crt\include;$xwin\sdk\include\ucrt;$xwin\sdk\include\um;$xwin\sdk\include\shared"
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = Join-Path $llvmBin "lld-link.exe"
    $env:CC_x86_64_pc_windows_msvc     = Join-Path $llvmBin "clang.exe"
    $env:CFLAGS_x86_64_pc_windows_msvc = "--target=x86_64-pc-windows-msvc -idirafter $xwin\crt\include -idirafter $xwin\sdk\include\ucrt -idirafter $xwin\sdk\include\um -idirafter $xwin\sdk\include\shared"
    $env:AR_x86_64_pc_windows_msvc     = Join-Path $llvmBin "llvm-ar.exe"
    $cargoArgs += "+stable-x86_64-pc-windows-msvc"
}

if (-not $env:RUSTFLAGS) {
    $env:RUSTFLAGS = "-C target-cpu=native"
}

Push-Location $root
try {
    if (-not $SkipTests) {
        Write-Host "=== Running cargo test ===" -ForegroundColor Cyan
        & cargo @cargoArgs test
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    Write-Host "=== Building release binaries ===" -ForegroundColor Cyan
    & cargo @cargoArgs build --release
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $binDir = Join-Path $root "bin"
    New-Item -ItemType Directory -Force -Path $binDir | Out-Null

    Copy-Item (Join-Path $root "target\release\clippress.exe") (Join-Path $binDir "clippress.exe") -Force
    Copy-Item (Join-Path $root "target\release\ultrapack.exe") (Join-Path $binDir "ultrapack.exe") -Force

    Write-Host "=== Build complete ===" -ForegroundColor Green
    Get-ChildItem $binDir -Filter "*.exe" | Select-Object Name, @{N='MB';E={[math]::Round($_.Length/1MB,2)}}, LastWriteTime | Format-Table -AutoSize
}
finally {
    Pop-Location
}
