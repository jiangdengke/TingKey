#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
case "${1:-}" in
  "") mode=local ;;
  --ci) mode=ci ;;
  *) echo "用法：$0 [--ci]" >&2; exit 2 ;;
esac
version="$(cargo metadata --locked --no-deps --format-version 1 | plutil -extract packages.0.version raw -)"
bundle_version="$(plutil -extract CFBundleShortVersionString raw resources/Info.plist)"
if [[ "$version" != "$bundle_version" ]]; then
  echo "Cargo.toml 版本 $version 与 Info.plist 版本 $bundle_version 不一致" >&2
  exit 1
fi
if [[ -n "${RELEASE_TAG:-}" ]]; then
  if [[ ! "$RELEASE_TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ || "$RELEASE_TAG" != "v$version" ]]; then
    echo "发布标签必须是 v${version}，当前为 $RELEASE_TAG" >&2
    exit 1
  fi
fi
if [[ "$mode" == ci ]]; then
  bash tests/release-source.sh
fi
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
bash scripts/build.sh
(cd dist && shasum -a 256 -c SHA256SUMS.txt)
unzip -tq dist/TingKey.zip
unzip -tq dist/TingKey-source.zip

# Verify the actual download, including the executable bit and resource seal.
verify="$(mktemp -d "$PWD/target/verify.XXXXXXXX")"
mount="$verify/volume"
mounted=0
cleanup_verification() {
  if [[ "$mounted" == 1 ]]; then
    hdiutil detach -quiet "$mount" || return
  fi
  rm -rf "$verify"
}
trap cleanup_verification EXIT
hdiutil verify -quiet dist/TingKey.dmg
mkdir "$mount"
hdiutil attach -quiet -readonly -nobrowse -noautoopen -mountpoint "$mount" dist/TingKey.dmg
mounted=1
test -f "$mount/.tingkey-installer"
test "$(readlink "$mount/Applications")" = /Applications
cmp resources/Install.zh-Hans.txt "$mount/安装说明.txt"
ditto "$mount/TingKey.app" "$verify/Applications/TingKey.app"
hdiutil detach -quiet "$mount"
mounted=0
installed="$verify/Applications/TingKey.app"
codesign --verify --deep --strict --verbose=2 "$installed"
test -x "$installed/Contents/MacOS/TingKey"
ditto -x -k dist/TingKey.zip "$verify"
ditto -x -k dist/TingKey-source.zip "$verify"
app="$verify/TingKey.app"
diff -qr "$app/Contents" "$installed/Contents"
test "$(plutil -extract CFBundleIconFile raw "$app/Contents/Info.plist")" = TingKey.icns
icon="$app/Contents/Resources/TingKey.icns"
cmp resources/TingKey.icns "$icon"
cmp resources/TingKey.icns "$verify/TingKey/resources/TingKey.icns"
cmp resources/TingKey.svg "$verify/TingKey/resources/TingKey.svg"
iconutil -c iconset -o "$verify/TingKey.iconset" "$icon"
for size in 16 32 128 256 512; do
  test -s "$verify/TingKey.iconset/icon_${size}x${size}.png"
  test -s "$verify/TingKey.iconset/icon_${size}x${size}@2x.png"
done
cmp config.example.toml "$app/Contents/Resources/config.example.toml"
cmp config.example.toml "$verify/TingKey/config.example.toml"
cmp README.md "$verify/TingKey/README.md"
for page in docs/cover.svg docs/feedback.gif docs/guide.md docs/development.md resources/Setup.png; do
  cmp "$page" "$verify/TingKey/$page"
done
test -x "$app/Contents/MacOS/TingKey"
codesign --verify --deep --strict --verbose=2 "$app"
plutil -lint "$app/Contents/Info.plist"
plutil -extract NSMicrophoneUsageDescription raw "$app/Contents/Info.plist" >/dev/null
codesign -d --entitlements - --xml "$app" > "$verify/entitlements.plist"
test "$(/usr/libexec/PlistBuddy -c 'Print :com.apple.security.device.audio-input' "$verify/entitlements.plist")" = true
cmp resources/TingKey.entitlements "$verify/TingKey/resources/TingKey.entitlements"
cmp src/asr.rs "$verify/TingKey/src/asr.rs"
cmp src/recording.rs "$verify/TingKey/src/recording.rs"
cmp src/wetype.rs "$verify/TingKey/src/wetype.rs"
cmp src/inline.rs "$verify/TingKey/src/inline.rs"
cmp src/platform/editor.rs "$verify/TingKey/src/platform/editor.rs"
cmp tests/inline.rs "$verify/TingKey/tests/inline.rs"
cmp tests/release-source.sh "$verify/TingKey/tests/release-source.sh"
cmp scripts/release-source.sh "$verify/TingKey/scripts/release-source.sh"
cmp src/setup.rs "$verify/TingKey/src/setup.rs"
cmp src/setup/authorization.rs "$verify/TingKey/src/setup/authorization.rs"
cmp src/platform/relaunch.rs "$verify/TingKey/src/platform/relaunch.rs"
cmp src/platform/audio.rs "$verify/TingKey/src/platform/audio.rs"
cmp src/brand.rs "$verify/TingKey/src/brand.rs"
cmp src/feedback.rs "$verify/TingKey/src/feedback.rs"
cmp src/feedback/motion.rs "$verify/TingKey/src/feedback/motion.rs"
cmp .github/workflows/macos.yml "$verify/TingKey/.github/workflows/macos.yml"
cmp Cargo.lock "$verify/TingKey/Cargo.lock"
if [[ "$mode" == ci ]]; then
  # GitHub-hosted builds do not require an interactive desktop or TCC grants.
  lipo "$app/Contents/MacOS/TingKey" -verify_arch arm64
else
  "$installed/Contents/MacOS/TingKey" --smoke-test
fi
