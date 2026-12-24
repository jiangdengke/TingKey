#!/bin/bash
# Optional. The checked-in ICNS is used for ordinary builds.
set -euo pipefail
cd "$(dirname "$0")/.."
command -v rsvg-convert >/dev/null || { echo "重新渲染 SVG 需要 librsvg 的 rsvg-convert" >&2; exit 1; }
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
icons="$tmp/TingKey.iconset"
mkdir "$icons"
for points in 16 32 128 256 512; do
  for scale in 1 2; do
    suffix=""
    if [[ "$scale" == 2 ]]; then suffix="@2x"; fi
    pixels=$((points * scale))
    rsvg-convert -w "$pixels" -h "$pixels" resources/TingKey.svg \
      -o "$icons/icon_${points}x${points}${suffix}.png"
  done
done
iconutil -c icns -o resources/TingKey.icns "$icons"
