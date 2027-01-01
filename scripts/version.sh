#!/bin/sh
set -eu
version=$(sed -n 's/^version="\(.*\)"$/\1/p' Cargo.toml | head -1)
printf '%s\n' "$version" | grep -E '^[0-9]+\.[0-9]+\.[0-9]+$'
