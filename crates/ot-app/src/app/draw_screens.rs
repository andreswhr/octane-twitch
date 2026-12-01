//! Drawing the browsing screens: menu, backdrop, cards and rows, Home, Following, Favorites, History, Browse, a
//! category, a channel, sign-in and profile.

use super::*;

impl App {
    /// Determines the active artwork URL for dynamic palette & hero backdrop on the current screen.
    pub(super) fn active_art(&self) -> (Option<String>, Option<String>) {
        let card_art = |c: &Card| -> (Option<String>, Option<String>) {
            match c.kind {
                Kind::Stream => (Some(c.image.replace("440x248", "1280x720")), Some(c.image.clone())),
                Kind::Category => (Some(c.image.clone()), Some(c.image.clone())),
                Kind::Channel | Kind::Fav => (None, Some(c.image.clone())),
                Kind::Video | Kind::Clip => (Some(ot_core::vod::sized(&c.image, 1280, 720)), Some(c.image.clone())),
            }
        };
        match self.screen {
            Screen::Home => self.home.focused().map(card_art).unwrap_or((None, None)),
            Screen::Following => self.following.focused().map(card_art).unwrap_or((None, None)),
            Screen::Favorites => self.fav_rows.focused().map(card_art).unwrap_or((None, None)),
            Screen::History => self.hist_rows.focused().map(card_art).unwrap_or((None, None)),
            Screen::Channel if self.ch_in_rows => self.ch_rows.focused().map(card_art).unwrap_or((None, None)),
            Screen::Browse => self.browse.get(self.browse_focus).map(card_art).unwrap_or((None, None)),
            Screen::Category => self.cat_cards.get(self.cat_focus).map(card_art).unwrap_or((None, None)),
            Screen::Search if self.sfocus == SearchFocus::Results => self.results.focused().map(card_art).unwrap_or((None, None)),
            Screen::Channel => {
                if let Some(ch) = &self.channel {
                    if let Some(s) = &ch.live {
                        let card = catalog::stream_card(s);
                        return card_art(&card);
                    }
                    return (None, Some(ch.avatar.clone()));
                }
                (None, None)
            }
            // The gate hides what it gates (bolli player.ts: its prompt covers the picture).
            Screen::Ended if self.prompt.no_art => (None, None),
            Screen::Ended => self.playing.as_ref().map(card_art).unwrap_or((None, None)),
            _ => (None, None),
        }
    }

    /// Updates dynamic cover-art palette, crossfade state, and bakes the blurred Liquid Glass backdrop FBO.
    pub(super) fn sync_theme_and_glass(&mut self, g: &mut Gfx, img: &mut Images) {
        // Settings' fixed Accent Color (Stremio Origin `fixed_accent`) holds on every screen.
        let fixed = self.prefs.accent_index();
        if fixed > 0 {
            self.accent.set_target(Accent::fixed(fixed - 1));
        }
        if matches!(self.screen, Screen::Player | Screen::Qr | Screen::NotInterested | Screen::ChatSettings) {
            return;
        }
        let (hero_url, pal_url) = self.active_art();
        // 1. Update dynamic cover-art accent (Settings' fixed one is held above, players included).
        if fixed > 0 {
            // (fixed: the artwork's colours are not looked at)
        } else if let Some(pu) = &pal_url {
            let _ = img.get(pu);
            if let Some(pal) = img.palette(pu) {
                if let Some(acc) = Accent::from_palette(pal) {
                    self.accent.set_target(acc);
                }
            }
        } else if matches!(self.screen, Screen::SignIn | Screen::Profile | Screen::Search) {
            self.accent.set_target(Accent::base());
        }

        // 2. Smooth hero backdrop crossfade (never snap to black while loading the next image).
        let want_bg = hero_url.unwrap_or_default();
        if want_bg != self.bg_cur {
            if want_bg.is_empty() {
                self.bg_cur.clear();
                self.bg_prev.clear();
                self.bg_fade = 1.0;
            } else if img.get(&want_bg).is_some() {
                self.bg_prev = std::mem::replace(&mut self.bg_cur, want_bg);
                self.bg_fade = 0.0;
            }
        }

        // 3. Bake 240x135 blurred Liquid Glass backdrop texture when dirty (~0.5 ms).
        let hero_tex_ref = if !self.bg_cur.is_empty() {
            img.get(&self.bg_cur)
        } else if !self.bg_prev.is_empty() {
            img.get(&self.bg_prev)
        } else {
            None
        };
        let acc = self.accent.cur;
        self.glass_bg.update(g, hero_tex_ref, &self.orbs, &acc, BG, self.time_s);
    }

    /// Draws the full-bleed crossfading backdrop, smooth oval vignette, and breathing ambient orbs.
    pub(super) fn draw_backdrop(&self, g: &mut Gfx, img: &mut Images, detail: bool, orb_strength: f32) {
        let k = ease(self.bg_fade);
        let has_prev = !self.bg_prev.is_empty();
        let has_cur = !self.bg_cur.is_empty();
        if has_prev && (!has_cur || k < 0.999) {
            let a = if has_cur { 0.86 } else { 0.86 * (1.0 - k) };
            if let Some(tex) = img.get(&self.bg_prev) {
                g.image(tex, 0.0, 0.0, W, H, 0.0, alpha(0xffff_ffff, a));
            }
        }
        if has_cur {
            if let Some(tex) = img.get(&self.bg_cur) {
                g.image(tex, 0.0, 0.0, W, H, 0.0, alpha(0xffff_ffff, 0.86 * k));
            }
        }
        if has_prev || has_cur {
            g.draw_vignette(detail, BG);
        }
        self.orbs.draw(g, orb_strength, &self.accent.cur);
    }

