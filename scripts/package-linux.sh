#!/usr/bin/env bash
# Build Linux release packages for EdgeTerm: .deb, .rpm and .AppImage.
#
# usage: scripts/package-linux.sh <version> <arch>
#   arch: x86_64|amd64 or aarch64|arm64 (defaults to uname -m)
#   EDGETERM_BINARY: binary to package (defaults to target/release/edgeterm)
#   OUT_DIR: output directory (defaults to dist/release)
set -euo pipefail

root_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root_dir"

version="${1:?usage: $0 <version> <arch>}"
arch="${2:-$(uname -m)}"
binary="${EDGETERM_BINARY:-target/release/edgeterm}"
out_dir="${OUT_DIR:-dist/release}"

if [[ ! -x "$binary" ]]; then
  printf 'missing executable binary: %s\n' "$binary" >&2
  exit 1
fi
binary="$(cd -- "$(dirname -- "$binary")" && pwd)/$(basename -- "$binary")"

case "$arch" in
  x86_64 | amd64)
    arch="x86_64"
    deb_arch="amd64"
    appimage_arch="x86_64"
    appimage_name="amd64"
    rpm_arch="x86_64"
    ;;
  aarch64 | arm64)
    arch="aarch64"
    deb_arch="arm64"
    appimage_arch="aarch64"
    appimage_name="aarch64"
    rpm_arch="aarch64"
    ;;
  *)
    printf 'unsupported architecture: %s\n' "$arch" >&2
    exit 2
    ;;
esac

if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]]; then
  printf 'invalid semver version: %s\n' "$version" >&2
  exit 1
fi

# Package managers reject some semver characters: Debian versions use `~` for
# pre-releases, while RPM keeps the numeric version and encodes the pre-release
# in Release (RPM does not allow `-` inside Version/Release).
base_version="${version%%+*}"
core_version="${base_version%%-*}"
prerelease=""
if [[ "$base_version" == *-* ]]; then
  prerelease="${base_version#*-}"
fi
deb_version="$core_version"
if [[ -n "$prerelease" ]]; then
  deb_version="${core_version}~${prerelease//-/.}"
fi
rpm_version="$core_version"
rpm_release="1"
if [[ -n "$prerelease" ]]; then
  rpm_release="0.${prerelease//-/_}"
  rpm_release="${rpm_release//[^A-Za-z0-9._+~]/_}"
fi

mkdir -p "$out_dir"
out_dir="$(cd -- "$out_dir" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

install_common() {
  local dest="$1"
  install -Dm755 "$binary" "$dest/usr/bin/edgeterm"
  install -Dm644 "$root_dir/flatpak/com.edgeterm.desktop.desktop" \
    "$dest/usr/share/applications/com.edgeterm.desktop.desktop"
  install -Dm644 "$root_dir/assets/icon.png" \
    "$dest/usr/share/icons/hicolor/512x512/apps/com.edgeterm.desktop.png"
  install -Dm644 "$root_dir/flatpak/com.edgeterm.desktop.metainfo.xml" \
    "$dest/usr/share/metainfo/com.edgeterm.desktop.metainfo.xml"
  install -Dm644 "$root_dir/LICENSE" "$dest/usr/share/doc/edgeterm/copyright"
}

# --- .deb -------------------------------------------------------------------
deb_root="$work/deb"
install_common "$deb_root"
mkdir -p "$deb_root/DEBIAN"
cat >"$deb_root/DEBIAN/control" <<EOF
Package: edgeterm
Version: ${deb_version}
Architecture: ${deb_arch}
Maintainer: EdgeTerm contributors <noreply@github.com>
Installed-Size: $(du -sk "$deb_root" | cut -f1)
Depends: libc6, libgcc-s1, libstdc++6, libudev1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libx11-6, libxcb1, libxcb-render0, libxcb-shape0, libxcb-xfixes0, libxcb-xkb1, libgl1, libegl1, libfontconfig1, libfreetype6
Section: x11
Priority: optional
Homepage: https://github.com/o-i-i-o/EdgeTerm
Description: Lightweight terminal, SSH, FTP and serial client
 EdgeTerm is a lightweight terminal built with Rust and GPUI. It provides
 local shells, SSH, SFTP, FTP, Telnet and serial connections, together with
 split panes, file management and session organization.
