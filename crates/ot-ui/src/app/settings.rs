//! Settings (bolli account/settings.ts): its rows' keys, texts and page, signing in and out.

use super::*;

impl App {
    pub(super) fn signed_in(&mut self, token: String, login: String, catalog: &Catalog) {
        self.auth_token = Some(token.clone());
        self.proxy_auth = Some(Some(token.clone()));
        catalog.ask(Ask::SetToken(Some(token)));
        self.account = Some(login);
        self.following_refresh.change_account();
        self.following = Rows::default();
        self.signin = None;
        self.sign_code = None;
        self.go(0, catalog);
        self.save_sign_in();
    }

    /// Applies `prefs.language` (resolved against the TV's `sys_lang`) to the global translation catalog.
    pub fn apply_lang(&mut self) {
        i18n::set(self.prefs.language.resolve(self.sys_lang));
    }

    /// Settings' Ad Blocking, Stream Delay and Watch with Your Account, for the next stream opened.
    pub fn set_ads(&self, player: &Player) {
        player.proxy.set_ads(self.prefs.ad_blocking, self.prefs.live_delay());
        player.proxy.set_as_account(self.prefs.use_account);
    }

    pub fn tell_use_account(&self, catalog: &Catalog) {
        catalog.ask(Ask::AsAccount(self.prefs.use_account));
    }

    pub(super) fn save_sign_in(&mut self) {
        let Some((token, login)) = self.auth_token.as_deref().zip(self.account.as_deref()) else { return };
        if let Err(e) = ot_core::profile::save(&self.data_dir, token, login) {
            crate::log(&format!("saving sign-in failed: {:?}", e.kind()));
            self.show_prompt(
                tr("Couldn't save your sign-in"),
                tr("You're signed in for this session. Try saving again to keep your profile when Octane restarts."),
                vec![(tr("Try again").into(), Act::SaveSignIn), (tr("Continue for now").into(), Act::Home)],
            );
        }
    }

    pub(super) fn sign_out(&mut self, catalog: &Catalog) {
        if let Err(e) = ot_core::profile::clear(&self.data_dir) {
            crate::log(&format!("removing saved sign-in failed: {:?}", e.kind()));
            self.toast(tr("Signed out for this session. Octane couldn't remove the saved sign-in."));
        }
        catalog.ask(Ask::SetToken(None));
        self.proxy_auth = Some(None);
        self.auth_token = None;
        self.account = None;
        self.following_refresh.change_account();
        self.following = Rows::default();
        self.go(0, catalog);
    }