    /// Floating Stremio Origin Liquid Glass top bar:
    /// - Left: Liquid Glass brand pill (the Octane mark and name)
    /// - Center: refractive Liquid Glass capsule (`Home · History · Favorites · Following · Browse · Search`) with elastic sliding accent pill
    /// - Right: Liquid Glass Account pill + Liquid Glass 24h live Clock pill (`23:21`)
    pub(super) fn draw_menu(&mut self, g: &mut Gfx, t: &mut Text) {
        let acc = self.accent.cur;
        let btex = self.glass_bg.tex_id();
        let bar_cy = 58.0;

        // 1. Top-left sleek Liquid Glass brand pill.
        let brand_w = 176.0;
        let brand_h = 64.0;
        let (bx, by) = (56.0, bar_cy - brand_h / 2.0);
        glass::lglass_liquid(g, btex, bx, by, brand_w, brand_h, brand_h / 2.0, 0.92, 0.10, 1, self.time_s, &acc);
        let logo = self.logo.get_or_insert_with(|| {
            let im = image::load_from_memory(include_bytes!("../ui/logo-menu.png")).expect("logo").to_rgba8();
            crate::ui::gfx::Texture::upload(im.as_raw(), im.width() as i32, im.height() as i32, false, 1.0)
        });
        g.image(logo, bx + 12.0, bar_cy - 20.0, 40.0, 40.0, 0.0, rgba(255, 255, 255, 255));
        t.draw(g, "Octane", bx + 62.0, bar_cy - 17.0, 28, Weight::Bold, TEXT);

        // 2. Centered floating Liquid Glass tab capsule.
        let menu = self.menu_items();
        let here = match self.screen {
            Screen::Home => Some("Home"),
            Screen::History => Some("History"),
            Screen::Favorites => Some("Favorites"),
            Screen::Following => Some("Following"),
            Screen::Browse => Some("Browse"),
            Screen::Search => Some("Search"),
            _ => None,
        };
        let current = match self.screen {
            Screen::Profile | Screen::Settings => menu.len(),
            _ => here.and_then(|n| menu.iter().position(|m| *m == n)).unwrap_or(self.menu.min(menu.len() - 1)),
        };
        let mut widths = vec![0.0f32; menu.len()];
        let mut total_w = 16.0;
        for (i, m) in menu.iter().enumerate() {
            widths[i] = t.measure(m, 28, Weight::Bold) + 46.0;
            total_w += widths[i];
            if i + 1 < menu.len() {
                total_w += 8.0;
            }
        }
        let cap_h = 74.0;
        let cap_x = (W - total_w) / 2.0;
        let cap_y = bar_cy - cap_h / 2.0;
        let cap_k = if self.in_menu { 1.15 } else { 0.88 };
        glass::lglass_liquid(g, btex, cap_x, cap_y, total_w, cap_h, cap_h / 2.0, cap_k, 0.08, 0, self.time_s, &acc);

        let mut tab_x = vec![0.0f32; menu.len()];
        let mut cx = cap_x + 8.0;
        for i in 0..menu.len() {
            tab_x[i] = cx;
            cx += widths[i] + 8.0;
        }

        // Update smooth sliding liquid pill position + elastic stretch.
        let active_idx = if self.in_menu && self.menu < menu.len() { self.menu } else { current.min(menu.len() - 1) };
        let (target_x, target_w) = (tab_x[active_idx], widths[active_idx]);
        if !self.nav_init {
            self.nav_px = target_x;
            self.nav_pw = target_w;
            self.nav_init = true;
        } else {
            let prev_x = self.nav_px;
            self.nav_px += (target_x - self.nav_px) * 0.24;
            self.nav_pw += (target_w - self.nav_pw) * 0.24;
            let vel = (self.nav_px - prev_x).abs();
            if vel > 0.3 {
                self.nav_dir = if self.nav_px > prev_x { 1.0 } else { -1.0 };
                self.nav_stretch = (self.nav_stretch + (vel / 48.0).min(1.0) * 0.45).min(1.0);
            }
        }

        // Current tab subtle frosted marker when focus is in content (Stremio Origin app.c line 518).
        if !self.in_menu && current < menu.len() {
            let (tx, tw) = (tab_x[current], widths[current]);
            let (ty, th) = (bar_cy - 29.0, 58.0);
            g.rrect(tx, ty, tw, th, th / 2.0, rgba(255, 255, 255, 22));
            g.ring(tx, ty, tw, th, th / 2.0, 1.0, rgba(255, 255, 255, 52));
        }

        // Sliding elastic Liquid Accent pill when top bar has focus.
        if self.nav_pill_a > 0.01 {
            glass::lglass_nav_pill(
                g,
                btex,
                self.nav_px,
                bar_cy - 30.0,
                self.nav_pw,
                60.0,
                self.nav_stretch,
                self.nav_dir,
                self.nav_pill_a,
                self.time_s,
                &acc,
            );
        }

        // Tab labels (always crisp white on the translucent Liquid Glass pill, matching Stremio Origin).
        for (i, m) in menu.iter().enumerate() {
            let focused = self.in_menu && i == self.menu;
            let is_cur = i == current && !self.in_menu;
            let col = if focused || is_cur {
                TEXT
            } else {
                rgba(255, 255, 255, 184)
            };
            t.draw_centered(g, m, tab_x[i] + widths[i] / 2.0, bar_cy - 17.0, 28, if focused || is_cur { Weight::Bold } else { Weight::Regular }, col);
            self.hit(tab_x[i], cap_y, widths[i], cap_h, Hit::Menu(i));
        }

        // 3. Far-right: Stremio Origin Liquid Glass Clock pill (`23:21`).
        let clock = local_clock();
        let clock_w = t.measure(&clock, 28, Weight::Bold) + 46.0;
        let clock_h = 64.0;
        let (clk_x, clk_y) = (W - 56.0 - clock_w, bar_cy - clock_h / 2.0);
        glass::lglass_liquid(g, btex, clk_x, clk_y, clock_w, clock_h, clock_h / 2.0, 0.90, 0.08, 2, self.time_s, &acc);
        t.draw_centered(g, &clock, clk_x + clock_w / 2.0, bar_cy - 17.0, 28, Weight::Bold, TEXT);

        // 4. Right-of-center (just left of Clock): Liquid Glass Account pill.
        let label = self.account.clone().unwrap_or_else(|| "Sign In".into());
        let acc_w = t.measure(&label, 25, Weight::Bold) + 74.0;
        let acc_h = 64.0;
        let (ax, ay) = (clk_x - 16.0 - acc_w, bar_cy - acc_h / 2.0);
        let acc_focused = self.in_menu && self.menu == menu.len();
        self.hit(ax, ay, acc_w, acc_h, Hit::Menu(menu.len()));
        if acc_focused {
            glass::lglass_accent(g, ax, ay, acc_w, acc_h, acc_h / 2.0, 1.0, &acc);
        } else {
            glass::lglass_liquid(g, btex, ax, ay, acc_w, acc_h, acc_h / 2.0, 0.92, 0.08, 3, self.time_s, &acc);
        }
        let fg = if acc_focused { acc.fg } else { TEXT };
        glass::draw_user_icon(g, ax + 30.0, bar_cy, 24.0, fg);
        t.draw(g, &label, ax + 50.0, bar_cy - 15.0, 25, Weight::Bold, fg);
    }

