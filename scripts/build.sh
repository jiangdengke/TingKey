#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "$(uname -s)" == Darwin ]] || { echo "请在 macOS 上构建" >&2; exit 1; }
export MACOSX_DEPLOYMENT_TARGET=13.0
cargo build --release --locked --target-dir target
plutil -lint resources/Info.plist
plutil -lint resources/TingKey.entitlements
mkdir -p dist
stage="$(mktemp -d "$PWD/dist/.build.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
app="$stage/TingKey.app"
mkdir -p "$app/Contents/"{MacOS,Resources}
install -m 755 target/release/tingkey "$app/Contents/MacOS/TingKey"
install -m 644 resources/Info.plist "$app/Contents/Info.plist"
install -m 644 resources/TingKey.icns config.example.toml "$app/Contents/Resources/"
identity="${CODE_SIGN_IDENTITY:--}"
if [[ "$identity" == "-" ]]; then
  codesign --force --entitlements resources/TingKey.entitlements --sign - --timestamp=none "$app"
else
  codesign --force --entitlements resources/TingKey.entitlements --sign "$identity" --options runtime --timestamp "$app"
fi
codesign --verify --deep --strict --verbose=2 "$app"
ditto -c -k --keepParent "$app" "$stage/TingKey.zip"
# Drag-to-install image, no privileged installer or post-install scripts.
image="$stage/installer"
mkdir "$image"
ditto "$app" "$image/TingKey.app"
ln -s /Applications "$image/Applications"
install -m 644 resources/Install.zh-Hans.txt "$image/安装说明.txt"
touch "$image/.tingkey-installer"
hdiutil create -quiet -srcfolder "$image" -volname 'TingKey · 拖到应用程序' \
  -fs HFS+ -format UDZO "$stage/TingKey.dmg"
mkdir -p "$stage/TingKey/.cargo" "$stage/TingKey/.github/workflows"
cp -p .cargo/config.toml "$stage/TingKey/.cargo/"
cp -p .github/workflows/macos.yml "$stage/TingKey/.github/workflows/"
cp -p .gitignore README.md Cargo.toml Cargo.lock config.example.toml "$stage/TingKey/"
cp -Rp src tests scripts resources docs "$stage/TingKey/"
ditto --norsrc -c -k --keepParent "$stage/TingKey" "$stage/TingKey-source.zip"
(cd "$stage" && shasum -a 256 TingKey.dmg TingKey.zip TingKey-source.zip > SHA256SUMS.txt)
# A developer can be using the previous build. Do not replace its resource
# directory while it is running. The installers always contain this build.
out=dist
running="$(ps -ax -o comm=)"
if grep -Fx "$PWD/dist/TingKey.app/Contents/MacOS/TingKey" <<< "$running" >/dev/null; then
  version="$(plutil -extract CFBundleShortVersionString raw resources/Info.plist)"
  out="dist/$version"
  if grep -Fx "$PWD/$out/TingKey.app/Contents/MacOS/TingKey" <<< "$running" >/dev/null; then
    out="$(mktemp -d "$PWD/dist/$version.XXXXXXXX")"
  fi
  mkdir -p "$out"
  echo "检测到旧版正在运行，保留原副本。"
fi
if [[ -e "$out/TingKey.app" ]]; then mv "$out/TingKey.app" "$stage/previous.app"; fi
mv "$app" "$out/TingKey.app"
mv -f "$stage/TingKey.dmg" dist/TingKey.dmg
mv -f "$stage/TingKey.zip" dist/TingKey.zip
mv -f "$stage/TingKey-source.zip" dist/TingKey-source.zip
mv -f "$stage/SHA256SUMS.txt" dist/SHA256SUMS.txt
file "$out/TingKey.app/Contents/MacOS/TingKey"
echo "应用位于 $out/TingKey.app"
echo "已在 $PWD/dist 生成 TingKey.dmg、TingKey.zip、TingKey-source.zip 和 SHA256SUMS.txt"
