#!/bin/sh
set -eu
umask 077
source_dir=$(CDPATH='' cd -P -- "$(dirname -- "$0")" && pwd -P)
. "$source_dir/layout.sh"
# KPM runs the *old* uninstall hook first. Keep the installed application
# until the replacement is fully staged. A failed install hook also invokes
# the *new* uninstall hook without arguments before it has committed.
[ "${1:-}" != upgrade ] || exit 0
if ! plain_file "$source_dir/.installed"; then
    printf '%s\n' 'Skipping cleanup of an uncommitted installation.'
    exit 0
fi
[ "$(cat "$source_dir/.installed")" = "$marker" ] || fail 'invalid installation marker'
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
