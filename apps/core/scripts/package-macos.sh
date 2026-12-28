#!/bin/bash
# Stage each product independently. Publish only after all requested checks pass.
set -euo pipefail
cd "$(dirname "$0")/.."
repo="$(cd ../.. && pwd)"
profile=release
cli_only=0
for option in "$@"; do
  case "$option" in
    release|debug) profile="$option" ;;
    --cli-only) cli_only=1 ;;
    *) echo 'Usage: scripts/package-macos.sh [release|debug] [--cli-only]' >&2; exit 2 ;;
  esac
done
cli=(cargo run --quiet --locked --manifest-path cli/verification/Cargo.toml -- package-macos "$profile")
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
mkdir -p "$repo/dist"
staging="$(mktemp -d "$repo/dist/.desktop-stage.XXXXXX")"
trap 'rm -rf "$staging"' EXIT
licenses="$staging/licenses"
cargo xtask licenses "$licenses"
app="$staging/Skaf.app"
bundle="$app/Contents"
mkdir -p "$bundle/MacOS" "$bundle/Resources"
cp "${CARGO_TARGET_DIR:-target}/$profile/Skaf" "$bundle/MacOS/Skaf"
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
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>CFBundleVersion</key><string>2</string>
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
plutil -lint "$bundle/Info.plist"
codesign --force --sign - "$app"
codesign --verify "$app"
"${cli[@]}" --desktop "$app"