EOF
deb_asset="EdgeTerm_${version}_linux_${deb_arch}.deb"
dpkg-deb --build --root-owner-group "$deb_root" "$out_dir/$deb_asset"

# --- .rpm -------------------------------------------------------------------
rpm_top="$work/rpmbuild"
mkdir -p "$rpm_top"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}
spec="$rpm_top/SPECS/edgeterm.spec"
cat >"$spec" <<EOF
%global debug_package %{nil}
Name: edgeterm
Version: ${rpm_version}
Release: ${rpm_release}
Summary: Lightweight terminal, SSH, FTP and serial client
License: GPL-3.0-only
URL: https://github.com/o-i-i-o/EdgeTerm
BuildArch: ${rpm_arch}
AutoReqProv: yes

%description
EdgeTerm is a lightweight terminal built with Rust and GPUI. It provides
local shells, SSH, SFTP, FTP, Telnet and serial connections, together with
split panes, file management and session organization.

%install
install -Dm755 ${binary} %{buildroot}/usr/bin/edgeterm
install -Dm644 ${root_dir}/flatpak/com.edgeterm.desktop.desktop %{buildroot}/usr/share/applications/com.edgeterm.desktop.desktop
install -Dm644 ${root_dir}/assets/icon.png %{buildroot}/usr/share/icons/hicolor/512x512/apps/com.edgeterm.desktop.png
install -Dm644 ${root_dir}/flatpak/com.edgeterm.desktop.metainfo.xml %{buildroot}/usr/share/metainfo/com.edgeterm.desktop.metainfo.xml
install -Dm644 ${root_dir}/LICENSE %{buildroot}/usr/share/doc/edgeterm/copyright

%files
/usr/bin/edgeterm
/usr/share/applications/com.edgeterm.desktop.desktop
/usr/share/icons/hicolor/512x512/apps/com.edgeterm.desktop.png
/usr/share/metainfo/com.edgeterm.desktop.metainfo.xml
/usr/share/doc/edgeterm/copyright
EOF
rpmbuild --define "_topdir $rpm_top" -bb "$spec"
built_rpm="$(find "$rpm_top/RPMS" -type f -name '*.rpm' -print -quit)"
if [[ -z "$built_rpm" ]]; then
  printf 'rpmbuild did not produce a package\n' >&2
  exit 1
fi
rpm_asset="EdgeTerm_${version}_linux_${rpm_arch}.rpm"
cp "$built_rpm" "$out_dir/$rpm_asset"

# --- .AppImage --------------------------------------------------------------
appdir="$work/EdgeTerm.AppDir"
install_common "$appdir"
install -Dm644 "$root_dir/flatpak/com.edgeterm.desktop.desktop" \
  "$appdir/com.edgeterm.desktop.desktop"
install -Dm644 "$root_dir/assets/icon.png" "$appdir/com.edgeterm.desktop.png"
install -Dm644 "$root_dir/assets/icon.png" "$appdir/.DirIcon"
cat >"$appdir/AppRun" <<'EOF'
#!/bin/sh
here="$(dirname "$(readlink -f "$0")")"
exec "$here/usr/bin/edgeterm" "$@"
EOF
chmod +x "$appdir/AppRun"

appimagetool="$work/appimagetool-${appimage_arch}.AppImage"
appimage_urls=(
  "https://github.com/AppImage/AppImageKit/releases/download/continuous/appimagetool-${appimage_arch}.AppImage"
  "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-${appimage_arch}.AppImage"
)
downloaded=0
for url in "${appimage_urls[@]}"; do
  if curl -fL --connect-timeout 30 --max-time 300 --retry 3 --retry-delay 2 \
    --retry-all-errors -o "$appimagetool" "$url"; then
    downloaded=1
    break
  fi
done
if [[ "$downloaded" -ne 1 || ! -s "$appimagetool" ]]; then
  printf 'failed to download appimagetool for %s\n' "$appimage_arch" >&2
  exit 1
fi
chmod +x "$appimagetool"
appimage_asset="EdgeTerm_${version}_linux_${appimage_name}.AppImage"
ARCH="$appimage_arch" "$appimagetool" --appimage-extract-and-run \
  "$appdir" "$out_dir/$appimage_asset"
chmod +x "$out_dir/$appimage_asset"

printf 'Built Linux packages in %s:\n' "$out_dir"
ls -lh "$out_dir/$deb_asset" "$out_dir/$rpm_asset" "$out_dir/$appimage_asset"
