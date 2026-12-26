//! Text layout, run splitting, caching, emoji, and word wrapping over a platform `Glyphs` backend.
//! Each `(string, size, weight)` is rendered once into an alpha texture and kept; screens draw it
//! tinted with `Gfx::alpha_tex`. Characters the primary font lacks are drawn with the platform's
//! fallback font in runs joined on one baseline.

use super::gfx::{Color, Gfx, Texture};
use std::borrow::Cow;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular,
    Bold,
}

pub struct Bitmap {
    pub alpha: Vec<u8>,
    pub w: i32,
    pub h: i32,
    pub ascent: i32,
}

/// Text rasterization backend (SDL2_ttf on webOS, fontdue + Android Canvas on Android TV).
pub trait Glyphs {
    fn has(&mut self, c: char) -> bool;
    fn width(&mut self, s: &str, px: i32, w: Weight, fallback: bool) -> f32;
    /// One run as an alpha bitmap.
    fn render(&mut self, s: &str, px: i32, w: Weight, fallback: bool) -> Option<Bitmap>;
}

pub struct Text {
    glyphs: Box<dyn Glyphs>,
    /// Whether the primary font has a character (else the fallback draws it).
    has: HashMap<char, bool>,
    cache: HashMap<(i32, Weight), HashMap<String, (Texture, u64)>>,
    cache_len: usize,
    widths: HashMap<(i32, Weight), HashMap<String, f32>>,
    widths_len: usize,
    frame: u64,
    /// Twemoji pictures for emoji in any text (ui/emoji.rs): a small loader of their own.
    emoji: super::images::Images,
}

impl Text {
    pub fn new(glyphs: Box<dyn Glyphs>) -> Text {
        Text {
            glyphs,
            has: HashMap::new(),
            cache: HashMap::new(),
            cache_len: 0,
            widths: HashMap::new(),
            widths_len: 0,
            frame: 0,
            emoji: super::images::Images::new(1),
        }
    }

    /// `s` in runs of (text, drawn with the fallback font).
    fn runs(&mut self, s: &str) -> Vec<(String, bool)> {
        let mut out: Vec<(String, bool)> = Vec::new();
        if s.is_ascii() {
            return vec![(s.to_string(), false)];
        }
        for c in s.chars() {
            let fb = if c == ' ' {
                false
            } else {
                !*self.has.entry(c).or_insert_with(|| self.glyphs.has(c))
            };
            match out.last_mut() {
                // a space keeps the run it is in
                Some((t, f)) if *f == fb || c == ' ' => t.push(c),
                _ => out.push((c.to_string(), fb)),
            }
        }
        out
    }

    /// Width in layout units.
    pub fn measure(&mut self, s: &str, px: i32, w: Weight) -> f32 {
        if super::emoji::has_emoji(s) {
            return self.pieces(s, px, w).iter().map(|p| p.1).sum();
        }
        self.measure_plain(s, px, w)
    }

    fn measure_plain(&mut self, s: &str, px: i32, w: Weight) -> f32 {
        let s = displayable(s);
        if s.is_empty() {
            return 0.0;
        }
        if let Some(&width) = self.widths.get(&(px, w)).and_then(|m| m.get(s.as_ref())) {
            return width;
        }
        let width = if s.is_ascii() {
            self.glyphs.width(&s, px, w, false)
        } else {
            self.runs(&s).iter().map(|(r, fb)| self.glyphs.width(r, px, w, *fb)).sum()
        };
        if self.widths_len >= 2000 {
            self.widths.clear();
            self.widths_len = 0;
        }
        self.widths.entry((px, w)).or_default().insert(s.into_owned(), width);
        self.widths_len += 1;
        width
    }

