#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
rust_version=$(awk -F '"' '/^rust-version[[:space:]]*=/ { print $2; exit }' Cargo.toml)
rubocop_revision=$(sed -n 's/^# RuboCop revision: //p' tools/oracle/baseline.txt)
if [ -z "$rust_version" ] || [ -z "$rubocop_revision" ]; then
    echo "error: could not read the Rust version or the RuboCop revision" >&2
    exit 1
fi

image=rustocop-test
docker build \
    --file Dockerfile.test \
    --build-arg RUST_VERSION="$rust_version" \
    --build-arg RUBOCOP_REVISION="$rubocop_revision" \
    --tag "$image" \
    .

# In a git worktree, .git names the main checkout's git directory by its
# host path. Mount that directory at the same path, so that git works.
git_dir=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)
case $git_dir in
    "" | "$PWD"/*) set -- "$image" "$@" ;;
    *) set -- --volume "$git_dir:$git_dir:ro" "$image" "$@" ;;
esac

exec docker run --rm \
    --volume "$PWD:/work:ro" \
    --volume rustocop-test-target:/target \
    --volume rustocop-test-registry:/usr/local/cargo/registry \
    "$@"
