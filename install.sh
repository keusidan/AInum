#!/bin/sh
# AInum installer for macOS and Linux.
#
#   sh install.sh [--version X.Y.Z] [--dir DIR] [--force] [--dry-run]
#
# Downloads the archive of the latest `ainum-v*` release of the repository (or of the version given),
# checks its SHA-256 against the `.sha256` file of the same release, and installs `ainum` and `arce`
# (the same program) into DIR (default ~/.local/bin). Nothing is installed when the check fails.
# Running it again is safe: the same version is left alone (--force installs it again).
#
# Download this file, read it, then run it. Do not pipe it from the network into a shell.
#
# Environment:  AINUM_REPO=owner/name   the repository (default keusidan/AInum)
#               AINUM_INSTALL_DIR=DIR   the same as --dir
#               AINUM_BASE_URL=URL      take the files from URL/ainum-v<version>/ instead of GitHub
#                                       (a mirror, or a test; needs --version)

set -eu

REPO="${AINUM_REPO:-keusidan/AInum}"
DIR="${AINUM_INSTALL_DIR:-}"
BASE_URL="${AINUM_BASE_URL:-}"
VERSION=""
FORCE=0
DRY_RUN=0

say() { printf '%s\n' "$*"; }
err() { printf 'error: %s\n' "$*" >&2; }
die() { err "$*"; exit 1; }

usage() {
  cat <<'EOF'
Usage: sh install.sh [--version X.Y.Z] [--dir DIR] [--force] [--dry-run]

  --version X.Y.Z   install this version instead of the latest ainum-v* release
  --dir DIR         install into DIR (default: ~/.local/bin)
  --force           install again even if this version is already there
  --dry-run         find the release and say what would happen; download and install nothing
  --help            this text

Installs `ainum` and `arce` (the same program). The SHA-256 of the download is checked first.
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --version)
      [ $# -ge 2 ] || die "--version needs a value like 0.1.0"
      VERSION="$2"; shift 2 ;;
    --version=*) VERSION="${1#--version=}"; shift ;;
    --dir)
      [ $# -ge 2 ] || die "--dir needs a folder"
      DIR="$2"; shift 2 ;;
    --dir=*) DIR="${1#--dir=}"; shift ;;
    --force) FORCE=1; shift ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) err "unknown option: $1"; usage >&2; exit 2 ;;
  esac
done

# the version, like 1.2.3 (a leading v is accepted)
VERSION="${VERSION#v}"
if [ -n "$VERSION" ]; then
  case "$VERSION" in
    *[!0-9.]*|.*|*.|*..*) die "'$VERSION' is not a version like 0.1.0" ;;
  esac
  [ "$(printf '%s' "$VERSION" | tr -cd '.' | wc -c | tr -d ' ')" = 2 ] || die "'$VERSION' is not a version like 0.1.0"
fi

case "$REPO" in
  */*) ;;
  *) die "AINUM_REPO must look like owner/name" ;;
esac
case "$REPO" in
  *[!A-Za-z0-9._/-]*) die "AINUM_REPO has a character that is not allowed" ;;
esac

if [ -z "$DIR" ]; then
  [ -n "${HOME:-}" ] || die "HOME is not set; give --dir"
  DIR="$HOME/.local/bin"
fi

# ---- what this machine is -------------------------------------------------------------------------

case "$(uname -s)" in
  Linux) OS=linux ;;
  Darwin) OS=macos ;;
  *) die "unsupported OS '$(uname -s)': this script is for macOS and Linux (Windows: install.ps1)" ;;
esac

case "$(uname -m)" in
  x86_64|amd64) ARCH=x86_64 ;;
  aarch64|arm64) ARCH=aarch64 ;;
  *) die "unsupported architecture '$(uname -m)' (x86_64 and aarch64 are released)" ;;
esac
# a shell started under Rosetta reports x86_64 on an Apple silicon Mac
if [ "$OS" = macos ] && [ "$ARCH" = x86_64 ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ]; then
  ARCH=aarch64
fi

# ---- tools -----------------------------------------------------------------------------------------

if command -v curl >/dev/null 2>&1; then
  FETCHER=curl
elif command -v wget >/dev/null 2>&1; then
  FETCHER=wget
else
  die "curl or wget is needed"
fi
command -v tar >/dev/null 2>&1 || die "tar is needed"

# fetch URL [OUTPUT]: to OUTPUT, or to standard output. Only https, unless a mirror (AINUM_BASE_URL) was named.
fetch() {
  _url="$1"
  _out="${2:-}"
  if [ "$FETCHER" = curl ]; then
    if [ -n "$BASE_URL" ]; then set -- -fsSL; else set -- -fsSL --proto '=https' --tlsv1.2; fi
    if [ -n "$_out" ]; then curl "$@" -o "$_out" "$_url"; else curl "$@" "$_url"; fi
  else
    if [ -n "$_out" ]; then wget -q -O "$_out" "$_url"; else wget -q -O - "$_url"; fi
  fi
}

# sha256_of FILE: the hash, from whichever tool the system has
sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d ' ' -f 1
  elif command -v openssl >/dev/null 2>&1; then
    openssl dgst -sha256 "$1" | sed 's/^.*= *//'
  else
    die "sha256sum, shasum or openssl is needed to check the download"
  fi
}

# ---- which version -------------------------------------------------------------------------------

