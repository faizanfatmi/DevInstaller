#!/usr/bin/env bash
set -euo pipefail

tag="v$RELEASE_VERSION"
repo_args=(--repo "$GITHUB_REPOSITORY")
ref="refs/tags/$tag"
existing_refs=$(git ls-remote "$GITHUB_SERVER_URL/$GITHUB_REPOSITORY.git" "$ref" "$ref^{}")
tag_sha=$(awk -v ref="$ref" '$2 == ref { print $1 }' <<< "$existing_refs")
peeled_sha=$(awk -v ref="$ref^{}" '$2 == ref { print $1 }' <<< "$existing_refs")

if [[ -n "$tag_sha" && "${peeled_sha:-$tag_sha}" != "$REVISION" ]]; then
  echo "$tag already points at a different revision" >&2
  exit 1
fi

cd release
artifacts=()
while read -r slug; do
  case "$slug" in
    linux-*) suffix=AppImage ;;
    windows-*) suffix=zip ;;
    macos-*) suffix=dmg ;;
    *) echo "Unrecognized target: $slug" >&2; exit 1 ;;
  esac
  artifact="DevInstaller-$tag-$slug.$suffix"
  test -s "$artifact"
  artifacts+=("$artifact")
done < <(jq -r '.[].slug' ../.github/desktop-targets.json)
test "${#artifacts[@]}" -gt 0
sha256sum "${artifacts[@]}" > SHA256SUMS

if [[ -z "$tag_sha" ]]; then
  gh api --method POST "repos/$GITHUB_REPOSITORY/git/refs" \
    -f ref="$ref" -f sha="$REVISION" --silent
fi

if draft=$(gh release view "$tag" "${repo_args[@]}" --json isDraft --jq .isDraft); then
  if [[ "$draft" == false ]]; then
    echo "$tag is already published"
    exit 0
  fi
else
  flags=()
  if [[ "${RELEASE_VERSION%%+*}" == *-* ]]; then
    flags+=(--prerelease)
  fi
  gh release create "$tag" "${repo_args[@]}" --verify-tag --draft --generate-notes "${flags[@]}"
fi

gh release upload "$tag" "${repo_args[@]}" --clobber "${artifacts[@]}" SHA256SUMS
gh release edit "$tag" "${repo_args[@]}" --draft=false
