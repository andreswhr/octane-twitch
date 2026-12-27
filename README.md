<p align="center">
  <img src="art/octane.svg" alt="Octane logo" width="140">
</p>

<h1 align="center">Octane for Twitch</h1>

<p align="center">
  <a href="https://github.com/andreswhr/octane-twitch/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/andreswhr/octane-twitch?color=7A34E6"></a>
  <a href="https://github.com/andreswhr/octane-twitch/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/andreswhr/octane-twitch/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="License: GPL-3.0" src="https://img.shields.io/badge/license-GPL--3.0-blue"></a>
  <img alt="Platform: LG webOS and Android TV" src="https://img.shields.io/badge/platform-LG%20webOS%20%7C%20Android%20TV-555555">
  <img alt="Made with Rust" src="https://img.shields.io/badge/made%20with-Rust-B7410E?logo=rust&logoColor=white">
  <a href="https://ko-fi.com/andreswhr"><img alt="Support on Ko-fi" src="https://img.shields.io/badge/Ko--fi-support-FF5E5B?logo=ko-fi&logoColor=white"></a>
</p>

Native ad-free Twitch client for LG webOS TVs and [Android TV / Google TV](#android-tv--google-tv), written in Rust with its own OpenGL ES 2.0 interface (no browser or WebView). Live stream ad breaks are skipped using a local HLS proxy, [as far as Twitch allows today](#how-are-ads-skipped).

> Unofficial project. Not affiliated with, endorsed by, or sponsored by Twitch or Amazon.

## Why this over other alternatives?

**Every Twitch app I've found for webOS is a web app**, so the performance is not as good as it should be.
Octane is written in Rust and draws its own interface with OpenGL ES, for smooth performance, near-zero input lag and
low memory use (about 50 MB while browsing).

## Features

- **Live streams, VODs, and clips**: live playback with ad breaks skipped via a local HLS proxy (with an optional "Ad break skipped" notice and an optional [30-second delay](#how-are-ads-skipped) that covers breaks better), VOD playback with seek bar, resume position, muted-segment indicators and a "Skip Muted Part" shortcut, clips with "Watch Full Video", and an in-app Picture-in-Picture mini-player (webOS 5+ and Android TV) so you can browse channels without stopping playback.
- **Download to your phone (LAN)**: scan a QR code from Settings › Download from Phone or a VOD/clip's Options to download VODs (as an `.m3u8` playlist straight from Twitch or a single file relayed through the TV) and clips on a phone on your local network; the temporary server only runs while the QR page is open.
- **Live rewind**: press Left on a live stream to go back into the broadcast's recording, with its own seek bar and chat replay; moving to the end returns to live. Broadcasts that are still live can also be opened from their channel page at any point.
- **Chat**: live chat and synchronized VOD chat replay, Twitch/7TV/BTTV/FFZ static and animated emotes, badges, Twemoji, and sending chat messages via the TV system keyboard.
- **Live Chat settings**: side-by-side or overlay layout, position and height, bottom styles (Ticker, Band, One at a time), interactive move and resize, background styles, timestamps, avatars, message fade, and per-kind emote filtering.
- **Quality**: stream and VOD quality selector (Auto and individual variants) with remembered preference, Twitch's 1440p when signed in, and Auto stepping down a quality when the picture keeps stalling.
- **Playback recovery**: a live stream restarts by itself if the device's player stalls, hits an error or drops the video, and a dropped lookup is retried once before the error with Reload.
- **Account**: device-code and QR sign-in (`twitch.tv/activate`), Following view (live and offline channels), Follow/Unfollow on channel pages and player, watch-time reporting, channel points balance, and optional bonus claiming (off by default).
- **Local Favorites and Watch History**: local Favorites tab (Continue Watching, Live Now, All Favorites, Latest Broadcasts) and an optional dedicated Watch History tab. Hold OK on any channel tile to add or remove a favorite, reorder favorites, or remove an entry from history. Optional Favorites Previews play a past broadcast in its tile.
- **Content warnings**: mature content gate (configurable in Settings) and unavailable or restricted playback notices.
- **Browse and Search**: Home, category Browse grid, channel pages (profile info, a live or latest-video preview, past broadcasts, clips), and Search with on-screen keyboard, recent searches, live suggestions, and channel/video/category results. What a tile opens is fetched ahead while focus rests on it, so it opens at once.
- **Settings**: start page, accent color, UI language (English, Spanish, and beta Russian and French; follows the TV by default), button style (Icons or Text), ad blocking, notices, chat and history options. Every row is described in [docs/SETTINGS.md](docs/SETTINGS.md).
- **Remote control**: D-pad remotes, the Magic Remote's pointer and scroll wheel (the cursor hides over the player after a few seconds), and the media keys (Play, Pause, Fast forward, Rewind). The TV's screensaver stays away while a video plays.
- **Updates**: the app looks for a new release once a day; **Settings › Updates** installs it on an LG TV with the Homebrew Channel (Android TV only [tells you](#android-tv--google-tv) about it), and a What's new page shows the changes after updating.

## FAQ

### Is this an official Twitch app?
No. It's an independent project, not affiliated with, endorsed by, or sponsored by Twitch or Amazon.

### Which TVs does it work on?
LG TVs with webOS, and Android TV / Google TV devices (see [Android TV](#android-tv--google-tv)). On LG we only test on webOS 10.3 (an LG C5). webOS 5 to 9 should be close; webOS 4 may show
video since 0.6.0, but nobody has confirmed it yet. See [docs/WEBOS-COMPAT.md](docs/WEBOS-COMPAT.md). Reports from other
models are very welcome.

### Have you vibecoded this?
Yes. I used Claude for most of the development, but I was always the one directing, reviewing and testing it on a
real TV.

### Do you collect any data?
No. There are no servers, analytics, crash reports or tracking of my own. Your sign-in, settings, favorites and watch
history are stored only on your device. The app does talk to other services to work:

- **Twitch** (and so Amazon): streams, chat, your account. When you are signed in and watching a live stream, the app
  sends the same "minute watched" events as Twitch's own TV app, which is how watch time and channel points are counted.
- **7TV, BetterTTV and FrankerFaceZ**: the emotes for the channel you open.
- **jsDelivr**: emoji images.

### Can you build Octane for Twitch for Samsung TVs?
I would like to, and I might if I get enough requests. Google TV is already covered by the
[Android TV build](#android-tv--google-tv).

### Can you build the same for YouTube, Kick or another platform?
That's the idea behind Octane: one interface, one app per service. If enough people ask, I'll gladly do it.

### How are ads skipped?
A small proxy inside the app reads the stream before the TV plays it. During an ad break it looks for the same seconds
without ads: in another copy of the stream, or in the recording Twitch makes of the broadcast.

Twitch has changed how it delivers ads: they are now stitched into the stream on its side, usually in every copy at
once. As far as I know, every alternative client has this problem. So a break can still stop the picture or lower its
quality for a while, and nobody can promise otherwise.

What works best today is **Settings › Stream Delay** (off by default). About 30 seconds behind live, there is time to
cover a break with the recording. That only works fully on channels that save their past broadcasts (VODs), which is the
streamer's choice. Leave it off if you talk in chat or watch something where seconds matter.

If you would rather see the ads, turn off **Settings › Ad Blocking**.

### I have a subscription or Turbo. Why do I still get ad breaks?
Octane asks for streams as a guest, so Twitch does not know about them. **Settings › Watch with Your Account** (off by
default) asks with your account instead. I have not been able to confirm yet that it removes the ads, and with Ad Blocking
on Twitch could tell that you skip them.

### Can my account get banned for using this?
I don't know of any case, but this is an unofficial client and it may go against Twitch's Terms of Service. Use it at
your own risk.

### Is signing in safe?
Sign-in uses Twitch's own device code page (twitch.tv/activate), so the app never sees your password. The resulting
token is kept only on your device.

### Do I need a rooted TV?
Not on Android TV. On LG, it was tested on a rooted TV with the Homebrew Channel. Developer Mode should work too, but it hasn't been verified.

### How do I update?
On Android TV, download the new `.apk` and install it over the old one. On an LG TV with the Homebrew Channel, open **Settings › Updates** in the app: it finds the newest release and, after
asking, installs it (the app closes while it installs; open it again). If you added the
[repository](#homebrew-channel-recommended) to the Homebrew Channel, you can update from there too. Otherwise,
download the new `.ipk` from [Releases](../../releases) and install it over the old one.

### Something doesn't work. What should I send?
[Open an issue](../../issues/new/choose) with your TV or box model, webOS or Android version and app version. Each release also has a
webOS `-debug.ipk` with the same app ID, which keeps a log you can read for a report: see
[CONTRIBUTING.md](CONTRIBUTING.md).

## I want to see what it looks like!

| | |
|---|---|
| ![Home: live channels and categories](docs/screenshots/home.jpg) | ![Browse: categories by viewers](docs/screenshots/browse.jpg) |
| **Home** | **Browse** |
| ![Search results](docs/screenshots/search.jpg) | ![The player with its overlay](docs/screenshots/player.jpg) |
| **Search** | **Player** |
| ![Live Chat settings with an example chat](docs/screenshots/chat-settings.jpg) | ![Settings](docs/screenshots/settings.jpg) |
| **Live Chat settings** | **Settings** |

## Install

This section is for LG webOS; for Android TV, see [Android TV / Google TV](#android-tv--google-tv).

It was only tested on **webOS 10.3** (LG C5); see [docs/WEBOS-COMPAT.md](docs/WEBOS-COMPAT.md) for other versions.
Reports from other TVs are very welcome.

### Homebrew Channel (recommended)

For rooted TVs. Add this repository once and install the app like any other:

1. Open the Homebrew Channel and go to **Settings** (the gear) **› Add repository**.
2. Enter:
   ```
   https://raw.githubusercontent.com/andreswhr/octane-twitch/main/homebrew-repository.json
   ```
3. Go back to the app list, open **Octane for Twitch** and install it. If it isn't listed yet, press the reload
   button next to the gear.

### The .ipk by hand

Download the `.ipk` from [Releases](../../releases/latest) (the one without `-debug`) and install it with either:

- [webOS Dev Manager](https://github.com/webosbrew/dev-manager-desktop), on a rooted or Developer Mode TV.
- LG's Developer Mode CLI:
  ```sh
  ares-install io.github.andreswhr.octane.twitch_<version>_arm.ipk
  ```

## Android TV / Google TV

The same ad-free client and interface for Android TV and Google TV. Video is decoded in hardware by Media3/ExoPlayer,
and live streams go through the same local proxy. Watching needs no account: streams are requested as a guest,
unless you turn on **Settings › Watch with Your Account**.

### Requirements

- Android 6.0 (API 23) or later.
- A device that runs 32-bit `armeabi-v7a` apps, which is what the released APK is built for. For a 64-bit-only system,
  [build it](#building-for-android-tv) with `ABI=arm64-v8a` (not tested).
- Tested on one device only: a Xiaomi TV box (`MiTV-AFMU0`, Android 14). Reports from others are very welcome.

### Installing

Download the `.apk` from [Releases](../../releases/latest), then either:

- copy it to the device, allow installing from unknown sources for the app that opens it, and open the file, or
- with USB or network debugging enabled on the device:
  ```sh
  adb install -r io.github.andreswhr.octane.twitch_<version>_armeabi-v7a.apk
  ```

### Differences from the webOS app

- No self-update: **Settings** tells you about a new release, and you install its APK yourself.
- Signing in uses the client id of Twitch's LG TV app. Sending chat messages has been confirmed, but the sign-in and
  the account features have not been fully verified end to end on Android TV.
- The playback proxy speaks plain (unencrypted) HTTP, only inside the device on `127.0.0.1`; it is the one address the
  app allows cleartext traffic to.

### Building for Android TV

Needs JDK 17+, Gradle 9, `cargo-ndk`, the Rust target, and the Android SDK and NDK in `$ANDROID_HOME`
(`~/Android/Sdk` by default):

```sh
rustup target add armv7-linux-androideabi   # aarch64-linux-android for ABI=arm64-v8a
sh android/build.sh                         # debug APK
# Signed release APK:
OCTANE_KEYSTORE=/path/to/release.jks OCTANE_KEYSTORE_PASS=... OCTANE_KEY_ALIAS=... OCTANE_KEY_PASS=... RELEASE=1 sh android/build.sh
```

The APK is written to `android/app/build/outputs/apk/debug/app-debug.apk` or `release/app-release.apk`. The release
keystore is not in the repository: to distribute your own build, sign it with your own key (without `OCTANE_KEYSTORE`
the release APK is unsigned). Android does not install a build over one signed with a different key, so uninstall the
released app first.

## Build

For the Android app, see [Building for Android TV](#building-for-android-tv).

### Requirements

- Rust toolchain with the ARMv7 webOS target:
  ```sh
  rustup target add armv7-unknown-linux-gnueabi
  ```
  On Windows, use the MSVC host toolchain (`rustup default stable-x86_64-pc-windows-msvc`).
- Python with Zig 0.13.0 for cross-linking:
  ```sh
  python -m pip install ziglang==0.13.0
  ```

### Compile and test

```sh
sh tools/build-tv.sh
cargo test -p ot-core
```

`tools/build-tv.sh` builds `out/octane-twitch-arm`, `out/otctl-arm`, and the `.ipk` package in `out/ipk/`. `CARGO_TARGET_DIR` is optional; on Windows, setting it to an ASCII-only path helps if the user directory contains accented or non-ASCII characters.

### Project layout

```text
crates/ot-core    Twitch API (GQL/Usher), HLS, ad-free timeline, local proxy, chat, settings     (PC and TV)
crates/otctl      CLI utility for probing streams, search, quality, and running the proxy       (PC and TV)
crates/ot-ui      Shared GLES2 UI, screens, chat, catalog worker and playback state machine
crates/ot-webos   webOS app: SDL2 + GLES2 window, exported video plane, Luna Service playback   (TV)
crates/ot-android Android TV native library: JNI, EGL/GLES2 Shell, ExoPlayer bridge             (Android TV)
android/          Gradle project of the Android app: activity, ExoPlayer, resources, build.sh       (Android TV)
tools/            build-tv.sh, mkipk.py, gen-stubs.py, zigcc.py, tv/deploy.sh, helper scripts
art/              the Octane logo (logo.py draws the SVG and the PNG icons)
ci/               stub symbol lists and expected DT_NEEDED entries
```

## Testing on a TV

On an LG TV. After installing the `.ipk` once, `tools/tv/deploy.sh` pushes the rebuilt binary over SSH and relaunches the app. Set `TV_HOST` to your TV's SSH host:

```sh
TV_HOST=<ssh-host> sh tools/tv/deploy.sh
TV_HOST=<ssh-host> sh tools/tv/deploy.sh '{"channel":"<login>"}'
```

Useful launch parameters:

- `{"channel":"<login>"}` — open a live stream directly
- `{"video":"<id>"}` — open a VOD directly
- `{"clip":"<slug>"}` — open a clip directly
- `{"tab":"favorites"}` — open a top-level tab directly
- `{"mute":true}` — mute the app's own media pipeline
- `{"keys":"down,right,ok"}` — replay remote key presses in sequence (requires a test build: `OT_FEATURES=ot-webos/test-hooks`)

Runtime status and logs are written on the TV to `/tmp/octane-twitch/status.json` and `/tmp/octane-twitch/app.log`.

## Contributing

Bug reports, TV compatibility reports and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Support

Octane is free and always will be. If it saves you from a few ad breaks and you'd like to say thanks, you can
[buy me a coffee on Ko-fi](https://ko-fi.com/andreswhr).

## License and credits

Licensed under **GPL-3.0-only**; see [LICENSE](LICENSE).

Code contributions by [@ryanspice](https://github.com/ryanspice) (sign-in and playback fixes, navigation, returning from
the background).

Credits and references:

- [ytnative](https://github.com/danzig666/ytnative) — link-only build stubs and IPK packaging
- [plx-native](https://github.com/GLinnik21/plx-native) — upstream basis for ytnative's native webOS media components
- [bolli-twitch](https://github.com/aktiwers/bolli-twitch) — ported flows, screens, and UI strings (GPL-3.0)
- [Twitch AdFree for webOS](https://github.com/adamff-dev/twitch-adfree-webos) — webOS Twitch reference (GPL-3.0)
- [SmartTwitchTV](https://github.com/fgl27/SmartTwitchTV) — Twitch TV client reference (GPL-3.0)
- [Stremio Origin](https://github.com/stremio-origin/webos) — visual style, native GLES2 UI renderer reference, and shared i18n glossary terms (GPL-3.0)
- [Twemoji](https://github.com/jdecked/twemoji) — emoji graphics shown in chat (CC-BY 4.0)
- [Inter](https://github.com/rsms/inter) — bundled UI font (SIL Open Font License 1.1, [crates/ot-webos/pkg/LICENSE-Inter.txt](crates/ot-webos/pkg/LICENSE-Inter.txt))
- [fontdue](https://github.com/mooman219/fontdue) — Rust font rasterizer used on Android TV (MIT / Apache-2.0 / Zlib)
- [AndroidX Media3 / ExoPlayer](https://github.com/androidx/media) — hardware HLS and MP4 playback on Android TV (Apache-2.0)
