//! Where the chat goes and where the picture goes with it, as bolli views/player/chat-choice.ts lays it out
//! (`chatLayout`, `sidePlace`, `fitted`, `lifted`): beside the video (Twitch's column at the right, or at the left; a
//! strip along the bottom or top, the picture whole above or below it or zoomed to the screen's width) or over it (at
//! the right or left at a height, along the bottom, or in a box of the viewer's own). Pure: from the settings only.
//! bolli's layout is 1280×720; here every length is ×1.5 (1920×1080).

use crate::prefs::{ChatBox, ChatHeight, ChatPicture, ChatPosition, ChatSide, ChatStripStyle, Prefs};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn of(b: ChatBox) -> Rect {
        Rect::new(b.left as f32, b.top as f32, b.width as f32, b.height as f32)
    }
    pub fn to_box(self) -> ChatBox {
        ChatBox { left: self.x.round() as i32, top: self.y.round() as i32, width: self.w.round() as i32, height: self.h.round() as i32 }
    }
}

pub const SCREEN_W: f32 = 1920.0;
pub const SCREEN_H: f32 = 1080.0;
/// The screen: the picture with chat hidden or over it (bolli `WHOLE`).
pub const WHOLE: Rect = Rect::new(0.0, 0.0, SCREEN_W, SCREEN_H);
/// Twitch's column (bolli `WIDTH` 320).
pub const COLUMN_W: f32 = 480.0;
/// Over the video: the distance from the screen's edges, the tall and half heights' tops, and the tall one's bottom
/// (above the player's controls: bolli `CONTROLS_TOP` 561 − `ABOVE_CONTROLS` 16).
const EDGE: f32 = 36.0;
const TALL_TOP: f32 = 180.0;
const ABOVE_CONTROLS: f32 = 24.0;
const CONTROLS_TOP: f32 = 841.5;
const TALL_BOTTOM: f32 = CONTROLS_TOP - ABOVE_CONTROLS;
const HALF_TOP: f32 = 540.0;
/// With the overlay up the controls start at the track (bolli `TRACK_TOP` 483).
const TRACK_TOP: f32 = 724.5;
/// A box of its own's least size (bolli `LEAST` 200×100).
pub const LEAST_W: f32 = 300.0;
pub const LEAST_H: f32 = 150.0;
/// A strip's height at Medium: one line (a ticker, one at a time), or a band of three (bolli 46, 130).
const LINE_HIGH: f32 = 69.0;
const BAND_HIGH: f32 = 195.0;

/// How the chat is placed (bolli `ChatLayout.kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placing {
    /// Beside the video at a side: Twitch's panel.
    Column,
    /// Over the video at a side.
    Side,
    /// Along the bottom or top.
    Strip,
    /// A box of the viewer's own.
    Own,
}

/// How its lines flow (bolli panel.ts `ChatMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// Twitch's column: the newest at the bottom, a panel behind.
    Column,
    /// Over the video: the same, without Twitch's panel.
    Rows,
    /// A strip: one line moving along.
    Ticker,
    /// A strip: a band of lines.
    Band,
    /// A strip: the newest message alone.
    One,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChatLayout {
    pub placing: Placing,
    pub flow: Flow,
    /// The chat's box.
    pub place: Rect,
    /// The room it leaves the picture, and where the picture goes in it.
    pub room: Rect,
    pub video: Rect,
    /// The chat's size (text, badges, emotes) next to Twitch's.
    pub scale: f32,
}

fn strip_flow(s: ChatStripStyle) -> Flow {
    match s {
        ChatStripStyle::Ticker => Flow::Ticker,
        ChatStripStyle::Band => Flow::Band,
        ChatStripStyle::One => Flow::One,
    }
}

