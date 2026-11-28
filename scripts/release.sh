#!/usr/bin/env bash
set -euo pipefail

if (( $# != 1 )); then
    echo "Usage: $0 <version>  (example: $0 0.1.2)" >&2
    exit 2
fi

cd "$(dirname "$0")/.."
version=${1#v}
tag="v$version"
if [[ $(git branch --show-current) != master ]]; then
    echo "Switch to master before releasing." >&2
    exit 1
fi
remote_tag=$(git ls-remote --refs origin "refs/tags/$tag")
if [[ -n $remote_tag ]] || git show-ref --verify --quiet "refs/tags/$tag"; then
    echo "Tag $tag already exists. Release tags are never moved." >&2
    exit 1
fi

# Use the exact requested SemVer; don't inherit build metadata from the old release.
nix develop --command cargo set-version --workspace --metadata '' -- "$version"
git diff HEAD -- Cargo.toml Cargo.lock
nix develop --command just verify

git commit --only -m "Bump version to $version" -- Cargo.toml Cargo.lock
git tag -a "$tag" -m "Orbit $version"
if ! git push --atomic origin refs/heads/master "refs/tags/$tag"; then
    echo "Release commit and tag kept locally. Resolve the push error, then retry:" >&2
    echo "  git push --atomic origin refs/heads/master refs/tags/$tag" >&2
    exit 1
fi
