#!/bin/sh
set -eu
source_dir=$(CDPATH='' cd -P -- "$(dirname -- "$0")" && pwd -P)
. "$source_dir/layout.sh"
require_installation
plain_dir "$state" && plain_dir "$state/runtime" || fail 'private state is unavailable'
for name in $binaries; do
    [ -x "$app/$name" ] || fail "cannot execute $name"
done
for name in $resources; do
    [ -s "$app/$name" ] || fail "empty asset $name"
done
own_shortcut || fail 'library entry is missing or changed'
printf '%s\n' 'Verified Mercury, integrated share button, private runtime and library entry.'
