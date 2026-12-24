#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "$(uname -s)" == Darwin ]] || { echo "请在 macOS 上构建" >&2; exit 1; }
export MACOSX_DEPLOYMENT_TARGET=13.0
cargo build --release --locked --target-dir target
plutil -lint resources/Info.plist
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
  codesign --force --sign - --timestamp=none "$app"
else
  codesign --force --sign "$identity" --options runtime --timestamp "$app"
fi
codesign --verify --deep --strict --verbose=2 "$app"
ditto -c -k --keepParent "$app" "$stage/TingKey.zip"
mkdir -p "$stage/TingKey/.cargo" "$stage/TingKey/.github/workflows"
cp -p .cargo/config.toml "$stage/TingKey/.cargo/"
cp -p .github/workflows/macos.yml "$stage/TingKey/.github/workflows/"
cp -p .gitignore README.md Cargo.toml Cargo.lock config.example.toml "$stage/TingKey/"
cp -Rp src tests scripts resources "$stage/TingKey/"
ditto --norsrc -c -k --keepParent "$stage/TingKey" "$stage/TingKey-source.zip"
(cd "$stage" && shasum -a 256 TingKey.zip TingKey-source.zip > SHA256SUMS.txt)
if [[ -e dist/TingKey.app ]]; then mv dist/TingKey.app "$stage/previous.app"; fi
mv "$app" dist/TingKey.app
mv -f "$stage/TingKey.zip" dist/TingKey.zip
mv -f "$stage/TingKey-source.zip" dist/TingKey-source.zip
mv -f "$stage/SHA256SUMS.txt" dist/SHA256SUMS.txt
file dist/TingKey.app/Contents/MacOS/TingKey
echo "已在 $PWD/dist 生成 TingKey.app、TingKey.zip、TingKey-source.zip 和 SHA256SUMS.txt"
