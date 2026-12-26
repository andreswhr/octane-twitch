#!/bin/sh
# Cross-build the TV app, strip it and package the ipk into out/ipk/.
# Needs: rustup target armv7-unknown-linux-gnueabi, python -m pip install ziglang==0.13.0
set -e
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
# Local settings (tools/local.env, git-ignored): an optional CARGO_TARGET_DIR (on Windows an ASCII path helps when the
# user folder has accents: mingw/rust dislike non-ASCII paths).
[ -f tools/local.env ] && . ./tools/local.env
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}"
# Optional cargo features for test builds, e.g. OT_FEATURES=ot-webos/test-hooks or ot-webos/test-hooks,ot-webos/say-hook (never for a release).
F="${OT_FEATURES:+--features $OT_FEATURES}"
# Fail on a build error (never package the previous binary).
cargo build -q --release -p ot-webos -p otctl $F --target armv7-unknown-linux-gnueabi 2>&1 | grep -v -E "soft-float|neon|not stably supported|previously accepted|issue #162235|^\s*\|?\s*$|= note" || true
cargo build -q --release -p ot-webos -p otctl $F --target armv7-unknown-linux-gnueabi 2>/dev/null
B="$CARGO_TARGET_DIR/armv7-unknown-linux-gnueabi/release"
mkdir -p out
python -m ziglang objcopy --strip-all "$B/octane-twitch" out/octane-twitch-arm
python -m ziglang objcopy --strip-all "$B/otctl" out/otctl-arm
python tools/mkipk.py out/octane-twitch-arm out/ipk

if [ "${OT_DEBUG_IPK:-0}" = "1" ] && [ -z "$OT_FEATURES" ]; then
    cargo build -q --release -p ot-webos --features ot-webos/debug-log --target armv7-unknown-linux-gnueabi 2>&1 | grep -v -E "soft-float|neon|not stably supported|previously accepted|issue #162235|^\s*\|?\s*$|= note" || true
    cargo build -q --release -p ot-webos --features ot-webos/debug-log --target armv7-unknown-linux-gnueabi 2>/dev/null
    python -m ziglang objcopy --strip-debug "$B/octane-twitch" out/octane-twitch-debug-arm
    size_bytes=$(wc -c < out/octane-twitch-debug-arm)
    if [ "$size_bytes" -gt 6291456 ]; then
        python -m ziglang objcopy --strip-all "$B/octane-twitch" out/octane-twitch-debug-arm
    fi
    python tools/mkipk.py --suffix debug --no-manifest out/octane-twitch-debug-arm out/ipk
fi
