//! webOS glyph rasterizer backed by the TV's `libSDL2_ttf-2.0.so.0` and LG's system fallback fonts.
//! Extracted from `ui/text.rs` so `ot-ui` has no SDL2_ttf dependency.
#![allow(non_snake_case)]

use ot_ui::ui::text::{Bitmap, Glyphs, Weight};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CString};

#[repr(C)]
struct SdlColor {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

extern "C" {
    fn TTF_Init() -> c_int;
    fn TTF_OpenFont(file: *const c_char, ptsize: c_int) -> *mut c_void;
    fn TTF_SetFontStyle(f: *mut c_void, style: c_int);
    fn TTF_SizeUTF8(f: *mut c_void, text: *const c_char, w: *mut c_int, h: *mut c_int) -> c_int;
    fn TTF_RenderUTF8_Blended(f: *mut c_void, text: *const c_char, fg: SdlColor) -> *mut c_void;
    fn TTF_GlyphIsProvided(f: *mut c_void, ch: u16) -> c_int;
    fn TTF_FontAscent(f: *mut c_void) -> c_int;
    fn SDL_FreeSurface(s: *mut c_void);
}

const TTF_STYLE_BOLD: c_int = 1;

/// The TV's fonts for what Inter lacks, the first that exists.
const FALLBACKS: [&str; 3] = [
    "/usr/share/fonts/DroidSansFallback.ttf",
    "/usr/share/fonts/LG_Display_JP.ttf",
    "/usr/share/fonts/LG_Smart_UI_SC.ttf",
];

pub struct SdlGlyphs {
    path: CString,
    fallback: Option<CString>,
    /// (size, weight, fallback font)
    fonts: HashMap<(i32, Weight, bool), *mut c_void>,
}

impl SdlGlyphs {
    pub fn new(font_path: &str) -> anyhow::Result<Self> {
        anyhow::ensure!(unsafe { TTF_Init() } == 0, "TTF_Init failed");
        let fallback = FALLBACKS.iter().find(|p| std::path::Path::new(p).exists()).and_then(|p| CString::new(*p).ok());
        Ok(Self {
            path: CString::new(font_path)?,
            fallback,
            fonts: HashMap::new(),
        })
    }

    fn font_of(&mut self, px: i32, w: Weight, fb: bool) -> *mut c_void {
        if let Some(&f) = self.fonts.get(&(px, w, fb)) {
            return f;
        }
        let path = if fb {
            match &self.fallback {
                Some(p) => p.clone(),
                None => return std::ptr::null_mut(),
            }
        } else {
            self.path.clone()
        };
        let f = unsafe {
            let f = TTF_OpenFont(path.as_ptr(), px);
            if !f.is_null() && w == Weight::Bold {
                TTF_SetFontStyle(f, TTF_STYLE_BOLD);
            }
            f
        };
        self.fonts.insert((px, w, fb), f);
        f
    }
}

impl Glyphs for SdlGlyphs {
    fn has(&mut self, c: char) -> bool {
        if self.fallback.is_none() || (c as u32) > 0xFFFF {
            return true;
        }
        let inter = self.font_of(16, Weight::Regular, false);
        let fbf = self.font_of(16, Weight::Regular, true);
        if inter.is_null() || fbf.is_null() {
            return true;
        }
        unsafe { TTF_GlyphIsProvided(inter, c as u16) != 0 || TTF_GlyphIsProvided(fbf, c as u16) == 0 }
    }

    fn width(&mut self, s: &str, px: i32, w: Weight, fb: bool) -> f32 {
        let f = self.font_of(px, w, fb);
        let Ok(c) = CString::new(s) else { return 0.0 };
        let (mut tw, mut th) = (0, 0);
        if f.is_null() || unsafe { TTF_SizeUTF8(f, c.as_ptr(), &mut tw, &mut th) } != 0 {
            return 0.0;
        }
        tw as f32
    }

    fn render(&mut self, s: &str, px: i32, w: Weight, fb: bool) -> Option<Bitmap> {
        let f = self.font_of(px, w, fb);
        let c = CString::new(s).ok()?;
        if f.is_null() || s.is_empty() {
            return None;
        }
        unsafe {
            let surf = TTF_RenderUTF8_Blended(f, c.as_ptr(), SdlColor { r: 255, g: 255, b: 255, a: 255 });
            if surf.is_null() {
                return None;
            }
            // SDL_Surface: flags, format*, w, h, pitch, pixels* (32-bit: offsets 0, 4, 8, 12, 16, 20).
            let p = surf as *const u8;
            let rd = |off: usize| *(p.add(off) as *const i32);
            let (sw, sh, pitch) = (rd(8), rd(12), rd(16));
            let pixels = *(p.add(4 + 4 * std::mem::size_of::<usize>()) as *const *const u8);
            let mut alpha = vec![0u8; (sw * sh) as usize];
            for y in 0..sh {
                let row = pixels.add((y * pitch) as usize);
                for x in 0..sw {
                    // ARGB8888, little endian: B G R A in memory.
                    alpha[(y * sw + x) as usize] = *row.add((x * 4 + 3) as usize);
                }
            }
            SDL_FreeSurface(surf);
            Some(Bitmap { alpha, w: sw, h: sh, ascent: TTF_FontAscent(f) })
        }
    }
}
