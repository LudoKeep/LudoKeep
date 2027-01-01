#!/bin/sh
set -eu
target=${CARGO_TARGET_DIR:-target}
version=$(./scripts/version.sh)
if [ "${1:-}" = --sparkle ]; then
    . ./release/sparkle.env
    SPARKLE_DIR=$(mise where "github:sparkle-project/Sparkle@$SPARKLE_VERSION")
    export SPARKLE_DIR MACOSX_DEPLOYMENT_TARGET=12.0
    cargo build --release --locked --features sparkle
    target_root=$target
    target="$target/distribution"
else
    cargo build --release --locked
    target_root=$target
fi
app="$target/LudoKeep.app"
c="$app/Contents"
mkdir -p "$c/MacOS" "$c/Resources"
cp "$target_root/release/ludokeep" "$c/MacOS/LudoKeep"
./scripts/package-rclone.sh "$c/MacOS" "$c/Resources"
codesign --force --sign - --timestamp=none "$c/MacOS/rclone"
cp catalog/Ludusavi-LICENSE fonts/*LICENSE "$c/Resources/"
cat > "$c/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>org.ludokeep.desktop</string>
<key>CFBundleName</key><string>LudoKeep</string>
<key>CFBundleExecutable</key><string>LudoKeep</string>
<key>CFBundleVersion</key><string>$version</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleIconFile</key><string>Keep</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
icons="$target/Keep.iconset"
mkdir -p "$icons"
for n in 16 32 128 256 512; do
 sips -z "$n" "$n" mark.png --out "$icons/icon_${n}x${n}.png" >/dev/null
 m=$((n * 2))
 sips -z "$m" "$m" mark.png --out "$icons/icon_${n}x${n}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$c/Resources/Keep.icns"
if [ "${1:-}" = --sparkle ]; then
    mkdir -p "$c/Frameworks"
    ditto "$SPARKLE_DIR/Sparkle.framework" "$c/Frameworks/Sparkle.framework"
    cp "$SPARKLE_DIR/LICENSE" "$c/Resources/Sparkle-LICENSE.txt"
    plutil -insert LSMinimumSystemVersion -string 12.0 "$c/Info.plist"
    plutil -insert SUFeedURL -string https://github.com/LudoKeep/LudoKeep/releases/latest/download/appcast.xml "$c/Info.plist"
    plutil -insert SUPublicEDKey -string "$SPARKLE_PUBLIC_KEY" "$c/Info.plist"
    plutil -insert SUVerifyUpdateBeforeExtraction -bool YES "$c/Info.plist"
    plutil -insert SURequireSignedFeed -bool YES "$c/Info.plist"
    plutil -insert SURequireFeedBundleIdentifier -bool YES "$c/Info.plist"
    plutil -insert SUEnableAutomaticChecks -bool YES "$c/Info.plist"
    plutil -insert SUAutomaticallyUpdate -bool NO "$c/Info.plist"
    otool -L "$c/MacOS/LudoKeep" | grep '@rpath/Sparkle.framework/'
fi
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict --deep "$app"
