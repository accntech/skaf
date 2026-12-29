#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
core=$(pwd -P)
repo=$(cd ../.. && pwd -P)
if [[ "$(uname -s)" != Linux ]]; then
  echo 'Linux packaging requires a native Linux build' >&2
  exit 1
fi
profile=release
make_deb=0
for option in "$@"; do
  case "$option" in
    release|debug) profile="$option" ;;
    --deb) make_deb=1 ;;
    *) echo 'Usage: bash apps/core/scripts/package-linux.sh [release|debug] [--deb]' >&2; exit 2 ;;
  esac
done
if [[ "$make_deb" == 1 ]]; then
  command -v dpkg-deb >/dev/null
  command -v dpkg-shlibdeps >/dev/null
fi

if [[ "${SKIP_BUILD:-0}" != 1 ]]; then
  flags=(--desktop-only)
  if [[ "$profile" == release ]]; then flags+=(--release); fi
  cargo xtask build "${flags[@]}"
fi
version=$(cargo xtask app-version)
arch=$(uname -m)
binary="${CARGO_TARGET_DIR:-${CARGO_BUILD_TARGET_DIR:-target}}/$profile/Skaf"
dist="$repo/dist"
mkdir -p "$dist"
staging=$(mktemp -d "$dist/.linux-stage.XXXXXX")
trap 'rm -rf "$staging"' EXIT

name="Skaf-$version-linux-$arch"
app="$staging/$name"
mkdir "$app"
install -m 755 "$binary" "$app/Skaf"
cargo xtask licenses "$app/licenses"
tar -czf "$staging/$name.tar.gz" -C "$staging" "$name"

if [[ "$make_deb" == 1 ]]; then
  deb_version=${version/-/\~}
  deb_root="$staging/deb"
  mkdir -p "$deb_root/DEBIAN" "$deb_root/usr/share/doc" "$staging/debian"
  install -Dm755 "$binary" "$deb_root/usr/bin/Skaf"
  install -Dm644 "$core/assets/skaf.png" "$deb_root/usr/share/icons/hicolor/256x256/apps/skaf.png"
  cp -R "$app/licenses" "$deb_root/usr/share/doc/skaf"
  cat > "$staging/debian/control" <<'CONTROL'
Source: skaf
Section: editors
Priority: optional
Maintainer: Skaf contributors

Package: skaf
Architecture: any
Description: Skaf PDF and Word document editor
CONTROL
  dependencies=$(cd "$staging" && dpkg-shlibdeps -O -e "$deb_root/usr/bin/Skaf")
  dependencies=${dependencies#shlibs:Depends=}
  deb_arch=$(dpkg --print-architecture)
  cat > "$deb_root/DEBIAN/control" <<CONTROL
Package: skaf
Version: $deb_version
Architecture: $deb_arch
Section: editors
Priority: optional
Maintainer: Skaf contributors
Depends: $dependencies
Recommends: libvulkan1, xdg-desktop-portal
Description: Skaf PDF and Word document editor
CONTROL
  mkdir -p "$deb_root/usr/share/applications"
  cat > "$deb_root/usr/share/applications/skaf.desktop" <<'DESKTOP'
[Desktop Entry]
Name=Skaf
Type=Application
Exec=Skaf %f
Icon=skaf
Terminal=false
Categories=Office;WordProcessor;
MimeType=application/pdf;application/msword;application/vnd.openxmlformats-officedocument.wordprocessingml.document;application/vnd.oasis.opendocument.text;application/rtf;application/vnd.openxmlformats-officedocument.spreadsheetml.sheet;application/vnd.ms-excel.sheet.macroEnabled.12;application/vnd.openxmlformats-officedocument.presentationml.presentation;
DESKTOP
  deb_name="skaf_${deb_version}_${deb_arch}.deb"
  dpkg-deb --root-owner-group --build "$deb_root" "$staging/$deb_name"
  mv -f "$staging/$deb_name" "$dist/$deb_name"
fi

mv -f "$staging/$name.tar.gz" "$dist/$name.tar.gz"
printf 'Packaged Skaf in %s\n' "$dist"
