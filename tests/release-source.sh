#!/bin/bash
# Offline fixtures for the GitHub Actions release gate. No network or tokens.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/release-source.sh

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
GITHUB_OUTPUT="$work/out"
GITHUB_STEP_SUMMARY="$work/summary"
GITHUB_EVENT_NAME=push
GITHUB_SHA=abc123
GITHUB_SERVER_URL=https://example.invalid
GITHUB_REPOSITORY=owner/TingKey
GITHUB_REPOSITORY_ID=42
good='{"id":123,"path":".github/workflows/macos.yml","event":"push","head_branch":"main",
  "repository":{"id":42},"head_repository":{"id":42},"head_sha":"abc123",
  "status":"completed","conclusion":"success"}'
files=$(jq -nc '
  ["TingKey.dmg","TingKey.zip","TingKey-source.zip","SHA256SUMS.txt"]
  | to_entries | map({id: (.key + 10), name: .value, expired:false,
      size_in_bytes:1, expires_at:"2099-01-01T00:00:00Z", digest:("sha256:" + "a"*64),
      workflow_run:{id:123,head_sha:"abc123",repository_id:42,head_repository_id:42}})')

gh() {
  case "${!#}" in
    */workflows/macos.yml/runs\?event=push\&head_sha=abc123\&*)
      [[ "$fixture" != error ]] || return 1
      printf '{"workflow_runs":[%s]}\n' "$fixture" ;;
    */runs/123/artifacts\?*)
      [[ "$assets" != error ]] || return 1
      printf '{"artifacts":%s}\n' "$assets" ;;
    *) echo "Unexpected API request: $*" >&2; return 1 ;;
  esac
}

sleep() {
  waits=$((waits + 1))
  [[ "$waits" -le 3 ]] || exit 1
  fixture=$next
}

fail() {
  echo "FAILED - $label, expected $expected, got $(cat "$GITHUB_OUTPUT") after $waits waits" >&2
  exit 1
}

check() {
  local label="$1" expected="$2" fixture="$3" assets="${4:-$files}" next="${5-$3}" waits=0
  : > "$GITHUB_OUTPUT"
  if resolve_packages > /dev/null; then
    grep -Fxq "mode=$expected" "$GITHUB_OUTPUT" || fail
    if [[ "$expected" == reuse ]]; then
      grep -Fxq 'run_id=123' "$GITHUB_OUTPUT" || fail
      grep -Fxq 'ids=10,11,12,13' "$GITHUB_OUTPUT" || fail
    else
      [[ "$(cat "$GITHUB_OUTPUT")" == mode=build ]] || fail
    fi
  else
    [[ "$expected" == error && ! -s "$GITHUB_OUTPUT" ]] || fail
  fi
  [[ "$waits" == "${6:-0}" ]] || fail
  echo "ok - $label"
}

check "reuse the exact commit" reuse "$good"
check "master branch" reuse "$(jq -c '.head_branch="master"' <<< "$good")"
check "prefer completed success over another active run" reuse "$(jq -c '.id=456 | .status="queued" | .conclusion=null' <<< "$good"),$good"
check "wait for simultaneous pushes" reuse "" "$files" "$good" 1
check "tag only" build "" "$files" "" 2
for status in queued in_progress; do
  check "wait for $status" reuse "$(jq -c --arg s "$status" '.status=$s | .conclusion=null' <<< "$good")" "$files" "$good" 1
done
cancelled=$(jq -c '.conclusion="cancelled"' <<< "$good")
check "cancelled build" build "$cancelled"
check "cancelled while waiting" build "$(jq -c '.status="queued" | .conclusion=null' <<< "$good")" "$files" "$cancelled" 1
check "failed build" build "$(jq -c '.conclusion="failure"' <<< "$good")"
untrusted=$(jq -rc '(.event="pull_request"), (.event="workflow_dispatch"), (.head_branch="v1.0.0"),
  (.path="other.yml"), (.head_sha="another"), (.head_repository.id=9), (.repository.id=9)' <<< "$good" | paste -sd, -)
check "exclude PRs, dispatches, tags, forks and other commits" build "$untrusted" error "$untrusted" 2
check "missing package" build "$good" "$(jq -c '.[1:]' <<< "$files")"
check "empty package" build "$good" "$(jq -c '.[1].size_in_bytes=0' <<< "$files")"
check "expired package" build "$good" "$(jq -c '.[2].expired=true' <<< "$files")"
check "near expiry" build "$good" "$(jq -c '.[2].expires_at=(now + 120 | todateiso8601)' <<< "$files")"
check "wrong run" build "$good" "$(jq -c '.[1].workflow_run.id=999' <<< "$files")"
check "wrong commit" build "$good" "$(jq -c '.[3].workflow_run.head_sha="another"' <<< "$files")"
check "duplicate package" build "$good" "$(jq -c '. + [.[1]]' <<< "$files")"
check "missing digest" build "$good" "$(jq -c '.[0].digest=null' <<< "$files")"
check "run lookup failed" error error
check "artifact lookup failed" error "$good" error
version=$(cargo metadata --locked --offline --no-deps --format-version 1 | jq -r '.packages[0].version')
check_version "v$version"
if check_version "v$version-rc" 2>/dev/null || check_version "v$version.0" 2>/dev/null ||
   check_version "v${version}0" 2>/dev/null; then exit 1; fi
echo "ok - release tags must match the package version"

# A release must ignore manual inputs even when an old build is available.
historical=0123456789abcdef0123456789abcdef01234567
git() { [[ "$*" == "merge-base --is-ancestor $historical $GITHUB_SHA" ]]; }
PREVIEW_SHA=$historical
check "ignore preview override on push" reuse "$good"
GITHUB_EVENT_NAME=workflow_dispatch
[[ "$(lookup_commit)" == "$historical" ]]
echo "ok - preview a previous commit"
PREVIEW_SHA=123456789abcdef0123456789abcdef012345678
check "reject unrelated history" error "$good" 2>/dev/null
PREVIEW_SHA=abc123
check "reject abbreviated preview SHA" error "$good" 2>/dev/null
PREVIEW_SHA=
check "preview the current commit" reuse "$good"
