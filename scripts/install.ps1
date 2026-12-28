# Orchestria Windows PowerShell Installer.
#
# One-line install:
#   irm https://raw.githubusercontent.com/abdullah-binmadhi/Orchestria/main/scripts/install.ps1 | iex
#
# Binary resolution order:
#   1. A sibling `orchestria.exe` next to this script (extracted GitHub Release ZIP);
#   2. A local Cargo repository checkout (built with `cargo build --release --locked`);
#   3. The latest GitHub Release archive, verified against SHA256SUMS before installation.

param(
    [string]$Version = "",
    [string]$InstallDir = "$env:LOCALAPPDATA\Programs\Orchestria",
    [switch]$NoModifyPath,
    [switch]$NoShortcut
)

$ErrorActionPreference = "Stop"

Write-Host "=======================================================================" -ForegroundColor Cyan
Write-Host "  ORCHESTRIA INSTALLER  ·  Windows 10/11 (x64)                        " -ForegroundColor Cyan
Write-Host "=======================================================================" -ForegroundColor Cyan

if ([IntPtr]::Size -ne 8) {
    Write-Error "Orchestria requires a 64-bit Windows operating system."
    exit 1
}

try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
}

New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
$BinaryPath = Join-Path $InstallDir "orchestria.exe"

# `irm ... | iex` runs without a script file on disk, so $PSScriptRoot may be empty.
$ScriptDir = if ($PSScriptRoot) { $PSScriptRoot } else { "" }
$RepoRoot = if ($ScriptDir) { Split-Path -Parent $ScriptDir } else { "" }

if ($Version) {
    if (-not $Version.StartsWith("v")) { $Version = "v$Version" }
    $ReleaseBase = "https://github.com/abdullah-binmadhi/Orchestria/releases/download/$Version"
    $ReleaseLabel = $Version
} else {
    $ReleaseBase = "https://github.com/abdullah-binmadhi/Orchestria/releases/latest/download"
    $ReleaseLabel = "latest stable"
}

function Install-BinarySafely {
    param(
        [Parameter(Mandatory=$true)][string]$SourceExe,
        [Parameter(Mandatory=$true)][string]$DestExe
    )
    if (Test-Path $DestExe) {
        $OldBackup = "$DestExe.old_version"
        Remove-Item -Path $OldBackup -Force -ErrorAction SilentlyContinue
        try {
            Move-Item -Path $DestExe -Destination $OldBackup -Force
        } catch {
            # If the running binary couldn't be renamed, fallback to Copy-Item -Force
        }
    }
    try {
        Copy-Item -Path $SourceExe -Destination $DestExe -Force
    } catch {
        throw "Failed to install $DestExe (close any running Orchestria window and retry): $($_.Exception.Message)"
    }
}

$TempRoot = Join-Path $env:TEMP ("orchestria_install_" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $TempRoot -Force | Out-Null

try {
    if (-not $Version -and $ScriptDir -and (Test-Path (Join-Path $ScriptDir "orchestria.exe"))) {
        Write-Host "[1/4] Using bundled orchestria.exe from extracted archive..." -ForegroundColor Yellow
        Install-BinarySafely -SourceExe (Join-Path $ScriptDir "orchestria.exe") -DestExe $BinaryPath
        $BundledDrivers = Join-Path $ScriptDir "drivers"
        if (Test-Path $BundledDrivers) {
            Copy-Item -Path $BundledDrivers -Destination (Join-Path $InstallDir "drivers") -Recurse -Force
        }
        Write-Host "[2/4] Installed binary at $BinaryPath" -ForegroundColor Green
    } elseif (-not $Version -and $RepoRoot -and (Test-Path (Join-Path $RepoRoot "Cargo.toml")) -and (Get-Command "cargo" -ErrorAction SilentlyContinue)) {
        Write-Host "[1/4] Building Orchestria from local source checkout with Cargo..." -ForegroundColor Yellow
        & cargo build --release --locked --manifest-path (Join-Path $RepoRoot "Cargo.toml")
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE. Nothing was installed."
        }
        Install-BinarySafely -SourceExe (Join-Path $RepoRoot "target\release\orchestria.exe") -DestExe $BinaryPath
        Write-Host "[2/4] Built and installed binary at $BinaryPath" -ForegroundColor Green
    } else {
        Write-Host "[1/4] Downloading Orchestria ($ReleaseLabel)..." -ForegroundColor Yellow
        $Archive = "orchestria-windows-x64.zip"
        $TempZip = Join-Path $TempRoot $Archive
        $TempSums = Join-Path $TempRoot "SHA256SUMS"
        $ExtractDir = Join-Path $TempRoot "extracted"

        Invoke-WebRequest -UseBasicParsing -Uri "$ReleaseBase/$Archive" -OutFile $TempZip
        # Save SHA256SUMS to disk and read as UTF-8 text so Windows PowerShell 5.1 does not
        # return a raw byte[] when GitHub serves SHA256SUMS as application/octet-stream.
        Invoke-WebRequest -UseBasicParsing -Uri "$ReleaseBase/SHA256SUMS" -OutFile $TempSums
        $SumLines = Get-Content -Path $TempSums -Encoding UTF8

        $Expected = $null
        foreach ($RawLine in $SumLines) {
            $Trimmed = $RawLine.Trim()
            if (-not $Trimmed) { continue }
            $Tokens = $Trimmed -split '\s+', 2
            if ($Tokens.Count -lt 2) { continue }
            $CandidateHash = $Tokens[0].ToLowerInvariant()
            $CandidateFile = $Tokens[1].Trim().TrimStart('*')
            if ($CandidateFile -eq $Archive -and $CandidateHash -match '^[0-9a-f]{64}$') {
                $Expected = $CandidateHash
                break
            }
        }
        if (-not $Expected) {
            throw "$Archive is missing from SHA256SUMS. Nothing was installed."
        }
        $Actual = (Get-FileHash -Algorithm SHA256 -Path $TempZip).Hash.ToLowerInvariant()
        if ($Expected -ne $Actual) {
            throw "Checksum mismatch for $Archive (expected $Expected, got $Actual). Nothing was installed."
        }

        Expand-Archive -Path $TempZip -DestinationPath $ExtractDir -Force
        $ExtractedExe = Get-ChildItem -Path $ExtractDir -Filter "orchestria.exe" -Recurse | Select-Object -First 1
        if (-not $ExtractedExe) {
            throw "Downloaded archive did not contain orchestria.exe."
        }
        Install-BinarySafely -SourceExe $ExtractedExe.FullName -DestExe $BinaryPath

        $ExtractedDrivers = Join-Path $ExtractDir "drivers"
        if (Test-Path $ExtractedDrivers) {
            Copy-Item -Path $ExtractedDrivers -Destination (Join-Path $InstallDir "drivers") -Recurse -Force
        }
        Write-Host "[2/4] Verified SHA-256 checksum and installed binary at $BinaryPath" -ForegroundColor Green
    }
} finally {
    Remove-Item -Path $TempRoot -Recurse -Force -ErrorAction SilentlyContinue
}

