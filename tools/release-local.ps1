# Publishes a new version of Grindwatch from this PC, the common market server: sets the version,
# builds the exe, puts it with its SHA-256 and the notes into %APPDATA%\Grindwatch\release (the
# market server offers it there as update and download, see market_server::release_files),
# commits and tags the version, installs it here and saves the code to OneDrive.
#
#   powershell -ExecutionPolicy Bypass -File tools\release-local.ps1 1.3.3
#   powershell -ExecutionPolicy Bypass -File tools\release-local.ps1 1.3.3 -NoInstall
#
# Every running Grindwatch from 1.3.85 on shows the update button within seconds (its update line,
# see update::listen), older ones within the hour (at once after a restart or "Nach Updates
# suchen"). Needs cargo with the x86_64-pc-windows-gnu toolchain.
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
# Never without the version on offer: a branch from before it would take back what is live, and
# with it the fix of a version taken back (1.3.109 and 1.3.110 hung at the start, see
# update::BANNED).
if (Test-Path $offered) {
    $live = 'v' + (Get-Content $offered -Raw).Trim()
    git rev-parse -q --verify "$live^{commit}" | Out-Null
    if ($LASTEXITCODE -eq 0) {
        git merge-base --is-ancestor $live HEAD
        if ($LASTEXITCODE -ne 0) { throw "$live ist live, aber nicht in diesem Stand: erst git merge $live" }
    }
}

# 1. The version, committed and tagged (only Cargo.toml and Cargo.lock; what other sessions have
#    not committed yet stays as it is and does not go out).
$utf8 = New-Object System.Text.UTF8Encoding($false)
# Temporary files of this run alone: two runs at once (three sessions started 1.3.158 within 18
# seconds) shared one index file, the end of one run deleted it in the middle of another, and that
# one committed an empty tree as its version and tagged it.
$tmpBase = Join-Path $env:TEMP "grindwatch-release-$PID"
$last = git describe --tags --abbrev=0 --match 'v*' 2>$null
# The commit titles through a file, read as UTF-8: PowerShell 5.1 reads what a program prints in
# the code page of the console (850 on a German Windows) and made "H├ñnger" of "Hänger" in the
# notes of every release up to 1.3.57.
$logFile = "$tmpBase-log.txt"
if ($last) { git log --no-merges --format='- %s' --output="$logFile" "$last..HEAD" } else { git log --no-merges --format='- %s' -n 20 --output="$logFile" }
$log = [IO.File]::ReadAllLines($logFile, $utf8)
Remove-Item $logFile -ErrorAction SilentlyContinue
# Box-drawing signs, the replacement sign or "Ã" before a second sign: the text went through a
# wrong code page somewhere. Stop before anything is committed or offered.
$wrongCode = '[' + [char]0x2500 + '-' + [char]0x259F + [char]0xFFFD + ']|' + [char]0xC3 + '[' + [char]0x80 + '-' + [char]0xBF + ']'
if (($log -join "`n") -match $wrongCode) { throw "Die Notizen sind falsch kodiert:`n$($log -join "`n")" }
$setVersion = @{
    'Cargo.toml' = { param($t) ([regex]'(?m)^version = ".*"').Replace($t, "version = `"$Version`"", 1) }
    'Cargo.lock' = { param($t) ([regex]'(name = "grindwatch"\r?\nversion = )"[^"]*"').Replace($t, "`${1}`"$Version`"", 1) }
}
# Only the version line goes into the commit: the files as last committed with the new version,
# through an index of its own. Other changes to them in this folder (a new dependency of another
# session) stay uncommitted in the folder and in its index.
$base = (git rev-parse HEAD).Trim()
$tmpIndex = "$tmpBase-index"
$env:GIT_INDEX_FILE = $tmpIndex
git read-tree $base
$blobs = @{}
$old = @{}
foreach ($f in $setVersion.Keys) {
    # The blob as committed, byte for byte (through cmd: PowerShell would re-encode the text).
    $tmp = "$tmpBase-$f"
    cmd /c "git cat-file -p ${base}:$f > `"$tmp`""
    $old[$f] = (git rev-parse "${base}:$f").Trim()
    [IO.File]::WriteAllText($tmp, (& $setVersion[$f] ([IO.File]::ReadAllText($tmp))), $utf8)
    $blobs[$f] = (git hash-object -w --no-filters $tmp).Trim()
    Remove-Item $tmp -ErrorAction SilentlyContinue
    git update-index --cacheinfo "100644,$($blobs[$f]),$f"
    if ($LASTEXITCODE -ne 0) { Remove-Item Env:GIT_INDEX_FILE; Remove-Item $tmpIndex -ErrorAction SilentlyContinue; throw "Version in $f nicht eingetragen" }
}
$tree = (git write-tree).Trim()
Remove-Item Env:GIT_INDEX_FILE
Remove-Item $tmpIndex -ErrorAction SilentlyContinue
# The version commit changes nothing but the version: a tree that lacks or changes anything else
# never becomes a version (the empty tree of 1.3.158 would have gone out as one).
$changed = @(git diff-tree -r --name-only $base $tree)
$other = @($changed | Where-Object { $_ -notin @('Cargo.toml', 'Cargo.lock') })
if (-not $tree -or $LASTEXITCODE -ne 0 -or $other.Count -gt 0) { throw "Der Versions-Commit würde mehr als die Version ändern ($($other.Count) Dateien, z. B. $($other | Select-Object -First 3)); nichts committet" }
$who = @('-c', 'user.name=I-Am-Machine', '-c', 'user.email=42501520+I-am-Machine@users.noreply.github.com')
$commit = (git @who commit-tree $tree -p $base -m "Version $Version").Trim()
if (-not $commit) { throw "Versions-Commit fehlgeschlagen" }
# The tag first, never over an existing one: it is what tells two runs of the same number apart.
# The second run stops here, before its folder, its branch or the other run's tag change (with
# -f the later run took the earlier one's tag, 1.3.148 and 1.3.158). A run that broke off after
# this point leaves its tag: take the next number, or delete the tag when nothing went out.
$tagged = git @who tag -a "v$Version" -m "Version $Version" $commit 2>&1
if ($LASTEXITCODE -ne 0) {
    $there = git rev-parse -q --verify --short "v$Version^{commit}" 2>$null
    if ($there) { throw "v$Version gibt es schon ($there): eine andere Session veröffentlicht diese Nummer, oder ein früherer Lauf brach ab. Nichts geändert; die nächste freie Nummer nehmen." }
    throw "Tag v$Version nicht angelegt, nichts geändert: $tagged"
}
git update-ref -m "Version $Version" HEAD $commit $base
if ($LASTEXITCODE -ne 0) { git tag -d "v$Version" | Out-Null; throw "Der Stand hat sich während des Laufs geändert; nichts geändert" }
# The folder gets the new version too, the rest of its changes stays; the folder's index takes
# the new file where nothing else was staged for it.
foreach ($f in $setVersion.Keys) {
    [IO.File]::WriteAllText("$repo\$f", (& $setVersion[$f] ([IO.File]::ReadAllText("$repo\$f"))), $utf8)
    $staged = ((git ls-files -s -- $f) -split '\s+')[1]
    if ($staged -eq $old[$f]) { git update-index --cacheinfo "100644,$($blobs[$f]),$f" }
}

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
