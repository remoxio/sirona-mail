#!/bin/sh
# Builds "target/release/Sirona Mail.app" for this Mac, with Chromium for writing mail in it.
# Needs Rust, Xcode's command line tools, CMake and Ninja (brew install cmake ninja).
# IDENTITY: a Developer ID to sign with; unset, the app runs on this Mac only.
set -eu
cd "$(dirname "$0")/../.."
VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
mkdir -p target/cef
cargo build --release --locked -p sm-app -p sm-chromium-helper
BIN=${CARGO_TARGET_DIR:-target}/release

APP="target/release/Sirona Mail.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN/sironamail" "$APP/Contents/MacOS/"
cp assets/icons/macos/*.icns "$APP/Contents/Resources/sironamail.icns"
cat > "$APP/Contents/Info.plist" <<END
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Sirona Mail</string>
<key>CFBundleExecutable</key><string>sironamail</string>
<key>CFBundleIdentifier</key><string>com.remoxio.sironamail</string>
<key>CFBundleIconFile</key><string>sironamail</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>$VERSION</string>
<key>CFBundleShortVersionString</key><string>$VERSION</string>
<key>LSMinimumSystemVersion</key><string>12.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
END
WEB=$(cargo metadata --format-version 1 | grep -o '"manifest_path":"[^"]*/gpui-web/Cargo.toml"' | head -1 | cut -d'"' -f4)
"${WEB%/Cargo.toml}/mac-chromium.sh" "$APP" "$BIN/sm-chromium-helper" target/cef
echo "$APP"