    pub(super) fn card_size(c: &Card) -> (f32, f32) {
        match c.kind {
            Kind::Stream | Kind::Channel | Kind::Video | Kind::Clip => (STREAM_W, STREAM_H),
            Kind::Category => (CAT_W, CAT_H),
            Kind::Fav => (FAV_W, FAV_W),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_card(&self, g: &mut Gfx, t: &mut Text, img: &mut Images, c: &Card, x: f32, y: f32, w: f32, h: f32, focused: bool) {
        let acc = self.accent.cur;
        let k = if focused { 1.0 + 0.06 * ease(self.lift) } else { 1.0 };
        let (cw, ch) = (w * k, h * k);
        let (cx, cy) = (x - (cw - w) / 2.0, y - (ch - h) / 2.0 - if focused { 8.0 * ease(self.lift) } else { 0.0 });
        let rad = 16.0;
        if c.kind == Kind::Fav {
            self.draw_fav_card(g, t, img, c, x, y, w, focused, (cx, cy, cw));
            return;
        }

        if focused {
            // Deep soft elevation shadow + dynamic cover-art ambient glow.
            g.shadow(cx, cy + 16.0, cw, ch, rad, 34.0, rgba(0, 0, 0, 150));
            g.shadow(cx, cy + 6.0, cw, ch, rad, 28.0, alpha(acc.acc, 0.36));
        } else {
            g.shadow(cx, cy + 8.0, cw, ch, rad, 14.0, rgba(0, 0, 0, 80));
        }

        let fade = img.fade(&c.image);
        if c.kind == Kind::Channel {
            g.rrect_v(cx, cy, cw, ch, rad, rgba(34, 31, 48, 230), rgba(20, 18, 30, 235));
            let d = ch * 0.58;
            let fade = if c.ghost { fade * 0.45 } else { fade };
            match img.get(&c.image) {
                Some(tex) => g.image(tex, cx + (cw - d) / 2.0, cy + (ch - d) / 2.0 - 8.0, d, d, d / 2.0, alpha(0xffff_ffff, fade)),
                None => g.circle(cx + cw / 2.0, cy + ch / 2.0 - 8.0, d / 2.0, SURFACE_HI),
            }
            g.ring(cx + (cw - d) / 2.0, cy + (ch - d) / 2.0 - 8.0, d, d, d / 2.0, 2.0, rgba(255, 255, 255, 40));
        } else {
            g.rrect(cx, cy, cw, ch, rad, SURFACE);
            if let Some(tex) = img.get(&c.image) {
                g.image(tex, cx, cy, cw, ch, rad, alpha(0xffff_ffff, fade));
            }
            // Subtle bottom gradient inside stream cards so badges always read crisply.
            if c.kind != Kind::Category {
                g.rrect_v(cx, cy + ch - 72.0, cw, 72.0, rad, rgba(0, 0, 0, 0), rgba(8, 8, 14, 155));
            }
        }

        // Top subtle specular sheen + sleek Stremio Origin focus frame.
        if focused {
            g.rrect_v(cx, cy, cw, ch * 0.28, rad, rgba(255, 255, 255, 24), rgba(255, 255, 255, 0));
            let rim = col_mix(acc.acc2, 0xffff_ffff, 0.58);
            g.ring_out(cx, cy, cw, ch, rad, 2.8, alpha(rim, 0.96));
            g.ring(cx, cy, cw, ch, rad, 1.0, rgba(255, 255, 255, 70));
        } else {
            g.ring(cx, cy, cw, ch, rad, 1.0, rgba(255, 255, 255, 26));
        }

        match c.kind {
            Kind::Stream => {
                // Frosted LIVE badge with pulsing red dot.
                let pulse = 0.5 + 0.5 * sin_f32(self.time_s * 3.0);
                g.rrect(cx + 12.0, cy + 12.0, 74.0, 30.0, 15.0, rgba(16, 14, 22, 185));
                g.ring(cx + 12.0, cy + 12.0, 74.0, 30.0, 15.0, 1.0, rgba(255, 255, 255, 42));
                g.circle(cx + 26.0, cy + 27.0, 6.0 + 2.0 * pulse, alpha(LIVE, 0.35 * (1.0 - pulse)));
                g.circle(cx + 26.0, cy + 27.0, 4.2, LIVE);
                t.draw(g, "LIVE", cx + 36.0, cy + 16.0, 17, Weight::Bold, TEXT);

                if c.viewers > 0 {
                    let v = catalog::viewers(c.viewers);
                    let vw = t.measure(&v, 18, Weight::Bold) + 22.0;
                    g.rrect(cx + 12.0, cy + ch - 40.0, vw, 28.0, 14.0, rgba(14, 13, 22, 180));
                    g.ring(cx + 12.0, cy + ch - 40.0, vw, 28.0, 14.0, 1.0, rgba(255, 255, 255, 36));
                    t.draw(g, &v, cx + 23.0, cy + ch - 36.0, 18, Weight::Bold, TEXT);
                }
                let name = t.fit(&c.id, 25, Weight::Bold, w);
                let name_col = if focused { acc.acc2 } else { TEXT };
                t.draw(g, &name, x, y + h + 16.0, 25, Weight::Bold, name_col);
                let title = t.fit(&c.title, 21, Weight::Regular, w);
                t.draw(g, &title, x, y + h + 49.0, 21, Weight::Regular, MUTED);
            }
            Kind::Channel => {
                let name = t.fit(if c.title.is_empty() { &c.id } else { &c.title }, 25, Weight::Bold, w);
                t.draw(g, &name, x, y + h + 16.0, 25, Weight::Bold, if focused { acc.acc2 } else { TEXT });
                let line = t.fit(if c.subtitle.is_empty() { "Offline" } else { &c.subtitle }, 21, Weight::Regular, w);
                t.draw(g, &line, x, y + h + 49.0, 21, Weight::Regular, MUTED);
            }
            Kind::Fav => {}
            Kind::Category => {
                let name = t.fit(&c.title, 23, Weight::Bold, w);
                t.draw(g, &name, x, y + h + 14.0, 23, Weight::Bold, if focused { acc.acc2 } else { TEXT });
            }
            Kind::Video | Kind::Clip => {
                // bolli tiles.ts videoItem: the length at the top, the views at the bottom, the watched part as a bar.
                let len = catalog::clock(c.length);
                let lw = t.measure(&len, 17, Weight::Bold) + 22.0;
                g.rrect(cx + 12.0, cy + 12.0, lw, 30.0, 15.0, rgba(16, 14, 22, 185));
                g.ring(cx + 12.0, cy + 12.0, lw, 30.0, 15.0, 1.0, rgba(255, 255, 255, 42));
                t.draw(g, &len, cx + 23.0, cy + 16.0, 17, Weight::Bold, TEXT);
                let v = format!("{} views", catalog::count(c.viewers));
                let vw = t.measure(&v, 18, Weight::Bold) + 22.0;
                g.rrect(cx + 12.0, cy + ch - 40.0, vw, 28.0, 14.0, rgba(14, 13, 22, 180));
                t.draw(g, &v, cx + 23.0, cy + ch - 36.0, 18, Weight::Bold, TEXT);
                if c.kind == Kind::Video {
                    let part = vodplay::watched_part(&self.resume, &c.id, c.position, c.length) as f32;
                    if part > 0.0 {
                        g.rect(cx, cy + ch - 6.0, cw, 6.0, rgba(255, 255, 255, 60));
                        g.rect(cx, cy + ch - 6.0, cw * part, 6.0, acc.acc2);
                    }
                }
                let title = t.fit(&c.title, 23, Weight::Bold, w);
                t.draw(g, &title, x, y + h + 16.0, 23, Weight::Bold, if focused { acc.acc2 } else { TEXT });
                let sub = if c.kind == Kind::Clip { format!("{}  •  {}", c.login, c.date) } else { format!("{}  •  {}", c.subtitle, c.date) };
                let sub = t.fit(&sub, 21, Weight::Regular, w);
                t.draw(g, &sub, x, y + h + 49.0, 21, Weight::Regular, MUTED);
            }
        }
    }

    pub(super) fn draw_hero_text(&self, g: &mut Gfx, t: &mut Text, c: &Card, y0: f32) {
        let acc = self.accent.cur;
        match c.kind {
            Kind::Stream => {
                // Sleek frosted LIVE pill + viewers pill on top row.
                let pulse = 0.5 + 0.5 * sin_f32(self.time_s * 3.0);
                g.rrect(LEFT, y0, 86.0, 34.0, 17.0, rgba(20, 18, 28, 190));
                g.ring(LEFT, y0, 86.0, 34.0, 17.0, 1.0, rgba(255, 255, 255, 50));
                g.circle(LEFT + 17.0, y0 + 17.0, 7.0 + 2.5 * pulse, alpha(LIVE, 0.35 * (1.0 - pulse)));
                g.circle(LEFT + 17.0, y0 + 17.0, 4.5, LIVE);
                t.draw(g, "LIVE", LEFT + 30.0, y0 + 6.0, 19, Weight::Bold, TEXT);

                if !c.subtitle.is_empty() {
                    let gw = t.measure(&c.subtitle, 19, Weight::Bold) + 28.0;
                    let gx = LEFT + 98.0;
                    g.rrect(gx, y0, gw, 34.0, 17.0, alpha(acc.acc, 0.28));
                    g.ring(gx, y0, gw, 34.0, 17.0, 1.0, alpha(acc.acc2, 0.65));
                    t.draw(g, &c.subtitle, gx + 14.0, y0 + 6.0, 19, Weight::Bold, TEXT);
                }

                // Channel headline with soft dark shadow for crisp OLED contrast.
                t.draw(g, &c.id, LEFT + 2.0, y0 + 52.0, 62, Weight::Bold, rgba(0, 0, 0, 140));
                t.draw(g, &c.id, LEFT, y0 + 50.0, 62, Weight::Bold, TEXT);

                // Metadata line with dynamic accent dot.
                if c.viewers > 0 {
                    let vw = catalog::viewers(c.viewers);
                    g.circle(LEFT + 5.0, y0 + 142.0, 4.5, acc.acc2);
                    t.draw(g, &vw, LEFT + 18.0, y0 + 128.0, 24, Weight::Bold, TEXT);
                }

                // Clean 2-line wrapped stream title.
                for (i, line) in t.wrap(&c.title, 26, Weight::Regular, 920.0, 2).iter().enumerate() {
                    let ly = y0 + 172.0 + i as f32 * 36.0;
                    t.draw(g, line, LEFT + 1.0, ly + 1.0, 26, Weight::Regular, rgba(0, 0, 0, 130));
                    t.draw(g, line, LEFT, ly, 26, Weight::Regular, rgba(232, 232, 242, 235));
                }
            }
            Kind::Category => {
                let tag = "CATEGORY";
                let tw = t.measure(tag, 18, Weight::Bold) + 28.0;
                g.rrect(LEFT, y0, tw, 32.0, 16.0, alpha(acc.acc, 0.30));
                g.ring(LEFT, y0, tw, 32.0, 16.0, 1.0, alpha(acc.acc2, 0.65));
                t.draw(g, tag, LEFT + 14.0, y0 + 6.0, 18, Weight::Bold, TEXT);

                t.draw(g, &c.title, LEFT + 2.0, y0 + 52.0, 60, Weight::Bold, rgba(0, 0, 0, 140));
                t.draw(g, &c.title, LEFT, y0 + 50.0, 60, Weight::Bold, TEXT);
                if c.viewers > 0 {
                    g.circle(LEFT + 5.0, y0 + 144.0, 4.5, acc.acc2);
                    t.draw(g, &catalog::viewers(c.viewers), LEFT + 18.0, y0 + 130.0, 26, Weight::Bold, MUTED);
                }
            }
            Kind::Channel | Kind::Fav => {
                t.draw(g, if c.title.is_empty() { &c.id } else { &c.title }, LEFT, y0 + 50.0, 60, Weight::Bold, TEXT);
                let line = if c.live {
                    format!("Live now{}", if c.subtitle.is_empty() { String::new() } else { format!("  •  {}", c.subtitle) })
                } else if c.subtitle.is_empty() {
                    "Offline channel".into()
                } else {
                    c.subtitle.clone()
                };
                if c.live {
                    g.circle(LEFT + 5.0, y0 + 146.0, 4.5, LIVE);
                    t.draw(g, &line, LEFT + 18.0, y0 + 132.0, 26, Weight::Bold, MUTED);
                } else {
                    t.draw(g, &line, LEFT, y0 + 132.0, 26, Weight::Regular, MUTED);
                }
            }
            Kind::Video | Kind::Clip => {
                let tag = if c.kind == Kind::Clip { "CLIP" } else { "VIDEO" };
                let tw = t.measure(tag, 18, Weight::Bold) + 28.0;
                g.rrect(LEFT, y0, tw, 32.0, 16.0, alpha(acc.acc, 0.30));
                g.ring(LEFT, y0, tw, 32.0, 16.0, 1.0, alpha(acc.acc2, 0.65));
                t.draw(g, tag, LEFT + 14.0, y0 + 6.0, 18, Weight::Bold, TEXT);
                for (i, line) in t.wrap(&c.title, 44, Weight::Bold, 1300.0, 2).iter().enumerate() {
                    t.draw(g, line, LEFT, y0 + 50.0 + i as f32 * 56.0, 44, Weight::Bold, TEXT);
                }
                g.circle(LEFT + 5.0, y0 + 192.0, 4.5, acc.acc2);
                let line = format!("{}  •  {}  •  {} views  •  {}", c.login, catalog::clock(c.length), catalog::count(c.viewers), c.date);
                t.draw(g, &line, LEFT + 18.0, y0 + 178.0, 25, Weight::Regular, MUTED);
            }
        }
    }

    /// Rows with the focused one kept at `row_y` (bolli rows.ts), clipped below `clip_top`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_rows(&self, g: &mut Gfx, t: &mut Text, img: &mut Images, rows: &Rows, focus: bool, row_y: f32, clip_top: f32) {
        let acc = self.accent.cur;
        let which = if std::ptr::eq(rows, &self.home) {
            0
        } else if std::ptr::eq(rows, &self.following) {
            1
        } else if std::ptr::eq(rows, &self.results) {
            2
        } else if std::ptr::eq(rows, &self.fav_rows) {
            4
        } else if std::ptr::eq(rows, &self.hist_rows) {
            5
        } else {
            3
        };
        g.clip_push(0.0, clip_top, W, H - clip_top);
        for (ri, r) in rows.rows.iter().enumerate() {
            let y = row_y + ri as f32 * ROW_STEP - rows.scroll;
            if y < clip_top - 320.0 || y > H + 40.0 {
                continue;
            }
            let frow = focus && rows.row == ri;
            let title_col = if frow { TEXT } else { rgba(220, 220, 232, 190) };
            if r.title.starts_with(super::GRID_MARK) {
                // (a grid's row under its first: no title)
            } else if frow {
                g.rrect(LEFT, y - 48.0, 5.0, 26.0, 2.5, acc.acc2);
                t.draw(g, &r.title, LEFT + 16.0, y - 54.0, 30, Weight::Bold, title_col);
            } else {
                t.draw(g, &r.title, LEFT, y - 54.0, 30, Weight::Bold, title_col);
            }
            let col = rows.col[ri];
            let (w, h) = r.cards.first().map(Self::card_size).unwrap_or((STREAM_W, STREAM_H));
            let shift = rows.col_scroll.get(ri).copied().unwrap_or(0.0);
            for (ci, c) in r.cards.iter().enumerate() {
                let x = LEFT + ci as f32 * (w + GAP) - shift;
                if x > W + 40.0 || x + w < -40.0 {
                    continue;
                }
                if y >= clip_top {
                    self.hit(x, y, w, h + 80.0, Hit::Card(which, ri, ci));
                }
                if frow && ci == col {
                    continue;
                }
                self.draw_card(g, t, img, c, x, y, w, h, false);
            }
            if frow {
                if let Some(c) = r.cards.get(col) {
                    // (a favorite being moved stands lifted above the others)
                    let y = if which == 4 && self.moving_row() == Some(ri) { y - 14.0 } else { y };
                    let x = LEFT + col as f32 * (w + GAP) - shift;
                    if which == 4 && self.fav_pv.as_deref() == Some(c.id.as_str()) {
                        // Favorites Previews (bolli grid-preview.ts): the tile without its lift, cut clear over the
                        // picture moving under the page, its focus frame kept.
                        g.shadow(x, y + 12.0, w, h, 16.0, 28.0, rgba(0, 0, 0, 140));
                        g.punch(x, y, w, h);
                        g.ring(x - 4.0, y - 4.0, w + 8.0, h + 8.0, 20.0, 3.0, acc.acc2);
                        let title = t.fit(&c.title, 23, Weight::Bold, w);
                        t.draw(g, &title, x, y + h + 16.0, 23, Weight::Bold, acc.acc2);
                        let sub = t.fit(&format!("{}  •  {}", c.subtitle, c.date), 21, Weight::Regular, w);
                        t.draw(g, &sub, x, y + h + 49.0, 21, Weight::Regular, MUTED);
                    } else {
                        self.draw_card(g, t, img, c, x, y, w, h, true);
                    }
                }
            }
        }
        g.clip_pop();
    }

    pub(super) fn draw_home(&mut self, g: &mut Gfx, t: &mut Text, img: &mut Images) {
        self.draw_backdrop(g, img, false, 0.55);
        if let Some(c) = self.home.focused().cloned() {
            self.draw_hero_text(g, t, &c, 152.0);
        }
        if self.home.rows.is_empty() && self.failed_shown() {
            self.draw_failed(g, t, 520.0);
        } else if self.home.rows.is_empty() {
            let msg = if self.loading { "Loading…".to_string() } else { self.error.clone().unwrap_or_else(|| "Nothing to show".into()) };
            t.draw_centered(g, &msg, W / 2.0, 600.0, 32, Weight::Regular, MUTED);
        } else {
            self.draw_rows(g, t, img, &self.home, !self.in_menu, 558.0, 466.0);
        }
        self.draw_menu(g, t);
    }

    /// Following (bolli account/following.ts): Home's look over the followed rows.
    pub(super) fn draw_following(&mut self, g: &mut Gfx, t: &mut Text, img: &mut Images) {
        self.draw_backdrop(g, img, false, 0.55);
        if let Some(c) = self.following.focused().cloned() {
            self.draw_hero_text(g, t, &c, 152.0);
        }
        if self.following.rows.is_empty() {
            if self.failed_shown() {
                self.draw_failed(g, t, 520.0);
            } else if self.loading {
                t.draw_centered(g, "Loading…", W / 2.0, 600.0, 32, Weight::Regular, MUTED);
            } else {
                t.draw_centered(g, "Follow your favorites!", W / 2.0, 520.0, 44, Weight::Bold, TEXT);
                t.draw_centered(g, "They'll show up here for easy access!", W / 2.0, 590.0, 28, Weight::Regular, MUTED);
            }
        } else {
            self.draw_rows(g, t, img, &self.following, !self.in_menu, 558.0, 466.0);
        }
        self.draw_menu(g, t);
    }

    /// Bolli's Favorites tab: Home's look over its rows; with no favorites it says how to add one (focus stays on the
    /// menu).
    pub(super) fn draw_favorites(&mut self, g: &mut Gfx, t: &mut Text, img: &mut Images) {
        self.draw_backdrop(g, img, false, 0.55);
        if let Some(c) = self.fav_rows.focused().cloned() {
            self.draw_hero_text(g, t, &c, 152.0);
        }
        if self.fav_rows.rows.is_empty() {
            if !self.favs.is_empty() && !self.fav_answered {
                t.draw_centered(g, "Loading…", W / 2.0, 600.0, 32, Weight::Regular, MUTED);
            } else {
                t.draw_centered(g, "No favorites yet", W / 2.0, 520.0, 44, Weight::Bold, TEXT);
                t.draw_centered(g, "Hold OK on a channel, or use the star on its page.", W / 2.0, 590.0, 28, Weight::Regular, MUTED);
            }
        } else {
            self.draw_rows(g, t, img, &self.fav_rows, !self.in_menu, 558.0, 466.0);
        }
        self.draw_menu(g, t);
    }

    /// Watch History's own page (bolli history.ts).
    pub(super) fn draw_history(&mut self, g: &mut Gfx, t: &mut Text, img: &mut Images) {
        self.draw_backdrop(g, img, false, 0.55);
        if let Some(c) = self.hist_rows.focused().cloned() {
            self.draw_hero_text(g, t, &c, 152.0);
        }
        if self.hist_rows.rows.is_empty() {
            t.draw_centered(g, "Nothing watched yet", W / 2.0, 520.0, 44, Weight::Bold, TEXT);
            t.draw_centered(g, "Streams and past broadcasts you watch show here, newest first.", W / 2.0, 590.0, 28, Weight::Regular, MUTED);
        } else {
            self.draw_rows(g, t, img, &self.hist_rows, !self.in_menu, 558.0, 466.0);
        }
        self.draw_menu(g, t);
    }

    /// A favorite's round card (bolli tiles.ts FAVORITE_CHANNEL): its avatar, in a red ring with LIVE while live;
    /// under it its name and what it plays, or when it was last live.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_fav_card(&self, g: &mut Gfx, t: &mut Text, img: &mut Images, c: &Card, x: f32, y: f32, w: f32, focused: bool, (cx, cy, d): (f32, f32, f32)) {
        let acc = self.accent.cur;
        let r = d / 2.0;
        g.shadow(cx, cy + if focused { 14.0 } else { 8.0 }, d, d, r, if focused { 30.0 } else { 14.0 }, rgba(0, 0, 0, if focused { 150 } else { 80 }));
        if focused {
            g.shadow(cx, cy + 6.0, d, d, r, 26.0, alpha(acc.acc, 0.36));
        }
        let fade = img.fade(&c.image);
        match img.get(&c.image) {
            Some(tex) => g.image(tex, cx, cy, d, d, r, alpha(0xffff_ffff, fade)),
            None => g.circle(cx + r, cy + r, r, SURFACE_HI),
        }
        if c.live {
            g.ring_out(cx, cy, d, d, r, 4.0, LIVE);
            let lw = t.measure("LIVE", 17, Weight::Bold) + 24.0;
            g.rrect(cx + (d - lw) / 2.0, cy + d - 18.0, lw, 30.0, 8.0, LIVE);
            t.draw_centered(g, "LIVE", cx + d / 2.0, cy + d - 14.0, 17, Weight::Bold, TEXT);
        } else {
            g.ring(cx, cy, d, d, r, 1.5, rgba(255, 255, 255, 40));
        }
        if focused {
            let rim = col_mix(acc.acc2, 0xffff_ffff, 0.58);
            g.ring_out(cx - if c.live { 5.0 } else { 0.0 }, cy - if c.live { 5.0 } else { 0.0 }, d + if c.live { 10.0 } else { 0.0 }, d + if c.live { 10.0 } else { 0.0 }, r + if c.live { 5.0 } else { 0.0 }, 2.8, alpha(rim, 0.96));
        }
        let name = t.fit(if c.title.is_empty() { &c.id } else { &c.title }, 23, Weight::Bold, w);
        let nw = t.measure(&name, 23, Weight::Bold);
        t.draw(g, &name, x + (w - nw) / 2.0, y + w + 22.0, 23, Weight::Bold, if focused { acc.acc2 } else { TEXT });
        if !c.subtitle.is_empty() {
            let line = t.fit(&c.subtitle, 19, Weight::Regular, w);
            let lw = t.measure(&line, 19, Weight::Regular);
            t.draw(g, &line, x + (w - lw) / 2.0, y + w + 54.0, 19, Weight::Regular, MUTED);
        }
    }

