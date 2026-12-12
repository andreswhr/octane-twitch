//! Top navigation bar drawing (Stremio Origin Liquid Glass top bar).

use super::*;

impl App {
    /// Floating Stremio Origin Liquid Glass top bar:
    /// - Left: Liquid Glass brand pill (the Octane mark and name), plus a circular refresh button on Home
    /// - Center: refractive Liquid Glass capsule (`Home · History · Favorites · Following · Browse · Search`) with elastic sliding accent pill
    /// - Right: Liquid Glass Account pill + Liquid Glass 24h live Clock pill (`23:21`)
    pub(super) fn draw_menu(&mut self, g: &mut Gfx, t: &mut Text) {
        let acc = self.accent.cur;
        let btex = self.glass_bg.tex_id();
        let bar_cy = 58.0;

        // 1. Top-left sleek Liquid Glass brand pill (wider, measured against "Octane").
        let brand_w = 12.0 + 44.0 + 12.0 + t.measure("Octane", 30, Weight::Bold) + 28.0;
        let brand_h = 64.0;
        let (bx, by) = (56.0, bar_cy - brand_h / 2.0);
        glass::lglass_liquid(g, btex, bx, by, brand_w, brand_h, brand_h / 2.0, 0.92, 0.10, 1, self.time_s, &acc);
        let logo = self.logo.get_or_insert_with(|| {
            let im = image::load_from_memory(include_bytes!("../ui/logo-menu.png")).expect("logo").to_rgba8();
            crate::ui::gfx::Texture::upload(im.as_raw(), im.width() as i32, im.height() as i32, false, 1.0)
        });
        g.image(logo, bx + 12.0, bar_cy - 22.0, 44.0, 44.0, 0.0, rgba(255, 255, 255, 255));
        t.draw(g, "Octane", bx + 68.0, bar_cy - 18.0, 30, Weight::Bold, TEXT);

        // 1b. Circular Home refresh button right of the brand pill.
        if self.screen == Screen::Home {
            let (rx, ry) = (bx + brand_w + 16.0, bar_cy - 32.0);
            let ref_focused = self.in_menu && self.menu_refresh;
            self.hit(rx, ry, 64.0, 64.0, Hit::Refresh);
            if ref_focused {
                glass::lglass_accent(g, rx, ry, 64.0, 64.0, 32.0, 1.0, &acc);
            } else {
                glass::lglass_liquid(g, btex, rx, ry, 64.0, 64.0, 32.0, 0.92, 0.08, 4, self.time_s, &acc);
            }
            let base_fg = if ref_focused { acc.fg } else { TEXT };
            let fg = if self.loading { alpha(base_fg, 0.5) } else { base_fg };
            self.icons.draw(g, Icon::Refresh, rx + 16.0, ry + 16.0, 32.0, fg);
        }

        // 2. Measure right-side Clock and Account pills first so the tab capsule centers in the free space.
        let clock = local_clock();
        let clock_w = t.measure(&clock, 28, Weight::Bold) + 46.0;
        let clock_h = 64.0;
        let (clk_x, clk_y) = (W - 56.0 - clock_w, bar_cy - clock_h / 2.0);

        let raw_label = self.account.clone().unwrap_or_else(|| tr("Sign In").into());
        let label = t.fit(&raw_label, 25, Weight::Bold, 260.0);
        let acc_w = t.measure(&label, 25, Weight::Bold) + 74.0;
        let acc_h = 64.0;
        let (ax, ay) = (clk_x - 16.0 - acc_w, bar_cy - acc_h / 2.0);

        // 3. Centered floating Liquid Glass tab capsule inside [left_bound, right_bound].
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

        // Measure translated tab labels; shrink horizontal padding to fit between the left buttons and Account pill.
        let left_bound = if self.screen == Screen::Home {
            bx + brand_w + 16.0 + 64.0 + 16.0
        } else {
            bx + brand_w + 16.0
        };
        let right_bound = ax - 16.0;
        let mut raw_w = vec![0.0f32; menu.len()];
        let mut text_sum = 0.0f32;
        for (i, m) in menu.iter().enumerate() {
            raw_w[i] = t.measure(tr(m), 28, Weight::Bold);
            text_sum += raw_w[i];
        }
        let gaps_w = 16.0 + (menu.len().saturating_sub(1) as f32) * 8.0;
        let max_total = (right_bound - left_bound).max(200.0);
        let pad = if text_sum + gaps_w + (menu.len() as f32) * 46.0 <= max_total {
            46.0
        } else {
            ((max_total - text_sum - gaps_w) / (menu.len().max(1) as f32)).clamp(20.0, 46.0)
        };
        let mut widths = vec![0.0f32; menu.len()];
        let mut total_w = 16.0;
        for i in 0..menu.len() {
            widths[i] = raw_w[i] + pad;
            total_w += widths[i];
            if i + 1 < menu.len() {
                total_w += 8.0;
            }
        }
        let cap_h = 74.0;
        let cap_x = left_bound + ((right_bound - left_bound - total_w) * 0.5).max(0.0);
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
        let active_idx = if self.in_menu && !self.menu_refresh && self.menu < menu.len() { self.menu } else { current.min(menu.len() - 1) };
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
        if (!self.in_menu || self.menu_refresh) && current < menu.len() {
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
            let focused = self.in_menu && !self.menu_refresh && i == self.menu;
            let is_cur = i == current && (!self.in_menu || self.menu_refresh);
            let col = if focused || is_cur {
                TEXT
            } else {
                rgba(255, 255, 255, 184)
            };
            t.draw_centered(g, tr(m), tab_x[i] + widths[i] / 2.0, bar_cy - 17.0, 28, if focused || is_cur { Weight::Bold } else { Weight::Regular }, col);
            self.hit(tab_x[i], cap_y, widths[i], cap_h, Hit::Menu(i));
        }

        // 4. Far-right: Stremio Origin Liquid Glass Clock pill (`23:21`).
        glass::lglass_liquid(g, btex, clk_x, clk_y, clock_w, clock_h, clock_h / 2.0, 0.90, 0.08, 2, self.time_s, &acc);
        t.draw_centered(g, &clock, clk_x + clock_w / 2.0, bar_cy - 17.0, 28, Weight::Bold, TEXT);

        // 5. Right-of-center (just left of Clock): Liquid Glass Account pill.
        let acc_focused = self.in_menu && !self.menu_refresh && self.menu == menu.len();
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
}
