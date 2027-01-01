#!/usr/bin/env bash
# Copy the pinned executable, never a shim from the build machine's PATH.
set -euo pipefail
name=rclone
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) name=rclone.exe ;;
esac
src=$(mise which rclone)
if command -v cygpath >/dev/null; then src=$(cygpath -u "$src"); fi
cp "$src" "$1/$name"
chmod +x "$1/$name"
cp release/rclone-LICENSE "$2/"
"$1/$name" version
