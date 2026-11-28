#!/bin/sh
# Long run on the TV: deploy with launch params, sample status.json every minute, then the notable log lines.
# usage (PC): sh tools/tv/soak.sh <minutes> '<params-json>' <out-file>
# Check first that nobody is watching the TV (it takes the decoder).
set -e
cd "$(dirname "$0")/../.."
# Local settings (tools/local.env, git-ignored): TV_HOST, CARGO_TARGET_DIR.
[ -f tools/local.env ] && . ./tools/local.env
: "${TV_HOST:?set TV_HOST (the TV ssh host) in tools/local.env}"
MIN=${1:-15}; P=${2:-{\}}; OUT=${3:-out/tv-soak.log}
sh tools/tv/deploy.sh "$P" >/dev/null
ssh -o BatchMode=yes "$TV_HOST" "for i in \$(seq 1 $MIN); do sleep 60; echo \"\$(date +%T) \$(cat /tmp/octane-twitch/status.json)\"; done; echo; grep -E 'BREAK|run .*spliced|error|type=18|PANIC|fatal|key |quit|refresh failed|bufferingStart|session ' /tmp/octane-twitch/app.log | cut -c1-160 | tail -60" > "$OUT" 2>/dev/null
echo "done: $OUT"