    /// A Settings row's Left/Right (value before/after) or OK (bolli settings.ts).
    pub(super) fn setting(&mut self, s: Set, k: Key, catalog: &Catalog) {
        let flip = matches!(k, Key::Left | Key::Right | Key::Ok);
        match s {
            Set::Profile if k == Key::Ok => {
                if self.account.is_some() {
                    self.screen = Screen::Profile;
                    self.prof_focus = 0;
                } else {
                    self.screen = Screen::SignIn;
                    self.sign_code = None;
                    self.sign_error = None;
                    self.signin = Some(signin::SignIn::start());
                }
                return;
            }
            Set::StartPage => {
                let i = STARTS.iter().position(|p| *p == self.prefs.start_page).unwrap_or(0) as isize;
                let d = if k == Key::Left { -1 } else { 1 };
                self.prefs.start_page = STARTS[(i + d).rem_euclid(STARTS.len() as isize) as usize];
            }
            Set::Accent if matches!(k, Key::Left | Key::Right) => self.prefs.step_accent(if k == Key::Left { -1 } else { 1 }),
            Set::Language if flip => {
                self.prefs.language = self.prefs.language.step(if k == Key::Left { -1 } else { 1 });
                self.apply_lang();
            }
            Set::ButtonStyle if flip => {
                self.prefs.button_style = self.prefs.button_style.step(if k == Key::Left { -1 } else { 1 });
                self.tab_w_frozen = None;
            }
            Set::ClockFormat if flip => {
                self.prefs.clock_format = self.prefs.clock_format.step(if k == Key::Left { -1 } else { 1 });
            }
            Set::Quality if k == Key::Ok => {
                self.prefs.remembered_quality = None;
                self.qpick = None;
            }
            Set::Mature if flip => self.prefs.mature_warning = !self.prefs.mature_warning,
            Set::AdBlocking if flip => self.prefs.ad_blocking = !self.prefs.ad_blocking,
            Set::AdDelay if flip && self.prefs.ad_blocking => self.prefs.ad_delay = !self.prefs.ad_delay,
            Set::UseAccount if flip && self.account.is_some() => {
                self.prefs.use_account = !self.prefs.use_account;
                self.tell_use_account(catalog);
            }
            Set::AdsNotice if flip && self.prefs.ad_blocking => self.prefs.ads_notice = !self.prefs.ads_notice,
            Set::StartDim if flip => self.prefs.start_dim = !self.prefs.start_dim,
            Set::KeepPreview if flip => self.prefs.keep_preview = !self.prefs.keep_preview,
            Set::PipOnBack if flip && self.caps.movable_video => self.prefs.pip_on_back = !self.prefs.pip_on_back,
            Set::FavPreviews if flip => self.prefs.favorite_previews = !self.prefs.favorite_previews,
            Set::Chat if k == Key::Ok => {
                self.chatset_back = Screen::Settings;
                self.chatset = Some(crate::chatset::ChatSettings::open());
                self.screen = Screen::ChatSettings;
                return;
            }
            Set::Download if k == Key::Ok => {
                self.start_dl(None);
                return;
            }
            Set::WatchHistory => {
                self.prefs.history_mode = self.prefs.history_mode.step(if k == Key::Left { -1 } else { 1 });
                // (History's item comes or goes before Settings': focus stays on Settings)
                self.menu = self.menu_items().len();
                self.rebuild_favorites();
            }
            Set::ClearHistory if k == Key::Ok => {
                if self.history.is_empty() {
                    return;
                }
                // bolli settings.ts: the confirm box's words.
                self.show_prompt(
                    tr("Clear Watch History?"),
                    tr("Everything you watched is taken out of History. Past broadcasts still resume where you stopped."),
                    vec![(tr("No, cancel").into(), Act::ToSettings), (tr("Yes, clear").into(), Act::ClearHistory)],
                );
                return;
            }
            Set::LiveRow if flip => {
                self.prefs.favorites_live_row = !self.prefs.favorites_live_row;
                self.rebuild_favorites();
            }
            Set::AllRow if flip => {
                self.prefs.favorites_all_row = !self.prefs.favorites_all_row;
                self.rebuild_favorites();
            }
            Set::Notices if flip => self.prefs.extra_notices = !self.prefs.extra_notices,
            Set::Points if flip => self.prefs.claim_points_bonus = !self.prefs.claim_points_bonus,
            Set::Updates if k == Key::Ok => {
                self.update_ok(catalog);
                return;
            }
            Set::Version if k == Key::Ok => {
                self.open_this_news();
                return;
            }
            _ => return,
        }
        let _ = self.prefs.save(&self.data_dir);
    }