    pub(super) fn draw_browse(&mut self, g: &mut Gfx, t: &mut Text, img: &mut Images) {
        // Browse shows a dense 8-column portrait poster wall: use a lush blurred ambient wash
        // from the focused category's cover art + breathing orbs rather than sharp stretched box art.
        let btex = self.glass_bg.tex_id();
        if btex != 0 {
            g.image_uv_id(btex, 0.0, 0.0, W, H, 0.0, alpha(0xffff_ffff, 0.62), [0.0, 1.0, 1.0, 0.0]);
            g.draw_vignette(false, BG);
        }
        self.orbs.draw(g, 0.88, &self.accent.cur);
        if self.browse.is_empty() {
            self.draw_menu(g, t);
            if self.failed_shown() {
                self.draw_failed(g, t, 480.0);
                return;
            }
            t.draw_centered(g, if self.loading { "Loading…" } else { "Nothing to show" }, W / 2.0, 500.0, 32, Weight::Regular, MUTED);
            return;
        }
        let step = 414.0;
        let start = (W - (BROWSE_PER as f32 * (BROWSE_W + BROWSE_GAP) - BROWSE_GAP)) / 2.0;
        g.clip_push(0.0, 128.0, W, H - 128.0);
        let pos = |i: usize| (start + (i % BROWSE_PER) as f32 * (BROWSE_W + BROWSE_GAP), 210.0 + (i / BROWSE_PER) as f32 * step);
        for (i, c) in self.browse.iter().enumerate() {
            let (x, y) = pos(i);
            let y = y - self.browse_scroll;
            if y > H || y + step < 0.0 || (!self.in_menu && i == self.browse_focus) {
                continue;
            }
            self.draw_card(g, t, img, c, x, y, BROWSE_W, BROWSE_H, false);
            t.draw(g, &catalog::viewers(c.viewers), x, y + BROWSE_H + 46.0, 20, Weight::Regular, MUTED);
            if y > 128.0 {
                self.hit(x, y, BROWSE_W, BROWSE_H + 70.0, Hit::Browse(i));
            }
        }
        if !self.in_menu {
            if let Some(c) = self.browse.get(self.browse_focus) {
                let (x, y) = pos(self.browse_focus);
                let y = y - self.browse_scroll;
                self.draw_card(g, t, img, c, x, y, BROWSE_W, BROWSE_H, true);
                t.draw(g, &catalog::viewers(c.viewers), x, y + BROWSE_H + 46.0, 20, Weight::Bold, TEXT);
                self.hit(x, y, BROWSE_W, BROWSE_H + 70.0, Hit::Browse(self.browse_focus));
            }
        }
        g.clip_pop();
        // Soft fade behind floating Liquid Glass bar (never a hard flat rectangle).
        g.grad_v(0.0, 0.0, W, 150.0, alpha(BG, 0.82), alpha(BG, 0.0));
        self.draw_menu(g, t);
    }

