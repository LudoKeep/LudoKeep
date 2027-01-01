#!/bin/bash
# Ask this exact running instance to close. Never send a quit signal.
set -eu
app=/Applications/LudoKeep.app/Contents/MacOS/LudoKeep
pids=$(ps -axo pid=,comm= | awk -v target="$app" '$2==target {print $1}')
[ -n "$pids" ] || exit 0
[[ "$pids" =~ ^[0-9]+$ ]] || { echo 'Multiple instances. Update deferred.' >&2; exit 1; }
request="$HOME/Library/Application Support/LudoKeep/.update-$pids"
[ ! -e "$request.ready" ] && [ ! -e "$request.busy" ] || exit 1
umask 077
mkdir "$request"
trap 'rmdir "$request" "$request.ready" "$request.busy" 2>/dev/null || true' EXIT
for ((i=0;i<120;i++)); do
    if [ -d "$request.busy" ]; then echo 'LudoKeep is busy. Update deferred.' >&2; exit 1; fi
    if [ -d "$request.ready" ] && ! kill -0 "$pids" 2>/dev/null; then exit 0; fi
    sleep 0.1
done
echo 'No confirmed idle shutdown. Update deferred.' >&2
exit 1