# Cleanly update User PATH without leading semicolons or duplicates
if (-not $NoModifyPath) {
    $RawUserPath = [Environment]::GetEnvironmentVariable("Path", [EnvironmentVariableTarget]::User)
    $Parts = @()
    if (-not [string]::IsNullOrWhiteSpace($RawUserPath)) {
        $Parts = @($RawUserPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    }
    $NormalizedInstall = $InstallDir.TrimEnd('\').ToLowerInvariant()
    $HasEntry = $false
    foreach ($p in $Parts) {
        if ($p.TrimEnd('\').ToLowerInvariant() -eq $NormalizedInstall) {
            $HasEntry = $true
            break
        }
    }
    if (-not $HasEntry) {
        $Parts += $InstallDir
        $NewUserPath = ($Parts -join ';')
        [Environment]::SetEnvironmentVariable("Path", $NewUserPath, [EnvironmentVariableTarget]::User)
        Write-Host "[3/4] Added $InstallDir to your User PATH." -ForegroundColor Green
    } else {
        Write-Host "[3/4] User PATH already includes $InstallDir." -ForegroundColor Green
    }
    $SessionParts = @()
    if (-not [string]::IsNullOrWhiteSpace($env:Path)) {
        $SessionParts = @($env:Path -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    }
    $InSessionPath = $false
    foreach ($sp in $SessionParts) {
        if ($sp.TrimEnd('\').ToLowerInvariant() -eq $NormalizedInstall) {
            $InSessionPath = $true
            break
        }
    }
    if (-not $InSessionPath) {
        $env:Path = "$InstallDir;$env:Path"
    }
}

# Create a Start Menu shortcut so Windows users can launch Orchestria without opening a shell first
if (-not $NoShortcut) {
    try {
        $StartMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
        if (Test-Path $StartMenuDir) {
            $ShortcutPath = Join-Path $StartMenuDir "Orchestria.lnk"
            $Wsh = New-Object -ComObject WScript.Shell
            $Shortcut = $Wsh.CreateShortcut($ShortcutPath)
            $WtCmd = Get-Command "wt.exe" -ErrorAction SilentlyContinue
            if ($WtCmd) {
                $Shortcut.TargetPath = $WtCmd.Source
                $Shortcut.Arguments = "`"$BinaryPath`""
            } else {
                $Shortcut.TargetPath = $BinaryPath
            }
            $Shortcut.WorkingDirectory = $env:USERPROFILE
            $Shortcut.Description = "Orchestria — Tune your headphones across apps. Play and organize your music from the terminal."
            $Shortcut.Save()
        }
    } catch {
        # Shortcut creation is optional and non-fatal
    }
}

Write-Host "[4/4] Running Sound Engine pre-flight check..." -ForegroundColor Yellow
Write-Host ""
try {
    & $BinaryPath doctor --brief
} catch {
    # Non-fatal if preflight encounters an unexpected host condition
}

Write-Host ""
Write-Host "Done! Open a new terminal (or search 'Orchestria' in Start Menu) and run:" -ForegroundColor Green
Write-Host "    orchestria" -ForegroundColor White
Write-Host "On first launch, the guided Setup Wizard will configure System-Wide EQ (1-click VB-Cable) and media helpers automatically." -ForegroundColor DarkGray
