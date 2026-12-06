//! Drawing the player: its overlay, buttons and menus, the track, the options and QR pages, the prompts.

use super::*;

impl App {
    pub(super) fn draw_player(&mut self, g: &mut Gfx, t: &mut Text, img: &mut Images, player: &Player) {
        if self.playing.is_none() {
            return;
        }
        let acc = self.accent.cur;
        let chat = self.chat.is_some();
        // The picture's place as the live chat settings leave it (beside the chat, or the screen), black around it.
        let v = self.video_rect();
        let (vx, vy, vw, vh) = (v.x, v.y, v.w, v.h);
        if chat {
            g.rect(0.0, 0.0, W, vy, rgba(0, 0, 0, 255));
            g.rect(0.0, vy + vh, W, H - vy - vh, rgba(0, 0, 0, 255));
            g.rect(0.0, vy, vx, vh, rgba(0, 0, 0, 255));
            g.rect(vx + vw, vy, W - vx - vw, vh, rgba(0, 0, 0, 255));
        }
        if player.phase == Phase::Loading {
            let cover = self.playing.as_ref().map(|c| c.image.as_str()).unwrap_or("");
            if let Some(tex) = img.get(cover) {
                g.image(tex, vx, vy, vw, vh, 0.0, 0xff707070);
            } else {
                g.rect(vx, vy, vw, vh, BG);
            }
            glass::lglass_shell(g, vx + vw / 2.0 - 150.0, vy + vh / 2.0 - 40.0, 300.0, 80.0, 40.0, rgba(16, 15, 24, 200), 1.0, &acc, 0.2);
            t.draw_centered(g, "Loading…", vx + vw / 2.0, vy + vh / 2.0 - 18.0, 32, Weight::Bold, TEXT);
        }
        // The chat over everything of the picture (beside it, or over it as Settings says).
        let mut look = self.chat_look();
        if look.over && Instant::now() < self.overlay_until {
            look.layout.place = crate::chatlayout::lifted(look.layout.place);
        }
        if let Some(ch) = self.chat.as_mut() {
            ch.draw(g, t, img, &look);
        }
        let vr = vx + vw;
        if Instant::now() < self.overlay_until {
            let Some(c) = self.playing.clone() else { return };
            g.grad_v(0.0, H - 340.0, vr, 340.0, rgba(0, 0, 0, 0), rgba(8, 8, 14, 225));
            g.grad_v(0.0, 0.0, vr, 150.0, rgba(8, 8, 14, 175), rgba(0, 0, 0, 0));

            // Frosted glass "Go Back" pill & live Clock pill.
            if self.pl_focus == PlFocus::Back {
                glass::lglass_accent(g, 56.0, 38.0, 174.0, 54.0, 27.0, 1.0, &acc);
                t.draw_centered(g, "‹  Go Back", 56.0 + 87.0, 51.0, 24, Weight::Bold, acc.fg);
            } else {
                glass::lglass_shell(g, 56.0, 38.0, 174.0, 54.0, 27.0, rgba(18, 17, 28, 175), 1.0, &acc, 0.15);
                t.draw_centered(g, "‹  Go Back", 56.0 + 87.0, 51.0, 24, Weight::Bold, TEXT);
            }

            let clock = local_clock();
            let cw = t.measure(&clock, 26, Weight::Bold) + 44.0;
            glass::lglass_shell(g, vr - 56.0 - cw, 38.0, cw, 54.0, 27.0, rgba(18, 17, 28, 175), 1.0, &acc, 0.3);
            t.draw_centered(g, &clock, vr - 56.0 - cw / 2.0, 50.0, 26, Weight::Bold, TEXT);

            if c.kind == Kind::Video || c.kind == Kind::Clip {
                let left = self.draw_ov_buttons(g, t, player, vr, H - 254.0, self.pl_focus == PlFocus::Btn);
                self.draw_pl_avatar(g, t, img, LEFT, H - 262.0, 104.0, false);
                self.draw_track(g, t, &c, player, vr, left - LEFT - 32.0 - 128.0);
                self.draw_ov_menus(g, t, player, vr, H - 274.0);
                if self.pl_focus == PlFocus::Avatar {
                    self.draw_pl_bubble(g, t, LEFT, H - 262.0 - 110.0);
                }
                return;
            }
            // bolli player.ts: as a past broadcast's, the channel's avatar (LIVE under it) with its name, title and
            // "game | uptime | viewers", the buttons beside, and the track (its uptime, the knob at live) under them.
            let y = H - 250.0;
            // (beside the chat, five buttons leave the title no room: they go up over the avatar)
            let up_row = vr - 56.0 - self.ov_buttons_w(t, player) - LEFT - 128.0 - 32.0 < 640.0;
            let btn_y = if up_row { H - 350.0 } else { H - 254.0 };
            let left = if self.compose.is_none() { self.draw_ov_buttons(g, t, player, vr, btn_y, self.pl_focus == PlFocus::Btn) } else { vr - 56.0 };
            let left = if up_row { vr - 56.0 } else { left };
            self.draw_pl_avatar(g, t, img, LEFT, H - 262.0, 104.0, true);
            let tx = LEFT + 128.0;
            let text_w = (left - LEFT - 32.0 - 128.0).min(1500.0);
            let name = self.pl_channel.as_ref().map(|p| p.display_name.clone()).unwrap_or_else(|| c.id.clone());
            t.draw(g, &name, tx, y - 6.0, 42, Weight::Bold, TEXT);
            let title = t.fit(&c.title, 28, Weight::Regular, text_w);
            t.draw(g, &title, tx, y + 50.0, 28, Weight::Regular, TEXT);
            let up = self.uptime();
            let mut parts = vec![c.subtitle.clone()];
            if let Some(u) = up {
                parts.push(catalog::clock(u as u64));
            }
            if c.viewers > 0 {
                parts.push(catalog::viewers(c.viewers));
            }
            let line = t.fit(&parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("  •  "), 24, Weight::Regular, text_w);
            t.draw(g, &line, tx, y + 94.0, 24, Weight::Regular, MUTED);
            let (bx, by, bw) = (LEFT, H - 96.0, vr - 2.0 * LEFT - 150.0);
            g.rrect(bx, by, bw, 8.0, 4.0, rgba(255, 255, 255, 70));
            g.rrect(bx, by, bw, 8.0, 4.0, acc.acc2);
            let knob = self.pl_focus == PlFocus::Knob;
            if knob {
                g.circle(bx + bw, by + 4.0, 21.0, alpha(acc.acc2, 0.55));
            }
            g.circle(bx + bw, by + 4.0, if knob { 15.0 } else { 11.0 }, 0xffffffff);
            if let Some(u) = up {
                let el = catalog::clock(u as u64);
                t.draw_centered(g, &el, bx + bw, by + 22.0, 22, Weight::Bold, TEXT);
                t.draw(g, &el, bx + bw + 28.0, by - 12.0, 24, Weight::Bold, TEXT);
            }
            // The viewer's channel points (signed in).
            if let Some(b) = self.watch.as_ref().and_then(|w| w.balance) {
                let label = format!("{} points", catalog::count(b));
                let pw = t.measure(&label, 22, Weight::Bold) + 48.0;
                let (px, py) = (LEFT, H - 120.0 - 70.0 - 260.0);
                g.rrect(px, py, pw, 40.0, 20.0, rgba(20, 18, 28, 200));
                g.circle(px + 20.0, py + 20.0, 6.0, acc.acc2);
                t.draw(g, &label, px + 34.0, py + 8.0, 22, Weight::Bold, TEXT);
            }
            if self.pl_focus == PlFocus::Avatar {
                self.draw_pl_bubble(g, t, LEFT, if up_row { btn_y - 110.0 } else { H - 262.0 - 110.0 });
            }
            if let Some((text, kb)) = &self.compose {
                self.draw_compose(g, t, text, *kb, vr);
            }
            self.draw_ov_menus(g, t, player, vr, btn_y - 20.0);
        }
        // The offer to skip a muted stretch (overlay hidden: OK takes it), bottom right of the picture.
        if self.skip_muted_to().is_some() && self.compose.is_none() {
            let label = "Skip Muted Part";
            let hint = "OK";
            let lw = t.measure(label, 26, Weight::Bold);
            let hw = t.measure(hint, 20, Weight::Bold) + 24.0;
            let (bw, bh) = (lw + hw + 64.0, 62.0);
            let (bx, by) = (vr - 56.0 - bw, vy + vh - 56.0 - bh);
            glass::lglass_accent(g, bx, by, bw, bh, bh / 2.0, 0.96, &acc);
            t.draw(g, label, bx + 28.0, by + 15.0, 26, Weight::Bold, acc.fg);
            let hx = bx + 28.0 + lw + 16.0;
            g.rrect(hx, by + 16.0, hw, 30.0, 8.0, rgba(0, 0, 0, 70));
            t.draw_centered(g, hint, hx + hw / 2.0, by + 19.0, 20, Weight::Bold, acc.fg);
            self.hit(bx, by, bw, bh, Hit::SkipMuted);
        }
        if player.in_break() {
            glass::lglass_accent(g, vr - 250.0, H - 94.0, 194.0, 46.0, 23.0, 0.92, &acc);
            t.draw_centered(g, "Ad-free", vr - 250.0 + 97.0, H - 83.0, 22, Weight::Bold, acc.fg);
        }
    }

