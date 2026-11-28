#!/bin/sh
# Fast loop: replace the installed binary (rename works while it runs) and relaunch with params.
# usage (on the PC): sh tools/tv/deploy.sh '{"fake_break":"25:20"}'
set -e
cd "$(dirname "$0")/../.."
# Local settings (tools/local.env, git-ignored): TV_HOST, CARGO_TARGET_DIR.
[ -f tools/local.env ] && . ./tools/local.env
: "${TV_HOST:?set TV_HOST (the TV ssh host) in tools/local.env}"
D=/media/developer/apps/usr/palm/applications/io.github.andreswhr.octane.twitch
scp -q -O out/octane-twitch-arm "$TV_HOST":$D/octane-twitch.new 2>/dev/null
P=$(printf '%s' "${1:-{\}}" | sed 's/"/\\"/g')
ssh -tt -o BatchMode=yes "$TV_HOST" "luna-send -n 1 -w 5000 luna://com.webos.applicationManager/closeByAppId '{\"id\":\"io.github.andreswhr.octane.twitch\"}' >/dev/null; sleep 1; chmod 755 $D/octane-twitch.new; mv -f $D/octane-twitch.new $D/octane-twitch; md5sum $D/octane-twitch; luna-send -n 1 -w 5000 luna://com.webos.applicationManager/launch \"{\\\"id\\\":\\\"io.github.andreswhr.octane.twitch\\\",\\\"params\\\":$P}\"; exit" 2>&1 | grep -v -i "quantum\|vulnerable\|upgraded\|closed"