    pub(super) fn draw_category(&mut self, g: &mut Gfx, t: &mut Text, img: &mut Images) {
        let acc = self.accent.cur;
        let btex = self.glass_bg.tex_id();
        self.draw_backdrop(g, img, true, 0.65);

        // Floating glass Back pill + Category heading.
        glass::lglass_liquid(g, btex, 56.0, 34.0, 152.0, 52.0, 26.0, 0.92, 0.14, 1, self.time_s, &acc);
        t.draw_centered(g, "‹  Back", 56.0 + 76.0, 46.0, 24, Weight::Bold, TEXT);

        t.draw(g, &self.cat_name, LEFT, 108.0, 52, Weight::Bold, TEXT);
        g.circle(LEFT + 5.0, 186.0, 4.5, acc.acc2);
        t.draw(g, "Live channels", LEFT + 18.0, 172.0, 25, Weight::Bold, MUTED);

        if self.cat_cards.is_empty() && self.failed_shown() {
            self.draw_failed(g, t, 500.0);
            return;
        }
        if self.cat_cards.is_empty() {
            t.draw_centered(g, if self.loading { "Loading…" } else { "No live channels" }, W / 2.0, 540.0, 32, Weight::Regular, MUTED);
            return;
        }
        g.clip_push(0.0, 212.0, W, H - 212.0);
        let row_h = STREAM_H + 114.0;
        let pos = |i: usize| (LEFT + (i % CAT_PER) as f32 * (STREAM_W + GAP), 248.0 + (i / CAT_PER) as f32 * row_h);
        for (i, c) in self.cat_cards.iter().enumerate() {
            let (x, y) = pos(i);
            let y = y - self.cat_scroll;
            if y > H || y + row_h < 0.0 {
                continue;
            }
            if y > 212.0 {
                self.hit(x, y, STREAM_W, STREAM_H + 80.0, Hit::Cat(i));
            }
            if i == self.cat_focus {
                continue;
            }
            self.draw_card(g, t, img, c, x, y, STREAM_W, STREAM_H, false);
        }
        if let Some(c) = self.cat_cards.get(self.cat_focus) {
            let (x, y) = pos(self.cat_focus);
            self.draw_card(g, t, img, c, x, y - self.cat_scroll, STREAM_W, STREAM_H, true);
        }
        g.clip_pop();
    }

