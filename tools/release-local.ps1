# Publishes a new version of Grindwatch from this PC, the common market server: sets the version,
# builds the exe, puts it with its SHA-256, the notes and the source code (a zip of the tag) into
# %APPDATA%\Grindwatch\release (the
# market server offers it there as update and download, see market_server::release_files),
# commits and tags the version, installs it here and saves the code to OneDrive.
#
#   powershell -ExecutionPolicy Bypass -File tools\release-local.ps1 1.3.3
#   powershell -ExecutionPolicy Bypass -File tools\release-local.ps1 1.3.3 -NoInstall
#   powershell -ExecutionPolicy Bypass -File tools\release-local.ps1 1.3.3 -Name markt
#
# Before anything is committed, every test of the crate runs on a clean copy of HEAD (step 0); a
# red test, or a test that would skip for want of its pictures or the game, ends the release
# there. Runs straight from a worktree under .claude\worktrees too (no private copy of this
# script); -Name gives the clean copy and the build folder names of their own
# (grindwatch-release-<Name>, target-release-<Name>).
#
# Every running Grindwatch from 1.3.85 on shows the update button within seconds (its update line,
# see update::listen), older ones within the hour (at once after a restart or "Nach Updates
# suchen"). Needs cargo with the x86_64-pc-windows-gnu toolchain.
param(
    [Parameter(Mandatory = $true)][string]$Version,
    [switch]$NoInstall,
    [string]$Name = ''
)
# Native programs write progress to stderr; errors are checked by hand.
$ErrorActionPreference = 'Continue'
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "Version wie 1.3.3 angeben" }
if ($Name -notmatch '^[A-Za-z0-9-]*$') { throw "Name nur aus Buchstaben, Ziffern und -" }
$repo = Split-Path -Parent $PSScriptRoot
Set-Location $repo
# The whole run below normal on the top quarter of the processors (threads 12 to 15 of 16, as
# tools/lowprio.rs gives every cargo run on this PC): cargo, the test programs and their test
# runs of the tracker inherit both from this process (Windows passes BELOW_NORMAL and the
# processors on to every child started without its own); rustc goes down to idle through
# tools/lowprio.rs. At normal priority the tests and the build took all 16 threads for about
# 6 minutes (23.10.2026: 98 to 100 % CPU during 1.3.243 and 1.3.244). Below normal on all
# processors was not enough: the game clients in the background run at idle by themselves (only
# the one in front at normal), so the release still went before them, and the three test runs of
# the tracker raised themselves above normal (24.10.2026, 1.3.249: up to 100 % CPU, every client
# lagged). With 5 of the 8 cores free it still stuttered (1.3.250); now 6 stay free for the
# clients, the tracker and Windows, and the test runs stay below normal
# (platform::reading_process_priority). The tracker installed in step 4 raises itself and takes
# all processors again.
$all = (Get-Process -Id $PID).ProcessorAffinity
$share = [int64]0
$bits = @(0..63 | Where-Object { ([int64]$all -shr $_) -band 1 })
$take = [math]::Max(2, [math]::Floor($bits.Count / 4) - ([math]::Floor($bits.Count / 4) % 2))
if ($bits.Count -ge 4) { $bits[($bits.Count - $take)..($bits.Count - 1)] | ForEach-Object { $share = $share -bor ([int64]1 -shl $_) } } else { $share = [int64]$all }
(Get-Process -Id $PID).PriorityClass = [Diagnostics.ProcessPriorityClass]::BelowNormal
(Get-Process -Id $PID).ProcessorAffinity = [IntPtr]$share
# The folder with the checkout, the test data and the build folders: the main checkout's parent,
# also when this runs in a worktree (whose common git folder is the main checkout's).
$common = [IO.Path]::GetFullPath((git rev-parse --path-format=absolute --git-common-dir).Trim())
$folder = Split-Path -Parent (Split-Path -Parent $common)
$suffix = if ($Name) { "-$Name" } else { '' }
$clean = Join-Path $folder "grindwatch-release$suffix"
$target = Join-Path $folder "target-release$suffix"
$fixtures = Join-Path $folder 'grindwatch-data\fixtures'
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

$utf8 = New-Object System.Text.UTF8Encoding($false)
# A number taken already ends the run at once.
$taken = git rev-parse -q --verify --short "v$Version^{commit}" 2>$null
if ($taken) { throw "v$Version gibt es schon ($taken): die nächste freie Nummer nehmen" }

