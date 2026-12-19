#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
version=$(python3 scripts/package-version.py)
# Keep the marketing version numeric and use Apple's beta build suffix.
release=${version%%+*}
short_version=${release%%-*}
build_version=$short_version
case "$release" in
    *-beta) build_version="${short_version}b1" ;;
    *-beta.*) build_version="${short_version}b${release##*.}" ;;
esac
cargo build --release --locked
app=target/release/MouseAnywhere.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
for locale in en zh-Hans; do
    target="$app/Contents/Resources/$locale.lproj"
    mkdir -p "$target"
    cp "scripts/$locale.lproj/InfoPlist.strings" "$target/"
    plutil -lint "$target/InfoPlist.strings"
done
cp target/release/mouse-anywhere "$app/Contents/MacOS/MouseAnywhere"
plist="$app/Contents/Info.plist"
cp scripts/Info.plist "$plist"
plutil -insert CFBundleShortVersionString -string "$short_version" "$plist"
plutil -insert CFBundleVersion -string "$build_version" "$plist"
plutil -lint "$plist"
identity=${MOUSEANYWHERE_SIGN_IDENTITY:--}
if [ "$identity" = "-" ]; then
    printf '%s\n' 'Using ad hoc signing. Rebuilt apps may need new macOS permissions.' >&2
fi
codesign --force --sign "$identity" "$app"
codesign --verify --strict "$app"
ditto -c -k --keepParent "$app" target/release/MouseAnywhere-macOS.zip
printf 'Created %s (v%s)\n' "$app" "$version"