    /// The channel page's preview box (bolli preview.ts): its picture until the video moves, then cut clear over it;
    /// LIVE in its corner for a live stream.
    fn draw_preview_box(&self, g: &mut Gfx, t: &mut Text, img: &mut Images, (px, py, pw, ph): (f32, f32, f32, f32), moving: bool) {
        let Some(c) = &self.channel else { return };
        g.shadow(px, py + 12.0, pw, ph, 18.0, 28.0, rgba(0, 0, 0, 140));
        if moving {
            g.punch(px, py, pw, ph);
        } else {
            let thumb = c.live.as_ref().map(|s| catalog::stream_card(s).image).or_else(|| self.ch_latest.as_ref().map(|v| v.image.clone())).unwrap_or_default();
            match img.get(&thumb) {
                Some(tex) => g.image(tex, px, py, pw, ph, 18.0, 0xffffffff),
                None => g.rrect(px, py, pw, ph, 18.0, rgba(255, 255, 255, 16)),
            }
        }
        g.ring(px, py, pw, ph, 18.0, 1.5, rgba(255, 255, 255, 45));
        if let Some(s) = &c.live {
            let lw = t.measure("LIVE", 20, Weight::Bold) + 24.0;
            g.rrect(px + 14.0, py + 14.0, lw, 32.0, 6.0, LIVE);
            t.draw(g, "LIVE", px + 26.0, py + 18.0, 20, Weight::Bold, TEXT);
            let v = catalog::viewers(s.viewers);
            let vw = t.measure(&v, 20, Weight::Bold) + 24.0;
            g.rrect(px + 14.0, py + ph - 46.0, vw, 32.0, 6.0, rgba(0, 0, 0, 170));
            t.draw(g, &v, px + 26.0, py + ph - 42.0, 20, Weight::Bold, TEXT);
        }
    }

