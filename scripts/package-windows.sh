#!/usr/bin/env bash
# Build Windows release packages for EdgeTerm: portable .zip and NSIS installer.
#
# usage: scripts/package-windows.sh <version> <arch>
#   arch: x64 or arm64
#   EDGETERM_BINARY: binary to package (defaults to target/release/edgeterm.exe)
#   OUT_DIR: output directory (defaults to dist/release)
set -euo pipefail

root_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root_dir"

version="${1:?usage: $0 <version> <arch>}"
arch="${2:?usage: $0 <version> <arch>}"
binary="${EDGETERM_BINARY:-target/release/edgeterm.exe}"
out_dir="${OUT_DIR:-dist/release}"

if [[ ! -f "$binary" ]]; then
  printf 'missing binary: %s\n' "$binary" >&2
  exit 1
fi
# NSIS resolves relative paths against its own working directory rather than
# the repository root, so always hand it absolute paths.
binary="$(cd -- "$(dirname -- "$binary")" && pwd)/$(basename -- "$binary")"
case "$arch" in
  x64 | arm64) ;;
  *)
    printf 'unsupported Windows architecture: %s\n' "$arch" >&2
    exit 2
    ;;
esac

mkdir -p "$out_dir"
out_dir="$(cd -- "$out_dir" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

win_path() {
  cygpath -w "$1" 2>/dev/null || printf '%s' "$1"
}

# --- Portable zip -----------------------------------------------------------
staging="$work/portable-staging"
mkdir -p "$staging/data"
cp "$binary" "$staging/EdgeTerm.exe"
cat >"$staging/README.txt" <<EOF
EdgeTerm ${version} portable (Windows ${arch})

Run EdgeTerm.exe directly; nothing is installed. All configuration
lives in the data folder next to the executable, so the whole
folder can move between machines or live on a removable drive.
If the data folder is missing after extraction, create it: an
empty data folder beside EdgeTerm.exe is what enables portable
mode. Without it the app stores configuration under %APPDATA%
like an installed copy.

Notes:
- Saved passwords are encrypted with a machine-bound key, so
  they do not decrypt on another machine; sessions and settings
  travel fine.
EOF
portable_asset="EdgeTerm_${version}_windows_${arch}-portable.zip"
portable_path="$out_dir/$portable_asset"
seven_zip=""
if command -v 7z >/dev/null 2>&1; then
  seven_zip="7z"
elif [[ -x "/c/Program Files/7-Zip/7z.exe" ]]; then
  seven_zip="/c/Program Files/7-Zip/7z.exe"
elif [[ -x "/c/Program Files (x86)/7-Zip/7z.exe" ]]; then
  seven_zip="/c/Program Files (x86)/7-Zip/7z.exe"
fi
if [[ -n "$seven_zip" ]]; then
  (cd "$staging" && "$seven_zip" a -tzip "$(win_path "$portable_path")" EdgeTerm.exe README.txt data >/dev/null)
else
  staging_win="$(win_path "$staging")"
  portable_win="$(win_path "$portable_path")"
  powershell.exe -NoProfile -Command \
    "Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::CreateFromDirectory('${staging_win}', '${portable_win}')"
fi

# --- NSIS installer ---------------------------------------------------------
makensis=""
if command -v makensis >/dev/null 2>&1; then
  makensis="$(command -v makensis)"
elif [[ -x "/c/Program Files (x86)/NSIS/makensis.exe" ]]; then
  makensis="/c/Program Files (x86)/NSIS/makensis.exe"
elif [[ -x "/c/Program Files/NSIS/makensis.exe" ]]; then
  makensis="/c/Program Files/NSIS/makensis.exe"
fi
if [[ -z "$makensis" ]]; then
  if command -v choco >/dev/null 2>&1; then
    choco install nsis -y --no-progress
  fi
  if [[ -x "/c/Program Files (x86)/NSIS/makensis.exe" ]]; then
    makensis="/c/Program Files (x86)/NSIS/makensis.exe"
  elif [[ -x "/c/Program Files/NSIS/makensis.exe" ]]; then
    makensis="/c/Program Files/NSIS/makensis.exe"
  else
    printf 'makensis was not found and could not be installed\n' >&2
    exit 1
  fi
fi

source_exe="$(win_path "$binary")"
setup_asset="EdgeTerm_${version}_windows_${arch}-setup.exe"
setup_path="$out_dir/$setup_asset"
setup_out="$(win_path "$setup_path")"
icon_path="$(win_path "$root_dir/assets/icon.ico")"
nsi_path="$(win_path "$root_dir/scripts/edgeterm.nsi")"

MSYS_NO_PATHCONV=1 "$makensis" \
  "/DVERSION=$version" \
  "/DARCH=$arch" \
  "/DSOURCE_EXE=$source_exe" \
  "/DOUTFILE=$setup_out" \
  "/DICON=$icon_path" \
  "$nsi_path"

printf 'Built Windows packages in %s:\n' "$out_dir"
ls -lh "$portable_path" "$setup_path"
