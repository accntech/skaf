#!/bin/bash
# Build both executables and assemble the local, ad-hoc-signed macOS application.
set -euo pipefail
cd "$(dirname "$0")/.."
profile="${1:-release}"
case "$profile" in
  release) flags=(--release) ;;
  debug) flags=() ;;
  *) echo 'Choose debug or release.' >&2; exit 2 ;;
esac
if [[ "${SKIP_BUILD:-0}" != 1 ]]; then
  cargo build --locked --workspace ${flags[@]+"${flags[@]}"}
fi
# Generate the notices and icons before replacing either executable.
staging="$(mktemp -d "${TMPDIR:-/tmp}/baya-pdf-package.XXXXXX")"
trap 'rm -rf "$staging"' EXIT
licenses="$staging/licenses"
icons="$staging/icons"
python3 scripts/package-licenses.py "$licenses"
xcode_major="$(xcrun xcodebuild -version 2>/dev/null | sed -nE 's/^Xcode ([0-9]+).*$/\1/p')" || xcode_major=0
if [[ "${xcode_major:-0}" -ge 26 ]]; then
  mkdir "$icons"
  xcrun actool --compile "$icons" --app-icon BayaPDF --platform macosx \
    --minimum-deployment-target 11.0 --output-partial-info-plist "$staging/icon.plist" \
    assets/BayaPDF.icon
fi
app="dist/Baya PDF.app"
bundle="$app/Contents"
mkdir -p "$bundle/MacOS" "$bundle/Resources"
cp -c "target/$profile/baya-pdf" "$bundle/MacOS/baya-pdf.new"
mv -f "$bundle/MacOS/baya-pdf.new" "$bundle/MacOS/baya-pdf"
rm -f "$bundle/MacOS/Baya PDF"
cp -c "target/$profile/baya-pdf-cli" dist/baya-pdf-cli.new
mv -f dist/baya-pdf-cli.new dist/baya-pdf-cli
mkdir -p dist/baya-pdf-cli-licenses
cp "$licenses"/* dist/baya-pdf-cli-licenses/
cp "$licenses"/* assets/BayaPDF.icns "$bundle/Resources/"
cat > "$bundle/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>baya-pdf</string>
<key>CFBundleName</key><string>Baya PDF</string>
<key>CFBundleDisplayName</key><string>Baya PDF</string>
<key>CFBundleIdentifier</key><string>app.baya-pdf.desktop</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>CFBundleVersion</key><string>2</string>
<key>CFBundleIconFile</key><string>BayaPDF.icns</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSAppleEventsUsageDescription</key><string>Baya PDF uses Microsoft Office to export the files you select as PDF pages.</string>
<key>CFBundleDocumentTypes</key>
<array><dict>
<key>CFBundleTypeName</key><string>PDF document</string>
<key>CFBundleTypeRole</key><string>Editor</string>
<key>LSHandlerRank</key><string>Alternate</string>
<key>LSItemContentTypes</key><array><string>com.adobe.pdf</string></array>
</dict></array>
<key>NSHighResolutionCapable</key><true/>
<key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
PLIST
if [[ -d "$icons" ]]; then
  cp "$icons/Assets.car" "$icons/BayaPDF.icns" "$bundle/Resources/"
  icon_name="$(plutil -extract CFBundleIconName raw -o - "$staging/icon.plist")"
  plutil -insert CFBundleIconName -string "$icon_name" "$bundle/Info.plist"
else
  rm -f "$bundle/Resources/Assets.car"
fi
plutil -lint "$bundle/Info.plist"
codesign --force --sign - "$app"
codesign --verify "$app"
