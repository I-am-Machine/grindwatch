#!/bin/bash
# The release on the Linux VM, as tools/release-local.ps1 does it on the PC (docs/RELEASE.md):
#   tools/vm/release.sh 1.3.255
# 1. The version commit (Cargo.toml and Cargo.lock only, "Version N") and its tag, never over an
#    existing one: the tag is the lock other runs wait on.
# 2. The test gate (tools/vm/vm-gate.sh: every test program against fixtures and data.grf).
# 3. The Windows program (cross-built, x86_64-pc-windows-gnu), checked to be a Windows exe.
# 4. The files on offer into the server's release folder (/srv/grindwatch/release): the source
#    zip of exactly this version, Grindwatch.exe, its SHA-256, notizen.md (the commit titles since
#    the last version), version.txt last, so the server never offers a version whose exe is not
#    there yet. The server picks it up within 2 s.
# No exe test in the market here (tests/market_exe.rs needs Windows OCR): the tracker on the
# operator's PC tests the release before it goes out by itself (docs/marktserver.md, "Getestet").
# Red: version commit and tag are taken back, nothing is offered.
set -u
V="${1:?Version, z. B. 1.3.255}"
REPO=/root/grindwatch
REL=/srv/grindwatch/release
GATE=/root/vm-gate.sh
WHO=(-c user.name=I-Am-Machine -c user.email=42501520+I-am-Machine@users.noreply.github.com)
cd "$REPO"
. /root/.cargo/env
[ -z "$(git status --porcelain)" ] || { echo "Arbeitskopie nicht sauber: nichts gemacht"; git status --short | head; exit 1; }
cur=$(grep -m1 '^version = "' Cargo.toml | sed 's/^version = "\(.*\)"$/\1/')
python3 -c 'import sys; a=tuple(map(int,sys.argv[1].split("."))); b=tuple(map(int,sys.argv[2].split("."))); sys.exit(0 if a>b else 1)' "$V" "$cur" || { echo "$V ist nicht neuer als $cur in Cargo.toml"; exit 1; }
if git rev-parse -q --verify "refs/tags/v$V" >/dev/null; then echo "Tag v$V gibt es schon: nichts gemacht"; exit 1; fi
last=$(git describe --tags --abbrev=0 --match 'v*' 2>/dev/null || echo "")
if [ -n "$last" ]; then titles=$(git log --no-merges --format='- %s' "$last..HEAD" | head -20); else titles=$(git log --no-merges --format='- %s' -n 20); fi
notes=$(printf '## Neu in %s\n\n%s\n' "$V" "$titles")

# 1. The version, committed and tagged.
sed -i "0,/^version = \".*\"/s//version = \"$V\"/" Cargo.toml
python3 - "$V" <<'EOF'
import re, sys
v = sys.argv[1]
p = "Cargo.lock"
s = open(p, encoding="utf-8").read()
s2 = re.sub(r'(name = "grindwatch"\nversion = )"[^"]*"', lambda m: m.group(1) + '"' + v + '"', s, count=1)
if s2 == s:
    sys.exit("Cargo.lock: Version nicht eingetragen")
open(p, "w", encoding="utf-8", newline="\n").write(s2)
EOF
[ $? -eq 0 ] || { git checkout -q -- Cargo.toml Cargo.lock; exit 1; }
base=$(git rev-parse HEAD)
git "${WHO[@]}" commit -q -m "Version $V" -- Cargo.toml Cargo.lock || { git checkout -q -- Cargo.toml Cargo.lock; echo "Versions-Commit fehlgeschlagen"; exit 1; }
git tag "v$V" || { git reset -q --hard "$base"; echo "Tag v$V nicht gesetzt"; exit 1; }
undo() {
  git tag -d "v$V" >/dev/null 2>&1
  git reset -q --hard "$base"
  echo "$1 (Version und Tag zurückgenommen, nichts angeboten)"
  exit 1
}
echo "Version $V committet und getaggt ($(git rev-parse --short HEAD)), Notizen:"
echo "$notes"

# 2. The test gate.
echo "TESTS $(date +%T)"
"$GATE" > /root/gate-release.log 2>&1
if grep -q -E '^EXIT [1-9]|^test result: FAILED|nicht gestartet' /root/gate-release.log || ! grep -q '^TESTS-ENDE' /root/gate-release.log; then
  grep -E '^(BUILD|TESTS|EXIT|test result|test .* FAILED)' /root/gate-release.log | tail -30
  undo "Tests rot (siehe /root/gate-release.log)"
fi
grep -h '^test result' /root/gate-release.log | awk '{p+=$4; f+=$6; i+=$8} END {print "Tests: " p " bestanden, " f " rot, " i " übersprungen"}'

# 3. The Windows program.
echo "BUILD $(date +%T)"
cargo build --release --locked --target x86_64-pc-windows-gnu > /root/build-release.log 2>&1 || undo "Windows-Build rot (siehe /root/build-release.log)"
built="$REPO/target/x86_64-pc-windows-gnu/release/grindwatch.exe"
[ "$(head -c 2 "$built")" = "MZ" ] || undo "$built ist kein Windows-Programm"

# 4. The files on offer; version.txt last.
mkdir -p "$REL"
src="grindwatch-$V-source.zip"
git archive --format=zip --prefix="grindwatch-$V/" -o "$REL/$src" "v$V" || undo "Quellcode-Zip nicht angelegt"
cp "$built" "$REL/Grindwatch.exe"
hash=$(sha256sum "$REL/Grindwatch.exe" | cut -d' ' -f1)
printf '%s  Grindwatch.exe\n' "$hash" > "$REL/Grindwatch.exe.sha256"
printf '%s' "$notes" > "$REL/notizen.md"
printf '%s\n' "$V" > "$REL/version.txt"
find "$REL" -maxdepth 1 -name 'grindwatch-*-source.zip' ! -name "$src" -delete
chown -R grindwatch:grindwatch "$REL"
echo "Angeboten: Grindwatch $V (SHA-256 $hash), Quellcode $src, $(stat -c %s "$REL/Grindwatch.exe") Bytes, $(date +%T)"

# 5. The server on this machine runs the same version: the Linux build and the service restart
#    (tools/vm/install.sh; the update lines of the trackers come back by themselves).
echo "SERVER $(date +%T)"
cargo build --release > /root/build-server.log 2>&1 || { echo "Linux-Build des Servers rot (siehe /root/build-server.log); die Version ist angeboten, der Server läuft weiter mit der alten"; exit 1; }
bash "$REPO/tools/vm/install.sh" | tail -2
