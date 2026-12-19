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
dmg=target/release/MouseAnywhere-macOS.dmg
tools=target/dmg-tools
dmgbuild_version=1.6.5
installed_version=$("$tools/bin/python" -c 'import dmgbuild; print(dmgbuild.__version__)' 2>/dev/null || true)
if [ "$installed_version" != "$dmgbuild_version" ]; then
    python3 -m venv "$tools"
    "$tools/bin/python" -m pip install "dmgbuild==$dmgbuild_version"
fi
work=$(mktemp -d target/release/dmg.XXXXXXXX)
trap 'rm -rf "$work"' EXIT
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
mkdir "$work/MouseAnywhere.iconset"
xcrun swift scripts/macos-artwork.swift "$work" "v$(printf '%s' "$release" | sed 's/-/./')"
iconutil -c icns "$work/MouseAnywhere.iconset" -o "$app/Contents/Resources/MouseAnywhere.icns"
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
"$tools/bin/dmgbuild" -s scripts/dmg-settings.py -D app="$app" -D artwork="$work" \
    MouseAnywhere "$work/MouseAnywhere-macOS.dmg"
hdiutil verify -quiet "$work/MouseAnywhere-macOS.dmg"
# Validate the distribution copy too. Finder metadata can invalidate a signed app.
(
    mount="$PWD/$work/volume"
    mkdir "$mount"
    hdiutil attach -quiet -readonly -nobrowse -mountpoint "$mount" "$work/MouseAnywhere-macOS.dmg"
    trap 'hdiutil detach -quiet "$mount"' EXIT
    test "$(readlink "$mount/Applications")" = /Applications
    codesign --verify --strict "$mount/MouseAnywhere.app"
)
mv "$work/MouseAnywhere-macOS.dmg" "$dmg"
printf 'Created %s and %s (v%s)\n' "$app" "$dmg" "$version"
