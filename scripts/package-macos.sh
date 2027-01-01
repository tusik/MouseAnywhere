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
if [ "$#" -eq 0 ]; then
    cargo build --release --locked
elif [ "$#" -eq 3 ] && [ "$1" = --universal ]; then
    lipo "$2" -verify_arch arm64
    lipo "$3" -verify_arch x86_64
    mkdir -p target/release
else
    echo "Usage: $0 [--universal ARM64_BINARY X86_64_BINARY]" >&2
    exit 2
fi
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
binary="$app/Contents/MacOS/MouseAnywhere"
if [ "$#" -eq 0 ]; then
    cp target/release/mouse-anywhere "$binary"
else
    # Actions artifacts do not preserve the executable bit.
    lipo -create "$2" "$3" -output "$work/MouseAnywhere"
    lipo "$work/MouseAnywhere" -verify_arch arm64 x86_64
    install -m 755 "$work/MouseAnywhere" "$binary"
fi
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
    codesign --verify --strict --all-architectures "$mount/MouseAnywhere.app"
    packaged="$mount/MouseAnywhere.app/Contents/MacOS/MouseAnywhere"
    test -x "$packaged"
    if [ "$#" -gt 0 ]; then
        lipo "$packaged" -verify_arch arm64 x86_64
    fi
)
mv "$work/MouseAnywhere-macOS.dmg" "$dmg"
printf 'Created %s and %s (v%s)\n' "$app" "$dmg" "$version"
