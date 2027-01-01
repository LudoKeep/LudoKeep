#!/bin/sh
# Invoke via mise exec -- ./scripts/test-vaults.sh
set -eu
dir=$(mktemp -d "${TMPDIR:-/tmp}/ludokeep-test.XXXXXXXX")
trap 'rm -rf "$dir"' EXIT
export RCLONE_CONFIG="$dir/rclone.conf"
# Never inherit remote definitions from the developer's environment.
for var in $(env | sed -n 's/^\(RCLONE_[A-Z0-9_]*\)=.*/\1/p'); do
    if [ "$var" != RCLONE_CONFIG ]; then unset "$var"; fi
done
touch "$RCLONE_CONFIG"
rclone config create plain local >/dev/null
for remote in versionfixture separatefixture nativefixture modfixture datafixture healthfixture configfixture installfixture integrityfixture isofixture assetfixture scanfixture inventoryfixture journalfixture migrationfixture rangefixture testcrypt compressedfixture secondcrypt primaryfixture replicafixture wirefixture livefixture; do
    rclone config create "$remote" crypt remote "$dir/$remote" password "fixture-$remote" --obscure >/dev/null
done
export LK_DISPOSABLE=yes
cargo test --release --locked "$@" -- --include-ignored