latest_version() {
  _page=1
  _found=""
  while [ "$_page" -le 5 ]; do
    _json="$(fetch "https://api.github.com/repos/$REPO/releases?per_page=100&page=$_page")" \
      || die "cannot read the releases of $REPO (no network, or the repository has none)"
    _tags="$(printf '%s\n' "$_json" | grep -o '"tag_name": *"ainum-v[0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*"' | sed 's/.*"ainum-v\([0-9.]*\)"/\1/' || true)"
    _found="$(printf '%s\n%s\n' "$_found" "$_tags" | grep . || true)"
    [ -n "$_found" ] && break
    # a short page is the last one
    [ "$(printf '%s\n' "$_json" | grep -c '"tag_name"' || true)" -ge 100 ] || break
    _page=$((_page + 1))
  done
  [ -n "$_found" ] || die "$REPO has no ainum-v* release yet"
  printf '%s\n' "$_found" | sort -t . -k 1,1n -k 2,2n -k 3,3n | tail -n 1
}

if [ -z "$VERSION" ]; then
  [ -z "$BASE_URL" ] || die "AINUM_BASE_URL needs --version"
  VERSION="$(latest_version)"
fi

TAG="ainum-v$VERSION"
PKG="ainum-v$VERSION-$OS-$ARCH"
ASSET="$PKG.tar.gz"
if [ -n "$BASE_URL" ]; then
  URL_DIR="${BASE_URL%/}/$TAG"
else
  URL_DIR="https://github.com/$REPO/releases/download/$TAG"
fi

say "AInum $VERSION for $OS $ARCH  ->  $DIR"

if [ "$DRY_RUN" = 1 ]; then
  say "dry run: would download $URL_DIR/$ASSET"
  say "dry run: would check it against $URL_DIR/$ASSET.sha256"
  say "dry run: would install ainum and arce into $DIR"
  exit 0
fi

# already there?
if [ "$FORCE" = 0 ] && [ -x "$DIR/ainum" ] && [ -f "$DIR/arce" ]; then
  _have="$("$DIR/ainum" --version 2>/dev/null || true)"
  if [ "$_have" = "ainum $VERSION" ]; then
    say "ainum $VERSION is already installed in $DIR (--force installs it again)"
    exit 0
  fi
fi

# ---- download, check, install ------------------------------------------------------------------

TMP="$(mktemp -d "${TMPDIR:-/tmp}/ainum-install.XXXXXX")" || die "cannot make a temporary folder"
trap 'rm -rf "$TMP"' EXIT HUP INT TERM

say "downloading $ASSET"
fetch "$URL_DIR/$ASSET" "$TMP/$ASSET" || die "cannot download $URL_DIR/$ASSET (is there a release for $OS $ARCH?)"
fetch "$URL_DIR/$ASSET.sha256" "$TMP/$ASSET.sha256" || die "cannot download $URL_DIR/$ASSET.sha256"

# the line of the checksum file that names this archive (or a bare hash), and nothing else
EXPECTED="$(awk -v a="$ASSET" 'NF == 1 && length($1) == 64 { print $1; exit } NF == 2 && length($1) == 64 { n = $2; sub(/^\*/, "", n); if (n == a) { print $1; exit } }' "$TMP/$ASSET.sha256" | tr 'A-F' 'a-f')"
case "$EXPECTED" in
  *[!0-9a-f]*|"") die "the checksum file has no SHA-256 for $ASSET" ;;
esac
[ "${#EXPECTED}" -eq 64 ] || die "the checksum file has no SHA-256 for $ASSET"

ACTUAL="$(sha256_of "$TMP/$ASSET" | tr 'A-F' 'a-f')"
if [ "$ACTUAL" != "$EXPECTED" ]; then
  err "SHA-256 does not match: expected $EXPECTED, got $ACTUAL"
  die "the download is not what was released; nothing was installed"
fi
say "SHA-256 checked: $ACTUAL"

mkdir "$TMP/x"
tar -xzf "$TMP/$ASSET" -C "$TMP/x" "$PKG/ainum" "$PKG/arce" || die "the archive does not hold $PKG/ainum and $PKG/arce"
[ -f "$TMP/x/$PKG/ainum" ] && [ -f "$TMP/x/$PKG/arce" ] || die "the archive does not hold ainum and arce"

mkdir -p "$DIR" || die "cannot make $DIR"
for name in ainum arce; do
  # a temporary file in the same folder, then a rename: a running program keeps working and a failure leaves the old file
  cp "$TMP/x/$PKG/$name" "$DIR/.$name.new.$$" || die "cannot write into $DIR"
  chmod 755 "$DIR/.$name.new.$$"
  mv -f "$DIR/.$name.new.$$" "$DIR/$name" || { rm -f "$DIR/.$name.new.$$"; die "cannot replace $DIR/$name"; }
done

GOT="$("$DIR/ainum" --version 2>/dev/null || true)"
if [ "$GOT" != "ainum $VERSION" ]; then
  die "installed, but '$DIR/ainum --version' says '$GOT' instead of 'ainum $VERSION'"
fi
say "installed: $DIR/ainum and $DIR/arce ($GOT)"

# ---- PATH ---------------------------------------------------------------------------------------

case ":${PATH:-}:" in
  *":$DIR:"*) ;;
  *)
    say ""
    say "$DIR is not on your PATH. Add this line to your shell's startup file (~/.profile, ~/.zshrc, ~/.bashrc):"
    say "    export PATH=\"$DIR:\$PATH\""
    ;;
esac
_other="$(command -v arce 2>/dev/null || true)"
if [ -n "$_other" ] && [ "$_other" != "$DIR/arce" ]; then
  say ""
  say "note: another 'arce' comes first on your PATH: $_other"
fi
say ""
say "Next: run 'ainum' (the same commands as 'arce'), 'ainum doctor', 'ainum update --check'."
