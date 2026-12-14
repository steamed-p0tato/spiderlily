# SpiderLily single-command installer for Windows (PowerShell 5.1+ and 7+).
#
#   irm https://raw.githubusercontent.com/steamed-p0tato/spiderlily/main/install.ps1 | iex
#
# Env overrides:
#   $env:SPIDERLILY_REPO         GitHub repo (default: steamed-p0tato/spiderlily)
#   $env:SPIDERLILY_VERSION      release tag to install (default: latest release)
#   $env:SPIDERLILY_INSTALL_DIR  install directory (default: $env:LOCALAPPDATA\spiderlily\bin)

$ErrorActionPreference = 'Stop'

$Repo = if ($env:SPIDERLILY_REPO) { $env:SPIDERLILY_REPO } else { 'steamed-p0tato/spiderlily' }
$InstallDir = if ($env:SPIDERLILY_INSTALL_DIR) { $env:SPIDERLILY_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'spiderlily\bin' }
$BinName = 'lily.exe'
$Target = 'x86_64-pc-windows-msvc'

function Fail([string]$Message) {
    throw "install: error: $Message"
}

# TLS 1.2 for Windows PowerShell 5.1 talking to GitHub.
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
} catch {
    # TLS 1.2 already default here; nothing to do.
}

$Tag = $env:SPIDERLILY_VERSION
if (-not $Tag) {
    Write-Host 'install: resolving latest release ...'
    try {
        $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -UseBasicParsing
    } catch {
        Fail "could not determine the latest release tag: $($_.Exception.Message)"
    }
    $Tag = $Release.tag_name
    if (-not $Tag) { Fail 'could not determine the latest release tag' }
}

$Asset = "spiderlily-$Tag-$Target.zip"
$BaseUrl = "https://github.com/$Repo/releases/download/$Tag"

$TmpDir = Join-Path ([IO.Path]::GetTempPath()) ("spiderlily-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
try {
    $ZipPath = Join-Path $TmpDir $Asset
    $SumsPath = Join-Path $TmpDir 'checksums.txt'

    Write-Host "install: downloading $Asset ($Tag) ..."
    try {
        Invoke-WebRequest -Uri "$BaseUrl/$Asset" -OutFile $ZipPath -UseBasicParsing
    } catch {
        Fail "download failed: $BaseUrl/$Asset ($($_.Exception.Message))"
    }
    try {
        Invoke-WebRequest -Uri "$BaseUrl/checksums.txt" -OutFile $SumsPath -UseBasicParsing
    } catch {
        Fail "download failed: $BaseUrl/checksums.txt ($($_.Exception.Message))"
    }

    Write-Host 'install: verifying checksum ...'
    $Expected = Get-Content $SumsPath | Where-Object { $_ -match [regex]::Escape($Asset) } | Select-Object -First 1
    if (-not $Expected) { Fail "no checksum entry found for $Asset" }
    $ExpectedHash = ($Expected -split '\s+')[0].Trim().ToLower()
    $ActualHash = (Get-FileHash $ZipPath -Algorithm SHA256).Hash.ToLower()
    if ($ActualHash -ne $ExpectedHash) {
        Fail "checksum verification failed for $Asset"
    }

    Write-Host "install: extracting to $InstallDir ..."
    $ExtractDir = Join-Path $TmpDir 'extract'
    Expand-Archive -Path $ZipPath -DestinationPath $ExtractDir -Force
    $Exe = Get-ChildItem -Path $ExtractDir -Filter $BinName -Recurse | Select-Object -First 1
    if (-not $Exe) { Fail "archive did not contain $BinName" }
    if (-not (Test-Path $InstallDir)) {
        New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    }
    Copy-Item $Exe.FullName (Join-Path $InstallDir $BinName) -Force

    Write-Host "install: SpiderLily $Tag installed to $(Join-Path $InstallDir $BinName)"
} finally {
    Remove-Item -Recurse -Force $TmpDir -ErrorAction SilentlyContinue
}

$UserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if ([string]::IsNullOrEmpty($UserPath)) {
    [Environment]::SetEnvironmentVariable('Path', $InstallDir, 'User')
    Write-Host "install: added $InstallDir to your User PATH."
} elseif ((($UserPath -split ';') -notcontains $InstallDir)) {
    [Environment]::SetEnvironmentVariable('Path', "$UserPath;$InstallDir", 'User')
    Write-Host "install: added $InstallDir to your User PATH."
} else {
    Write-Host "install: $InstallDir is already in your User PATH."
}
if (($env:Path -split ';') -notcontains $InstallDir) {
    $env:Path = "$env:Path;$InstallDir"
    Write-Host 'install: PATH updated for this session too.'
}
Write-Host 'install: restart your terminal (or open a new one), then run: lily'

$Smoke = Join-Path $InstallDir $BinName
& $Smoke -p 'hello' | Out-Null
if ($LASTEXITCODE -ne 0) {
    Write-Host "install: warning: smoke test failed; run '$Smoke' to investigate."
} else {
    Write-Host 'install: smoke test passed.'
}
