#!/usr/bin/env bash
set -euo pipefail

repo=$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
cd -- "$repo"
stage=${1:-target/mercury}
mkdir -p -- "$stage"
stage=$(cd -- "$stage" && pwd -P)
target=armv7-unknown-linux-musleabihf
export CARGO_TARGET_DIR="${KINDLE_BUILD_DIR:-$repo/target/mercury/kindle-arm}"
export MERCURY_KINDLE_ZIG
MERCURY_KINDLE_ZIG=$(command -v "${ZIG:-zig}")
if [[ $MERCURY_KINDLE_ZIG != /* ]]; then MERCURY_KINDLE_ZIG="$PWD/$MERCURY_KINDLE_ZIG"; fi
tools=$(mktemp -d)
trap 'rm -f -- "$tools/cc" "$tools/ar"; rmdir -- "$tools"' EXIT
cat > "$tools/cc" <<'EOF'
#!/usr/bin/env bash
args=()
for arg; do
    if [[ $arg != -Wl,-O1 ]]; then args+=("$arg"); fi
done
exec "$MERCURY_KINDLE_ZIG" cc "${args[@]}" -target arm-linux.4.9-musleabihf -mcpu=cortex_a7
EOF
cat > "$tools/ar" <<'EOF'
#!/usr/bin/env bash
exec "$MERCURY_KINDLE_ZIG" ar "$@"
EOF
chmod 700 "$tools/cc" "$tools/ar"
export CC_armv7_unknown_linux_musleabihf="$tools/cc"
export AR_armv7_unknown_linux_musleabihf="$tools/ar"
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER="$tools/cc"
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_RUSTFLAGS='-C target-feature=+crt-static -C link-self-contained=no'

cargo build --manifest-path Cargo.toml --locked --release --target "$target" -p mercury-agent
install -m 755 "$CARGO_TARGET_DIR/$target/release/mercury-agent" "$stage/mercury-agent"
kfx_manifest=${MERCURY_KFX_MANIFEST:-}
if [[ -z "$kfx_manifest" ]]; then
    kfx_manifest="$repo/kindle/export/Cargo.toml"
fi
[[ -f "$kfx_manifest" ]] || { echo "Set MERCURY_KFX_MANIFEST to the export tool's Cargo.toml" >&2; exit 1; }
cargo build --manifest-path "$kfx_manifest" --locked --release --target "$target"
install -m 755 "$CARGO_TARGET_DIR/$target/release/mercury-kfx" "$stage/mercury-kfx"
jxr_dir=${MERCURY_JXR_DIR:-"$(dirname -- "$kfx_manifest")/../jxr"}
install -m 755 "$jxr_dir/mercury-jxr" "$stage/mercury-jxr"
for file in LICENSE.jxrlib LICENSE.musl LICENSE.zig; do
    install -m 644 "$jxr_dir/$file" "$stage/$file"
done
share_dir=${MERCURY_SHARE_DIR:-"$repo/kindle/share"}
python3 "$share_dir/build.py" floating --output "$stage/mercury-share"
ZIG="$MERCURY_KINDLE_ZIG" sh "$(python3 kindle/peer_sdk.py)/native/kindle/build-helper.sh" "$CARGO_TARGET_DIR/helper"
install -m 755 "$CARGO_TARGET_DIR/helper/peer-kindle-ble-helper" "$stage/mercury-ble"
ZIG="$MERCURY_KINDLE_ZIG" sh kindle/ui-gtk/build.sh
if [[ "$stage" != "$repo/target/mercury" ]]; then
    install -m 755 "$repo/target/mercury/mercury-ui" "$stage/mercury-ui"
fi
python3 kindle/package/build-package.py --output-dir "$stage" --bin-dir "$stage"
