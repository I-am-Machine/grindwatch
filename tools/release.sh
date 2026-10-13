#!/usr/bin/env bash
# Publishes a new version of Grindwatch for the players: bumps the version, builds the
# Windows exe, writes its SHA-256 and creates a GitHub release with both files in the public
# repository I-am-Machine/grindwatch, where the update button of the tracker finds
# it. Pushes no code anywhere: the only writes go to the releases of the public repository, plus
# a local commit and tag of the version bump here (never pushed by this script).
#
#   tools/release.sh 1.2.0                   notes: the commit subjects since the last tag
#   tools/release.sh 1.2.0 notizen.md        notes: this Markdown file (shown in the tracker)
#   tools/release.sh --dry-run 1.2.0         build and checksum only, nothing is sent
#
# Needs: cargo with the x86_64-pc-windows-gnu target, sha256sum, and gh logged in with a token
# that may write releases of the public repository (gh auth status).
set -euo pipefail

REPO="I-am-Machine/grindwatch"
TARGET="x86_64-pc-windows-gnu"
EXE="Grindwatch.exe"

die() {
  echo "Fehler: $*" >&2
  exit 1
}

dry=0
if [[ "${1:-}" == "--dry-run" ]]; then
  dry=1
  shift
fi
version="${1:-}"
notes_file="${2:-}"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || {
  echo "Aufruf: tools/release.sh [--dry-run] <version> [notizen.md]   (z. B. 1.2.0)" >&2
  exit 2
}
tag="v$version"
if [[ -n "$notes_file" ]]; then
  [[ -f "$notes_file" ]] || die "Notizen $notes_file gibt es nicht"
  notes_file="$(cd "$(dirname "$notes_file")" && pwd)/$(basename "$notes_file")"
fi

cd "$(dirname "$0")/.."
api="repos/$REPO/releases"

# Checks first, so a mistake changes nothing.
command -v cargo >/dev/null || die "cargo fehlt"
command -v sha256sum >/dev/null || die "sha256sum fehlt"
current="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)"
newer() { [[ "$1" != "$2" && "$(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -1)" == "$1" ]]; }
# The version may already be set by hand, but never go back: the button only offers newer ones.
[[ "$version" == "$current" ]] || newer "$version" "$current" || die "$version ist älter als $current in Cargo.toml"
if ((!dry)); then
  command -v gh >/dev/null || die "gh (GitHub CLI) fehlt"
  gh auth status >/dev/null 2>&1 || die "gh ist nicht angemeldet (gh auth login)"
  gh api "repos/$REPO" --jq .full_name >/dev/null || die "$REPO ist nicht erreichbar"
  if gh api "$api/tags/$tag" --jq .id >/dev/null 2>&1; then
    die "Release $tag gibt es schon"
  fi
  latest="$(gh api "$api/latest" --jq .tag_name 2>/dev/null || true)"
  if [[ -n "$latest" ]]; then
    newer "$version" "${latest#v}" || die "$version ist nicht neuer als die veröffentlichte $latest"
  fi
fi
if git rev-parse --git-dir >/dev/null 2>&1 && [[ -n "$(git status --porcelain --untracked-files=no -- . ':!Cargo.toml' ':!Cargo.lock')" ]]; then
  echo "Hinweis: Es gibt nicht committete Änderungen; sie kommen mit in die exe." >&2
fi

# 1. Version and build. The exe carries the version in its file properties (build.rs) and in
#    the app (CARGO_PKG_VERSION), which the update check compares with the release tag.
sed -i "0,/^version = \".*\"\$/s//version = \"$version\"/" Cargo.toml
cargo build --release --target "$TARGET"
built="target/$TARGET/release/grindwatch.exe"
[[ "$(head -c 2 "$built")" == "MZ" ]] || die "$built ist kein Windows-Programm"

# 2. The two release files and the notes.
dist="dist/$tag"
mkdir -p "$dist"
cp "$built" "$dist/$EXE"
(cd "$dist" && sha256sum "$EXE" >"$EXE.sha256")
hash="$(cut -d ' ' -f 1 "$dist/$EXE.sha256")"
notes="$dist/notizen.md"
if [[ -n "$notes_file" ]]; then
  cp "$notes_file" "$notes"
else
  last="$(git describe --tags --abbrev=0 --match 'v*' 2>/dev/null || true)"
  {
    echo "## Neu in $version"
    echo
    git log --no-merges --format='- %s' ${last:+"$last..HEAD"} 2>/dev/null | head -n 20
  } >"$notes"
fi
echo "Version $version: $dist/$EXE ($(stat -c %s "$dist/$EXE") Bytes)"
echo "SHA-256: $hash"
echo "Notizen ($notes):"
sed 's/^/  /' "$notes"
if ((dry)); then
  echo "Probelauf: nichts hochgeladen."
  exit 0
fi

# 3. The release: a draft first, so the update check (which never sees drafts) cannot find a
#    release without its files; published once both are up and GitHub confirms the checksum.
id="$(gh api "$api" -f tag_name="$tag" -f name="Grindwatch $version" -F body=@"$notes" -F draft=true --jq .id)"
published=0
drop_draft() {
  if ((!published)) && [[ -n "${id:-}" ]]; then
    gh api -X DELETE "$api/$id" >/dev/null 2>&1 && echo "Entwurf $tag wieder gelöscht." >&2
  fi
}
trap drop_draft EXIT

upload() {
  gh api -X POST -H "Content-Type: $2" "https://uploads.github.com/$api/$id/assets?name=$(basename "$1")" --input "$1" --jq .state
}
[[ "$(upload "$dist/$EXE" application/vnd.microsoft.portable-executable)" == "uploaded" ]] || die "Hochladen von $EXE fehlgeschlagen"
[[ "$(upload "$dist/$EXE.sha256" text/plain)" == "uploaded" ]] || die "Hochladen von $EXE.sha256 fehlgeschlagen"
size="$(gh api "$api/$id" --jq ".assets[] | select(.name == \"$EXE\") | .size")"
[[ "$size" == "$(stat -c %s "$dist/$EXE")" ]] || die "GitHub meldet $size Bytes für $EXE"
digest="$(gh api "$api/$id" --jq ".assets[] | select(.name == \"$EXE\") | .digest // empty")"
[[ -z "$digest" || "$digest" == "sha256:$hash" ]] || die "GitHub meldet eine andere Prüfsumme: $digest"

url="$(gh api -X PATCH "$api/$id" -F draft=false -f make_latest=true --jq .html_url)"
published=1
echo "Veröffentlicht: $url"

# 4. Locally note what was released (nothing is pushed).
if git rev-parse --git-dir >/dev/null 2>&1; then
  who=()
  git config user.email >/dev/null || who=(-c user.name=I-Am-Machine -c user.email=42501520+I-am-Machine@users.noreply.github.com)
  if ! git diff --quiet -- Cargo.toml Cargo.lock; then
    git "${who[@]}" commit -q -m "Version $version" -- Cargo.toml Cargo.lock
  fi
  git "${who[@]}" tag -a "$tag" -m "Version $version" 2>/dev/null || true
  echo "Lokal: Commit und Tag $tag (nicht gepusht)."
fi