if (-not (Test-Path $fixtures)) { throw "Testdaten fehlen: $fixtures (grindwatch-data neben dem Checkout auschecken)" }

# 1. The version, committed and tagged (only Cargo.toml and Cargo.lock; what other sessions have
#    not committed yet stays as it is and does not go out). Before the tests: the tag is the lock
#    the other sessions wait on while the tests run (a run of about 6 minutes; in the first runs with tests
#    they ran first, and three times, 1.3.165 to 1.3.167, another session released the next
#    number meanwhile).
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
# this point (closed during the tests) leaves its tag and version commit: when nothing went out,
# git tag -d v<N> and move the branch back to the commit before "Version <N>".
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


# Taken back when the tests, the build or the built exe fail: the tag, the version commit (the
# branch back where it was) and the version line in the folder's files and index. Nothing was
# offered then.
$unsetVersion = @{
    'Cargo.toml' = { param($t) ([regex]('(?m)^version = "' + [regex]::Escape($Version) + '"')).Replace($t, "version = `"$current`"", 1) }
    'Cargo.lock' = { param($t) ([regex]('(name = "grindwatch"\r?\nversion = )"' + [regex]::Escape($Version) + '"')).Replace($t, "`${1}`"$current`"", 1) }
}
function Undo-Version([string]$why) {
    git worktree remove --force $clean 2>$null | Out-Null
    git tag -d "v$Version" 2>$null | Out-Null
    git update-ref -m "Version $Version zurückgenommen" HEAD $base $commit 2>$null
    foreach ($f in $unsetVersion.Keys) {
        [IO.File]::WriteAllText("$repo\$f", (& $unsetVersion[$f] ([IO.File]::ReadAllText("$repo\$f"))), $utf8)
        $staged = ((git ls-files -s -- $f) -split '\s+')[1]
        if ($staged -eq $blobs[$f]) { git update-index --cacheinfo "100644,$($old[$f]),$f" }
    }
    throw $why
}

