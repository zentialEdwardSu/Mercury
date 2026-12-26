#!/bin/sh
set -eu
umask 077
source_dir=$(CDPATH='' cd -P -- "$(dirname -- "$0")" && pwd -P)
. "$source_dir/layout.sh"
plain_dir /pdata || fail 'Kindle state partition is unavailable'
mkdir -m 700 "$install_lock" || fail 'another lifecycle operation is active'
trap 'rmdir -- "$install_lock"' EXIT
trap 'exit 1' HUP INT TERM

if [ -e "$app" ] || [ -L "$app" ]; then
    require_installation
    if [ -e "$state" ] || [ -L "$state" ]; then
        plain_dir "$state" || fail 'private state path is invalid'
    fi
    stop_ui
    stop_service
    for name in $payload .owner; do rm -- "$app/$name"; done
    rmdir -- "$app"
fi
if plain_dir "$documents" && own_shortcut; then rm -- "$shortcut"; fi
printf '%s\n' 'Removed Mercury executables. Private pairing state and books were retained.'
