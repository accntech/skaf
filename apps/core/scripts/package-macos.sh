#!/bin/bash
# Stage each product independently. Publish only after all requested checks pass.
set -euo pipefail
cd "$(dirname "$0")/.."
repo="$(cd ../.. && pwd)"
if [[ "$(uname -s)" != Darwin ]]; then
  echo 'macOS packaging requires a native Apple build' >&2
  exit 1
fi
profile=release
cli_only=0
desktop_only=0
make_dmg=0
for option in "$@"; do
  case "$option" in
    release|debug) profile="$option" ;;
    --cli-only) cli_only=1 ;;
    --desktop-only) desktop_only=1 ;;
    --dmg) make_dmg=1 ;;
    *) echo 'Usage: scripts/package-macos.sh [release|debug] [--cli-only|--desktop-only] [--dmg]' >&2; exit 2 ;;
  esac
done
identity=${SKAF_MAC_SIGN_IDENTITY:-}
notary_profile=${SKAF_MAC_NOTARY_PROFILE:-}
if [[ "$cli_only" == 1 && ( "$desktop_only" == 1 || "$make_dmg" == 1 ) ]]; then
  echo '--cli-only cannot be combined with --desktop-only or --dmg' >&2
  exit 2
fi
if [[ "$cli_only" != 1 && -n "$notary_profile" ]]; then
  if [[ -z "$identity" || "$profile" != release ]]; then
    echo 'Notarization requires a release build and SKAF_MAC_SIGN_IDENTITY' >&2
    exit 2
  fi
  make_dmg=1
fi
packager=(cargo run --quiet --locked --manifest-path cli/verification/Cargo.toml --)
cli=("${packager[@]}" package-macos "$profile")
if [[ "${SKIP_BUILD:-0}" == 1 ]]; then
  cli+=(--skip-build)
fi
if [[ "$cli_only" == 1 ]]; then
  exec "${cli[@]}"
fi
if [[ "${SKIP_BUILD:-0}" != 1 ]]; then
  flags=(--desktop-only)
  if [[ "$profile" == release ]]; then flags+=(--release); fi
  cargo xtask build "${flags[@]}"
fi
version=$(cargo xtask app-version --numeric)
build_version=${SKAF_MAC_BUILD_VERSION:-$version}
if [[ ! "$build_version" =~ ^[0-9]+(\.[0-9]+){0,2}$ ]]; then
  echo 'SKAF_MAC_BUILD_VERSION must contain one to three numeric components' >&2
  exit 2
