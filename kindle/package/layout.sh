#!/bin/sh
# Shared KPM layout and ownership checks. Sourced by each lifecycle entry point.
export PATH=/usr/sbin:/usr/bin:/sbin:/bin:/usr/local/bin
IFS=$(printf ' \t\n_')
IFS=${IFS%_}
unset LD_PRELOAD LD_LIBRARY_PATH
package=mercury
title='Mercury'
app=/pdata/.$package
state=/pdata/$package
documents=/mnt/us/documents
shortcut="$documents/$title.sh"
marker=$package/kindlehf
binaries="mercury-agent mercury-ui mercury-ble mercury-kfx mercury-jxr mercury-share"
resources="icon.png LICENSE.jxrlib LICENSE.musl LICENSE.zig"
payload="$binaries $resources"
install_lock=/pdata/.$package.install-lock
lock=$app/.launch-lock
service_record=$state/service.pid
service_socket=$state/mercury.sock

fail() { printf '%s\n' "$package: $*" >&2; exit 1; }

plain_dir() { [ -d "$1" ] && [ ! -L "$1" ]; }
plain_file() { [ -f "$1" ] && [ ! -L "$1" ]; }

owned() {
    plain_dir "$app" && plain_file "$app/.owner" && [ "$(cat "$app/.owner")" = "$marker" ]
}

launcher() {
    printf '%s\n' '#!/bin/sh' "# Name: $title" '# Author: Mercury'
    printf '%s' '# Icon: data:image/png;base64,'
    base64 -w 0 "$source_dir/launcher.png" || return 1
    printf '\n%s\n%s\n' '# DontUseFBInk' "exec /var/local/kmc/bin/kpm launch $package"
}

own_shortcut() {
    plain_file "$source_dir/launcher.png" && [ -s "$source_dir/launcher.png" ] &&
        plain_file "$shortcut" && launcher | cmp -s - "$shortcut"
}

# Only in-app installs carry a digest from the independently fetched index.
verify_download() {
    [ -n "${MERCURY_UPDATE_SHA256:-}" ] || return 0
    case "${MERCURY_UPDATE_VERSION:-}" in
        ''|*[!0-9.]*|.*|*.|*..*|*.*.*.*) fail 'invalid update version' ;;
        *.*.*) ;;
        *) fail 'invalid update version' ;;
    esac
    archive="/mnt/us/kmc/kpm/packages/tmp/${package}_${MERCURY_UPDATE_VERSION}_kindlehf.kpkg"
    plain_file "$archive" || fail 'KPM archive is missing'
    digest=$(sha256sum "$archive") || fail 'cannot verify the KPM archive'
    [ "${digest%% *}" = "$MERCURY_UPDATE_SHA256" ] || fail 'unexpected KPM package digest'
}

safe_pid() {
    case "$1" in ''|*[!0-9]*|0|1) return 1;; esac
}

service_pid() {
    plain_file "$service_record" || return 1
    pid=$(cat "$service_record")
    safe_pid "$pid" || return 1
    [ "$(readlink "/proc/$pid/exe" 2>/dev/null)" = "$app/mercury-agent" ] || return 1
    tr '\000' '\n' 2>/dev/null <"/proc/$pid/cmdline" | grep -Fx -- --service >/dev/null || return 1
    printf '%s\n' "$pid"
}

stop_service() {
    if [ ! -e "$service_record" ] && [ ! -L "$service_record" ]; then return; fi
    plain_file "$service_record" || fail 'service PID path is invalid'
    old=$(cat "$service_record")
    safe_pid "$old" || fail 'service PID record is invalid'
    if pid=$(service_pid); then
        kill "-${1:-TERM}" "$pid" || fail 'could not stop Mercury service'
        for attempt in 1 2 3 4 5 6 7 8 9 10; do
            [ "$(readlink "/proc/$pid/exe" 2>/dev/null || :)" != "$app/mercury-agent" ] && break
            sleep 1
        done
        [ "$(readlink "/proc/$pid/exe" 2>/dev/null || :)" != "$app/mercury-agent" ] ||
            fail 'Mercury service shutdown was not confirmed'
    elif [ -e "/proc/$old" ]; then
        fail 'service PID ownership could not be verified'
    fi
    if plain_file "$service_record" && [ "$(cat "$service_record")" = "$old" ]; then
        rm -- "$service_record"
    fi
}

stop_ui() {
    if [ -e "$lock" ] || [ -L "$lock" ]; then
        if ! pid=$(ui_pid); then
            sleep 1
            [ ! -e "$lock" ] && [ ! -L "$lock" ] && return 0
            fail 'existing launch lock could not be verified'
        fi
        kill -TERM "$pid"
        for attempt in 1 2 3 4 5 6 7 8 9 10; do
            [ -e "$lock" ] || break
            sleep 1
        done
        [ ! -e "$lock" ] || fail 'application shutdown could not be confirmed'
    fi
}

ui_pid() {
    plain_dir "$lock" && plain_file "$lock/pid" || return 1
    pid=$(cat "$lock/pid")
    safe_pid "$pid" || return 1
    [ "$(readlink "/proc/$pid/exe" 2>/dev/null)" = "$app/mercury-ui" ] || return 1
    printf '%s\n' "$pid"
}

# Before stopping processes or replacing files, require the complete current
# layout. Only a verified running UI can add an entry to this directory.
require_installation() {
    owned || fail 'installation directory has unknown ownership'
    for name in $payload; do
        plain_file "$app/$name" || fail "missing or invalid installed file: $name"
    done
    set -- .owner $payload
    count=0
    for entry in "$app"/* "$app"/.[!.]* "$app"/..?*; do
        [ -e "$entry" ] || [ -L "$entry" ] || continue
        if [ "$entry" = "$lock" ]; then
            ui_pid >/dev/null || fail 'existing launch lock could not be verified'
        else
            count=$((count + 1))
        fi
    done
    [ "$count" -eq "$#" ] || fail 'installation contains unrelated files'
}
