#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --release --locked
app=target/release/MouseAnywhere.app
mkdir -p "$app/Contents/MacOS"
cp target/release/mouse-anywhere "$app/Contents/MacOS/MouseAnywhere"
cp scripts/Info.plist "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
identity=${MOUSEANYWHERE_SIGN_IDENTITY:--}
if [ "$identity" = "-" ]; then
    printf '%s\n' 'Using ad hoc signing. Rebuilt apps may need new macOS permissions.' >&2
fi
codesign --force --sign "$identity" "$app"
codesign --verify --strict "$app"
ditto -c -k --keepParent "$app" target/release/MouseAnywhere-macOS.zip
printf 'Created %s\n' "$app"