    pub(super) fn draw_channel(&self, g: &mut Gfx, t: &mut Text, img: &mut Images, moving: bool) {
        let acc = self.accent.cur;
        let btex = self.glass_bg.tex_id();
        self.draw_backdrop(g, img, true, 0.80);
        // Focus in the rows: the header gives way to them (bolli channel.ts), the rows move up.
        let up = ((900.0 - self.ch_rows_y) / 540.0).clamp(0.0, 1.0);
        let raised = self.preview_rect().filter(|_| self.ch_in_rows);
        if up > 0.5 {
            if let Some(c) = &self.channel {
                glass::lglass_liquid(g, btex, 56.0, 34.0, 174.0, 52.0, 26.0, 0.92, 0.14, 1, self.time_s, &acc);
                t.draw_centered(g, "‹  Go Back", 56.0 + 87.0, 46.0, 24, Weight::Bold, TEXT);
                if let Some(tex) = img.get(&c.avatar) {
                    g.image(tex, LEFT, 120.0, 88.0, 88.0, 44.0, 0xffffffff);
                }
                t.draw(g, &c.display_name, LEFT + 112.0, 128.0, 44, Weight::Bold, TEXT);
                if let Some(f) = self.ch_rows.focused() {
                    let room = if raised.is_some() { super::preview::PV_RAISED.0 - 32.0 - LEFT - 112.0 } else { 1500.0 };
                    let line = t.fit(&f.title, 26, Weight::Regular, room);
                    t.draw(g, &line, LEFT + 112.0, 184.0, 26, Weight::Regular, MUTED);
                }
            }
            // Keep Preview: the rows go under the raised box (cut at its end), the box clear over its video.
            if let Some(b) = raised {
                self.draw_rows(g, t, img, &self.ch_rows, true, self.ch_rows_y, b.1 + b.3 + 24.0);
                self.draw_preview_box(g, t, img, b, moving);
            } else {
                self.draw_rows(g, t, img, &self.ch_rows, true, self.ch_rows_y, 230.0);
            }
            return;
        }

        glass::lglass_liquid(g, btex, 56.0, 34.0, 174.0, 52.0, 26.0, 0.92, 0.14, 1, self.time_s, &acc);
        t.draw_centered(g, "‹  Go Back", 56.0 + 87.0, 46.0, 24, Weight::Bold, TEXT);

        let Some(c) = &self.channel else {
            if self.failed_shown() {
                self.draw_failed(g, t, 460.0);
                return;
            }
            t.draw_centered(g, "Loading…", W / 2.0, 500.0, 32, Weight::Regular, MUTED);
            return;
        };

        // Main frosted glass channel panel.
        glass::lglass_liquid(g, btex, 72.0, 136.0, W - 144.0, 560.0, 28.0, 0.92, 0.42, 0, self.time_s, &acc);

        let (ax, ay, d) = (128.0, 196.0, 180.0);
        g.shadow(ax, ay + 12.0, d, d, d / 2.0, 24.0, rgba(0, 0, 0, 130));
        match img.get(&c.avatar) {
            Some(tex) => g.image(tex, ax, ay, d, d, d / 2.0, 0xffffffff),
            None => g.circle(ax + d / 2.0, ay + d / 2.0, d / 2.0, SURFACE_HI),
        }
        g.ring_out(ax, ay, d, d, d / 2.0, 3.0, alpha(acc.acc2, 0.85));

        let x = ax + d + 48.0;
        let (status, is_live) = if c.live.is_some() { ("LIVE NOW", true) } else { ("OFFLINE", false) };
        let sw = t.measure(status, 20, Weight::Bold) + if is_live { 44.0 } else { 30.0 };
        g.rrect(x, ay, sw, 34.0, 17.0, if is_live { rgba(22, 16, 26, 200) } else { rgba(255, 255, 255, 22) });
        g.ring(x, ay, sw, 34.0, 17.0, 1.0, rgba(255, 255, 255, 50));
        if is_live {
            let pulse = 0.5 + 0.5 * sin_f32(self.time_s * 3.0);
            g.circle(x + 17.0, ay + 17.0, 6.5 + 2.0 * pulse, alpha(LIVE, 0.35 * (1.0 - pulse)));
            g.circle(x + 17.0, ay + 17.0, 4.5, LIVE);
            t.draw(g, status, x + 30.0, ay + 6.0, 20, Weight::Bold, TEXT);
        } else {
            t.draw(g, status, x + 15.0, ay + 6.0, 20, Weight::Bold, MUTED);
        }

        t.draw(g, &c.display_name, x, ay + 48.0, 56, Weight::Bold, TEXT);
        let fol = format!("{} followers", catalog::viewers(c.followers).trim_end_matches(" viewers").trim_end_matches(" viewer"));
        g.circle(x + 5.0, ay + 136.0, 4.5, acc.acc2);
        t.draw(g, &fol, x + 18.0, ay + 122.0, 26, Weight::Regular, MUTED);

        if !c.description.is_empty() {
            t.draw(g, &format!("About {}:", c.display_name), ax, ay + 268.0, 26, Weight::Bold, TEXT);
            for (i, line) in t.wrap(&c.description, 24, Weight::Regular, 980.0, 4).iter().enumerate() {
                t.draw(g, line, ax, ay + 308.0 + i as f32 * 34.0, 24, Weight::Regular, MUTED);
            }
        }

        let (px, py, pw, ph) = super::preview::PV_BOX;
        self.draw_preview_box(g, t, img, (px, py, pw, ph), moving);

        // The buttons: Follow (signed in) and Watch, the focused one lit.
        let btns = self.ch_buttons();
        let fi = self.ch_btn.min(btns.len() - 1);
        let fav_label = if self.favs.contains(&c.id) { "★  Favorited" } else { "☆  Favorite" };
        let follow_label = if c.followed == Some(true) { "Unfollow" } else { "Follow" };
        let fav_x = if btns.contains(&ChBtn::Follow) { x + t.measure(follow_label, 27, Weight::Bold) + 72.0 + 20.0 } else { x };
        for (i, b) in btns.iter().enumerate() {
            let (label, bx, by) = match b {
                ChBtn::Follow => (follow_label, x, ay + 176.0),
                ChBtn::Favorite => (fav_label, fav_x, ay + 176.0),
                ChBtn::Watch => (if c.live.is_some() { "Watch Live" } else { "Watch Latest Video" }, px, py + ph + 28.0),
            };
            let w = t.measure(label, 27, Weight::Bold) + 72.0;
            self.hit(bx, by, w, 66.0, Hit::ChBtn(i));
            let focused = i == fi;
            if focused {
                glass::lglass_accent(g, bx, by, w, 66.0, 33.0, 1.0, &acc);
            } else {
                glass::lglass_liquid(g, btex, bx, by, w, 66.0, 33.0, 0.9, 0.25, i as i32 + 1, self.time_s, &acc);
            }
            t.draw_centered(g, label, bx + w / 2.0, by + 17.0, 27, Weight::Bold, if focused { acc.fg } else { TEXT });
        }

        if let Some(s) = &c.live {
            let title = t.fit(&s.title, 28, Weight::Bold, 1600.0);
            t.draw(g, &title, 128.0, 748.0, 28, Weight::Bold, TEXT);
            g.circle(133.0, 808.0, 4.5, acc.acc2);
            t.draw(g, &format!("{}  •  {}", s.game, catalog::viewers(s.viewers)), 146.0, 794.0, 25, Weight::Regular, MUTED);
        }
        if !self.ch_rows.rows.is_empty() {
            self.draw_rows(g, t, img, &self.ch_rows, false, self.ch_rows_y, 820.0);
        }
    }