/// Where the chat goes as set (bolli `chatLayout`); `own`: a box of its own being moved.
pub fn layout(p: &Prefs, own: Option<Rect>) -> ChatLayout {
    let scale = p.chat_size.scale();
    let high = ((if p.chat_bottom == ChatStripStyle::Band { BAND_HIGH } else { LINE_HIGH }) * scale).round();
    let mut l = ChatLayout {
        placing: Placing::Column,
        flow: Flow::Column,
        place: Rect::new(SCREEN_W - COLUMN_W, 0.0, COLUMN_W, SCREEN_H),
        room: WHOLE,
        video: WHOLE,
        scale,
    };
    if !p.chat_over {
        match p.chat_side {
            ChatSide::Right | ChatSide::Left => {
                let left = p.chat_side == ChatSide::Left;
                l.place = Rect::new(if left { 0.0 } else { SCREEN_W - COLUMN_W }, 0.0, COLUMN_W, SCREEN_H);
                l.room = Rect::new(if left { COLUMN_W } else { 0.0 }, 0.0, SCREEN_W - COLUMN_W, SCREEN_H);
                l.video = l.room;
            }
            ChatSide::Bottom | ChatSide::Top => {
                // A strip beside the picture: the picture whole above or below it, in the middle, or zoomed to the
                // screen's width with its middle in the middle of the room (a band would cut too much of it: whole).
                let top = p.chat_side == ChatSide::Top;
                let room = Rect::new(0.0, if top { high } else { 0.0 }, SCREEN_W, SCREEN_H - high);
                let wide = (room.h * 16.0 / 9.0).round();
                l.placing = Placing::Strip;
                l.flow = strip_flow(p.chat_bottom);
                l.room = room;
                l.place = Rect::new(0.0, if top { 0.0 } else { room.h }, SCREEN_W, high);
                l.video = if p.chat_picture == ChatPicture::Fill && p.chat_bottom != ChatStripStyle::Band {
                    Rect::new(0.0, room.y + ((room.h - SCREEN_H) / 2.0).round(), SCREEN_W, SCREEN_H)
                } else {
                    Rect::new(((SCREEN_W - wide) / 2.0).round(), room.y, wide, room.h)
                };
            }
        }
        return l;
    }
    l.flow = Flow::Rows;
    match p.chat_position {
        ChatPosition::Custom => {
            l.placing = Placing::Own;
            l.place = fitted(own.or(p.chat_box.map(Rect::of)).unwrap_or_else(|| side_place(p, scale)));
        }
        ChatPosition::Bottom => {
            l.placing = Placing::Strip;
            l.flow = strip_flow(p.chat_bottom);
            l.place = Rect::new(EDGE, SCREEN_H - EDGE - high, SCREEN_W - 2.0 * EDGE, high);
        }
        _ => {
            l.placing = Placing::Side;
            l.place = side_place(p, scale);
        }
    }
    l
}

/// Over the video at the right or left, its height as set (bolli `sidePlace`).
fn side_place(p: &Prefs, scale: f32) -> Rect {
    let w = (COLUMN_W * scale).round();
    let top = match p.chat_height {
        ChatHeight::Full => EDGE,
        ChatHeight::Half => HALF_TOP,
        ChatHeight::Tall => TALL_TOP,
    };
    let bottom = if p.chat_height == ChatHeight::Tall { TALL_BOTTOM } else { SCREEN_H - EDGE };
    let x = if p.chat_position == ChatPosition::Left { EDGE } else { SCREEN_W - EDGE - w };
    Rect::new(x, top, w, bottom - top)
}

/// A box kept on the screen, at least LEAST (bolli `fitted`).
pub fn fitted(b: Rect) -> Rect {
    let w = b.w.min(SCREEN_W - 2.0 * EDGE).max(LEAST_W);
    let h = b.h.min(SCREEN_H - 2.0 * EDGE).max(LEAST_H);
    Rect::new(b.x.min(SCREEN_W - EDGE - w).max(EDGE), b.y.min(SCREEN_H - EDGE - h).max(EDGE), w, h)
}

