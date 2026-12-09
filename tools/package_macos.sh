#!/bin/sh
# Builds MeloTune.app (Apple silicon + Intel) and zips it into dist/.
# Run by the "macos" job in .github/workflows/build.yml, from the repository root,
# after `cargo build --release` for both Apple targets.
set -eu

version=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -n 1)
printf '%s\n' "$version" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?' || {
    echo "error: unusable version in Cargo.toml: '$version'" >&2
    exit 1
}

app=dist/MeloTune.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
lipo -create -output "$app/Contents/MacOS/melotune" \
    target/aarch64-apple-darwin/release/melotune \
    target/x86_64-apple-darwin/release/melotune

# macOS refuses microphone access, without asking, to an app that gives no reason.
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>MeloTune</string>
    <key>CFBundleIdentifier</key><string>com.evalrj.melotune</string>
    <key>CFBundleExecutable</key><string>melotune</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>${version}</string>
    <key>CFBundleVersion</key><string>${version}</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>MeloTune records audio when you press Record.</string>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"

# Ad-hoc signature: Apple silicon will not run unsigned code. This is not
# notarisation, so the first launch still needs the user's permission.
codesign --force --sign - "$app"
codesign --verify --strict "$app"

(cd dist && ditto -c -k --keepParent MeloTune.app "melotune_v${version}_macos_universal.zip")
