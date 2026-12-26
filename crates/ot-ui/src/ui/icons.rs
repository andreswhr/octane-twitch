//! White-on-transparent icon atlas (`icons.png`, 512x192, 8x3 grid of 64x64 cells), tinted on draw.

use crate::ui::gfx::{Color, Gfx, Texture};

/// Icons packed row-major in `icons.png` (8 columns × 3 rows).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Gear = 0,
    Chat = 1,
    Back = 2,
    Refresh = 3,
    ChatOff = 4,
    Home = 5,
    History = 6,
    Browse = 7,
    Search = 8,
    Heart = 9,
    HeartFilled = 10,
    Star = 11,
    StarFilled = 12,
    Play = 13,
    FullVideo = 14,
    Pencil = 15,
    Pip = 16,
    Expand = 17,
    Close = 18,
}

const COLS: u32 = 8;
const ROWS: u32 = 3;
const CELL: f32 = 64.0;
const ATLAS_W: f32 = COLS as f32 * CELL;
const ATLAS_H: f32 = ROWS as f32 * CELL;

#[derive(Default)]
pub struct Icons {
    tex: Option<Texture>,
}

impl Icons {
    pub fn discard_gl(&mut self) {
        if let Some(t) = self.tex.take() {
            t.discard_without_delete();
        }
    }

    /// Draws `icon` inside the square `(x, y, size, size)`, multiplied by `tint`.
    pub fn draw(&mut self, g: &mut Gfx, icon: Icon, x: f32, y: f32, size: f32, tint: Color) {
        let tex = self.tex.get_or_insert_with(|| {
            let im = image::load_from_memory(include_bytes!("icons.png")).expect("icons").to_rgba8();
            Texture::upload(im.as_raw(), im.width() as i32, im.height() as i32, false, 1.0)
        });
        let idx = icon as u32;
        let col = (idx % COLS) as f32;
        let row = (idx / COLS) as f32;
        // Half-texel inset prevents linear filtering from bleeding neighboring cells across rows/cols.
        let hu = 0.5 / ATLAS_W;
        let hv = 0.5 / ATLAS_H;
        let u0 = col / COLS as f32 + hu;
        let v0 = row / ROWS as f32 + hv;
        let u1 = (col + 1.0) / COLS as f32 - hu;
        let v1 = (row + 1.0) / ROWS as f32 - hv;
        g.image_uv_id(tex.id, x, y, size, size, 0.0, tint, [u0, v0, u1, v1]);
    }
}