    /// Word-wrapped lines of at most `max_w`, at most `max_lines` (the last one cut with an ellipsis).
    pub fn wrap(&mut self, s: &str, px: i32, w: Weight, max_w: f32, max_lines: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let mut cur = String::new();
        for word in s.split_whitespace() {
            let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
            if self.measure(&cand, px, w) <= max_w || cur.is_empty() {
                cur = cand;
            } else {
                lines.push(std::mem::replace(&mut cur, word.to_string()));
                if lines.len() == max_lines {
                    break;
                }
            }
        }
        if lines.len() < max_lines && !cur.is_empty() {
            lines.push(cur);
        } else if lines.len() == max_lines {
            let last = lines.pop().unwrap_or_default();
            lines.push(self.fit(&(last + " …"), px, w, max_w));
        }
        lines
    }

    /// `s` cut with an ellipsis to fit `max_w`.
    pub fn fit(&mut self, s: &str, px: i32, w: Weight, max_w: f32) -> String {
        if self.measure(s, px, w) <= max_w {
            return s.to_string();
        }
        let chars: Vec<char> = s.chars().collect();
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            let t: String = chars[..mid].iter().collect::<String>() + "…";
            if self.measure(&t, px, w) <= max_w {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        chars[..lo].iter().collect::<String>().trim_end().to_string() + "…"
    }

    fn texture(&mut self, s: &str, px: i32, w: Weight) -> Option<&Texture> {
        let s = displayable(s);
        if s.is_empty() {
            return None;
        }
        if self.cache.get(&(px, w)).is_some_and(|m| m.contains_key(s.as_ref())) {
            let entry = self.cache.get_mut(&(px, w)).unwrap().get_mut(s.as_ref()).unwrap();
            entry.1 = self.frame;
            return Some(&entry.0);
        }
        let parts: Vec<Bitmap> = self.runs(&s).iter().filter_map(|(r, fb)| self.glyphs.render(r, px, w, *fb)).collect();
        if parts.is_empty() {
            return None;
        }
        // Joined on one baseline.
        let asc = parts.iter().map(|p| p.ascent).max().unwrap_or(0);
        let tw: i32 = parts.iter().map(|p| p.w).sum();
        let th = parts.iter().map(|p| asc - p.ascent + p.h).max().unwrap_or(0);
        if tw <= 0 || th <= 0 {
            return None;
        }
        let mut a = vec![0u8; (tw * th) as usize];
        let mut x0 = 0;
        for b in &parts {
            let dy = asc - b.ascent;
            for y in 0..b.h {
                let ty = y + dy;
                if ty < 0 || ty >= th {
                    continue;
                }
                let src = &b.alpha[(y * b.w) as usize..((y + 1) * b.w) as usize];
                let d = (ty * tw + x0) as usize;
                a[d..d + b.w as usize].copy_from_slice(src);
            }
            x0 += b.w;
        }
        let tex = Texture::upload(&a, tw, th, true, 1.0);
        let key = s.into_owned();
        let map = self.cache.entry((px, w)).or_default();
        map.insert(key.clone(), (tex, self.frame));
        self.cache_len += 1;
        Some(&map.get(&key).unwrap().0)
    }

    /// A string with emoji in pieces: each text (its edge spaces as gaps) or emoji with its width.
    fn pieces(&mut self, s: &str, px: i32, w: Weight) -> Vec<(Option<String>, f32, f32)> {
        let gap = px as f32 * 0.28;
        let em = px as f32 * 1.2;
        let mut out = Vec::new();
        for p in super::emoji::split(s) {
            match p {
                super::emoji::Piece::Text(t) => {
                    let lead = if t.starts_with(char::is_whitespace) { gap } else { 0.0 };
                    let trail = if t.ends_with(char::is_whitespace) && !t.trim().is_empty() { gap } else { 0.0 };
                    let inner = displayable(&t).into_owned();
                    let tw = if inner.is_empty() { 0.0 } else { self.measure_plain(&inner, px, w) };
                    // (a piece of spaces only is one gap)
                    let width = if inner.is_empty() { if t.is_empty() { 0.0 } else { gap } } else { lead + tw + trail };
                    out.push((None, width, lead));
                    if let Some(last) = out.last_mut() {
                        last.0 = (!inner.is_empty()).then_some(inner);
                    }
                }
                super::emoji::Piece::Emoji(u) => out.push((Some(u), em, -1.0)),
            }
        }
        out
    }

    /// Draws `s` with its top-left at (x, y); returns its width.
    pub fn draw(&mut self, g: &mut Gfx, s: &str, x: f32, y: f32, px: i32, w: Weight, c: Color) -> f32 {
        if super::emoji::has_emoji(s) {
            let mut cx = x;
            let size = px as f32 * 1.08;
            for (what, width, lead) in self.pieces(s, px, w) {
                match what {
                    // an emoji: its picture (white: drawn as it is), centred in its room on the text's line
                    Some(u) if lead < 0.0 => {
                        let dy = px as f32 * 0.14;
                        let a = (c >> 24) & 255;
                        self.emoji.draw(g, &u, cx + (width - size) / 2.0, y + dy, size, size, (a << 24) | 0x00ff_ffff);
                    }
                    Some(t) => {
                        self.draw_plain(g, &t, cx + lead, y, px, w, c);
                    }
                    None => {}
                }
                cx += width;
            }
            return cx - x;
        }
        self.draw_plain(g, s, x, y, px, w, c)
    }

    fn draw_plain(&mut self, g: &mut Gfx, s: &str, x: f32, y: f32, px: i32, w: Weight, c: Color) -> f32 {
        match self.texture(s, px, w) {
            Some(t) => {
                let tw = t.w as f32;
                g.alpha_tex(t, x, y, c);
                tw
            }
            None => 0.0,
        }
    }

    /// Centred on cx.
    pub fn draw_centered(&mut self, g: &mut Gfx, s: &str, cx: f32, y: f32, px: i32, w: Weight, c: Color) {
        let tw = if super::emoji::has_emoji(s) {
            self.measure(s, px, w)
        } else if let Some(t) = self.texture(s, px, w) {
            t.w as f32
        } else {
            self.measure_plain(s, px, w)
        };
        self.draw(g, s, cx - tw / 2.0, y, px, w, c);
    }

    /// Discards all uploaded glyph and emoji textures without `glDeleteTextures` (after EGL context loss).
    pub fn discard_gl(&mut self) {
        for (_, mut m) in self.cache.drain() {
            for (_, (tex, _)) in m.drain() {
                tex.discard_without_delete();
            }
        }
        self.cache_len = 0;
        self.emoji.discard_gl();
    }

    /// Once per frame: forget strings not drawn for a while when the cache is big.
    pub fn end_frame(&mut self) {
        self.frame += 1;
        self.emoji.pump(2);
        if self.cache_len > 600 {
            let now = self.frame;
            let mut n = 0usize;
            for m in self.cache.values_mut() {
                m.retain(|_, (_, f)| now.saturating_sub(*f) <= 120);
                n += m.len();
            }
            self.cache_len = n;
        }
    }
}

/// What Inter can draw: emoji and pictographs are left out (they drew as boxes) until an emoji font is bundled.
fn displayable(s: &str) -> Cow<'_, str> {
    if s.is_ascii()
        && !s.starts_with(char::is_whitespace)
        && !s.ends_with(char::is_whitespace)
        && !s.contains("  ")
        && !s.bytes().any(|b| matches!(b, b'\n' | b'\r' | b'\t'))
    {
        return Cow::Borrowed(s);
    }
    let out: String = s
        .chars()
        .filter(|&c| {
            let u = c as u32;
            !(u >= 0x1F000 || (0x2600..=0x27BF).contains(&u) || u == 0xFE0F || u == 0x200D || (0x2B00..=0x2BFF).contains(&u))
        })
        .collect();
    Cow::Owned(out.split_whitespace().collect::<Vec<_>>().join(" "))
}
