# Publishes a new version of Grindwatch from this PC, the common market server: sets the version,
# builds the exe, puts it with its SHA-256 and the notes into %APPDATA%\Grindwatch\release (the
# market server offers it there as update and download, see market_server::release_files),
# commits and tags the version, installs it here and saves the code to OneDrive.
#
#   powershell -ExecutionPolicy Bypass -File tools\release-local.ps1 1.3.3
#   powershell -ExecutionPolicy Bypass -File tools\release-local.ps1 1.3.3 -NoInstall
#
# Every running Grindwatch shows the update button within 6 hours (at once after a restart or
# "Nach Updates suchen"). Needs cargo with the x86_64-pc-windows-gnu toolchain.
param(
    [Parameter(Mandatory = $true)][string]$Version,
    [switch]$NoInstall
)
# Native programs write progress to stderr; errors are checked by hand.
$ErrorActionPreference = 'Continue'
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "Version wie 1.3.3 angeben" }
$repo = Split-Path -Parent $PSScriptRoot
Set-Location $repo
$data = Join-Path $env:APPDATA 'Grindwatch'
$release = Join-Path $data 'release'

# Never back: the button offers only newer versions.
$current = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if ([version]$Version -lt [version]$current) { throw "$Version ist älter als $current in Cargo.toml" }
$offered = Join-Path $release 'version.txt'
if ((Test-Path $offered) -and ([version]$Version -le [version](Get-Content $offered -Raw).Trim())) { throw "$Version ist nicht neuer als die angebotene $((Get-Content $offered -Raw).Trim())" }

# 1. The version, committed and tagged (only Cargo.toml and Cargo.lock; what other sessions have
#    not committed yet stays as it is and does not go out).
$utf8 = New-Object System.Text.UTF8Encoding($false)
$last = git describe --tags --abbrev=0 --match 'v*' 2>$null
$log = if ($last) { git log --no-merges --format='- %s' "$last..HEAD" } else { git log --no-merges --format='- %s' -n 20 }
$toml = [IO.File]::ReadAllText("$repo\Cargo.toml")
$toml = ([regex]'(?m)^version = ".*"').Replace($toml, "version = `"$Version`"", 1)
[IO.File]::WriteAllText("$repo\Cargo.toml", $toml, $utf8)
$lock = [IO.File]::ReadAllText("$repo\Cargo.lock")
$lock = ([regex]'(name = "grindwatch"\r?\nversion = )"[^"]*"').Replace($lock, "`${1}`"$Version`"", 1)
[IO.File]::WriteAllText("$repo\Cargo.lock", $lock, $utf8)
git -c user.name=I-Am-Machine -c user.email=42501520+I-am-Machine@users.noreply.github.com commit -q -m "Version $Version" -- Cargo.toml Cargo.lock
git tag -a "v$Version" -m "Version $Version" -f | Out-Null

# 2. The build, from a clean copy of that commit: several sessions work in this folder, and a
#    half-done change of one must never reach the players. The global git config may name a
#    proxy that is not running; cargo would use it, so it is switched off for this build.
$clean = Join-Path (Split-Path -Parent $repo) 'grindwatch-release'
git worktree remove --force $clean 2>$null | Out-Null
git worktree prune
git worktree add --detach $clean "v$Version" | Out-Null
if (-not (Test-Path (Join-Path $clean 'Cargo.toml'))) { throw "Saubere Kopie in $clean fehlt" }
$env:CARGO_TARGET_DIR = Join-Path (Split-Path -Parent $repo) 'target-release'
Push-Location $clean
cargo --config "http.proxy=''" build --release --locked
$ok = $LASTEXITCODE -eq 0
Pop-Location
git worktree remove --force $clean | Out-Null
if (-not $ok) { throw "Build fehlgeschlagen" }
$built = Join-Path $env:CARGO_TARGET_DIR 'release\grindwatch.exe'
$head = [IO.File]::ReadAllBytes($built)[0..1]
if ($head[0] -ne 0x4D -or $head[1] -ne 0x5A) { throw "$built ist kein Windows-Programm" }

# 3. The files on offer; version.txt last, so the server never offers a version whose exe is
#    not there yet.
$notes = "## Neu in $Version`n`n" + (($log | Select-Object -First 20) -join "`n") + "`n"
New-Item -ItemType Directory -Force $release | Out-Null
Copy-Item $built (Join-Path $release 'Grindwatch.exe') -Force
$hash = (Get-FileHash (Join-Path $release 'Grindwatch.exe') -Algorithm SHA256).Hash.ToLower()
[IO.File]::WriteAllText((Join-Path $release 'Grindwatch.exe.sha256'), "$hash  Grindwatch.exe`n", $utf8)
[IO.File]::WriteAllText((Join-Path $release 'notizen.md'), $notes, $utf8)
[IO.File]::WriteAllText($offered, "$Version`n", $utf8)
Write-Host "Angeboten: Grindwatch $Version (SHA-256 $hash)"
Write-Host $notes

# 4. Install here: the running exe is set aside, the new one takes its place and takes over.
if (-not $NoInstall) {
    $prog = Join-Path $env:LOCALAPPDATA 'Programs\Grindwatch'
    $exe = Join-Path $prog 'Grindwatch.exe'
    $alt = Join-Path $prog 'Grindwatch.alt.exe'
    if (Test-Path $alt) { Remove-Item $alt -Force -ErrorAction SilentlyContinue }
    if (Test-Path $exe) { Rename-Item $exe 'Grindwatch.alt.exe' }
    Copy-Item $built $exe
    Start-Process $exe
    Write-Host "Installiert und gestartet: $exe"
}

# 5. The code to OneDrive: the whole history of both repositories as bundles.
$save = Join-Path $env:OneDrive 'Grindwatch-Sicherung'
New-Item -ItemType Directory -Force $save | Out-Null
git bundle create (Join-Path $save 'grindwatch.bundle') --all 2>$null
$dataRepo = Join-Path (Split-Path -Parent $repo) 'grindwatch-data'
if (Test-Path (Join-Path $dataRepo '.git')) { git -C $dataRepo bundle create (Join-Path $save 'grindwatch-data.bundle') --all 2>$null }
Write-Host "Code gesichert nach $save"
