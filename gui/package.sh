#!/bin/sh
# Build "Armchair Remote.app" in target/. To install it, copy it to /Applications.
set -eu
cd "$(dirname "$0")/.."

name="Armchair Remote"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' gui/Cargo.toml)
app="target/$name.app"
iconset="target/icon.iconset"

cargo build --release --locked -p lgtv-gui

rm -rf "$app" "$iconset"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$iconset"
cp target/release/armchair-remote "$app/Contents/MacOS/"
cp LICENSE THIRD-PARTY-LICENSES.txt "$app/Contents/Resources/"

for size in 16 32 128 256 512; do
    sips -z $size $size gui/assets/icon.png --out "$iconset/icon_${size}x$size.png" >/dev/null
    double=$((size * 2))
    sips -z $double $double gui/assets/icon.png --out "$iconset/icon_${size}x$size@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/icon.icns"
rm -rf "$iconset"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>$name</string>
    <key>CFBundleDisplayName</key><string>$name</string>
    <key>CFBundleIdentifier</key><string>local.armchair-remote</string>
    <key>CFBundleExecutable</key><string>armchair-remote</string>
    <key>CFBundleIconFile</key><string>icon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSLocalNetworkUsageDescription</key>
    <string>To find and control your TV and its speaker.</string>
</dict>
</plist>
PLIST

# Signed for this Mac only; sharing the app would need an Apple developer ID.
codesign --force --sign - "$app"
echo "Built $app"
