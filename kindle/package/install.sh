#!/bin/sh
set -eu
umask 077
source_dir=$(CDPATH='' cd -P -- "$(dirname -- "$0")" && pwd -P)
. "$source_dir/layout.sh"
plain_dir /pdata && plain_dir "$documents" || fail 'Kindle storage is unavailable'

mkdir -m 700 "$install_lock" || fail 'another lifecycle operation is active'
stage=
backup=
cleanup() {
    if [ -n "$stage" ]; then
        for name in $payload .owner; do rm -f -- "$stage/$name"; done
        rmdir -- "$stage" 2>/dev/null || :
    fi
    if [ -n "$backup" ] && [ ! -e "$app" ] && [ ! -L "$app" ]; then
        mv -- "$backup" "$app" 2>/dev/null || :
    fi
    rmdir -- "$install_lock"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

plain_file "$source_dir/launcher.png" && [ -s "$source_dir/launcher.png" ] || fail 'launcher icon is missing'
if [ -e "$shortcut" ] || [ -L "$shortcut" ]; then
    own_shortcut || fail 'library entry is already owned by another file'
fi

replace=1
if [ -e "$app" ] || [ -L "$app" ]; then
    require_installation
    replace=0
fi
for name in $payload; do
    plain_file "$source_dir/$name" && [ -s "$source_dir/$name" ] || fail "missing package file: $name"
    if [ "$replace" = 0 ] && ! cmp -s "$source_dir/$name" "$app/$name"; then replace=1; fi
done
if [ -e "$state" ] || [ -L "$state" ]; then
    plain_dir "$state" || fail 'private state path is invalid'
else
    mkdir -m 700 "$state"
fi
if [ -e "$state/runtime" ] || [ -L "$state/runtime" ]; then
    plain_dir "$state/runtime" || fail 'private runtime path is invalid'
else
    mkdir -m 700 "$state/runtime"
fi
chmod 700 "$state" "$state/runtime"

if [ "$replace" = 1 ]; then
    stage=$(mktemp -d /pdata/.mercury.stage.XXXXXX)
    for name in $payload; do
        cp -- "$source_dir/$name" "$stage/$name"
        case "$name" in *.png|LICENSE.*) chmod 644 "$stage/$name";; *) chmod 755 "$stage/$name";; esac
    done
    printf '%s\n' "$marker" > "$stage/.owner"
    if [ -d "$app" ]; then
        stop_ui
        stop_service
        backup=$(mktemp -d /pdata/.mercury.previous.XXXXXX)
        rmdir -- "$backup"
        mv -- "$app" "$backup"
    fi
    mv -- "$stage" "$app"
    stage=
fi
if [ ! -e "$shortcut" ] && [ ! -L "$shortcut" ]; then
    (umask 022; set -C; launcher > "$shortcut") || fail 'cannot create library entry'
fi
own_shortcut || fail 'library entry changed during installation'
chmod 755 "$shortcut"
if [ -n "$backup" ]; then printf '%s\n' "Previous executables retained in $backup"; fi