    /// The channel's round picture on the player, lit while focused (LIVE under it on a live stream).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_pl_avatar(&self, g: &mut Gfx, t: &mut Text, img: &mut Images, x: f32, y: f32, d: f32, live: bool) {
        let acc = self.accent.cur;
        let r = d / 2.0;
        self.hit(x, y, d, d, Hit::PlAvatar);
        let url = self.pl_channel.as_ref().map(|c| c.avatar.clone()).unwrap_or_default();
        let fade = img.fade(&url);
        match img.get(&url) {
            Some(tex) => g.image(tex, x, y, d, d, r, alpha(0xffff_ffff, fade)),
            None => g.circle(x + r, y + r, r, SURFACE_HI),
        }
        if self.pl_focus == PlFocus::Avatar {
            g.ring_out(x, y, d, d, r, 4.0, col_mix(acc.acc2, 0xffff_ffff, 0.58));
        } else {
            g.ring(x, y, d, d, r, 1.5, rgba(255, 255, 255, 60));
        }
        if live {
            let lw = t.measure("LIVE", 17, Weight::Bold) + 24.0;
            g.rrect(x + (d - lw) / 2.0, y + d - 16.0, lw, 30.0, 8.0, LIVE);
            t.draw_centered(g, "LIVE", x + d / 2.0, y + d - 12.0, 17, Weight::Bold, TEXT);
        }
    }

    /// bolli player.ts: a white bubble over the avatar while it has focus, "Go to <name>'s profile...".
    pub(super) fn draw_pl_bubble(&self, g: &mut Gfx, t: &mut Text, x: f32, y: f32) {
        let name = self.pl_channel.as_ref().map(|c| c.display_name.clone()).unwrap_or_else(|| self.play_login());
        let text = format!("Go to {name}'s profile...");
        let w = t.measure(&name, 26, Weight::Bold).max(t.measure(&text, 22, Weight::Regular)) + 48.0;
        g.shadow(x, y + 6.0, w, 92.0, 18.0, 20.0, rgba(0, 0, 0, 120));
        g.rrect(x, y, w, 92.0, 18.0, 0xffffffff);
        t.draw(g, &name, x + 24.0, y + 12.0, 26, Weight::Bold, rgba(14, 14, 20, 255));
        t.draw(g, &text, x + 24.0, y + 50.0, 22, Weight::Regular, rgba(60, 60, 72, 255));
    }

    /// The player's options page (bolli options.ts): Go Back alone over full-width rows.
    pub(super) fn draw_options(&mut self, g: &mut Gfx, t: &mut Text) {
        let acc = self.accent.cur;
        let btex = self.glass_bg.tex_id();
        self.orbs.draw(g, 0.95, &acc);
        if self.opt_focus.is_none() {
            glass::lglass_accent(g, 56.0, 38.0, 174.0, 54.0, 27.0, 1.0, &acc);
            t.draw_centered(g, "‹  Go Back", 56.0 + 87.0, 51.0, 24, Weight::Bold, acc.fg);
        } else {
            glass::lglass_shell(g, 56.0, 38.0, 174.0, 54.0, 27.0, rgba(18, 17, 28, 175), 1.0, &acc, 0.15);
            t.draw_centered(g, "‹  Go Back", 56.0 + 87.0, 51.0, 24, Weight::Bold, TEXT);
        }
        self.hit(56.0, 38.0, 174.0, 54.0, Hit::Back);
        let (rh, top, w) = (120.0, 180.0, W - 2.0 * LEFT);
        for (i, o) in self.opt_rows().iter().enumerate() {
            let y = top + i as f32 * rh;
            let (title, line) = Self::opt_text(*o);
            let focused = self.opt_focus == Some(i);
            self.hit(LEFT, y, w, rh - 16.0, Hit::Setting(i));
            if focused {
                glass::lglass_accent(g, LEFT, y, w, rh - 16.0, 22.0, 0.96, &acc);
            } else {
                glass::lglass_liquid(g, btex, LEFT, y, w, rh - 16.0, 22.0, 0.9, 0.25, (i % 4) as i32, self.time_s, &acc);
            }
            let fg = if focused { acc.fg } else { TEXT };
            t.draw(g, title, LEFT + 36.0, y + 16.0, 30, Weight::Bold, fg);
            t.draw(g, line, LEFT + 36.0, y + 60.0, 23, Weight::Regular, if focused { fg } else { MUTED });
            t.draw(g, "›", LEFT + w - 56.0, y + 22.0, 40, Weight::Bold, fg);
        }
    }

    /// Twitch's QR pages (bolli qr.ts): a title, its line and the address, the code at the right.
    pub(super) fn draw_qr_page(&mut self, g: &mut Gfx, t: &mut Text) {
        let acc = self.accent.cur;
        self.orbs.draw(g, 0.95, &acc);
        glass::lglass_accent(g, 56.0, 38.0, 174.0, 54.0, 27.0, 1.0, &acc);
        t.draw_centered(g, "‹  Go Back", 56.0 + 87.0, 51.0, 24, Weight::Bold, acc.fg);
        let Some((title, text, url, qr)) = &self.qr_page else { return };
        t.draw(g, title, 156.0, 300.0, 56, Weight::Bold, TEXT);
        for (i, line) in t.wrap(text, 28, Weight::Regular, 900.0, 3).iter().enumerate() {
            t.draw(g, line, 156.0, 390.0 + i as f32 * 40.0, 28, Weight::Regular, MUTED);
        }
        t.draw(g, url, 156.0, 540.0, 28, Weight::Bold, acc.acc2);
        let n = qr.size();
        let m = (440.0 / n as f32).floor();
        let side = m * n as f32;
        let (qx, qy) = (1450.0 - side / 2.0, H / 2.0 - side / 2.0);
        g.rrect(qx - 34.0, qy - 34.0, side + 68.0, side + 68.0, 28.0, 0xffffffff);
        for y in 0..n {
            for x in 0..n {
                if qr.get_module(x, y) {
                    g.rect((qx + x as f32 * m).round(), (qy + y as f32 * m).round(), m, m, BG);
                }
            }
        }
    }

    /// bolli not-interested.ts: "Are you sure?" with Go Back and Yes, I'm sure.
    pub(super) fn draw_not_interested(&mut self, g: &mut Gfx, t: &mut Text) {
        let acc = self.accent.cur;
        self.orbs.draw(g, 0.95, &acc);
        let name = self.pl_channel.as_ref().map(|c| c.display_name.clone()).unwrap_or_default();
        t.draw_centered(g, "Are you sure?", W / 2.0, 400.0, 52, Weight::Bold, TEXT);
        t.draw_centered(g, &format!("We will no longer recommend content by {name} to you."), W / 2.0, 480.0, 28, Weight::Regular, MUTED);
        for (i, label) in ["Go Back", "Yes, I'm sure"].iter().enumerate() {
            let w = 300.0;
            let x = W / 2.0 - w - 12.0 + i as f32 * (w + 24.0);
            let y = 580.0;
            if i == self.ni_focus {
                glass::lglass_accent(g, x, y, w, 64.0, 32.0, 1.0, &acc);
                t.draw_centered(g, label, x + w / 2.0, y + 18.0, 26, Weight::Bold, acc.fg);
            } else {
                glass::lglass_shell(g, x, y, w, 64.0, 32.0, rgba(18, 17, 28, 190), 1.0, &acc, 0.2);
                t.draw_centered(g, label, x + w / 2.0, y + 18.0, 26, Weight::Bold, TEXT);
            }
        }
    }

    /// The overlay's buttons, right-aligned at `y`, the focused one lit when `lit`; returns the row's left edge.
    fn ov_label(&self, b: OvBtn, playing_q: &str) -> String {
        match b {
            OvBtn::Full => "Watch Full Video".to_string(),
            OvBtn::Options => "Options".to_string(),
            OvBtn::Follow => if self.pl_follow.as_ref().is_some_and(|f| f.1) { "Unfollow".to_string() } else { "Follow".to_string() },
            OvBtn::Quality => format!("Quality: {}", if self.qpick.is_none() { "Auto" } else { playing_q }),
            OvBtn::Chat => (if self.chat.is_some() { "Hide Chat" } else { "Show Chat" }).to_string(),
            OvBtn::Say => "Chat".to_string(),
        }
    }

    /// How wide the overlay's buttons are together.
    fn ov_buttons_w(&self, t: &mut Text, player: &Player) -> f32 {
        let (_, playing_q) = self.quality_list(player);
        self.ov_buttons().iter().map(|b| t.measure(&self.ov_label(*b, &playing_q), 24, Weight::Bold) + 56.0 + 16.0).sum()
    }

    pub(super) fn draw_ov_buttons(&self, g: &mut Gfx, t: &mut Text, player: &Player, vr: f32, y: f32, lit: bool) -> f32 {
        let acc = self.accent.cur;
        let (_, playing_q) = self.quality_list(player);
        let btns = self.ov_buttons();
        let mut bx = vr - 56.0;
        for (i, b) in btns.iter().enumerate().rev() {
            let label = self.ov_label(*b, &playing_q);
            let bw = t.measure(&label, 24, Weight::Bold) + 56.0;
            bx -= bw;
            self.hit(bx, y, bw, 58.0, Hit::Ov(i));
            if lit && *b == self.ov_btn && self.qmenu.is_none() && self.unf_box.is_none() {
                glass::lglass_accent(g, bx, y, bw, 58.0, 29.0, 1.0, &acc);
                t.draw_centered(g, &label, bx + bw / 2.0, y + 15.0, 24, Weight::Bold, acc.fg);
            } else {
                glass::lglass_shell(g, bx, y, bw, 58.0, 29.0, rgba(18, 17, 28, 190), 1.0, &acc, 0.2);
                t.draw_centered(g, &label, bx + bw / 2.0, y + 15.0, 24, Weight::Bold, TEXT);
            }
            if *b == OvBtn::Quality {
                self.q_x.set(bx);
            }
            bx -= 16.0;
        }
        bx
    }

    /// The quality menu over its button (Auto, naming what plays, and each quality, best first, a dot on the choice)
    /// and the Unfollow box (bolli follow.ts), over the overlay; `bottom`: where the menu ends.
    pub(super) fn draw_ov_menus(&self, g: &mut Gfx, t: &mut Text, player: &Player, vr: f32, bottom: f32) {
        let acc = self.accent.cur;
        if let Some(f) = self.qmenu {
            let (qs, playing_q) = self.quality_list(player);
            let mut items = vec![if playing_q == "Auto" { "Auto".to_string() } else { format!("Auto ({playing_q})") }];
            if self.qpick.is_some() || self.playing.as_ref().is_some_and(|c| c.kind != Kind::Stream) {
                items[0] = "Auto".into();
            }
            items.extend(qs.iter().map(|q| q.0.clone()));
            let (mw, rh) = (340.0, 58.0);
            let mh = items.len() as f32 * rh + 16.0;
            let (mx, my) = (self.q_x.get().min(vr - 56.0 - mw), bottom - mh);
            g.rrect(mx, my, mw, mh, 18.0, rgba(24, 24, 27, 240));
            g.ring(mx, my, mw, mh, 18.0, 1.0, rgba(255, 255, 255, 40));
            for (i, it) in items.iter().enumerate() {
                let y = my + 8.0 + i as f32 * rh;
                self.hit(mx, y, mw, rh, Hit::Quality(i));
                if i == f {
                    g.rrect(mx + 8.0, y, mw - 16.0, rh, 12.0, acc.acc);
                }
                let picked = if i == 0 { self.qpick.is_none() } else { self.qpick == qs.get(i - 1).map(|q| q.1) };
                if picked {
                    g.circle(mx + 34.0, y + rh / 2.0, 6.0, if i == f { acc.fg } else { acc.acc2 });
                }
                t.draw(g, it, mx + 60.0, y + 14.0, 24, Weight::Bold, if i == f { acc.fg } else { TEXT });
            }
        }
        if let Some(f) = self.unf_box {
            let name = self.play_login();
            let (bw, bh) = (900.0, 330.0);
            let (bx, by) = ((vr - bw) / 2.0, (H - bh) / 2.0);
            g.rrect(bx, by, bw, bh, 24.0, rgba(24, 24, 27, 245));
            g.ring(bx, by, bw, bh, 24.0, 1.0, rgba(255, 255, 255, 40));
            t.draw_centered(g, &format!("Unfollow {name}?"), bx + bw / 2.0, by + 36.0, 36, Weight::Bold, TEXT);
            for (i, line) in t.wrap(UNFOLLOW_TEXT, 24, Weight::Regular, bw - 100.0, 3).iter().enumerate() {
                t.draw_centered(g, line, bx + bw / 2.0, by + 100.0 + i as f32 * 34.0, 24, Weight::Regular, MUTED);
            }
            for (i, label) in ["No, cancel", "Yes, unfollow"].iter().enumerate() {
                let w = 300.0;
                let x = bx + bw / 2.0 - w - 12.0 + i as f32 * (w + 24.0);
                let y = by + bh - 90.0;
                self.hit(x, y, w, 60.0, Hit::Unfollow(i));
                if i == f {
                    glass::lglass_accent(g, x, y, w, 60.0, 30.0, 1.0, &acc);
                    t.draw_centered(g, label, x + w / 2.0, y + 16.0, 24, Weight::Bold, acc.fg);
                } else {
                    glass::lglass_shell(g, x, y, w, 60.0, 30.0, rgba(18, 17, 28, 190), 1.0, &acc, 0.2);
                    t.draw_centered(g, label, x + w / 2.0, y + 16.0, 24, Weight::Bold, TEXT);
                }
            }
        }
    }

    /// The chat's keyboard over the picture: the line being written, Search's keys (Search sends).
    pub(super) fn draw_compose(&self, g: &mut Gfx, t: &mut Text, text: &str, _kb: (usize, usize), vr: f32) {
        // The line being written at the top of the picture (the TV's keyboard comes up at the bottom).
        let (fx, fy, fw) = (KB_X, 120.0, (vr - 2.0 * KB_X).min(1100.0));
        g.rrect(fx - 20.0, fy - 20.0, fw + 40.0, 150.0, 24.0, rgba(14, 13, 22, 225));
        g.rrect(fx, fy, fw, 72.0, 18.0, rgba(255, 255, 255, 20));
        g.ring(fx, fy, fw, 72.0, 18.0, 1.0, rgba(255, 255, 255, 50));
        let shown = if text.is_empty() { "Send a message".to_string() } else { t.fit(&format!("{text}|"), 30, Weight::Regular, fw - 40.0) };
        t.draw(g, &shown, fx + 20.0, fy + 18.0, 30, Weight::Regular, if text.is_empty() { MUTED } else { TEXT });
        t.draw(g, "Enter sends  •  Back with nothing written closes", fx, fy + 88.0, 22, Weight::Regular, MUTED);
    }

    /// A video's lines and its track (bolli track.ts): the bar with its purple part, the white knob with the time
    /// under it, the length at the end; a pending position moves the knob, not the picture.
    pub(super) fn draw_track(&self, g: &mut Gfx, t: &mut Text, c: &Card, player: &Player, vr: f32, text_w: f32) {
        let acc = self.accent.cur;
        let y = H - 250.0;
        // (right of the channel's avatar, left of the overlay's buttons)
        let tx = LEFT + 128.0;
        let name = self.pl_channel.as_ref().map(|p| p.display_name.clone()).unwrap_or_else(|| c.login.clone());
        t.draw(g, &name, tx, y - 6.0, 42, Weight::Bold, TEXT);
        let title = t.fit(&c.title, 28, Weight::Regular, text_w.min(1500.0));
        t.draw(g, &title, tx, y + 50.0, 28, Weight::Regular, TEXT);
        // (a live stream rewound: still the live line)
        let line = match &self.rw.behind {
            Some(l) if l.viewers > 0 => format!("{}  •  {}", l.subtitle, catalog::viewers(l.viewers)),
            Some(l) => l.subtitle.clone(),
            None => format!("{}  •  {} views  •  {}", c.subtitle, catalog::count(c.viewers), c.date),
        };
        let line = t.fit(&line, 24, Weight::Regular, text_w.min(1500.0));
        t.draw(g, &line, tx, y + 94.0, 24, Weight::Regular, MUTED);
        let dur = if player.duration > 0.0 { player.duration } else { c.length as f64 };
        let pos = self.seek.pending.unwrap_or(player.position).max(0.0);
        let (bx, by, bw) = (LEFT, H - 96.0, vr - 2.0 * LEFT - 150.0);
        let k = if dur > 0.0 { (pos / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        g.rrect(bx, by, bw, 8.0, 4.0, rgba(255, 255, 255, 70));
        g.rrect(bx, by, (bw * k).max(8.0), 8.0, 4.0, acc.acc2);
        // Twitch's muted stretches in red over the bar (as SmartTwitchTV and Twitch's site mark them).
        if dur > 0.0 {
            for (a, b) in &self.muted {
                let (x0, x1) = (bx + bw * (*a / dur).clamp(0.0, 1.0) as f32, bx + bw * (*b / dur).clamp(0.0, 1.0) as f32);
                g.rect(x0, by, (x1 - x0).max(2.0), 8.0, rgba(235, 38, 48, 230));
            }
        }
        let kx = bx + bw * k;
        g.circle(kx, by + 4.0, if self.seek.pending.is_some() { 15.0 } else { 11.0 }, 0xffffffff);
        let el = catalog::clock(pos as u64);
        t.draw_centered(g, &el, kx, by + 22.0, 22, Weight::Bold, TEXT);
        t.draw(g, &catalog::clock(dur as u64), bx + bw + 28.0, by - 12.0, 24, Weight::Bold, TEXT);
        if player.paused && self.seek.pending.is_none() {
            let cx = vr / 2.0;
            g.rrect(cx - 60.0, H / 2.0 - 60.0, 120.0, 120.0, 60.0, rgba(14, 13, 22, 170));
            g.rect(cx - 22.0, H / 2.0 - 28.0, 14.0, 56.0, TEXT);
            g.rect(cx + 8.0, H / 2.0 - 28.0, 14.0, 56.0, TEXT);
        }
    }

    pub(super) fn draw_ended(&self, g: &mut Gfx, t: &mut Text, img: &mut Images) {
        let acc = self.accent.cur;
        let btex = self.glass_bg.tex_id();
        self.draw_backdrop(g, img, true, 0.85);

        if let Some(c) = self.playing.as_ref().filter(|_| !self.prompt.no_art && !self.prompt.buttons.iter().any(|b| b.1 == Act::Cancel)) {
            g.shadow(140.0, 356.0, 640.0, 360.0, 22.0, 36.0, rgba(0, 0, 0, 150));
            match img.get(&c.image) {
                Some(tex) => g.image(tex, 140.0, 340.0, 640.0, 360.0, 22.0, 0xff888888),
                None => g.rrect(140.0, 340.0, 640.0, 360.0, 22.0, SURFACE),
            }
            g.ring(140.0, 340.0, 640.0, 360.0, 22.0, 1.5, rgba(255, 255, 255, 45));
        }
        t.draw(g, &self.prompt.title, 860.0, 400.0, 52, Weight::Bold, TEXT);
        let mut ly = 480.0;
        for (text, strong) in &self.prompt.lines {
            let (weight, color) = if *strong { (Weight::Bold, TEXT) } else { (Weight::Regular, MUTED) };
            for line in t.wrap(text, 28, weight, 900.0, 3) {
                t.draw(g, &line, 860.0, ly, 28, weight, color);
                ly += 40.0;
            }
            ly += 12.0;
        }
        let by = ly.max(520.0) + 40.0;
        self.draw_update_bar(g, 860.0, by);
        let mut x = 860.0;
        for (i, (label, _)) in self.prompt.buttons.iter().enumerate() {
            let w = t.measure(label, 27, Weight::Bold) + 64.0;
            self.hit(x, by, w, 66.0, Hit::Prompt(i));
            let focused = self.prompt.focus == i;
            if focused {
                glass::lglass_accent(g, x, by, w, 66.0, 33.0, 1.0, &acc);
            } else {
                glass::lglass_liquid(g, btex, x, by, w, 66.0, 33.0, 0.9, 0.25, i as i32 + 1, self.time_s, &acc);
            }
            t.draw_centered(g, label, x + w / 2.0, by + 17.0, 27, Weight::Bold, if focused { acc.fg } else { TEXT });
            x += w + 24.0;
        }
    }
}
