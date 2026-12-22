#!/bin/sh
# Builds the app and wraps it as target/release/Gannin.app, with Gannin's
# icon and bundle ID, so the Dock and Command-Tab show it as Gannin.
#
#   scripts/bundle.sh             build, then bundle
#   scripts/bundle.sh --no-build  bundle the last build
#
# The executable inside is `gannin` (lowercase): Gannin's own relaunch
# script stops anything at Gannin.app/Contents/MacOS/Gannin, which must
# never be this app.
set -e
cd "$(dirname "$0")/.."

if [ "$1" != "--no-build" ]; then
    export PATH="/opt/homebrew/opt/rustup/bin:$HOME/.cargo/bin:$PATH"
    SDKROOT="$(xcrun --show-sdk-path)"
    export SDKROOT BINDGEN_EXTRA_CLANG_ARGS="-isysroot $SDKROOT"
    cargo build --release
fi

app=target/release/Gannin.app
icons=../Gannin/Assets.xcassets/AppIcon.appiconset
version="${MARKETING_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}"
build="${BUILD_NUMBER:-$version}"
min_macos="${MIN_SYSTEM_VERSION:-14.0}"
entitlements="scripts/entitlements.plist"

# Pick a stable signing identity so macOS TCC keeps Microphone & Speech
# Recognition permissions across rebuilds (ad-hoc `-` changes CDHash every
# build and forces macOS to re-prompt).
explicit_sign=0
if [ -n "${SIGN_IDENTITY:-}" ]; then
    sign_identity="$SIGN_IDENTITY"
    explicit_sign=1
else
    team=$(sed -n 's/^[[:space:]]*DEVELOPMENT_TEAM:[[:space:]]*\([A-Z0-9]*\).*/\1/p' ../project.yml 2>/dev/null | head -1)
    identities=$(security find-identity -v -p codesigning 2>/dev/null || true)
    sign_identity=""
    if [ -n "$team" ]; then
        sign_identity=$(printf '%s\n' "$identities" | grep -E "Developer ID Application:.*\($team\)" | head -1 | awk '{print $2}')
        if [ -z "$sign_identity" ]; then
            sign_identity=$(printf '%s\n' "$identities" | grep -E "Apple Development:.*\($team\)" | head -1 | awk '{print $2}')
        fi
    fi
    if [ -z "$sign_identity" ]; then
        sign_identity=$(printf '%s\n' "$identities" | grep -E "Developer ID Application:|Apple Development:" | head -1 | awk '{print $2}')
    fi
    [ -n "$sign_identity" ] || sign_identity="-"
fi

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/gannin-gpui-pilot "$app/Contents/MacOS/gannin"

# The icon, from the PNGs in Gannin's asset catalog.
iconset=$(mktemp -d)/AppIcon.iconset
mkdir -p "$iconset"
cp "$icons"/icon_*.png "$iconset/"
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"
rm -rf "$(dirname "$iconset")"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Gannin</string>
    <key>CFBundleDisplayName</key><string>Gannin</string>
    <key>CFBundleIdentifier</key><string>dev.andon.gannin</string>
    <key>CFBundleExecutable</key><string>gannin</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$build</string>
    <key>LSMinimumSystemVersion</key><string>$min_macos</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>Gannin uses the microphone to dictate prompts into your local and SSH sessions.</string>
    <key>NSSpeechRecognitionUsageDescription</key><string>Gannin uses speech recognition to transcribe your spoken prompts into text.</string>
</dict>
</plist>
PLIST

if [ "$sign_identity" = "-" ]; then
    # Signed ad hoc locally when no certificate is installed in the keychain.
    codesign --force --sign - "$app" 2>/dev/null || true
elif [ "$explicit_sign" = "1" ]; then
    # Developer ID release signing with hardened runtime + secure timestamp for notarisation.
    codesign --force --deep --options runtime --timestamp --entitlements "$entitlements" --sign "$sign_identity" "$app"
else
    # Local certificate signing: stable designated requirement so TCC grants persist across rebuilds.
    codesign --force --deep --options runtime --entitlements "$entitlements" --sign "$sign_identity" "$app"
fi
echo "Bundled $app ($version, build $build, signed: $sign_identity)"