# 1b. The tests, on a clean copy of what goes out (the version commit): library, program and the
#    tests folder, with the test pictures (grindwatch-data) and the game required, in a data
#    folder of their own (never the one of the tracker running here), all test programs at once.
#    A red test ends the release: version commit and tag are taken back, nothing is built or
#    offered. Up to 1.3.167 no release
#    ran a test: six tests had been red for days, one of them over a real fault.
git worktree remove --force $clean 2>$null | Out-Null
git worktree prune
git worktree add --detach $clean "v$Version" 2>$null | Out-Null
if (-not (Test-Path (Join-Path $clean 'Cargo.toml'))) { Undo-Version "Saubere Kopie in $clean fehlt" }
$testHome = Join-Path $env:TEMP "grindwatch-release-tests$suffix"
Remove-Item -Recurse -Force $testHome -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $testHome | Out-Null
$testLog = Join-Path $folder "tests-release$suffix.txt"
$env:CARGO_TARGET_DIR = Join-Path $folder 'target-release-tests'
$env:GRINDWATCH_FIXTURES = $fixtures
$env:GRINDWATCH_REQUIRE_FIXTURES = '1'
$env:GRINDWATCH_HOME = $testHome
$env:CARGO_MANIFEST_DIR = $clean
Remove-Item Env:GRINDWATCH_WRITE_ANLEITUNG -ErrorAction SilentlyContinue
Write-Host "Tests laufen auf $clean (etwa 3 Minuten), Ausgabe in $testLog"
# Built with optimization, in the tests' build folder only (the sessions' own builds stay as they
# are): the tests do a lot of picture work, and unoptimized all of them one after another took
# about 10 minutes (17.10.2026); optimized and all test programs at once about 1, and the build
# of the crate 1 instead of 1.5 to 2. Overflow checks and debug assertions stay on.
$optimized = "--config `"profile.dev.opt-level=1`" --config `"profile.dev.package.'*'.opt-level=2`""
Push-Location $clean
# Through cmd: PowerShell 5.1 would turn every line cargo writes to stderr into an error record.
cmd /c "cargo --config `"http.proxy=''`" $optimized test --locked --no-run > `"$testLog`" 2>&1"
$testsOk = $LASTEXITCODE -eq 0
Pop-Location
$programs = @([IO.File]::ReadAllLines($testLog, $utf8) | ForEach-Object { if ($_ -match '^\s*Executable (.+?) \((.+)\)\s*$') { [pscustomobject]@{ Name = $Matches[1]; Exe = $Matches[2] } } })
if (-not $programs.Count) { $testsOk = $false }
# Every test program at once, each with its tests on all cores this run has, as cargo would start
# them one after another (from the crate's folder); a program that has not ended after 15 minutes
# hangs and counts as failed. The outputs go into one log, in cargo's form. Only the tests of the
# tracker against pictures (tests/market_exe.rs) are not among them: they run the tracker on the
# clock, and on 3 cores beside the 1,000 tests of the library it read the item window of a store
# only after 16 to 28 seconds, the store had been gone for more than 8 seconds by then
# (market_ocr::RELEASE_GAP_SECS) and the row was dropped (four gates red after 1.3.250,
# 24.10.2026). They run once, on the exe as it goes out (step 2b).
$runDir = Join-Path $folder "tests-release$suffix"
Remove-Item -Recurse -Force $runDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $runDir | Out-Null
# A program linked a moment ago can refuse to start for a few seconds: the 76 MB update_e2e
# program, written just before, failed with "Zugriff verweigert" (1.3.246, 23.10.2026) and started
# fine a few minutes later, at either priority. Tried again for about 20 seconds; a program that
# does not start counts as failed.
function Start-Tests($p, [string]$out) {
    $why = ''
    for ($i = 0; $i -lt 10; $i++) {
        try {
            return Start-Process -FilePath $p.Exe -WorkingDirectory $clean -RedirectStandardOutput $out -RedirectStandardError "$out.err" -NoNewWindow -PassThru -ErrorAction Stop
        } catch {
            $why = $_.Exception.Message
            Start-Sleep -Seconds 2
        }
    }
    Write-Host "$($p.Name) startet nicht: $why"
    return $null
}
function Start-All($list) {
    @(foreach ($p in $list) {
        $out = Join-Path $runDir (($p.Name -replace '[^A-Za-z0-9]+', '_') + '.txt')
        $proc = Start-Tests $p $out
        # PowerShell 5.1 knows the exit code only of a process whose handle was taken while it ran.
        if ($proc) { $null = $proc.Handle }
        [pscustomobject]@{ Name = $p.Name; Exe = $p.Exe; Proc = $proc; Out = $out }
    })
}
# An output file is read while others still hold it: right after a program ended, PowerShell
# keeps its file open for a moment, and a plain read failed ("von einem anderen Prozess
# verwendet"); the library's 905 tests went missing from the log of 1.3.176 (they had passed).
function Read-Shared([string]$path) {
    for ($i = 0; $i -lt 40; $i++) {
        try {
            $fs = [IO.File]::Open($path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
            try { return (New-Object IO.StreamReader($fs, $utf8)).ReadToEnd() } finally { $fs.Dispose() }
        } catch { Start-Sleep -Milliseconds 250 }
    }
    return $null
}
function Wait-All($running) {
    $deadline = (Get-Date).AddMinutes(15)
    $ok = $true
    foreach ($r in $running) {
        $left = [Math]::Max(0, [int]($deadline - (Get-Date)).TotalMilliseconds)
        $note = ''
        if (-not $r.Proc) {
            $ok = $false
            $note = "`ntest $($r.Name) ... FAILED`n(startete nicht)`n"
        } elseif (-not $r.Proc.WaitForExit($left)) {
            cmd /c "taskkill /T /F /PID $($r.Proc.Id) >nul 2>&1"
            $ok = $false
            $note = "`ntest $($r.Name) ... FAILED`n(nach 15 Minuten nicht beendet)`n"
        } elseif ($r.Proc.ExitCode -ne 0) {
            $ok = $false
        }
        $out = Read-Shared $r.Out
        $err = Read-Shared "$($r.Out).err"
        # A program whose result line is not in its output counts as failed: its outcome is unknown.
        if ($null -eq $out -or $out -notmatch '(?m)^test result: ') {
            $ok = $false
            $note += "`ntest $($r.Name) ... FAILED`n(keine Ergebniszeile in seiner Ausgabe $($r.Out))`n"
        }
        [IO.File]::AppendAllText($testLog, "     Running $($r.Name) ($($r.Exe))`n" + $out + $err + $note, $utf8)
    }
    $ok
}
$exeTest = $programs | Where-Object { $_.Name -match 'market_exe\.rs$' } | ForEach-Object { $_.Exe } | Select-Object -First 1
if (-not (Wait-All (Start-All @($programs | Where-Object { $_.Name -notmatch 'market_exe\.rs$' })))) { $testsOk = $false }
Remove-Item Env:GRINDWATCH_HOME, Env:GRINDWATCH_REQUIRE_FIXTURES, Env:GRINDWATCH_FIXTURES, Env:CARGO_MANIFEST_DIR -ErrorAction SilentlyContinue
$lines = if (Test-Path $testLog) { [IO.File]::ReadAllLines($testLog, $utf8) } else { @() }
$failed = @($lines | ForEach-Object { if ($_ -match '^test (.+) \.\.\. FAILED$') { $Matches[1] } } | Sort-Object -Unique)
$summary = @($lines | Where-Object { $_ -match '^test result: ' })
# The test programs of this copy, not of another run in the same build folder: cargo shares one
# test program between copies of the crate and takes it as fresh by the files' times.
$fresh = @($lines | Where-Object { $_ -match '^\s*Compiling grindwatch v' -and $_.Contains($clean) })
if (-not $testsOk) {
    $why = if ($failed.Count) { "Rote Tests:`n  " + ($failed -join "`n  ") } else { ($lines | Select-Object -Last 30) -join "`n" }
    Undo-Version "Tests nicht bestanden: kein Release (Version und Tag zurückgenommen, nichts angeboten).`n$why`nGanze Ausgabe: $testLog"
}
if (-not $fresh.Count) {
    Undo-Version "Die Tests liefen nicht auf $clean (grindwatch wurde nicht neu gebaut, ein anderer Lauf im selben Build-Ordner?): noch einmal starten. Ausgabe: $testLog"
}
$passed = ($summary | ForEach-Object { if ($_ -match '(\d+) passed') { [int]$Matches[1] } else { 0 } } | Measure-Object -Sum).Sum
Write-Host "Tests bestanden: $passed Tests in $($summary.Count) Testprogrammen"
# A session with a script from before the lock may have released while the tests ran (1.3.165
# to 1.3.167 went live during the first runs with tests): a version without it would take it back.
$liveNow = if (Test-Path $offered) { (Get-Content $offered -Raw).Trim() } else { '' }
if ($liveNow -and $liveNow -ne $Version) {
    git merge-base --is-ancestor "v$liveNow" HEAD 2>$null
    if ($LASTEXITCODE -ne 0) { Undo-Version "Während der Tests ging $liveNow live: erst git merge v$liveNow, dann neu starten (Version und Tag zurückgenommen)" }
}

# 2. The build, from a clean copy of that commit: several sessions work in this folder, and a
#    half-done change of one must never reach the players. The global git config may name a
#    proxy that is not running; cargo would use it, so it is switched off for this build.
git worktree remove --force $clean 2>$null | Out-Null
git worktree prune
git worktree add --detach $clean "v$Version" | Out-Null
if (-not (Test-Path (Join-Path $clean 'Cargo.toml'))) { Undo-Version "Saubere Kopie in $clean fehlt" }
$env:CARGO_TARGET_DIR = $target
Push-Location $clean
cargo --config "http.proxy=''" build --release --locked
$ok = $LASTEXITCODE -eq 0
Pop-Location
git worktree remove --force $clean | Out-Null
if (-not $ok) { Undo-Version "Build fehlgeschlagen (Version und Tag zurückgenommen)" }
$built = Join-Path $env:CARGO_TARGET_DIR 'release\grindwatch.exe'
$head = [IO.File]::ReadAllBytes($built)[0..1]
if ($head[0] -ne 0x4D -or $head[1] -ne 0x5A) { Undo-Version "$built ist kein Windows-Programm" }

# 2b. The program as it goes out, in the market: the tests of tests/market_exe.rs (built in step
#     1b) start this exe with market pictures instead of game windows and a market server of
#     their own; the rows of the store must arrive, also after a start in front of the store and
#     over a restart. Red: version and tag are taken back, nothing is offered. One test after
#     another: each starts the tracker on the clock, and four of them at once on the 2 cores of
#     this run took 540 instead of 150 seconds and four came out red (24.10.2026).
if (-not $exeTest -or -not (Test-Path $exeTest)) { Undo-Version "Test der exe (market_exe) nicht gefunden in ${testLog}: nichts angeboten" }
$exeLog = Join-Path $folder "tests-release-exe$suffix.txt"
Remove-Item -Recurse -Force $testHome -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $testHome | Out-Null
$env:GRINDWATCH_TEST_EXE = $built
$env:GRINDWATCH_FIXTURES = $fixtures
$env:GRINDWATCH_REQUIRE_FIXTURES = '1'
$env:GRINDWATCH_HOME = $testHome
Write-Host "Die gebaute exe im Markt (einige Minuten), Ausgabe in $exeLog"
cmd /c "`"$exeTest`" --test-threads=1 > `"$exeLog`" 2>&1"
$exeOk = $LASTEXITCODE -eq 0
Remove-Item Env:GRINDWATCH_TEST_EXE, Env:GRINDWATCH_HOME, Env:GRINDWATCH_REQUIRE_FIXTURES, Env:GRINDWATCH_FIXTURES -ErrorAction SilentlyContinue
$exeLines = if (Test-Path $exeLog) { [IO.File]::ReadAllLines($exeLog, $utf8) } else { @() }
if (-not $exeOk -or -not ($exeLines | Where-Object { $_ -match '^test result: ok\. [1-9]' })) {
    Undo-Version "Die gebaute exe hat den Markt-Test nicht bestanden: nichts angeboten, Version und Tag zurückgenommen.`n$(($exeLines | Select-Object -Last 30) -join "`n")`nGanze Ausgabe: $exeLog"
}
Write-Host "Die gebaute exe liefert Ladenzeilen an den Marktserver"

# 3. The files on offer; version.txt last, so the server never offers a version whose exe is
#    not there yet.
$notes = "## Neu in $Version`n`n" + (($log | Select-Object -First 20) -join "`n") + "`n"
New-Item -ItemType Directory -Force $release | Out-Null
# The source code of exactly this version, for the download page (market_server::source_asset);
# first, so a failure leaves the version on offer as it was.
$source = "grindwatch-$Version-source.zip"
git archive --format=zip --prefix="grindwatch-$Version/" -o (Join-Path $release $source) "v$Version"
if ($LASTEXITCODE -ne 0 -or -not (Test-Path (Join-Path $release $source))) { Undo-Version "Quellcode-Zip nicht angelegt: nichts angeboten, Version und Tag zurückgenommen" }
Copy-Item $built (Join-Path $release 'Grindwatch.exe') -Force
$hash = (Get-FileHash (Join-Path $release 'Grindwatch.exe') -Algorithm SHA256).Hash.ToLower()
[IO.File]::WriteAllText((Join-Path $release 'Grindwatch.exe.sha256'), "$hash  Grindwatch.exe`n", $utf8)
[IO.File]::WriteAllText((Join-Path $release 'notizen.md'), $notes, $utf8)
[IO.File]::WriteAllText($offered, "$Version`n", $utf8)
Get-ChildItem $release -Filter 'grindwatch-*-source.zip' | Where-Object { $_.Name -ne $source } | Remove-Item -Force -ErrorAction SilentlyContinue
Write-Host "Angeboten: Grindwatch $Version (SHA-256 $hash), Quellcode $source"
Write-Host $notes

# 4. Install here: the running exe is set aside, the new one takes its place and takes over.
if (-not $NoInstall) {
    $prog = Join-Path $env:LOCALAPPDATA 'Programs\Grindwatch'
    $exe = Join-Path $prog 'Grindwatch.exe'
    $alt = Join-Path $prog 'Grindwatch.alt.exe'
    if (Test-Path $alt) { Remove-Item $alt -Force -ErrorAction SilentlyContinue }
    if (Test-Path $exe) { Rename-Item $exe 'Grindwatch.alt.exe' }
    Copy-Item $built $exe
    # Not below normal on 3 cores like this run, also for a tracker that would keep both.
    (Get-Process -Id $PID).PriorityClass = [Diagnostics.ProcessPriorityClass]::Normal
    (Get-Process -Id $PID).ProcessorAffinity = $all
    Start-Process $exe
    Write-Host "Installiert und gestartet: $exe"
}

# 5. The code to OneDrive: the whole history of both repositories as bundles.
$save = Join-Path $env:OneDrive 'Grindwatch-Sicherung'
New-Item -ItemType Directory -Force $save | Out-Null
git bundle create (Join-Path $save 'grindwatch.bundle') --all 2>$null
$dataRepo = Join-Path $folder 'grindwatch-data'
if (Test-Path (Join-Path $dataRepo '.git')) { git -C $dataRepo bundle create (Join-Path $save 'grindwatch-data.bundle') --all 2>$null }
Write-Host "Code gesichert nach $save"
