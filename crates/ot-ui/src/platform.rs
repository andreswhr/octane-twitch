//! Platform boundary between the shared UI (`ot-ui`) and each host system (webOS, Android TV).
//! Orders go out through `Platform` without blocking; results and input come back as `Event`s
//! drained once per frame.

use crate::app::Key;

/// What this system can do; fixed at start.
#[derive(Clone, Copy, Debug)]
pub struct Caps {
    /// The picture can be placed anywhere (PiP, chat beside it). False on webOS 3/4.
    pub movable_video: bool,
    /// The app can install its own updates.
    pub self_update: bool,
    /// The remote has a pointer whose cursor the app hides.
    pub pointer: bool,
}

pub enum Source<'a> {
    /// The proxy's master playlist.
    Live { url: &'a str },
    Hls { url: &'a str, start_s: f64 },
    File { url: &'a str, start_s: f64 },
}

/// Identifies one load: an event from an older one is dropped (today's load_seq).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct LoadId(pub u32);

/// Orders to the system. None of them blocks; results come back as `Event`s.
#[allow(dead_code)]
pub trait Platform {
    fn caps(&self) -> Caps;

    fn load(&mut self, id: LoadId, source: Source<'_>, muted: bool) -> anyhow::Result<()>;
    fn unload(&mut self);
    fn set_paused(&mut self, paused: bool);
    fn seek(&mut self, to_s: f64);
    /// The picture's box in the 1920x1080 layout space. Called every frame: it ignores a repeated one.
    fn place_video(&mut self, x: i32, y: i32, w: i32, h: i32);

    fn keyboard(&mut self, open: bool);
    fn show_cursor(&mut self, _on: bool) {}
    /// True while a picture runs: the screensaver stays away.
    fn keep_awake(&mut self, on: bool);

    fn check_installer(&mut self) {}
    fn install(&mut self, _r: &ot_core::update::Release) -> anyhow::Result<()> {
        anyhow::bail!("not supported")
    }

    /// Everything that happened since the last call.
    fn poll(&mut self, out: &mut Vec<Event>);
}

#[allow(dead_code)]
pub enum Event {
    KeyDown(Key),
    KeyUp(Key),
    Text(String),
    /// Replaces the chat compose text (`Some`) or cancels compose (`None`) from a native text field (Android IME).
    Compose(Option<String>),
    Pointer { x: f32, y: f32, click: bool },
    Wheel { up: bool },
    /// False: the surface and the decoder are gone or about to be.
    Visible(bool),
    /// The GL context was lost: every texture and program is made again.
    ContextLost,
    Quit,
    Media(LoadId, Media),
    Locale(String),
    Installer(Installer),
}

#[allow(dead_code)]
pub enum Media {
    Playing,
    Paused,
    Buffering(bool),
    Clock { position_s: f64, duration_s: Option<f64> },
    Size { w: u32, h: u32, fps: f32 },
    SeekDone,
    Ended,
    /// Load itself was refused before playback could start (both live and recording fail immediately).
    Refused(String),
    /// Live: the watchdog decides whether to load again. A recording: it failed.
    Failed(String),
}

pub enum Installer {
    Available(bool),
    Progress { text: String, share: Option<f32> },
    Done,
    Failed(String),
}