    pub(super) fn setting_text(&self, s: Set) -> (&'static str, String, String) {
        let on = |b: bool| if b { tr("On").to_string() } else { tr("Off").to_string() };
        match s {
            Set::Profile => (tr("Your Profile"), String::new(), match &self.account {
                Some(a) => trf("Signed in as {0}. Visit your profile to sign out.", &[a]),
                None => tr("Visit your profile to sign in.").into(),
            }),
            Set::StartPage => {
                let raw = match self.prefs.start_page {
                    StartPage::History => "History",
                    StartPage::Favorites => "Favorites",
                    StartPage::Following => "Following",
                    StartPage::Browse => "Browse",
                    StartPage::Search => "Search",
                    _ => "Home",
                };
                let name = tr(raw);
                let desc = match raw {
                    "Home" => tr("The app opens on Home, as Twitch's TV app does.").into(),
                    "Following" => trf("The app opens on {0} (on Home when signed out).", &[name]),
                    "History" => trf("The app opens on {0} (on Home unless Watch History has its own page).", &[name]),
                    _ => trf("The app opens on {0}.", &[name]),
                };
                (tr("Start Page"), name.into(), desc)
            }
            // Stremio Origin settings.c lookS "accent".
            Set::Accent => {
                let (key, raw_name) = crate::prefs::ACCENTS[self.prefs.accent_index()];
                let name = tr(raw_name);
                (tr("Accent Color"), name.into(), if key == "dynamic" {
                    tr("Dynamic: the colors of the channel or game in focus.").into()
                } else {
                    trf("Every screen keeps {0}, whatever is in focus.", &[name])
                })
            }
            Set::Language => {
                let val = match self.prefs.language {
                    Language::System => trf("System ({0})", &[self.sys_lang.native_name()]),
                    Language::English => Lang::En.native_name().into(),
                    Language::Spanish => Lang::EsEs.native_name().into(),
                    Language::Russian => Lang::Ru.native_name().into(),
                    Language::French => Lang::Fr.native_name().into(),
                };
                (tr("Language"), val, tr("The language of the app's texts. System follows the TV.").into())
            }
            Set::ButtonStyle => match self.prefs.button_style {
                ButtonStyle::Icons => (
                    tr("Button Style"),
                    tr("Icons").into(),
                    tr("Buttons and top tabs show icons; focused buttons show their name.").into(),
                ),
                ButtonStyle::Text => (
                    tr("Button Style"),
                    tr("Text").into(),
                    tr("Buttons and top tabs show text labels, as in Twitch's TV app.").into(),
                ),
            },
            Set::ClockFormat => match self.prefs.clock_format {
                ot_core::prefs::ClockFormat::H24 => (
                    tr("Clock"),
                    tr("24-hour").into(),
                    tr("Show the time in 24-hour format (13:07).").into(),
                ),
                ot_core::prefs::ClockFormat::H12 => (
                    tr("Clock"),
                    tr("12-hour").into(),
                    tr("Show the time in 12-hour format (1:07 PM).").into(),
                ),
            },
            Set::Quality => match self.prefs.remembered_quality {
                None => (tr("Remembered Quality"), tr("Auto").into(), tr("New streams start at Auto: no quality is remembered.").into()),
                Some(q) => {
                    let h = q.height.to_string();
                    (tr("Remembered Quality"), format!("{h}p"), trf("New streams start at {0}p. OK forgets it: they start at Auto.", &[&h]))
                }
            },
            // bolli settings.ts GATE.
            Set::Mature => (tr("Mature Content Warning"), on(self.prefs.mature_warning), if self.prefs.mature_warning {
                tr("Mature content asks \"Just one second...\" first, once per channel, as Twitch's TV app does.").into()
            } else {
                tr("Mature content plays at once; Twitch's age and region restrictions still apply.").into()
            }),
            Set::AdBlocking => (tr("Ad Blocking"), on(self.prefs.ad_blocking), if self.prefs.ad_blocking {
                tr("Commercial breaks in live streams are skipped.").into()
            } else {
                tr("Commercial breaks in live streams play as Twitch sends them.").into()
            }),
            Set::AdDelay | Set::AdsNotice if !self.prefs.ad_blocking => {
                (if s == Set::AdDelay { tr("Stream Delay") } else { tr("Ads Skipped Notice") }, on(false), tr("Needs Ad Blocking.").into())
            }
            Set::AdDelay => (tr("Stream Delay"), on(self.prefs.ad_delay), if self.prefs.ad_delay {
                tr("Live streams play 30 seconds late, so breaks are skipped more smoothly.").into()
            } else {
                tr("Live streams play as they come; a break can stop the picture for a moment.").into()
            }),
            Set::AdsNotice => (tr("Ads Skipped Notice"), on(self.prefs.ads_notice), if self.prefs.ads_notice { tr("A short notice shows each time a commercial break is skipped.").into() } else { tr("Commercial breaks are skipped without a notice.").into() }),
            Set::UseAccount => (tr("Watch with Your Account"), on(self.prefs.use_account && self.account.is_some()), if self.account.is_none() {
                tr("Sign in to use it. Streams and videos are requested as a guest.").into()
            } else if !self.prefs.use_account {
                tr("Streams and videos are requested as a guest, unless they need your account.").into()
            } else if self.prefs.ad_blocking {
                tr("Your subscriptions and Turbo count, but Twitch could tell that you skip ads.").into()
            } else {
                tr("Streams and videos are requested with your account: subscriptions and Turbo count.").into()
            }),
            // bolli settings.ts DIM.
            Set::StartDim => (tr("Start Dim"), on(self.prefs.start_dim), if self.prefs.start_dim {
                tr("A player opens with its info over a dimmed picture for a moment, as in Twitch's TV app.").into()
            } else {
                // (bolli's line goes on "keys act at once": here, as ever with the info hidden, a key shows it first)
                tr("A player opens on a clear picture; the first key shows its info.").into()
            }),
            // bolli settings.ts PREVIEW.
            Set::KeepPreview => (tr("Keep Preview on Channel Page"), on(self.prefs.keep_preview), if self.prefs.keep_preview {
                tr("On a channel's page, its live preview stays in view beside the header while you browse its videos.").into()
            } else {
                tr("On a channel's page, the header covers its live preview while you browse its videos, as in Twitch's TV app.").into()
            }),
            Set::PipOnBack => {
                if !self.caps.movable_video {
                    (tr("PiP on Back"), tr("Off").into(), tr("This TV has no Picture-in-Picture (it needs webOS 5 or later).").into())
                } else if self.prefs.pip_on_back {
                    (tr("PiP on Back"), tr("On").into(), tr("Back in a player shrinks it into the mini-player; Go Back on screen still leaves it.").into())
                } else {
                    (tr("PiP on Back"), tr("Off").into(), tr("Back in a player leaves it, as in Twitch's TV app.").into())
                }
            }
            // bolli settings.ts FAV_PREVIEWS.
            Set::FavPreviews => (tr("Favorites Previews"), on(self.prefs.favorite_previews), if self.prefs.favorite_previews {
                tr("On Favorites, a past broadcast plays in its tile, with sound, once focus rests on it.").into()
            } else {
                tr("Favorites shows pictures only; OK still starts a past broadcast at once.").into()
            }),
            Set::Chat => (tr("Live Chat"), String::new(), crate::chatset::summary(&self.prefs)),
            Set::Download => (
                tr("Download from Phone"),
                String::new(),
                tr("OK shows a QR code: paste a Twitch video or clip link on your phone to download it.").into(),
            ),
            // bolli settings.ts HISTORY, CLEAR, LIVE_ROW, ALL_ROW (docs/SETTINGS.md).
            Set::WatchHistory => match self.prefs.history_mode {
                HistoryMode::Favorites => (tr("Watch History"), tr("In Favorites").into(), tr("What you watched, in a Continue Watching row at the top of Favorites. Kept only on this TV.").into()),
                HistoryMode::Page => (tr("Watch History"), tr("Own Page").into(), tr("What you watched, on a History page in the menu, after Home. Kept only on this TV.").into()),
                HistoryMode::Off => (tr("Watch History"), tr("Off").into(), tr("Not shown, but still kept on this TV: it is all there when you show it again.").into()),
            },
            Set::ClearHistory => (tr("Clear History"), String::new(), if self.history.is_empty() {
                tr("Watch History is empty.").into()
            } else {
                let n = self.history.len();
                let ns = n.to_string();
                trn(
                    "Takes everything out of Watch History ({0} item). OK asks first.",
                    "Takes everything out of Watch History ({0} items). OK asks first.",
                    n as u64,
                    &[&ns],
                )
            }),
            Set::LiveRow => (tr("Live Now Row"), on(self.prefs.favorites_live_row), if self.prefs.favorites_live_row {
                tr("Favorites shows the favorites that are live in a row of their own.").into()
            } else {
                tr("Favorites leaves the Live Now row out.").into()
            }),
            Set::AllRow => (tr("All Favorites Row"), on(self.prefs.favorites_all_row), if self.prefs.favorites_all_row {
                tr("Favorites shows every favorite in a row, live or not.").into()
            } else {
                tr("Favorites leaves the All Favorites row out; hold OK on a broadcast to manage its channel.").into()
            }),
            Set::Notices => (tr("Gift and Raid Notices"), on(self.prefs.extra_notices), tr("Chat shows gift subs and raids too, which Twitch's TV app leaves out.").into()),
            Set::Points => (tr("Channel Points Bonus"), on(self.prefs.claim_points_bonus), if self.prefs.claim_points_bonus { tr("Signed in, the bonus Twitch offers as you watch a live stream is claimed for you.").into() } else { tr("The bonus Twitch offers as you watch is left for you to claim elsewhere.").into() }),
            Set::Updates => self.update_text(),
            Set::Version => (
                tr("Version"),
                if cfg!(feature = "debug-log") {
                    format!("{} (debug)", env!("CARGO_PKG_VERSION"))
                } else {
                    env!("CARGO_PKG_VERSION").into()
                },
                if self.caps.self_update {
                    tr("Octane for Twitch, an ad-free Twitch client for LG TVs. OK shows what's new.").into()
                } else {
                    tr("Octane for Twitch, an ad-free Twitch client for TV. OK shows what's new.").into()
                },
            ),
        }
    }

