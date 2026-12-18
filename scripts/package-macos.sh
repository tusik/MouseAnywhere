#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
version=$(python3 scripts/package-version.py)
cargo build --release --locked
app=target/release/MouseAnywhere.app
mkdir -p "$app/Contents/MacOS"
cp target/release/mouse-anywhere "$app/Contents/MacOS/MouseAnywhere"
plist="$app/Contents/Info.plist"
cp scripts/Info.plist "$plist"
plutil -insert CFBundleShortVersionString -string "$version" "$plist"
plutil -insert CFBundleVersion -string "$version" "$plist"
plutil -lint "$plist"
identity=${MOUSEANYWHERE_SIGN_IDENTITY:--}
if [ "$identity" = "-" ]; then
    printf '%s\n' 'Using ad hoc signing. Rebuilt apps may need new macOS permissions.' >&2
fi
codesign --force --sign "$identity" "$app"
codesign --verify --strict "$app"
ditto -c -k --keepParent "$app" target/release/MouseAnywhere-macOS.zip
printf 'Created %s (v%s)\n' "$app" "$version"
