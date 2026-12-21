# Orbita (ob) installer for Windows: https://k-wrk.github.io/Orbita/
#
#   irm https://k-wrk.github.io/Orbita/install.ps1 | iex
#
# The archive is checked against the SHA-256 published next to it in the GitHub release before
# anything is extracted, and the extracted file must be a regular ob.exe.
#
# Environment (all optional):
#   ORBITA_VERSION      a tag such as v0.9.9 (default: the latest release)
#   ORBITA_INSTALL_DIR  where ob.exe goes (default: %USERPROFILE%\.orbita\bin)
#   ORBITA_BASE_URL     replaces the release download URL (a mirror, or a test)

$ErrorActionPreference = 'Stop'
# Windows PowerShell 5.1 does not offer TLS 1.2 by default.
try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 } catch { }

$Repo = 'k-wrk/Orbita'

$Arch = $env:PROCESSOR_ARCHITECTURE
if ($Arch -ne 'AMD64' -and $Arch -ne 'ARM64') {
    throw "Unsupported architecture: $Arch. Build from source with: cargo install --git https://github.com/$Repo.git orbita-cli"
}
if ($Arch -eq 'ARM64') {
    # There is no native ARM64 build yet; Windows on ARM runs the x64 one through emulation.
    Write-Host 'Windows on ARM: installing the x64 build (it runs through emulation).'
}
$Asset = 'ob-windows-x64.zip'

$Version = if ($env:ORBITA_VERSION) { $env:ORBITA_VERSION } else { 'latest' }
if ($Version -ne 'latest' -and $Version -notmatch '^v?[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.]+)?$') {
    throw "Invalid ORBITA_VERSION '$Version' (expected 'latest' or a semver tag like v0.9.26)."
}
if ($env:ORBITA_BASE_URL) {
    $BaseUrl = $env:ORBITA_BASE_URL.TrimEnd('/')
    if ($BaseUrl -notmatch '^https://') {
        throw "ORBITA_BASE_URL must use https:// (got '$BaseUrl')."
    }
} elseif ($Version -eq 'latest') {
    $BaseUrl = "https://github.com/$Repo/releases/latest/download"
} else {
    $BaseUrl = "https://github.com/$Repo/releases/download/$Version"
}

$InstallDir = if ($env:ORBITA_INSTALL_DIR) { $env:ORBITA_INSTALL_DIR } else { Join-Path $env:USERPROFILE '.orbita\bin' }

$Tmp = Join-Path ([IO.Path]::GetTempPath()) ("orbita-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $Tmp | Out-Null
try {
    $ZipPath = Join-Path $Tmp $Asset
    $SumPath = "$ZipPath.sha256"

    Write-Host "Downloading Orbita ($Asset) from $BaseUrl/$Asset ..."
    Invoke-WebRequest -UseBasicParsing -Uri "$BaseUrl/$Asset" -OutFile $ZipPath
    Write-Host "Downloading the checksum ($Asset.sha256) ..."
    Invoke-WebRequest -UseBasicParsing -Uri "$BaseUrl/$Asset.sha256" -OutFile $SumPath

    # The release publishes "<sha256>  <filename>".
    $Expected = $null
    foreach ($Token in ((Get-Content -Raw $SumPath) -split '\s+')) {
        if ($Token -match '^[0-9a-fA-F]{64}$') { $Expected = $Token.ToLowerInvariant(); break }
    }
    if (-not $Expected) { throw "Could not read a SHA-256 checksum from $Asset.sha256." }

    $Actual = (Get-FileHash -Algorithm SHA256 -Path $ZipPath).Hash.ToLowerInvariant()
    if ($Actual -ne $Expected) {
        throw "Checksum mismatch for $Asset.`n  expected: $Expected`n  actual:   $Actual`nThe download was corrupted or tampered with; nothing was installed."
    }
    Write-Host "Verified SHA-256 $Actual"

    # Extract into a folder of its own so a stray path in the archive cannot write outside it.
    $Extract = Join-Path $Tmp 'extract'
    Expand-Archive -Path $ZipPath -DestinationPath $Extract -Force
    $Exe = Join-Path $Extract 'ob.exe'
    $Item = Get-Item -LiteralPath $Exe -ErrorAction SilentlyContinue
    if (-not $Item -or $Item.PSIsContainer -or ($Item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "The archive did not contain a regular 'ob.exe' file."
    }

    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    $Target = Join-Path $InstallDir 'ob.exe'
    # Remove the destination first so an existing link there is replaced, not followed.
    if (Test-Path -LiteralPath $Target) { Remove-Item -LiteralPath $Target -Force }
    Copy-Item -LiteralPath $Exe -Destination $Target

    Write-Host ''
    Write-Host "Installed Orbita to $Target"

    # Put the folder on the user's PATH (not the machine's) and on this session's.
    $UserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $Entries = @()
    if ($UserPath) { $Entries = $UserPath -split ';' | Where-Object { $_ } }
    if ($Entries -notcontains $InstallDir) {
        $NewPath = (@($Entries) + $InstallDir) -join ';'
        [Environment]::SetEnvironmentVariable('Path', $NewPath, 'User')
        Write-Host "Added $InstallDir to your user PATH. Open a new terminal to use ob."
    }
    if (($env:Path -split ';') -notcontains $InstallDir) { $env:Path = "$env:Path;$InstallDir" }

    & $Target --version
}
finally {
    Remove-Item -LiteralPath $Tmp -Recurse -Force -ErrorAction SilentlyContinue
}
