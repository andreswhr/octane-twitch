# Contributing to Octane for Twitch

Thanks for helping. This is a small project run by one person in their spare time, so please be patient with
replies. The most useful things you can send, from easiest to hardest:

1. **A report from your TV.** Octane has only been tested on webOS 10.3 (an LG C5) and on one Android 14 TV box.
   Telling us whether it works on your model, even with a single line, helps a lot.
2. **A bug report** with steps to reproduce it.
3. **An idea** for something the app should do.
4. **A pull request.**

## Reporting a bug or a TV

[Open an issue](../../issues/new/choose) and pick the bug report form. Please include:

- your TV or box model and its webOS version (in the TV's settings, under About This TV or TV Information) or Android
  version,
- the Octane version (shown at the bottom of Settings),
- on an LG TV, whether it is rooted (Homebrew Channel) or in Developer Mode,
- what you did, what you expected and what happened instead,
- if you can reach the TV over SSH, logs or proxy status (see [Collecting logs](#collecting-logs) below).

Before opening one, have a quick look at the [open issues](../../issues) in case it is already reported.

### Collecting logs

Tokens and signed stream URLs are never logged, though channel names and your Twitch login may appear (remove them if you prefer).

**Android TV (with `adb`):**

```sh
adb logcat -d -s Octane
```

**Rooted TV (Homebrew Channel / root SSH):**

```sh
tail -n 120 /tmp/octane-twitch/app.log
cat /tmp/octane-twitch/status.json
curl -s http://127.0.0.1:8089/status
```

**Developer Mode (unrooted TV, `prisoner` SSH or `ares-shell`):**

webOS runs Developer Mode apps inside a jail with a private `/tmp`, so `/tmp/octane-twitch/` is not visible from the shell. Loopback (`127.0.0.1`) is shared, so you can query the local proxy directly:

- With the **normal `.ipk`**, during a live playback issue, grab 2–3 samples ~15–20 seconds apart plus the current playlist:

  ```sh
  curl -s http://127.0.0.1:8089/status
  curl -s http://127.0.0.1:8089/live.m3u8
  ```

- With the **`-debug.ipk`** (attached to each GitHub Release alongside the normal `.ipk`; it uses the same app ID so installing it over the normal build keeps your sign-in and settings, and shows `(debug)` in Settings › Version), you can also fetch the scrubbed app log and `com.webos.media` player events:

  ```sh
  curl -s http://127.0.0.1:8089/debug/status
  curl -s http://127.0.0.1:8089/debug/log
  ```

  Reinstall the normal `.ipk` when you are done troubleshooting.

## Proposing a feature

Open an issue first and describe what you would like and why. Octane follows how
[bolli-twitch](https://github.com/aktiwers/bolli-twitch) and Twitch's own TV app behave (screens, flows and texts), so
a feature that already exists there is the easiest to accept. Talking about it before writing code saves you from
work that may not fit.

## Sending a pull request

1. **Fork** the repository on GitHub and clone your fork.
2. Create a branch for your change: `git switch -c fix-chat-scroll`.
3. Make the change, keeping it small and focused on one thing.
4. Build and test (see below), ideally on a real TV.
5. Push the branch to your fork and open a pull request against `main`. Describe what changes, why, and how you
   tested it (TV or box model, webOS or Android version).

Small fixes (typos, docs, an obvious bug) can go straight to a pull request without an issue.

### Building and testing

The README's [Build](README.md#build) and [Building for Android TV](README.md#building-for-android-tv) sections list the
tools. In short:

```sh
cargo test -p ot-core          # the platform-free core: runs on any PC
sh tools/build-tv.sh           # cross-builds the webOS app and packages the .ipk into out/ipk/
cargo check -p ot-android      # type-checks the Android library without the SDK
sh android/build.sh            # builds the Android APK
```

The cross-build currently works from Windows only (the linker wrappers are `.cmd` files). A Linux variant is welcome.

To try a change on your TV, install the `.ipk` once, then push new builds over SSH:

```sh
TV_HOST=<ssh-host> sh tools/tv/deploy.sh '{}'
TV_HOST=<ssh-host> sh tools/tv/deploy.sh '{"channel":"<login>","mute":true}'
```

The README lists more launch parameters. CI runs the core tests, checks `ot-android` and builds the `.ipk` on every pull request. It does
not build the APK, so run `sh android/build.sh` and try the change on a device if it touches Android.

### Code guidelines

- **Logic that does not need the TV goes in `ot-core`**, with a test. `ot-webos` cannot run its tests on a PC, so
  parsing, decisions and state machines belong in the core.
- **Code, comments, commit messages and interface texts are in English.**
- **Interface texts** come from bolli-twitch or Twitch's TV app where they exist, rather than new wording.
- **Keep it simple**: no new dependency for a few lines of code, and no new library on the TV
  (`ci/expected-dt-needed.txt` lists the only ones allowed).
- **No personal data** in the repository: no local paths, hosts, IP addresses, tokens or account names. Test fixtures
  made from real Twitch answers must be anonymized (users as `viewerN`, channels as `channel_x`, made-up ids).
- **Never log the sign-in token.**
- **Don't write to the user's account** (follow, chat, claiming points) unless the user chose it in the app.

Using AI tools to help write code is fine, as long as you understand the change and have tested it.

## License

Octane for Twitch is licensed under [GPL-3.0-only](LICENSE). By sending a contribution, you agree that it is
released under the same license. If you copy code or assets from another project, check that its license allows
it and say so in the pull request, so it can be credited in the README.
