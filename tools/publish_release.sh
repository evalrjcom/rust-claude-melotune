#!/bin/sh
# Publishes the GitHub release for the version in Cargo.toml.
# Run by the "release" job in .github/workflows/build.yml, from the repository root,
# with the built binaries in dist/. Needs GH_TOKEN, GITHUB_REPOSITORY, GITHUB_SHA,
# GITHUB_REF_TYPE and GITHUB_REF_NAME.
#
# Push to main: publishes vX.Y.Z once; does nothing if it is already published.
# Push of a v* tag: attaches the binaries to that release, creating it if needed.
set -eu

version=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -n 1)
# The version ends up in a tag and in command arguments, so accept only SemVer.
printf '%s\n' "$version" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?' || {
    echo "error: unusable version in Cargo.toml: '$version'" >&2
    exit 1
}
tag="v$version"
repo=$GITHUB_REPOSITORY

if [ "$GITHUB_REF_TYPE" = tag ] && [ "$GITHUB_REF_NAME" != "$tag" ]; then
    echo "error: tag $GITHUB_REF_NAME does not match Cargo.toml version $version" >&2
    exit 1
fi

[ -n "$(ls -A dist 2>/dev/null)" ] || { echo "error: dist/ is empty" >&2; exit 1; }
(cd dist && rm -f SHA256SUMS && sha256sum melotune_* > SHA256SUMS)

# "true" = unfinished draft, "false" = published, empty = no release.
draft=$(gh release view "$tag" --repo "$repo" --json isDraft --jq .isDraft 2>/dev/null || true)

if [ "$draft" = false ]; then
    if [ "$GITHUB_REF_TYPE" = tag ]; then
        # Published by hand from the web page: add the binaries.
        gh release upload "$tag" dist/* --repo "$repo" --clobber
    else
        # Never replace released binaries with ones from a later commit.
        echo "$tag is already published; nothing to do."
    fi
    exit 0
fi

# An existing tag must point at the commit these binaries were built from.
if tagged=$(gh api "repos/$repo/commits/refs/tags/$tag" --jq .sha 2>/dev/null) &&
    [ "$tagged" != "$GITHUB_SHA" ]; then
    echo "error: tag $tag exists on another commit; bump the version instead" >&2
    exit 1
fi

notes=$(mktemp)
trap 'rm -f "$notes"' EXIT
awk -v v="$version" '/^## /{ on = ($2 == v); next } on' CHANGELOG.md > "$notes"
grep -q '[^[:space:]]' "$notes" || {
    echo "error: CHANGELOG.md has no section for $version" >&2
    exit 1
}

# Left over from a run that failed part-way.
[ "$draft" != true ] || gh release delete "$tag" --repo "$repo" --yes

pre=
case $version in *-*) pre=--prerelease ;; esac
# Upload to a draft first, so a half-uploaded release is never visible.
gh release create "$tag" dist/* --repo "$repo" --draft $pre --target "$GITHUB_SHA" \
    --title "MeloTune $tag" --notes-file "$notes"
gh release edit "$tag" --repo "$repo" --draft=false
echo "Published $tag."
