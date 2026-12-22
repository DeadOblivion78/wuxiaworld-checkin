#!/usr/bin/env bash
# Marks the highest version in a repo as its latest release. Installed apps
# read releases/latest/download/latest.json, so the mark decides what they get.
# Usage: GH_TOKEN=... mark-latest.sh owner/repo
set -euo pipefail
repo=$1
newest=$(gh api "repos/$repo/releases?per_page=100" \
  --jq '.[] | select((.draft or .prerelease) | not) | "\(.tag_name) \(.id)"' |
  { grep -E '^v[0-9]+\.[0-9]+\.[0-9]+ ' || true; } | sort -V | tail -n 1)
if [ -z "$newest" ]; then
  echo "$repo has no releases yet"
  exit 0
fi
read -r tag id <<<"$newest"
now=$(gh api "repos/$repo/releases/latest" --jq .tag_name || true)
if [ "$now" = "$tag" ]; then
  echo "$repo: $tag is already the latest"
  exit 0
fi
gh api -X PATCH "repos/$repo/releases/$id" -f make_latest=true --silent
echo "$repo: latest is now $tag (was ${now:-not set})"
