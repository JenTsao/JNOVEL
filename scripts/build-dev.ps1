param(
    [ValidateSet("Debug", "Release")]
    [string]$Configuration = "Debug",
    [switch]$SkipTests
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root

try {
    Write-Host "==> Building Rust workspace ($Configuration)..." -ForegroundColor Cyan
    if ($Configuration -eq "Release") {
        cargo build -p jnovel-ffi --release
    } else {
        cargo build -p jnovel-ffi
    }
    if ($LASTEXITCODE -ne 0) { throw "Rust build failed" }

    if (-not $SkipTests) {
        Write-Host "==> Running Rust tests..." -ForegroundColor Cyan
        cargo test --workspace
        if ($LASTEXITCODE -ne 0) { throw "Rust tests failed" }
    }

    Write-Host "==> Building .NET desktop solution ($Configuration)..." -ForegroundColor Cyan
    dotnet build desktop/Jnovel.sln -c $Configuration
    if ($LASTEXITCODE -ne 0) { throw ".NET build failed" }

    if (-not $SkipTests) {
        Write-Host "==> Running .NET tests..." -ForegroundColor Cyan
        dotnet test desktop/Jnovel.sln -c $Configuration --no-build
        if ($LASTEXITCODE -ne 0) { throw ".NET tests failed" }
    }

    Write-Host "==> Done! Launch app with: dotnet run --project desktop/src/Jnovel.App -c $Configuration" -ForegroundColor Green
} finally {
    Pop-Location
}
