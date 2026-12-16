<#
.SYNOPSIS
  Oxide-Mesh-Net Installer for Windows (x64 / arm64)

.EXAMPLE
  .\scripts\install.ps1
  .\scripts\install.ps1 -FromDir dist\v1.0.0
  .\scripts\install.ps1 -Uninstall
#>
[CmdletBinding()]
param(
    [string]$Version = "latest",
    [string]$FromDir = "",
    [string]$Repo = "FaezBarghasa/Oxide-mesh-net",
    [switch]$SystemWide,
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"

$InstallRoot = if ($SystemWide) {
    Join-Path $env:ProgramFiles "OxideMesh"
} else {
    Join-Path $env:LOCALAPPDATA "OxideMesh"
}
$BinDir = Join-Path $InstallRoot "bin"
$TaskName = "OxideMeshDaemon"

if ($Uninstall) {
    Write-Host "Uninstalling Oxide-Mesh-Net..."
    Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false -ErrorAction SilentlyContinue
    Get-Process -Name "oxide-daemon" -ErrorAction SilentlyContinue | Stop-Process -Force
    if (Test-Path $InstallRoot) {
        Remove-Item -Recurse -Force $InstallRoot
    }
    Write-Host "Oxide-Mesh-Net removed."
    exit 0
}

$Arch = if ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq "Arm64") { "aarch64" } else { "x86_64" }
$TempDir = $null

try {
    if (-not $FromDir -and (Test-Path "dist\v1.0.0\oxide-daemon.exe")) {
        $FromDir = "dist\v1.0.0"
    }

    if ($FromDir) {
        $SourceDir = (Resolve-Path $FromDir).Path
        Write-Host "Installing from local directory: $SourceDir"
    } else {
        $TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("oxide-install-" + [Guid]::NewGuid().ToString("N"))
        New-Item -ItemType Directory -Force -Path $TempDir | Out-Null
        $ZipPath = Join-Path $TempDir "oxide-windows.zip"
        $Url = if ($Version -eq "latest") {
            "https://github.com/$Repo/releases/latest/download/oxide-mesh-net-windows-$Arch.zip"
        } else {
            "https://github.com/$Repo/releases/download/$Version/oxide-mesh-net-$Version-windows-$Arch.zip"
        }
        Write-Host "Downloading $Url..."
        Invoke-WebRequest -Uri $Url -OutFile $ZipPath -UseBasicParsing
        Expand-Archive -Path $ZipPath -DestinationPath $TempDir -Force
        $SourceDir = $TempDir
    }

    $SumsFile = Join-Path $SourceDir "SHA256SUMS"
    if (Test-Path $SumsFile) {
        Write-Host "Verifying SHA256 checksums..."
        Get-Content $SumsFile | ForEach-Object {
            $parts = $_ -split "\s+"
            if ($parts.Length -ge 2) {
                $expected = $parts[0].ToLower()
                $file = Join-Path $SourceDir $parts[1]
                if (Test-Path $file) {
                    $actual = (Get-FileHash -Path $file -Algorithm SHA256).Hash.ToLower()
                    if ($actual -ne $expected) {
                        throw "Checksum mismatch for $($parts[1]): expected $expected, got $actual"
                    }
                }
            }
        }
    }

    New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
    Copy-Item (Join-Path $SourceDir "oxide-daemon.exe") (Join-Path $BinDir "oxide-daemon.exe") -Force
    Copy-Item (Join-Path $SourceDir "oxide.exe") (Join-Path $BinDir "oxide.exe") -Force

    $Scope = if ($SystemWide) { "Machine" } else { "User" }
    $CurrentPath = [Environment]::GetEnvironmentVariable("Path", $Scope)
    if ($CurrentPath -notlike "*$BinDir*") {
        [Environment]::SetEnvironmentVariable("Path", "$CurrentPath;$BinDir", $Scope)
        $env:Path = "$env:Path;$BinDir"
    }

    $Action = New-ScheduledTaskAction -Execute (Join-Path $BinDir "oxide-daemon.exe")
    $Trigger = New-ScheduledTaskTrigger -AtLogOn
    Register-ScheduledTask -TaskName $TaskName -Action $Action -Trigger $Trigger -Force | Out-Null

    Write-Host "Installed oxide.exe and oxide-daemon.exe to $BinDir."
    Write-Host "Run 'oxide status' or 'oxide up' in a new terminal."
}
finally {
    if ($TempDir -and (Test-Path $TempDir)) {
        Remove-Item -Recurse -Force $TempDir
    }
}
