#!/bin/bash
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."
npm run build:ui
command -v cargo >/dev/null || { echo "Install stable Rust and put cargo on PATH." >&2; exit 1; }
# Rust includes source locations in panic messages, including locations in dependencies.
sep=$'\x1f'
flags="${CARGO_ENCODED_RUSTFLAGS:-}"
if [[ -z "$flags" && -n "${RUSTFLAGS:-}" ]]; then
  flags="${RUSTFLAGS// /$sep}"
fi
for mapping in "$HOME=/home/build" "$PWD=/src/fokus" "${CARGO_HOME:-$HOME/.cargo}=/cargo" "$(rustc --print sysroot)=/rust"; do
  flags="${flags:+$flags$sep}--remap-path-prefix=$mapping"
done
export CARGO_ENCODED_RUSTFLAGS="$flags"
export COPYFILE_DISABLE=1
cargo build --workspace --locked --release --features custom-protocol
app="dist/Nomore.app"
mac="$app/Contents/MacOS"
res="$app/Contents/Resources"
rm -rf "$app"
mkdir -p "$mac" "$res" "$app/Contents/Library/LaunchAgents" target/Nomore.iconset
install -m 755 target/release/fokus "$mac/Nomore"
install -m 755 target/release/fokus-helper "$mac/fokus-helper"
install -m 755 target/release/nomore-recovery "$mac/nomore-recovery"
cp desktop/io.github.rezayov.nomore.recovery.plist "$app/Contents/Library/LaunchAgents/"
/usr/bin/strip -S -x "$mac/Nomore" "$mac/fokus-helper" "$mac/nomore-recovery"
cp -R public/icons "$res/"
cp -R themes "$res/"
cp scripts/{install,uninstall}-helper.sh "$res/"
mkdir -p "$res/licenses"
cp LICENSE NOTICE.md licenses/*.txt "$res/licenses/"
cp desktop/Info.plist "$app/Contents/Info.plist"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" desktop/icons/icon.png --out "target/Nomore.iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" desktop/icons/icon.png --out "target/Nomore.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns target/Nomore.iconset -o "$res/Nomore.icns"
# Ensure Finder, Dock, LaunchServices, and iconservicesagent can read the bundle and icons
# even when packaged under a restrictive shell umask (e.g. 077).
chmod -R u+rwX,go+rX,go-w "$app"
sign=(--force --sign "${NOMORE_SIGN_IDENTITY:--}")
if [[ -n "${NOMORE_SIGN_IDENTITY:-}" ]]; then
  sign+=(--options runtime --timestamp)
fi
codesign "${sign[@]}" "$mac/fokus-helper"
codesign "${sign[@]}" "$mac/nomore-recovery"
codesign "${sign[@]}" --entitlements desktop/entitlements.plist "$app"
codesign --verify --strict --deep "$app"
zip="dist/Nomore-$(uname -m).zip"
ditto --norsrc --noextattr --noqtn -c -k --keepParent "$app" "$zip"
if [[ -n "${NOMORE_NOTARY_PROFILE:-}" ]]; then
  xcrun notarytool submit "$zip" --keychain-profile "$NOMORE_NOTARY_PROFILE" --wait
  xcrun stapler staple "$app"
  xcrun stapler validate "$app"
  ditto --norsrc --noextattr --noqtn -c -k --keepParent "$app" "$zip"
fi
# Standard Installer payload. No install hooks or automatic helper activation.
pkg_meta=$(mktemp -d "$PWD/target/pkg.XXXXXX")
staging="$pkg_meta/root"
components="$pkg_meta/components.plist"
trap 'rm -rf "$pkg_meta"' EXIT
mkdir -p "$staging"
ditto --norsrc --noextattr --noqtn "$app" "$staging/Nomore.app"
chmod -R u+rwX,go+rX,go-w "$staging/Nomore.app"
# Disable bundle relocation so Installer always writes to /Applications/Nomore.app
# even when another copy (such as dist/Nomore.app) exists on disk.
pkgbuild --analyze --root "$staging" "$components"
/usr/libexec/PlistBuddy -c 'Set :0:BundleIsRelocatable false' "$components"
pkgbuild --root "$staging" --component-plist "$components" --install-location /Applications \
  --ownership recommended \
  --identifier io.github.rezayov.nomore --version "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' desktop/Info.plist)" \
  dist/Nomore.pkg
echo "Built $app, $zip and dist/Nomore.pkg"
