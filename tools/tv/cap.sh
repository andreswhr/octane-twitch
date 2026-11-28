#!/bin/sh
# Screenshot of the TV into out/caps/<name>.png (960x540). usage (on the PC): sh tools/tv/cap.sh <name>
set -e
cd "$(dirname "$0")/../.."
# Local settings (tools/local.env, git-ignored): TV_HOST, CARGO_TARGET_DIR.
[ -f tools/local.env ] && . ./tools/local.env
: "${TV_HOST:?set TV_HOST (the TV ssh host) in tools/local.env}"
mkdir -p out/caps
ssh -tt -o BatchMode=yes "$TV_HOST" "mkdir -p /tmp/octane-cap; luna-send -n 1 -w 8000 luna://com.webos.service.capture/executeOneShot '{\"path\":\"/tmp/octane-cap/cap.png\",\"method\":\"DISPLAY\",\"format\":\"PNG\",\"width\":960,\"height\":540}' >/dev/null; exit" >/dev/null 2>&1
scp -q -O "$TV_HOST":/tmp/octane-cap/cap.png "out/caps/$1.png" 2>/dev/null
echo "out/caps/$1.png"