/// A box kept above the player's controls while they show (bolli `lifted`): moved up as much as it needs, or, where
/// that would take it off the screen, shorter instead.
pub fn lifted(b: Rect) -> Rect {
    let by = (b.y + b.h + ABOVE_CONTROLS - TRACK_TOP).max(0.0);
    if by == 0.0 {
        return b;
    }
    if b.y - by < EDGE {
        Rect::new(b.x, b.y, b.w, (b.h - by).max(LEAST_H))
    } else {
        Rect::new(b.x, b.y - by, b.w, b.h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::ChatSize;

    #[test]
    fn default_is_twitchs_column() {
        let l = layout(&Prefs::default(), None);
        assert_eq!(l.placing, Placing::Column);
        assert_eq!(l.place, Rect::new(1440.0, 0.0, 480.0, 1080.0));
        assert_eq!(l.video, Rect::new(0.0, 0.0, 1440.0, 1080.0));
    }

    #[test]
    fn beside_left_and_strips() {
        let mut p = Prefs { chat_side: ChatSide::Left, ..Default::default() };
        let l = layout(&p, None);
        assert_eq!(l.place.x, 0.0);
        assert_eq!(l.video, Rect::new(480.0, 0.0, 1440.0, 1080.0));
        p.chat_side = ChatSide::Bottom;
        let l = layout(&p, None);
        assert_eq!((l.placing, l.flow), (Placing::Strip, Flow::Ticker));
        assert_eq!(l.place, Rect::new(0.0, 1011.0, 1920.0, 69.0));
        // Fit: the picture whole above the strip, in the middle.
        assert_eq!(l.video.h, 1011.0);
        assert_eq!(l.video.w, (1011.0f32 * 16.0 / 9.0).round());
        p.chat_picture = ChatPicture::Fill;
        p.chat_side = ChatSide::Top;
        let l = layout(&p, None);
        assert_eq!(l.place.y, 0.0);
        assert_eq!(l.video.w, 1920.0);
        p.chat_bottom = ChatStripStyle::Band;
        let l = layout(&p, None);
        assert_eq!(l.place.h, 195.0);
        assert!(l.video.w < 1920.0, "a band keeps the picture whole");
    }

    #[test]
    fn over_the_video() {
        let mut p = Prefs { chat_over: true, ..Default::default() };
        let l = layout(&p, None);
        assert_eq!((l.placing, l.flow), (Placing::Side, Flow::Rows));
        assert_eq!(l.place, Rect::new(1920.0 - 36.0 - 480.0, 180.0, 480.0, 817.5 - 180.0));
        assert_eq!(l.video, WHOLE);
        p.chat_size = ChatSize::Large;
        p.chat_position = ChatPosition::Left;
        p.chat_height = ChatHeight::Half;
        let l = layout(&p, None);
        assert_eq!(l.place, Rect::new(36.0, 540.0, 576.0, 1080.0 - 36.0 - 540.0));
        p.chat_position = ChatPosition::Bottom;
        let l = layout(&p, None);
        assert_eq!(l.placing, Placing::Strip);
        assert_eq!(l.place.w, 1920.0 - 72.0);
        p.chat_position = ChatPosition::Custom;
        p.chat_box = Some(ChatBox { left: -50, top: 100, width: 100, height: 5000 });
        let l = layout(&p, None);
        assert_eq!(l.placing, Placing::Own);
        assert_eq!(l.place, Rect::new(36.0, 36.0, 300.0, 1008.0), "kept on the screen, at least the least");
    }

    #[test]
    fn lifted_above_controls() {
        let b = Rect::new(100.0, 600.0, 300.0, 300.0);
        let l = lifted(b);
        assert_eq!(l.y + l.h, 724.5 - 24.0);
        let tall = Rect::new(100.0, 36.0, 300.0, 1008.0);
        let l = lifted(tall);
        assert_eq!((l.y, l.h), (36.0, 1008.0 - (36.0 + 1008.0 + 24.0 - 724.5)));
        let high = Rect::new(100.0, 100.0, 300.0, 200.0);
        assert_eq!(lifted(high), high);
    }
}