fi
mkdir -p "$repo/dist"
staging="$(mktemp -d "$repo/dist/.desktop-stage.XXXXXX")"
trap 'rm -rf "$staging"' EXIT
licenses="$staging/licenses"
cargo xtask licenses "$licenses"
app="$staging/Skaf.app"
bundle="$app/Contents"
mkdir -p "$bundle/MacOS" "$bundle/Resources"
cp "${CARGO_TARGET_DIR:-${CARGO_BUILD_TARGET_DIR:-target}}/$profile/Skaf" "$bundle/MacOS/Skaf"
cp "$licenses"/* assets/Skaf.icns "$bundle/Resources/"
cmp engines/pdf/LICENSE-MIT "$bundle/Resources/LICENSE-MIT"
cmp engines/pdf/NOTICE.md "$bundle/Resources/ENGINE-NOTICE.md"
grep -q 'ArtCraft Team' "$bundle/Resources/THIRD-PARTY-NOTICES.txt"
cat > "$bundle/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Skaf</string>
<key>CFBundleName</key><string>Skaf</string>
<key>CFBundleDisplayName</key><string>Skaf</string>
<key>CFBundleIdentifier</key><string>app.skaf.desktop</string>
<key>CFBundleShortVersionString</key><string></string>
<key>CFBundleVersion</key><string></string>
<key>CFBundleIconFile</key><string>Skaf.icns</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSAppleEventsUsageDescription</key><string>Skaf uses Microsoft Office to export the files you select as PDF pages.</string>
<key>CFBundleDocumentTypes</key>
<array><dict>
<key>CFBundleTypeName</key><string>PDF document</string>
<key>CFBundleTypeRole</key><string>Editor</string>
<key>LSHandlerRank</key><string>Alternate</string>
<key>LSItemContentTypes</key><array><string>com.adobe.pdf</string></array>
</dict><dict>
<key>CFBundleTypeName</key><string>Word document</string>
<key>CFBundleTypeRole</key><string>Editor</string>
<key>LSHandlerRank</key><string>Alternate</string>
<key>LSItemContentTypes</key><array>
<string>org.openxmlformats.wordprocessingml.document</string>
<string>org.openxmlformats.wordprocessingml.template</string>
<string>com.microsoft.word.openxmlformats.wordprocessingml.document</string>
<string>com.microsoft.word.openxmlformats.wordprocessingml.template</string>
<string>com.microsoft.word.doc</string>
<string>com.microsoft.word.dot</string>
<string>org.oasis-open.opendocument.text</string>
<string>org.oasis-open.opendocument.text-template</string>
<string>public.rtf</string>
</array>
</dict><dict>
<key>CFBundleTypeName</key><string>Excel workbook</string>
<key>CFBundleTypeRole</key><string>Editor</string>
<key>LSHandlerRank</key><string>Alternate</string>
<key>LSItemContentTypes</key><array>
<string>org.openxmlformats.spreadsheetml.sheet</string>
<string>org.openxmlformats.spreadsheetml.sheet.macroenabled</string>
</array>
</dict><dict>
<key>CFBundleTypeName</key><string>PowerPoint presentation</string>
<key>CFBundleTypeRole</key><string>Editor</string>
<key>LSHandlerRank</key><string>Alternate</string>
<key>LSItemContentTypes</key><array>
<string>org.openxmlformats.presentationml.presentation</string>
</array>
</dict><dict>
<key>CFBundleTypeName</key><string>Read-only Word document</string>
<key>CFBundleTypeRole</key><string>Viewer</string>
<key>LSHandlerRank</key><string>Alternate</string>
<key>LSItemContentTypes</key><array>
<string>org.openxmlformats.wordprocessingml.document.macroenabled</string>
<string>org.openxmlformats.wordprocessingml.template.macroenabled</string>
<string>com.microsoft.word.openxmlformats.wordprocessingml.document.macroenabled</string>
<string>com.microsoft.word.openxmlformats.wordprocessingml.template.macroenabled</string>
<string>com.microsoft.word.strictopenxmlformats.wordprocessingml.document</string>
</array>
</dict></array>
<key>NSHighResolutionCapable</key><true/>
<key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
PLIST
plutil -replace CFBundleShortVersionString -string "$version" "$bundle/Info.plist"
plutil -replace CFBundleVersion -string "$build_version" "$bundle/Info.plist"
plutil -lint "$bundle/Info.plist"
if [[ -n "$identity" ]]; then
  codesign --force --sign "$identity" --timestamp --options runtime \
    --entitlements scripts/macos-entitlements.plist "$app"
else
  codesign --force --sign - "$app"
fi
codesign --verify --strict "$app"

if [[ "$desktop_only" == 1 ]]; then
  package=("${packager[@]}" install-desktop-macos "$app")
else
  package=("${cli[@]}" --desktop "$app")
fi
if [[ "$make_dmg" == 1 ]]; then
  dmg="$staging/Skaf.dmg"
  mkdir "$staging/image"
  ditto "$app" "$staging/image/Skaf.app"
  ln -s /Applications "$staging/image/Applications"
  hdiutil create -quiet -format UDZO -volname Skaf -srcfolder "$staging/image" "$dmg"
  if [[ -n "$identity" ]]; then
    codesign --sign "$identity" --timestamp "$dmg"
    codesign --verify "$dmg"
  fi
  if [[ -n "$notary_profile" ]]; then
    xcrun notarytool submit "$dmg" --keychain-profile "$notary_profile" --wait
    xcrun stapler staple "$dmg"
    xcrun stapler validate "$dmg"
    xcrun stapler staple "$app"
    xcrun stapler validate "$app"
  fi
  package+=(--dmg "$dmg")
fi

"${package[@]}"
