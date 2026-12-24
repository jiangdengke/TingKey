#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
case "${1:-}" in
  "") mode=local ;;
  --ci) mode=ci ;;
  *) echo "用法：$0 [--ci]" >&2; exit 2 ;;
esac
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
bash scripts/build.sh
(cd dist && shasum -a 256 -c SHA256SUMS.txt)
unzip -tq dist/TingKey.zip
unzip -tq dist/TingKey-source.zip

# Verify the actual download, including the executable bit and resource seal.
verify="$(mktemp -d "$PWD/target/verify.XXXXXXXX")"
trap 'rm -rf "$verify"' EXIT
ditto -x -k dist/TingKey.zip "$verify"
ditto -x -k dist/TingKey-source.zip "$verify"
app="$verify/TingKey.app"
test -x "$app/Contents/MacOS/TingKey"
codesign --verify --deep --strict --verbose=2 "$app"
plutil -lint "$app/Contents/Info.plist"
cmp .github/workflows/macos.yml "$verify/TingKey/.github/workflows/macos.yml"
cmp Cargo.lock "$verify/TingKey/Cargo.lock"
if [[ "$mode" == ci ]]; then
  # GitHub-hosted builds do not require an interactive desktop or TCC grants.
  lipo "$app/Contents/MacOS/TingKey" -verify_arch arm64
else
  "$app/Contents/MacOS/TingKey" --smoke-test
fi
