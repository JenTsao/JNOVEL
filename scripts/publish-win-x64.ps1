param(
    [string]$OutputDir = "dist/win-x64"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root

try {
    Write-Host "==> Building Rust jnovel-ffi (release)..." -ForegroundColor Cyan
    cargo build -p jnovel-ffi --release
    if ($LASTEXITCODE -ne 0) { throw "Rust release build failed" }

    Write-Host "==> Publishing Avalonia desktop app (win-x64, self-contained)..." -ForegroundColor Cyan
    $outAbs = Join-Path $root $OutputDir
    if (Test-Path $outAbs) {
        Remove-Item -Path $outAbs -Recurse -Force
    }
    dotnet publish desktop/src/Jnovel.App/Jnovel.App.csproj `
        -c Release `
        -r win-x64 `
        --self-contained true `
        -p:PublishSingleFile=false `
        -o $outAbs
    if ($LASTEXITCODE -ne 0) { throw ".NET publish failed" }

    $dllSrc = Join-Path $root "target/release/jnovel_ffi.dll"
    Copy-Item -Path $dllSrc -Destination (Join-Path $outAbs "jnovel_ffi.dll") -Force

    $configDest = Join-Path $outAbs "config"
    if (Test-Path (Join-Path $root "config")) {
        Copy-Item -Path (Join-Path $root "config") -Destination $configDest -Recurse -Force
    }

    Write-Host "==> Publish complete: $outAbs" -ForegroundColor Green
} finally {
    Pop-Location
}