    pub(super) fn draw_settings(&mut self, g: &mut Gfx, t: &mut Text) {
        let acc = self.accent.cur;
        let btex = self.glass_bg.tex_id();
        self.orbs.draw(g, 0.95, &acc);
        t.draw(g, tr("Settings"), LEFT, 150.0, 52, Weight::Bold, TEXT);
        // Rows in groups, each under its subtitle; the focused row stops at the same height while the list scrolls.
        let (rh, sub, top, stop) = (104.0_f32, 62.0_f32, 224.0_f32, 740.0_f32);
        let mut ys = [0.0; SETTINGS.len()];
        let mut end = top;
        for (y, s) in ys.iter_mut().zip(SETTINGS) {
            if settings_group(s).is_some() {
                end += sub;
            }
            *y = end;
            end += rh;
        }
        let scroll = (ys[self.set_focus] - stop).max(0.0);
        for (i, s) in SETTINGS.iter().enumerate() {
            let y = ys[i] - scroll;
            if let Some(name) = settings_group(*s).filter(|_| y - sub >= top) {
                t.draw(g, name, LEFT, y - 44.0, 26, Weight::Bold, MUTED);
            }
            if y < top {
                continue;
            }
            let (title, value, line) = self.setting_text(*s);
            let focused = !self.in_menu && self.set_focus == i;
            // (what belongs to Ad Blocking sits under it, set in)
            let inset = if matches!(s, Set::AdDelay | Set::AdsNotice) { 48.0 } else { 0.0 };
            let (left, w) = (LEFT + inset, 1300.0 - inset);
            self.hit(left, y, w, rh - 14.0, Hit::Setting(i));
            if focused {
                glass::lglass_accent(g, left, y, w, rh - 14.0, 22.0, 0.96, &acc);
            } else {
                glass::lglass_liquid(g, btex, left, y, w, rh - 14.0, 22.0, 0.9, 0.25, (i % 4) as i32, self.time_s, &acc);
            }
            let fg = if focused { acc.fg } else { TEXT };
            t.draw(g, title, left + 32.0, y + 12.0, 28, Weight::Bold, fg);
            let line = t.fit(&line, 22, Weight::Regular, w - 360.0);
            t.draw(g, &line, left + 32.0, y + 52.0, 22, Weight::Regular, if focused { fg } else { MUTED });
            if !value.is_empty() {
                let v = if matches!(s, Set::Version | Set::Profile | Set::Updates) { value } else { format!("‹  {value}  ›") };
                let vw = t.measure(&v, 26, Weight::Bold);
                t.draw(g, &v, left + w - 32.0 - vw, y + 28.0, 26, Weight::Bold, fg);
                if matches!(s, Set::Accent) {
                    // the colour itself beside its name (Stremio Origin draws its swatches)
                    let (cx, cy) = (left + w - 32.0 - vw - 26.0, y + 45.0);
                    g.circle(cx, cy, 13.0, 0xffff_ffff);
                    g.circle(cx, cy, 11.0, acc.acc);
                }
            }
        }
        self.draw_menu(g, t);
    }
}
