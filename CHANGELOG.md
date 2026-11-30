# Changelog

Each release's ipk is attached to its GitHub Release. Versions follow [Semantic Versioning](https://semver.org).

## [Unreleased]

## [0.2.1]

- Fix: during a skipped ad break, the picture could freeze (with the Ad-free badge on) while chat kept going.
  When Twitch's main playlist did not move for a moment, the live proxy dropped the ad-free copy's segments
  instead of passing them on (issue #1).
- Tested on webOS 10.3 only.

## [0.2.0]

- Live rewind: Left on a live stream goes back into the broadcast's recording, with its seek bar and chat replay;
  the live overlay now has a track with the stream's uptime.
- Broadcasts that are still recording open at any point (before, they only played from the live edge).
- Hold OK on a channel tile for its menu: add or remove a favorite, move favorites, remove from Watch History.
- Favorites Previews setting: a past broadcast in Latest Broadcasts plays in its tile; Latest Broadcasts is a grid.
- Twitch's 1440p (HEVC) when signed in; Auto steps one quality down when the picture stalls twice.
- Channel pages play a live (or latest video) preview, handed to the full-screen player without reloading; Keep
  Preview setting.
- Settings: Accent Color, Start Dim, Keep Preview, Favorites Previews.
- Past broadcasts: Skip Muted Part.
- Lists that fail retry by themselves and offer Try Again; favorites past the first 100; subscribers-only streams
  retried with the account.
- The screensaver stays away while a video plays; emoji show as Twemoji everywhere.
- Fix: the live proxy could hand the TV a few seconds it had already played after a network error or a stalled
  Twitch playlist (issue #1).
- Tested on webOS 10.3 only.

## [0.1.0]

First public version.

- Live streams without ad breaks (a local HLS proxy), past broadcasts with resume, and clips.
- Live chat and past broadcasts' chat replay, with Twitch, 7TV, BTTV and FFZ emotes, badges and Twemoji.
- Home, Following, Browse, Search, channel pages, local Favorites and Watch History.
- Device-code sign-in, Follow and Unfollow, channel points.
- Settings and Live Chat settings ported from bolli-twitch.
- Tested on webOS 10.3 only.
