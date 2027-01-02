param(
    [string]$Version = "",
    [string]$MihomoPath = "",
    [string]$WintunPath = ""
)

$ErrorActionPreference = "Stop"

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $Root

if (-not $Version) {
    $cargoToml = Get-Content (Join-Path $Root "Cargo.toml") -Raw
    if ($cargoToml -match '(?ms)^\[package\][^\[]*?^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        $Version = "0.1.0"
    }
}

$Arch = "x64"
$DistDir = Join-Path $Root "dist"
$StageDir = Join-Path $DistDir "Cicada-$Version-windows-$Arch"
$BinDir = Join-Path $StageDir "bin"
$ZipPath = Join-Path $DistDir "Cicada-$Version-windows-$Arch.zip"
$ShaPath = "$ZipPath.sha256"

Write-Host "[1/5] Building Windows release binary (v$Version, $Arch)..."
cargo build --release --locked
if ($LASTEXITCODE -ne 0) {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
}

$CicadaExe = Join-Path $Root "target\release\cicada.exe"
if (-not (Test-Path $CicadaExe)) {
    throw "Missing release binary: $CicadaExe"
}

Write-Host "[2/5] Preparing staging directory: $StageDir"
if (Test-Path $StageDir) { Remove-Item $StageDir -Recurse -Force }
New-Item -ItemType Directory -Path $BinDir -Force | Out-Null
Copy-Item $CicadaExe (Join-Path $StageDir "cicada.exe")

Write-Host "[3/5] Resolving mihomo.exe and wintun.dll..."
$CacheDir = Join-Path $DistDir ".cache-windows"
New-Item -ItemType Directory -Path $CacheDir -Force | Out-Null

# 3a. mihomo.exe
if (-not $MihomoPath -or -not (Test-Path $MihomoPath)) {
    $cachedMihomo = Join-Path $CacheDir "mihomo.exe"
    if (Test-Path $cachedMihomo) {
        $MihomoPath = $cachedMihomo
    } else {
        Write-Host "  Fetching latest Mihomo Windows amd64 release..."
        $headers = @{ "User-Agent" = "Cicada-Builder" }
        if ($env:GITHUB_TOKEN) {
            $headers["Authorization"] = "Bearer $($env:GITHUB_TOKEN)"
        }
        $rel = Invoke-RestMethod -Uri "https://api.github.com/repos/MetaCubeX/mihomo/releases/latest" -Headers $headers
        $asset = $rel.assets | Where-Object { $_.name -match '^mihomo-windows-amd64-compatible-v.*\.zip$' } | Select-Object -First 1
        if (-not $asset) {
            $asset = $rel.assets | Where-Object { $_.name -match '^mihomo-windows-amd64-v.*\.zip$' } | Select-Object -First 1
        }
        if (-not $asset) { throw "Could not find mihomo windows amd64 asset in latest release" }
        $mihomoZip = Join-Path $CacheDir $asset.name
        Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $mihomoZip -UseBasicParsing
        $extractDir = Join-Path $CacheDir "mihomo-extract"
        if (Test-Path $extractDir) { Remove-Item $extractDir -Recurse -Force }
        Expand-Archive -Path $mihomoZip -DestinationPath $extractDir -Force
        $foundExe = Get-ChildItem -Path $extractDir -Filter "*.exe" -Recurse | Select-Object -First 1
        if (-not $foundExe) { throw "No .exe found inside $($asset.name)" }
        Copy-Item $foundExe.FullName $cachedMihomo -Force
        $MihomoPath = $cachedMihomo
    }
}
Copy-Item $MihomoPath (Join-Path $BinDir "mihomo.exe") -Force
Write-Host "  Bundled mihomo: $((& (Join-Path $BinDir 'mihomo.exe') -v | Select-Object -First 1))"

# 3b. wintun.dll (required by Mihomo TUN mode on Windows)
if (-not $WintunPath -or -not (Test-Path $WintunPath)) {
    $cachedWintun = Join-Path $CacheDir "wintun.dll"
    if (Test-Path $cachedWintun) {
        $WintunPath = $cachedWintun
    } else {
        Write-Host "  Fetching official wintun 0.14.1 (amd64)..."
        $wintunZip = Join-Path $CacheDir "wintun-0.14.1.zip"
        Invoke-WebRequest -Uri "https://www.wintun.net/builds/wintun-0.14.1.zip" -OutFile $wintunZip -UseBasicParsing
        $wintunExtract = Join-Path $CacheDir "wintun-extract"
        if (Test-Path $wintunExtract) { Remove-Item $wintunExtract -Recurse -Force }
        Expand-Archive -Path $wintunZip -DestinationPath $wintunExtract -Force
        $dll = Join-Path $wintunExtract "wintun\bin\amd64\wintun.dll"
        if (-not (Test-Path $dll)) { throw "Missing wintun.dll at $dll" }
        Copy-Item $dll $cachedWintun -Force
        $WintunPath = $cachedWintun
    }
}
Copy-Item $WintunPath (Join-Path $BinDir "wintun.dll") -Force

Write-Host "[4/5] Creating portable ZIP package..."
if (Test-Path $ZipPath) { Remove-Item $ZipPath -Force }
Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $ZipPath -CompressionLevel Optimal

Write-Host "[5/5] Writing SHA-256 checksum..."
$hash = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLower()
$line = "$hash  $(Split-Path $ZipPath -Leaf)`n"
[System.IO.File]::WriteAllText($ShaPath, $line, [System.Text.Encoding]::ASCII)

$zipSizeMB = [math]::Round((Get-Item $ZipPath).Length / 1MB, 2)
Write-Host ""
Write-Host "Done:"
Write-Host "  Dir : $StageDir"
Write-Host "  ZIP : $ZipPath ($zipSizeMB MB)"
Write-Host "  SHA : $ShaPath"
