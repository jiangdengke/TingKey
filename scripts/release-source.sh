#!/bin/bash
# Read-only Linux gate for version tags and manual release previews.
set -euo pipefail

lookup_commit() {
  # Historical previews use the current workflow, never code from the target.
  if [[ "$GITHUB_EVENT_NAME" == workflow_dispatch && -n "${PREVIEW_SHA:-}" ]]; then
    if [[ ! "$PREVIEW_SHA" =~ ^[0-9a-f]{40}$ ]] || ! git merge-base --is-ancestor "$PREVIEW_SHA" "$GITHUB_SHA"; then
      echo "::error::Preview requires the full SHA of a commit in the selected ref's history." >&2
      return 1
    fi
    echo "$PREVIEW_SHA"
  else
    echo "$GITHUB_SHA"
  fi
}

branch_runs() {
  # Filter by immutable commit first. A PR, dispatch, different workflow or
  # another tag can have the very same SHA and must not supply release files.
  gh api --paginate "repos/$GITHUB_REPOSITORY/actions/workflows/macos.yml/runs?event=push&head_sha=$1&per_page=100" |
    jq -rs --arg sha "$1" --argjson repo "$GITHUB_REPOSITORY_ID" '
      .[].workflow_runs[]
      | select(.event == "push" and .path == ".github/workflows/macos.yml"
          and (.id | type) == "number"
          and .repository.id == $repo and .head_repository.id == $repo
          and .head_sha == $sha and (.head_branch == "main" or .head_branch == "master"))
      | [.id, .status, (.conclusion // "-")] | @tsv'
}

package_ids() {
  local run="$1"
  # Require one complete set from one run. Allow time to download before
  # expiry and pin immutable artifact IDs instead of resolving names again.
  gh api "repos/$GITHUB_REPOSITORY/actions/runs/$run/artifacts?per_page=100" |
    jq -r --arg sha "$2" --argjson repo "$GITHUB_REPOSITORY_ID" --argjson run "$run" '
      ["SHA256SUMS.txt", "TingKey-source.zip", "TingKey.dmg", "TingKey.zip"] as $names
      | [.artifacts[] | select(.name as $name | $names | index($name))]
      | select((map(.name) | sort) == $names)
      | select(all(.[];
          (.id | type) == "number" and .workflow_run.id == $run and .workflow_run.head_sha == $sha
          and .workflow_run.repository_id == $repo and .workflow_run.head_repository_id == $repo
          and .expired == false and (.expires_at | fromdateiso8601) > (now + 600)
          and .size_in_bytes > 0 and ((.digest // "") | test("^sha256:[0-9a-f]{64}$"))))
      | map(.id | tostring) | join(",")'
}

resolve_packages() {
  local sha runs run status conclusion ids active
  sha=$(lookup_commit) || return 1
  # A branch push and tag push can reach Actions a few seconds apart.
  local grace=2
  while true; do
    runs=$(branch_runs "$sha") || return 1
    active=false
    while IFS=$'\t' read -r run status conclusion; do
      [[ -n "$run" ]] || continue
      if [[ "$status" != completed ]]; then
        active=true
      elif [[ "$conclusion" == success ]]; then
        ids=$(package_ids "$run" "$sha") || return 1
        if [[ -n "$ids" ]]; then
          printf 'mode=reuse\nrun_id=%s\nids=%s\n' "$run" "$ids" >> "$GITHUB_OUTPUT"
          echo "Reusing verified packages from $GITHUB_SERVER_URL/$GITHUB_REPOSITORY/actions/runs/$run" | tee -a "$GITHUB_STEP_SUMMARY"
          return
        fi
      fi
    done <<< "$runs"
    if [[ "$active" == true ]]; then
      echo "Waiting for the branch build of $sha"
    elif [[ -z "$runs" && "$grace" -gt 0 ]]; then
      grace=$((grace - 1))
      echo "Waiting for a concurrent branch push to appear"
    else
      echo "mode=build" >> "$GITHUB_OUTPUT"
      echo "No complete, unexpired build for $sha. A version tag requires a macOS build." | tee -a "$GITHUB_STEP_SUMMARY"
      return
    fi
    # The job timeout bounds waiting. API failures and timeouts stop the
    # workflow rather than launching a second build on uncertain evidence.
    sleep 15
  done
}

check_version() {
  local version
  version=$(cargo metadata --locked --no-deps --offline --format-version 1 | jq -er '.packages[0].version') || return 1
  if [[ ! "$1" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ || "$1" != "v$version" ]]; then
    echo "::error::Expected v$version, got $1" >&2
    return 1
  fi
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  [[ "$(git rev-parse HEAD)" == "$GITHUB_SHA" ]] || exit 1
  if [[ "$GITHUB_EVENT_NAME" == push ]]; then
    [[ "$GITHUB_REF_TYPE" == tag ]] || exit 1
    check_version "$GITHUB_REF_NAME"
  fi
  resolve_packages
fi
