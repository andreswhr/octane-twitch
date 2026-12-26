//! Android TV glyph rasterizer: `fontdue` with bundled Inter for Latin/Cyrillic/symbols (with
//! synthetic embolden for `Weight::Bold`, matching webOS SDL2_ttf), plus a JNI callback to
//! `android.graphics.Canvas` for fallback scripts (CJK, Arabic, etc.) that Inter lacks.

use jni::objects::{GlobalRef, JValue};
use jni::JavaVM;
use ot_ui::ui::text::{Bitmap, Glyphs, Weight};
use std::sync::Arc;

static INTER_TTF: &[u8] = include_bytes!("../../ot-webos/pkg/inter.ttf");

pub struct AndroidGlyphs {
    font: fontdue::Font,
    vm: Arc<JavaVM>,
    activity: GlobalRef,
}

impl AndroidGlyphs {
    pub fn new(vm: Arc<JavaVM>, activity: GlobalRef) -> anyhow::Result<Self> {
        let font = fontdue::Font::from_bytes(INTER_TTF, fontdue::FontSettings::default())
            .map_err(|e| anyhow::anyhow!("loading Inter font: {e}"))?;
        Ok(Self { font, vm, activity })
    }

    fn bold_extra(px: i32, w: Weight) -> i32 {
        if w == Weight::Bold {
            (px / 28).clamp(1, 2)
        } else {
            0
        }
    }

    fn fallback_width(&self, s: &str, px: i32, w: Weight) -> f32 {
        let Ok(mut env) = self.vm.attach_current_thread() else { return 0.0 };
        let Ok(js) = env.new_string(s) else { return 0.0 };
        let res = env.call_method(
            &self.activity,
            "measureFallbackText",
            "(Ljava/lang/String;IZ)F",
            &[JValue::Object(&js), JValue::Int(px), JValue::Bool((w == Weight::Bold) as u8)],
        );
        match res {
            Ok(v) => v.f().unwrap_or(0.0),
            Err(_) => {
                let _ = env.exception_clear();
                0.0
            }
        }
    }

    fn fallback_render(&self, s: &str, px: i32, w: Weight) -> Option<Bitmap> {
        let mut env = self.vm.attach_current_thread().ok()?;
        let js = env.new_string(s).ok()?;
        let obj = match env.call_method(
            &self.activity,
            "renderFallbackText",
            "(Ljava/lang/String;IZ)[B",
            &[JValue::Object(&js), JValue::Int(px), JValue::Bool((w == Weight::Bold) as u8)],
        ) {
            Ok(v) => v.l().ok()?,
            Err(_) => {
                let _ = env.exception_clear();
                return None;
            }
        };
        if obj.is_null() {
            return None;
        }
        let jarr: jni::objects::JByteArray = obj.into();
        let bytes = env.convert_byte_array(jarr).ok()?;
        if bytes.len() < 12 {
            return None;
        }
        let bw = i32::from_le_bytes(bytes[0..4].try_into().ok()?);
        let bh = i32::from_le_bytes(bytes[4..8].try_into().ok()?);
        let ascent = i32::from_le_bytes(bytes[8..12].try_into().ok()?);
        let expected = (bw.max(0) as usize).saturating_mul(bh.max(0) as usize);
        if bw <= 0 || bh <= 0 || bytes.len() < 12 + expected {
            return None;
        }
        Some(Bitmap {
            alpha: bytes[12..12 + expected].to_vec(),
            w: bw,
            h: bh,
            ascent,
        })
    }
}

impl Glyphs for AndroidGlyphs {
    fn has(&mut self, c: char) -> bool {
        self.font.lookup_glyph_index(c) != 0
    }

    fn width(&mut self, s: &str, px: i32, w: Weight, fallback: bool) -> f32 {
        if s.is_empty() || px <= 0 {
            return 0.0;
        }
        if fallback {
            return self.fallback_width(s, px, w);
        }
        let size = px as f32;
        let extra = Self::bold_extra(px, w) as f32 * 0.5;
        let mut pen = 0.0f32;
        let mut prev: Option<char> = None;
        for c in s.chars() {
            if let Some(p) = prev {
                if let Some(k) = self.font.horizontal_kern(p, c, size) {
                    pen += k;
                }
            }
            let m = self.font.metrics(c, size);
            pen += m.advance_width + extra;
            prev = Some(c);
        }
        pen.ceil()
    }

    fn render(&mut self, s: &str, px: i32, w: Weight, fallback: bool) -> Option<Bitmap> {
        if s.is_empty() || px <= 0 {
            return None;
        }
        if fallback {
            return self.fallback_render(s, px, w);
        }
        let size = px as f32;
        let bold = Self::bold_extra(px, w);
        let extra = bold as f32 * 0.5;
        let lm = self.font.horizontal_line_metrics(size);
        let ascent = lm.map(|m| m.ascent.ceil() as i32).unwrap_or(px);
        let descent = lm.map(|m| (-m.descent).ceil() as i32).unwrap_or(px / 4);

        let mut placed = Vec::new();
        let mut pen = 0.0f32;
        let mut prev: Option<char> = None;
        let mut max_x = 0i32;
        let mut min_y = 0i32;
        let mut max_y = (ascent + descent).max(px);

        for c in s.chars() {
            if let Some(p) = prev {
                if let Some(k) = self.font.horizontal_kern(p, c, size) {
                    pen += k;
                }
            }
            let (m, bmp) = self.font.rasterize(c, size);
            let gx = pen.round() as i32 + m.xmin;
            let gy = ascent - m.ymin - m.height as i32;
            if m.width > 0 && m.height > 0 {
                max_x = max_x.max(gx + m.width as i32 + bold);
                min_y = min_y.min(gy);
                max_y = max_y.max(gy + m.height as i32);
                placed.push((gx, gy, m.width as i32, m.height as i32, bmp));
            }
            pen += m.advance_width + extra;
            max_x = max_x.max(pen.ceil() as i32);
            prev = Some(c);
        }

        let tw = max_x.max(1);
        let y_shift = -min_y;
        let th = (max_y + y_shift).max(1);
        let mut alpha = vec![0u8; (tw * th) as usize];

        for (gx, gy, gw, gh, bmp) in placed {
            for y in 0..gh {
                let dy = gy + y + y_shift;
                if dy < 0 || dy >= th {
                    continue;
                }
                for x in 0..gw {
                    let v = bmp[(y * gw + x) as usize];
                    if v == 0 {
                        continue;
                    }
                    for b in 0..=bold {
                        let dx = gx + x + b;
                        if dx >= 0 && dx < tw {
                            let idx = (dy * tw + dx) as usize;
                            alpha[idx] = alpha[idx].max(v);
                        }
                    }
                }
            }
        }

        Some(Bitmap {
            alpha,
            w: tw,
            h: th,
            ascent: ascent + y_shift,
        })
    }
}
