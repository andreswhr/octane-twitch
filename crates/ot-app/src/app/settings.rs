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

    pub(super) fn save_sign_in(&mut self) {
        let Some((token, login)) = self.auth_token.as_deref().zip(self.account.as_deref()) else { return };
        if let Err(e) = ot_core::profile::save(&self.data_dir, token, login) {
            crate::log(&format!("saving sign-in failed: {:?}", e.kind()));
            self.show_prompt(
                "Couldn't save your sign-in",
                "You're signed in for this session. Try saving again to keep your profile when Octane restarts.",
                vec![("Try again".into(), Act::SaveSignIn), ("Continue for now".into(), Act::Home)],
            );
        }
    }

    pub(super) fn sign_out(&mut self, catalog: &Catalog) {
        if let Err(e) = ot_core::profile::clear(&self.data_dir) {
            crate::log(&format!("removing saved sign-in failed: {:?}", e.kind()));
            self.toast("Signed out for this session. Octane couldn't remove the saved sign-in.");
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
            Set::Quality if k == Key::Ok => {
                self.prefs.remembered_quality = None;
                self.qpick = None;
            }
            Set::Mature if flip => self.prefs.mature_warning = !self.prefs.mature_warning,
            Set::AdsNotice if flip => self.prefs.ads_notice = !self.prefs.ads_notice,
            Set::StartDim if flip => self.prefs.start_dim = !self.prefs.start_dim,
            Set::KeepPreview if flip => self.prefs.keep_preview = !self.prefs.keep_preview,
            Set::FavPreviews if flip => self.prefs.favorite_previews = !self.prefs.favorite_previews,
            Set::Chat if k == Key::Ok => {
                self.chatset_back = Screen::Settings;
                self.chatset = Some(crate::chatset::ChatSettings::open());
                self.screen = Screen::ChatSettings;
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
                    "Clear Watch History?",
                    "Everything you watched is taken out of History. Past broadcasts still resume where you stopped.",
                    vec![("No, cancel".into(), Act::ToSettings), ("Yes, clear".into(), Act::ClearHistory)],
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
        let on = |b: bool| if b { "On".to_string() } else { "Off".to_string() };
        match s {
            Set::Profile => ("Your Profile", String::new(), match &self.account {
                Some(a) => format!("Signed in as {a}. Visit your profile to sign out."),
                None => "Visit your profile to sign in.".into(),
            }),
            Set::StartPage => {
                let name = match self.prefs.start_page {
                    StartPage::History => "History",
                    StartPage::Favorites => "Favorites",
                    StartPage::Following => "Following",
                    StartPage::Browse => "Browse",
                    StartPage::Search => "Search",
                    _ => "Home",
                };
                let more = match name {
                    "Following" => " (on Home when signed out).",
                    "History" => " (on Home unless Watch History has its own page).",
                    _ => ".",
                };
                ("Start Page", name.into(), if name == "Home" { "The app opens on Home, as Twitch's TV app does.".into() } else { format!("The app opens on {name}{more}") })
            }
            // Stremio Origin settings.c lookS "accent".
            Set::Accent => {
                let (key, name) = crate::prefs::ACCENTS[self.prefs.accent_index()];
                ("Accent Color", name.into(), if key == "dynamic" {
                    "Dynamic: the colors of the channel or game in focus.".into()
                } else {
                    format!("Every screen keeps {name}, whatever is in focus.")
                })
            }
            Set::Quality => match self.prefs.remembered_quality {
                None => ("Remembered Quality", "Auto".into(), "New streams start at Auto: no quality is remembered.".into()),
                Some(q) => ("Remembered Quality", format!("{}p", q.height), format!("New streams start at {}p. OK forgets it: they start at Auto.", q.height)),
            },
            // bolli settings.ts GATE.
            Set::Mature => ("Mature Content Warning", on(self.prefs.mature_warning), if self.prefs.mature_warning {
                "Mature content asks \"Just one second...\" first, once per channel, as Twitch's TV app does.".into()
            } else {
                "Mature content plays at once; Twitch's age and region restrictions still apply.".into()
            }),
            Set::AdsNotice => ("Ads Skipped Notice", on(self.prefs.ads_notice), if self.prefs.ads_notice { "A short notice shows each time a commercial break is skipped.".into() } else { "Commercial breaks are skipped without a notice.".into() }),
            // bolli settings.ts DIM.
            Set::StartDim => ("Start Dim", on(self.prefs.start_dim), if self.prefs.start_dim {
                "A player opens with its info over a dimmed picture for a moment, as in Twitch's TV app.".into()
            } else {
                // (bolli's line goes on "keys act at once": here, as ever with the info hidden, a key shows it first)
                "A player opens on a clear picture; the first key shows its info.".into()
            }),
            // bolli settings.ts PREVIEW.
            Set::KeepPreview => ("Keep Preview on Channel Page", on(self.prefs.keep_preview), if self.prefs.keep_preview {
                "On a channel's page, its live preview stays in view beside the header while you browse its videos.".into()
            } else {
                "On a channel's page, the header covers its live preview while you browse its videos, as in Twitch's TV app.".into()
            }),
            // bolli settings.ts FAV_PREVIEWS.
            Set::FavPreviews => ("Favorites Previews", on(self.prefs.favorite_previews), if self.prefs.favorite_previews {
                "On Favorites, a past broadcast plays in its tile, with sound, once focus rests on it.".into()
            } else {
                "Favorites shows pictures only; OK still starts a past broadcast at once.".into()
            }),
            Set::Chat => ("Live Chat", String::new(), crate::chatset::summary(&self.prefs)),
            // bolli settings.ts HISTORY, CLEAR, LIVE_ROW, ALL_ROW (docs/SETTINGS.md).
            Set::WatchHistory => match self.prefs.history_mode {
                HistoryMode::Favorites => ("Watch History", "In Favorites".into(), "What you watched, in a Continue Watching row at the top of Favorites. Kept only on this TV.".into()),
                HistoryMode::Page => ("Watch History", "Own Page".into(), "What you watched, on a History page in the menu, after Home. Kept only on this TV.".into()),
                HistoryMode::Off => ("Watch History", "Off".into(), "Not shown, but still kept on this TV: it is all there when you show it again.".into()),
            },
            Set::ClearHistory => ("Clear History", String::new(), if self.history.is_empty() {
                "Watch History is empty.".into()
            } else {
                let n = self.history.len();
                format!("Takes everything out of Watch History ({n} {}). OK asks first.", if n == 1 { "item" } else { "items" })
            }),
            Set::LiveRow => ("Live Now Row", on(self.prefs.favorites_live_row), if self.prefs.favorites_live_row {
                "Favorites shows the favorites that are live in a row of their own.".into()
            } else {
                "Favorites leaves the Live Now row out.".into()
            }),
            Set::AllRow => ("All Favorites Row", on(self.prefs.favorites_all_row), if self.prefs.favorites_all_row {
                "Favorites shows every favorite in a row, live or not.".into()
            } else {
                "Favorites leaves the All Favorites row out; hold OK on a broadcast to manage its channel.".into()
            }),
            Set::Notices => ("Gift and Raid Notices", on(self.prefs.extra_notices), "Chat shows gift subs and raids too, which Twitch's TV app leaves out.".into()),
            Set::Points => ("Channel Points Bonus", on(self.prefs.claim_points_bonus), if self.prefs.claim_points_bonus { "Signed in, the bonus Twitch offers as you watch a live stream is claimed for you.".into() } else { "The bonus Twitch offers as you watch is left for you to claim elsewhere.".into() }),
            Set::Updates => self.update_text(),
            Set::Version => (
                "Version",
                if cfg!(feature = "debug-log") {
                    format!("{} (debug)", env!("CARGO_PKG_VERSION"))
                } else {
                    env!("CARGO_PKG_VERSION").into()
                },
                "Octane for Twitch, an ad-free Twitch client for LG TVs. OK shows what's new.".into(),
            ),
        }
    }

    pub(super) fn draw_settings(&mut self, g: &mut Gfx, t: &mut Text) {
        let acc = self.accent.cur;
        let btex = self.glass_bg.tex_id();
        self.orbs.draw(g, 0.95, &acc);
        t.draw(g, "Settings", LEFT, 150.0, 52, Weight::Bold, TEXT);
        let (rh, top) = (104.0, 240.0);
        let scroll = (self.set_focus as f32 - 5.0).max(0.0) * rh;
        for (i, s) in SETTINGS.iter().enumerate() {
            let y = top + i as f32 * rh - scroll;
            if y < 200.0 {
                continue;
            }
            let (title, value, line) = self.setting_text(*s);
            let focused = !self.in_menu && self.set_focus == i;
            let w = 1300.0;
            self.hit(LEFT, y, w, rh - 14.0, Hit::Setting(i));
            if focused {
                glass::lglass_accent(g, LEFT, y, w, rh - 14.0, 22.0, 0.96, &acc);
            } else {
                glass::lglass_liquid(g, btex, LEFT, y, w, rh - 14.0, 22.0, 0.9, 0.25, (i % 4) as i32, self.time_s, &acc);
            }
            let fg = if focused { acc.fg } else { TEXT };
            t.draw(g, title, LEFT + 32.0, y + 12.0, 28, Weight::Bold, fg);
            let line = t.fit(&line, 22, Weight::Regular, w - 360.0);
            t.draw(g, &line, LEFT + 32.0, y + 52.0, 22, Weight::Regular, if focused { fg } else { MUTED });
            if !value.is_empty() {
                let v = if matches!(s, Set::Version | Set::Profile | Set::Updates) { value } else { format!("‹  {value}  ›") };
                let vw = t.measure(&v, 26, Weight::Bold);
                t.draw(g, &v, LEFT + w - 32.0 - vw, y + 28.0, 26, Weight::Bold, fg);
                if matches!(s, Set::Accent) {
                    // the colour itself beside its name (Stremio Origin draws its swatches)
                    let (cx, cy) = (LEFT + w - 32.0 - vw - 26.0, y + 45.0);
                    g.circle(cx, cy, 13.0, 0xffff_ffff);
                    g.circle(cx, cy, 11.0, acc.acc);
                }
            }
        }
        self.draw_menu(g, t);
    }
}
