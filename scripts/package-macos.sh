#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --release --locked
app=target/release/MouseAnywhere.app
mkdir -p "$app/Contents/MacOS"
cp target/release/mouse-anywhere "$app/Contents/MacOS/MouseAnywhere"
cp scripts/Info.plist "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify "$app"
ditto -c -k --keepParent "$app" target/release/MouseAnywhere-macOS.zip
printf 'Created %s\n' "$app"
