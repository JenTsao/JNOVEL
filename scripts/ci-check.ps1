param(
    [switch]$SkipClippy,
    [switch]$SkipAudit
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root

try {
    Write-Host "==> [1/6] Checking Rust formatting..." -ForegroundColor Cyan
    cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { throw "rustfmt check failed" }

    if (-not $SkipClippy) {
        Write-Host "==> [2/6] Running cargo clippy (-D warnings)..." -ForegroundColor Cyan
        cargo clippy --workspace --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { throw "clippy failed" }
    }

    Write-Host "==> [3/6] Running Rust tests & building jnovel-ffi..." -ForegroundColor Cyan
    cargo test --workspace
    if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }
    cargo build -p jnovel-ffi
    if ($LASTEXITCODE -ne 0) { throw "jnovel-ffi build failed" }

    Write-Host "==> [4/6] Checking .NET formatting..." -ForegroundColor Cyan
    dotnet format desktop/Jnovel.sln --no-restore --verify-no-changes --exclude desktop/src/Jnovel.Interop/Generated
    if ($LASTEXITCODE -ne 0) { throw "dotnet format check failed" }

    Write-Host "==> [5/6] Building & testing .NET solution..." -ForegroundColor Cyan
    dotnet build desktop/Jnovel.sln -c Debug --no-restore
    if ($LASTEXITCODE -ne 0) { throw "dotnet build failed" }
    dotnet test desktop/Jnovel.sln -c Debug --no-build
    if ($LASTEXITCODE -ne 0) { throw "dotnet test failed" }

    if (-not $SkipAudit) {
        Write-Host "==> [6/6] Checking NuGet vulnerabilities..." -ForegroundColor Cyan
        $json = dotnet list desktop/Jnovel.sln package --vulnerable --include-transitive --format json | ConvertFrom-Json
        $vulns = @()
        foreach ($proj in $json.projects) {
            foreach ($fw in $proj.frameworks) {
                foreach ($pkg in @($fw.topLevelPackages) + @($fw.transitivePackages)) {
                    if ($null -ne $pkg -and $pkg.vulnerabilities) {
                        $vulns += "$($proj.path): $($pkg.id) $($pkg.resolvedVersion)"
                    }
                }
            }
        }
        if ($vulns.Count -gt 0) {
            throw ("Vulnerable NuGet packages found:`n" + ($vulns -join "`n"))
        }
    }

    Write-Host "==> All local CI checks passed!" -ForegroundColor Green
} finally {
    Pop-Location
}
