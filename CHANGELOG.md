# Changelog

Each release's ipk is attached to its GitHub Release. Versions follow [Semantic Versioning](https://semver.org).

## [0.8.1]

- Stream Delay now also works when a stream opens with an ad. On some channels (8 of the 24 we checked) the recording
  could not be used in that case: the picture took about 25 seconds to appear, the delay was not applied, and the next
  break could stop the picture.
- Stream Delay still needs the channel's recording. If Octane cannot get it (the streamer does not save past
  broadcasts, or keeps them for subscribers) and the stream opens with an ad, there may be little or no delay, and a
  break can stop the picture.
- Stream Delay is now tested on Android TV too: 28 minutes on an Android 14 box without a stop, after opening with a
  real ad. On a computer, two real breaks in the middle of a stream (34 and 49 seconds) were covered whole. A real
  break of 90 seconds or more is still untested.
- On Android TV 13 or newer, dark scenes no longer look washed out: video is now shown with the brightness it was made
  for. Thanks to @WantbeFree (#29). Tested on two Android 14 devices, up to 1080p60; other devices, 1440p and HDR are not
  tested. If a device cannot show video this way, Octane goes back to the old way by itself. Android 12 and older, and
  LG TVs, do not change.

## [0.8.0]

- Where ads stand today: Twitch has changed how it delivers them. They are now stitched into the stream itself, on
  Twitch's side, usually in every copy of the stream at once, so the old trick of switching to a clean copy during a
  break rarely works. As far as we know every alternative Twitch client has this same problem, Octane included. We
  cannot promise a stream with no interruptions: a break can still stop the picture or lower its quality for a while.
- The most effective answer we have found is to watch with a delay (the new Stream Delay setting, off by default). About
  30 seconds behind live, Octane has time to cover a break with the recording Twitch makes of the stream. It depends on
  the streamer: it only works fully if the channel saves its past broadcasts (VODs). If it does not, a long break can
  still stop the picture, and neither you nor Octane can change that.
- How far it is tested: on an LG C5 (webOS 10.3), the two real breaks we caught with a delay on (about 20 and 30
  seconds long) played through without a stop. Longer breaks on a TV and Stream Delay on Android TV are not tested yet.
  Reports are welcome.
- New setting, Stream Delay (Settings › Ads, off by default): plays live streams, and their chat, 30 seconds behind.
  Turn it on if breaks bother you and you mostly watch. Leave it off if you talk in chat, join giveaways or
  predictions, or watch something where seconds matter, such as live sports.
- New setting, Ad Blocking (Settings › Ads, on by default, as Octane has always worked): skips the breaks in live
  streams. Turn it off to see them as Twitch sends them, for example to support a streamer or if skipping them gives you
  trouble on a channel. Stream Delay and Ads Skipped Notice need it on.
- New setting, Watch with Your Account (Settings › Account, off by default): asks Twitch for streams and videos with
  your account instead of as a guest, so that your subscriptions and Turbo can count. Turn it on if you pay for either;
  we have not been able to confirm yet that it removes the ads. Leave it off if you would rather keep what you watch
  apart from your account: with Ad Blocking on, Twitch could tell that you skip ads. This is an unofficial client, so
  use it at your own risk.
- Ads Skipped Notice moves next to Ad Blocking: a short notice each time a break is skipped. Turn it off if you would
  rather not see it.
- Settings are now in groups with subtitles: Account, Ads, Playback, Chat, Appearance, Browsing & Favorites, and App.
  The values you had chosen are kept.
- The three new settings apply from the next stream or video you open.

## [0.7.1]

- Ad breaks when every live path carries ads: falls back to the broadcast's live recording in the same quality instead
  of pausing the picture until the break ends (channels without an active recording keep the commercial break card and
  countdown). Tested on webOS 10.3 with real prerolls, simulated mid-rolls and 1440p HEVC step-down; live mid-roll on
  TV and Android TV (ExoPlayer) playback are pending verification.
- Clock setting (Settings › Clock): choose 24-hour (13:07, default) or 12-hour (1:07 PM) format for the menu bar,
  player overlay and chat timestamps.

## [0.7.0]

- Android TV / Google TV port (`ot-android` + `android/`): plays live streams, past broadcasts and clips through the
  same ad-free local HLS proxy using Media3/ExoPlayer hardware decoding under the full GLES2 UI (`ot-ui`), with
  minSdk 23, D-pad/OK/media key navigation, chat beside the video, PiP, and EGL context-loss recovery.
- Shared UI architecture: split `ot-app` into `ot-ui` (platform-neutral UI, screens, playback state machine and
  `Platform`/`Glyphs` traits) and `ot-webos` (SDL2, Luna Service, exported window, legacy ACB and Homebrew Channel
  updates), keeping the webOS binary and `.ipk` layout unchanged.
- Android TV checks GitHub Releases for newer versions and notifies in Settings without self-updating.
- Player overlay vertical focus now follows the visual layout top-to-bottom: Go Back, channel profile and action
  buttons, then the playback bar.

## [0.6.0]

- Leaving the app releases the video; coming back reconnects the live stream, or resumes a video where it was, still
  paused if it was paused. By @ryanspice (#12).
- A broadcast still being recorded that Twitch refuses to play now offers Watch Live, and subscriber-only videos are
  asked again with your account. By @ryanspice (#12).
- Home keeps your place when its rows refresh, a resting Magic Remote no longer takes the focus back, and the Unfollow
  box works with the pointer. By @ryanspice (#12).
- A click while the Magic Remote's cursor is hidden only brings the player's controls back.
- A commercial break every stream has now says so, with the time left, in the channel preview, the player and PiP;
  "Ad break skipped" only shows for breaks that were skipped.
- Home draws much faster on older TVs: from under 30 to about 60 fps on a 2020 LG BX. By @galagus (#19).
- First step for video on webOS 4, which has no exported window (libAcbAPI). Its author saw it work on webOS 3.4 with a
  modified build; webOS 4 is untested, and webOS 3 still cannot start this one. By @ledocteurpeste (#20).
- Tested by us on webOS 10.3 only.

## [0.5.0]

Release 0.5.0: see CHANGELOG.

- Russian and french translations
- PiP Inside the app: Navigate through Octane For Twitch while watching a stream.
- Download VODs directly on your phone
- Minor UI tweaks and bugfixes.

## [0.4.0]

- Player overlay: compact icon buttons for Options (gear), Show/Hide Chat (rounded speech bubble) and Go Back (`<`),
  with focus tooltips; Quality now shows only the active quality (for example `Auto` or `1080p60`).
- Languages: added Spanish (Spain) translation and a Language setting (System, English, Español (España)) that follows
  the TV's UI locale by default.
- Home top bar: wider Octane brand pill and a circular refresh button beside it to reload Home while keeping row focus.
- Magic Remote on past broadcasts: clicking the video after hovering a button or the avatar now pauses/resumes instead
  of activating the previously hovered control, and hovering the seek bar returns focus to the track.

## [0.3.2]

- Following: selecting it, or coming back to it with Back from the player or a channel, asks Twitch for a fresh
  list. Before, a stream that had ended stayed in the live row for the rest of the session (issue #6).
- Sign-in: if the profile cannot be saved, the app offers Try again or Continue for now instead of silently losing
  the sign-in at the next start. The saved sign-in is replaced atomically, and the app says when a saved profile
  cannot be read or removed at sign-out.
- Playback: a live, video or clip lookup whose connection drops is retried once before the error with Reload
  appears.
- Tested on webOS 10.3 only.

## [0.3.1]

- Player: the Magic Remote's cursor hides after 3 seconds without moving the remote, or when a D-pad key is
  pressed. A click, the wheel or a key brings it back (webOS sends no pointer movement while it is hidden, so a
  shake alone does not).

## [0.3.0]

- Settings › Updates: looks for a newer release and, on a TV with the Homebrew Channel, installs it after asking
  (it downloads from GitHub and checks the file's SHA-256). The app looks once a day at start.
- What's new: after an update, the first start shows that version's changes once; Settings › Version shows them
  again.
- Remote media keys: Play resumes, Pause pauses, the single play/pause key toggles; Fast forward and Rewind seek in
  a video, and Rewind on a live stream goes back into its recording.
- Ad breaks: a break that starts in the middle of a refresh is caught, the ad-free copy keeps playing when the main
  stream has a short network error, and the app no longer cycles through the ad-free copies when all of them carry
  ads.
- Live playback automatically recovers if the TV's player stalls silently, hits an error, or drops its pipeline, and
  uses a constant HLS target duration plus extra ad-free backup ways.
- Each GitHub Release now also attaches a `-debug.ipk` build for troubleshooting (same app ID; exposes scrubbed logs
  and `com.webos.media` player events on `127.0.0.1:8089/debug/log` and `/debug/status`, accessible from Developer Mode).
- Playback is steadier when switching channels, qualities or tiles quickly: an older video's events no longer act on
  the new one, and the TV's decoders are always freed.
- Back to live after rewinding no longer leaves playback paused; Watch Live from a channel page rewinds that
  channel's own recording.
- The 1440p quality no longer returns in the middle of an ad break longer than a minute.
- Chat: connections time out instead of hanging on a stalled network, and a broken emote no longer makes the chat
  lay itself out again every frame.
- Sign-in links and stream addresses no longer appear in the app's log or error messages.
- Long sessions: bounded caches for pictures, avatars and texts, a log that rotates at 2 MiB, and fewer
  allocations while drawing.
- A settings file with one unknown value keeps the rest of the settings.
- Tested on webOS 10.3 only.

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