    pub(super) fn draw_signin(&self, g: &mut Gfx, t: &mut Text) {
        let acc = self.accent.cur;
        let btex = self.glass_bg.tex_id();
        self.orbs.draw(g, 1.05, &acc);

        glass::lglass_liquid(g, btex, 56.0, 34.0, 152.0, 52.0, 26.0, 0.92, 0.14, 1, self.time_s, &acc);
        t.draw_centered(g, "‹  Back", 56.0 + 76.0, 46.0, 24, Weight::Bold, TEXT);

        // Left frosted glass welcome + code card.
        glass::lglass_liquid(g, btex, 96.0, 160.0, 920.0, 760.0, 32.0, 0.96, 0.42, 0, self.time_s, &acc);
        t.draw(g, "Join the Twitch community!", 156.0, 224.0, 50, Weight::Bold, TEXT);
        t.draw(g, "Scan the QR code with your phone, or enter the code below:", 156.0, 304.0, 26, Weight::Regular, MUTED);

        match &self.sign_code {
            Some((code, uri, qr)) => {
                t.draw(g, &format!("Go to {uri}"), 156.0, 460.0, 28, Weight::Bold, acc.acc2);
                glass::lglass_shell(g, 156.0, 520.0, 780.0, 160.0, 24.0, rgba(14, 12, 22, 170), 1.0, &acc, 0.25);
                t.draw_centered(g, code, 156.0 + 390.0, 548.0, 92, Weight::Bold, TEXT);

                // Floating crisp white QR card on the right.
                let n = qr.size();
                let m = (520.0 / n as f32).floor();
                let side = m * n as f32;
                let (qx, qy) = (1450.0 - side / 2.0, H / 2.0 - side / 2.0);
                g.shadow(qx - 38.0, qy - 24.0, side + 76.0, side + 76.0, 30.0, 42.0, rgba(0, 0, 0, 150));
                g.rrect(qx - 38.0, qy - 38.0, side + 76.0, side + 76.0, 30.0, 0xffffffff);
                g.ring_out(qx - 38.0, qy - 38.0, side + 76.0, side + 76.0, 30.0, 2.5, alpha(acc.acc2, 0.7));
                for y in 0..n {
                    for x in 0..n {
                        if qr.get_module(x, y) {
                            g.rect((qx + x as f32 * m).round(), (qy + y as f32 * m).round(), m, m, BG);
                        }
                    }
                }
            }
            None => {
                let msg = self.sign_error.clone().map(|e| format!("Could not get a code: {e}")).unwrap_or_else(|| "Requesting code…".into());
                let msg = t.fit(&msg, 28, Weight::Regular, 800.0);
                t.draw(g, &msg, 156.0, 560.0, 28, Weight::Regular, MUTED);
            }
        }
    }

    pub(super) fn draw_profile(&mut self, g: &mut Gfx, t: &mut Text) {
        let acc = self.accent.cur;
        let btex = self.glass_bg.tex_id();
        self.orbs.draw(g, 0.95, &acc);

        t.draw(g, "Your Profile", LEFT, 176.0, 52, Weight::Bold, TEXT);
        if let Some(a) = &self.account {
            g.circle(LEFT + 6.0, 266.0, 5.0, acc.acc2);
            t.draw(g, &format!("Signed in as {a}"), LEFT + 22.0, 250.0, 28, Weight::Regular, MUTED);
        }
        for (i, label) in ["Sign Out", "Go back"].iter().enumerate() {
            let y = 340.0 + i as f32 * 124.0;
            self.hit(LEFT, y, 760.0, 96.0, Hit::Profile(i));
            let focused = !self.in_menu && self.prof_focus == i;
            if focused {
                glass::lglass_accent(g, LEFT, y, 760.0, 96.0, 26.0, 0.96, &acc);
            } else {
                glass::lglass_liquid(g, btex, LEFT, y, 760.0, 96.0, 26.0, 0.90, 0.30, i as i32 + 1, self.time_s, &acc);
            }
            t.draw(g, label, LEFT + 40.0, y + 30.0, 30, Weight::Bold, if focused { acc.fg } else { TEXT });
        }
        self.draw_menu(g, t);
    }
}
