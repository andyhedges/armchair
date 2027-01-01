#!/bin/sh
# Build Armchair Remote and add it to this user's applications menu.
# Building needs a C compiler, pkg-config and the OpenSSL headers
# (on Debian and Ubuntu: build-essential pkg-config libssl-dev).
set -eu
cd "$(dirname "$0")/.."

bin="$HOME/.local/bin"
data="${XDG_DATA_HOME:-$HOME/.local/share}"

cargo build --release --locked -p lgtv-gui
target="${CARGO_TARGET_DIR:-target}"

install -Dm755 "$target/release/armchair-remote" "$bin/armchair-remote"
install -Dm644 gui/assets/icon.svg "$data/icons/hicolor/scalable/apps/armchair-remote.svg"
install -Dm644 -t "$data/doc/armchair-remote" LICENSE THIRD-PARTY-LICENSES.txt
mkdir -p "$data/applications"
cat > "$data/applications/armchair-remote.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Armchair Remote
Comment=Control your TV and see what is on
Exec="$bin/armchair-remote"
Icon=armchair-remote
StartupWMClass=armchair-remote
Categories=AudioVideo;TV;
DESKTOP
echo "Installed. Look for Armchair Remote in your applications menu."
