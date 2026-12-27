# Settings

Octane for Twitch follows the Settings page of [bolli-twitch](https://github.com/aktiwers/bolli-twitch): one column
of rows, each with a line that explains the chosen value, here grouped under subtitles. Values are saved at once to `data/prefs.json` inside the
app folder (`crates/ot-core/src/prefs.rs`). Unknown or missing keys fall back to the defaults below, so an older
`prefs.json` keeps working after an update.

## Remote control

- **Up / Down**: move between rows.
- **Left / Right**: previous or next value.
- **OK**: next value, or the row's action (open a page, forget a value, ask to confirm).
- **Back**: leave Settings.

## Rows

The rows come in groups, each under a subtitle that the remote skips.

### Account

| Row | Values | Default | What it does |
|---|---|---|---|
| Your Profile | — | — | Opens the profile page to sign out, or the sign-in page (device code and QR) when signed out. |
| Watch with Your Account | On, Off | Off | Signed in, streams and videos are requested with your account, so your subscriptions and Turbo count as in Twitch's apps. Off: they are requested as a guest, and the account is only used where it is needed (subscriber-only content, 1440p). With Ad Blocking on, requesting them with your account could let Twitch tell that it skips ads. Applies from the next stream or video opened. |
| Channel Points Bonus | On, Off | **Off** | When signed in, claims the bonus Twitch offers while you watch a live stream. Off by default because it acts on your account (bolli turns it on). |

### Ads

| Row | Values | Default | What it does |
|---|---|---|---|
| Ad Blocking | On, Off | On | On: commercial breaks in live streams are skipped. Off: they play as Twitch sends them, and the two rows below do nothing. Applies from the next stream opened. |
| Stream Delay | On, Off | Off | A way of skipping breaks, with Ad Blocking on: live streams (and their chat) play 30 seconds behind, time enough for the broadcast's recording to cover a break in full quality. On a channel that keeps no recording a long break can still stop the picture. |
| Ads Skipped Notice | On, Off | On | With Ad Blocking on, a short notice each time a commercial break is skipped. |

### Playback

| Row | Values | Default | What it does |
|---|---|---|---|
| Remembered Quality | Auto, or the last quality picked | Auto | The quality new streams start at. OK forgets it. |
| Start Dim | On, Off | On | On: a player opens with its info over a dimmed picture for a moment once the picture plays. Off: it opens on a clear picture and the first key shows its info. |
| PiP on Back | On, Off | Off | On webOS 5+, pressing Back in a live stream, VOD, or clip shrinks it into the in-app mini-player instead of leaving it; the on-screen Go Back button still leaves it. Always Off on webOS 4 (no video plane). |
| Mature Content Warning | On, Off | Off | When on, mature streams ask "Just one second..." first, once per channel. Twitch's age and region restrictions always apply. |

### Chat

| Row | Values | Default | What it does |
|---|---|---|---|
| Live Chat | page | see below | Opens the chat settings page, with an example chat behind it. |
| Gift and Raid Notices | On, Off | On | Chat also shows gift subs and raids. |

### Appearance

| Row | Values | Default | What it does |
|---|---|---|---|
| Language | System, English, Español (España), Русский (beta), Français (beta) | System | The language of the app's texts. System follows the TV's UI locale (`es-*`, `ru-*`, and `fr-*` map to Spanish, Russian, and French; everything else uses English). |
| Accent Color | From the artwork, Purple, Violet, Fuchsia, Pink, Rose, Red, Orange, Amber, Gold, Lime, Green, Emerald, Teal, Cyan, Sky, Blue, Indigo, Graphite | From the artwork | From the artwork follows the colors of the channel or game in focus; a fixed colour holds on every screen. The colors are Stremio Origin's. |
| Button Style | Icons, Text | Icons | Icons shows icon buttons with focus tooltips and compact icon tabs in the top bar. Text restores bolli-twitch's text labels everywhere (the top bar still switches to icon tabs automatically if translated labels would overflow). |
| Clock | 24-hour, 12-hour | 24-hour | Shows the clock in the menu, player overlay and chat timestamps in 24-hour (`13:07`) or 12-hour (`1:07 PM`) format. |

### Browsing & Favorites

| Row | Values | Default | What it does |
|---|---|---|---|
| Start Page | Home, History, Favorites, Following, Browse, Search | Home | The page the app opens on. Following needs a signed-in account and History needs its own page; otherwise the app opens on Home. |
| Keep Preview on Channel Page | On, Off | Off | A channel's page plays its live stream (or its newest video) in the preview box. On: the box stays in view beside the header while you browse the channel's videos. Off: the header covers it and only its sound goes on, as in Twitch's TV app. |
| Live Now Row | On, Off | On | The row of live favorites in Favorites. |
| All Favorites Row | On, Off | On | The row with every favorite, live or not. |
| Favorites Previews | On, Off | Off | On: in Favorites' Latest Broadcasts, a past broadcast plays in its tile, with sound, once focus rests on it; OK takes it full screen as it is. Off: pictures only. |
| Watch History | In Favorites, Own Page, Off | In Favorites | Where the local watch history shows: a Continue Watching row in Favorites, its own page in the menu, or hidden. It is kept on the TV in every case. |
| Clear History | action | — | Empties Watch History after a confirmation. Past broadcasts still resume where you stopped. |

### App

| Row | Values | Default | What it does |
|---|---|---|---|
| Download from Phone | action | — | Opens a QR code for a temporary local-network web page (only active while the QR screen is open, up to 10 minutes idle) where you can paste a Twitch video or clip link on your phone to download it. |
| Updates | — | — | OK looks for a newer release on GitHub. On a TV with the Homebrew Channel, OK on a newer version asks first, then downloads it, checks its SHA-256 and installs it; the app closes while it installs and is opened again from the TV's apps. Without the Homebrew Channel it only says a newer version is out. The app also looks once a day at start and shows a short notice. |
| Version | — | — | The installed version. OK shows what's new in it (also shown once after an update). |

## Live Chat page

Some rows only show when they apply (for example, Height only for an overlay on the left or right).

| Row | Values | Default | Shown when |
|---|---|---|---|
| Chat | On, Off | On | always |
| Mode | Beside the video, Over the video | Beside the video | always |
| Position | Right, Left, Bottom, Top (beside) / Right, Left, Bottom, Custom (over) | Right | always |
| Height | Full, Tall, Half | Tall | the chat is a column over the video (Right or Left) |
| Bottom style | Ticker, Band, One at a time | Ticker | the chat is a strip (Bottom or Top) |
| Picture | Fit, Fill | Fit | a strip beside the video, in any style but Band |
| Move and resize | action | — | Custom position, with the chat on |
| Size | Very small, Small, Medium, Large | Medium | always |
| Background | One panel, Bubbles, Text only | One panel | over the video |
| Timestamps | Off, On | Off | always |
| Avatars | Off, On | Off | always |
| Old messages | Stay, Fade after 15 s, 30 s, 1 min | Stay | always |
| Emotes | Pictures, Text, Hidden, By kind | Pictures | always |
| Twitch / This channel's / Other channels' / Word emotes | Pictures, Text, Hidden | Pictures | Emotes is By kind |

In **Move and resize**, the arrows move the chat box; OK switches to resizing (Left/Right width, Up/Down height);
OK again saves it and Back restores the previous box.

## Settings from bolli that are not here

Not done yet: **Stream Requests**.

Left out on purpose:

- **Stable Volume**: Android only; webOS TVs have their own volume levelling.
- **Need Help, Terms, Privacy, Cookies**: Twitch's own pages.
- **Check for New Versions**: replaced by Updates, which installs from this repository's Releases.
