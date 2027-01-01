#!/bin/bash
set -euo pipefail
. release/sparkle.env
version=$(./scripts/version.sh)
app="$CARGO_TARGET_DIR/distribution/LudoKeep.app"
framework="$app/Contents/Frameworks/Sparkle.framework"
bin="$(mise where github:sparkle-project/Sparkle@$SPARKLE_VERSION)/bin"
out="$CARGO_TARGET_DIR/release-assets"
mkdir "$out"
archive="LudoKeep-macos-arm64.dmg"
[[ $(lipo -archs "$app/Contents/MacOS/LudoKeep") == arm64 ]]
identity=$(security find-identity -v -p codesigning "$1" | awk '/Developer ID Application: .*\(624KJV575U\)/ {print $2}')
[[ $identity =~ ^[0-9A-Fa-f]{40}$ ]]
for item in "$app/Contents/MacOS/rclone" "$framework"/Versions/B/XPCServices/*.xpc "$framework/Versions/B/Autoupdate" \
    "$framework/Versions/B/Updater.app" "$framework" "$app"; do
    codesign --force --options runtime --timestamp --sign "$identity" "$item"
done
codesign --verify --deep --strict "$app"
ditto -c -k --keepParent "$app" "$CARGO_TARGET_DIR/submit.zip"
xcrun notarytool submit "$CARGO_TARGET_DIR/submit.zip" --keychain-profile ludokeep-ci \
    --keychain "$1" --wait --output-format json > "$CARGO_TARGET_DIR/notary.json"
cat "$CARGO_TARGET_DIR/notary.json"
[[ $(plutil -extract status raw "$CARGO_TARGET_DIR/notary.json") == Accepted ]]
xcrun stapler staple "$app"
xcrun stapler validate "$app"
codesign --verify --deep --strict "$app"
spctl --assess --type execute --verbose=2 "$app"
stage="$CARGO_TARGET_DIR/dmg-stage"
mkdir "$stage"
ditto "$app" "$stage/LudoKeep.app"
ln -s /Applications "$stage/Applications"
dmg="$out/$archive"
hdiutil create -volname LudoKeep -srcfolder "$stage" -format UDZO -fs HFS+ "$dmg"
codesign --force --timestamp --sign "$identity" "$dmg"
xcrun notarytool submit "$dmg" --keychain-profile ludokeep-ci \
    --keychain "$1" --wait --output-format json > "$CARGO_TARGET_DIR/notary-dmg.json"
cat "$CARGO_TARGET_DIR/notary-dmg.json"
[[ $(plutil -extract status raw "$CARGO_TARGET_DIR/notary-dmg.json") == Accepted ]]
xcrun stapler staple "$dmg"
xcrun stapler validate "$dmg"
codesign --verify --strict "$dmg"
spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
"$bin/generate_appcast" --ed-key-file "$2" --maximum-deltas 0 \
    --download-url-prefix "https://github.com/LudoKeep/LudoKeep/releases/download/v$version/" \
    --full-release-notes-url "https://github.com/LudoKeep/LudoKeep/releases/tag/v$version" "$out"
"$bin/sign_update" --ed-key-file "$2" --verify "$out/appcast.xml"
python3 scripts/verify-feed.py "$out" "$version" "$SPARKLE_PUBLIC_KEY"
(cd "$out" && shasum -a 256 "$archive" appcast.xml > SHA256SUMS)
