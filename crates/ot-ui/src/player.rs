//! Platform-neutral playback state machine for the UI: drives the local ad-free HLS proxy for live
//! streams and passes live/VOD/clip loads, pauses, seeks and unloads out through `Platform`.
//! Platform replies come back as `Event::Media(LoadId, Media)` and update phase, clock, stalls and errors.

use crate::log;
use crate::platform::{LoadId, Media, Platform, Source as PlatSource};
use ot_core::server::Proxy;
use std::time::Instant;

const SEQ_MASK: u32 = 0x3FFF_FFFF;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Phase {
    Idle,
    Loading,
    Playing,
    /// The stream ended (usher no longer finds the channel), or the video reached its end.
    Ended,
    /// The video could not play.
    Failed,
}

#[derive(PartialEq)]
enum Source {
    None,
    Live,
    Video { url: String, hls: bool },
}

enum Cmd {
    Load { id: LoadId, url: String, kind: LoadKind, start_s: f64, muted: bool },
    Unload,
    SetPaused(bool),
    Seek(f64),
}

enum LoadKind {
    Live,
    Hls,
    File,
}

pub struct Player {
    pub proxy: Proxy,
    load_seq: u32,
    active_load: LoadId,
    loaded: bool,
    generation: u64,
    load_sent: Option<Instant>,
    pub phase: Phase,
    pub login: String,
    pub video: String,
    pub first_frame_ms: Option<u128>,
    pub buffering: u32,
    pub seen_time: bool,
    pub last_pos_at: Option<Instant>,
    pub last_event_at: Option<Instant>,
    pub live_fatal: Option<String>,
    pub reloads: u32,
    seen_skipped: u64,
    /// A pending catalog lookup has no source until the app accepts its address and content gate.
    source: Source,
    background: bool,
    start_at: f64,
    /// Position and length (s) as the platform player reports them.
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    seek_wait: Option<Instant>,
    pub error: String,
    /// Test hook: the pipeline's own volume at 0.
    pub silent: bool,
    /// A live stream's session is built but the picture waits (Twitch's content gate shows: bolli player.ts
    /// prefetches the session meanwhile); false lets it load.
    pub hold: bool,
    pending: Vec<Cmd>,
    awake_sent: bool,
}

impl Player {
    pub fn new(proxy: Proxy) -> Player {
        Player {
            proxy,
            load_seq: 0,
            active_load: LoadId(0),
            loaded: false,
            generation: 0,
            load_sent: None,
            phase: Phase::Idle,
            login: String::new(),
            video: String::new(),
            first_frame_ms: None,
            buffering: 0,
            seen_time: false,
            last_pos_at: None,
            last_event_at: None,
            live_fatal: None,
            reloads: 0,
            seen_skipped: 0,
            source: Source::None,
            background: false,
            start_at: 0.0,
            position: 0.0,
            duration: 0.0,
            paused: false,
            seek_wait: None,
            error: String::new(),
            silent: false,
            hold: false,
            pending: Vec::new(),
            awake_sent: false,
        }
    }

    pub fn is_vod(&self) -> bool {
        matches!(self.source, Source::Video { .. })
    }

    pub fn media_id_present(&self) -> bool {
        self.loaded
    }

    /// Waiting for the address of a video or clip (asked on the catalog worker): shows Loading.
    pub fn prepare(&mut self, key: &str) {
        self.stop();
        self.login = key.to_string();
        self.phase = Phase::Loading;
        self.first_frame_ms = None;
        self.video.clear();
        self.position = 0.0;
        self.duration = 0.0;
        self.paused = false;
        self.seen_time = false;
        self.last_pos_at = None;
        self.live_fatal = None;
        self.error.clear();
    }

    /// A past broadcast (HLS) or a clip (an MP4 file), starting at `start` s.
    pub fn play_url(&mut self, url: &str, hls: bool, start: f64) {
        self.unload();
        if self.source == Source::Live {
            self.proxy.stop();
        }
        self.source = Source::Video { url: url.to_string(), hls };
        self.start_at = start;
        self.position = start;
        // (another video's length would cut the start's seek: a preview going from one tile to the next)
        self.duration = 0.0;
        self.paused = false;
        self.seek_wait = None;
        self.first_frame_ms = None;
        self.video.clear();
        self.error.clear();
        self.buffering = 0;
        self.seen_time = false;
        self.last_pos_at = None;
        self.live_fatal = None;
        self.reloads = 0;
        self.phase = Phase::Loading;
        self.load_sent = None;
        log(&format!("player: video ({}) from {start:.0} s", if hls { "hls" } else { "file" }));
        self.load();
    }

    pub fn fail(&mut self, why: &str) {
        self.unload();
        self.error = why.to_string();
        self.phase = Phase::Failed;
    }

    fn next_seq(&mut self) -> LoadId {
        self.load_seq = self.load_seq.wrapping_add(1) & SEQ_MASK;
        if self.load_seq == 0 {
            self.load_seq = 1;
        }
        LoadId(self.load_seq)
    }

    fn load(&mut self) {
        if self.background {
            return;
        }
        let id = self.next_seq();
        self.active_load = id;
        self.loaded = true;
        self.load_sent = Some(Instant::now());
        let (url, kind, start_s) = match &self.source {
            Source::Video { url, hls } => (url.clone(), if *hls { LoadKind::Hls } else { LoadKind::File }, self.start_at),
            Source::Live => (format!("{}?r={}", self.proxy.master_url(), id.0), LoadKind::Live, 0.0),
            Source::None => return,
        };
        self.pending.push(Cmd::Load { id, url, kind, start_s, muted: self.silent });
    }

    pub fn pause(&mut self) {
        if !self.paused {
            self.paused = true;
            self.pending.push(Cmd::SetPaused(true));
        }
    }

    pub fn resume(&mut self) {
        if self.paused {
            self.paused = false;
            self.pending.push(Cmd::SetPaused(false));
        }
    }

    /// Jumps to `to` s (videos and clips).
    pub fn seek(&mut self, to: f64) {
        self.seek_position(to);
        self.resume();
    }

    fn seek_position(&mut self, to: f64) {
        let to = if self.duration > 0.0 { to.clamp(0.0, (self.duration - 1.0).max(0.0)) } else { to.max(0.0) };
        self.position = to;
        self.seek_wait = Some(Instant::now());
        if self.loaded {
            self.pending.push(Cmd::Seek(to));
        } else {
            self.start_at = to;
        }
    }

    pub fn play(&mut self, login: &str) {
        self.unload();
        self.source = Source::Live;
        self.error.clear();
        self.login = login.to_string();
        self.hold = false;
        self.paused = false;
        self.seek_wait = None;
        self.position = 0.0;
        self.duration = 0.0;
        self.buffering = 0;
        self.seen_time = false;
        self.last_pos_at = None;
        self.live_fatal = None;
        self.reloads = 0;
        self.phase = Phase::Loading;
        self.first_frame_ms = None;
        self.video.clear();
        self.seen_skipped = 0;
        if !self.background {
            self.generation = self.proxy.switch(login);
        }
        log(&format!("player: play {login}"));
    }

    /// Reloads the live media pipeline without resetting the proxy session.
    pub fn reload_pipeline(&mut self, why: &str) {
        if self.source != Source::Live || self.background {
            return;
        }
        self.reloads += 1;
        log(&format!("player: reloading live pipeline ({why}, reload #{})", self.reloads));
        self.unload();
        self.phase = Phase::Loading;
        self.first_frame_ms = None;
        self.seen_time = false;
        self.last_pos_at = None;
        self.live_fatal = None;
        self.buffering = 0;
        self.paused = false;
        self.video.clear();
        self.load();
    }

    pub fn stop(&mut self) {
        self.unload();
        if self.source == Source::Live {
            self.proxy.stop();
        }
        self.source = Source::None;
        self.phase = Phase::Idle;
    }

    pub fn enter_background(&mut self) {
        if self.background {
            return;
        }
        self.background = true;
        self.unload();
        if self.source == Source::Live {
            self.proxy.stop();
        }
        if matches!(self.phase, Phase::Loading | Phase::Playing) {
            self.phase = Phase::Loading;
            self.start_at = self.position;
            self.load_sent = None;
            self.first_frame_ms = None;
            self.seen_time = false;
            self.last_pos_at = None;
            self.last_event_at = None;
            self.live_fatal = None;
            self.seek_wait = None;
        }
    }

    pub fn return_to_foreground(&mut self) {
        if !self.background {
            return;
        }
        self.background = false;
        if self.phase == Phase::Loading {
            match self.source {
                Source::Live => {
                    // (the proxy counts a new session's skipped breaks from 0)
                    self.seen_skipped = 0;
                    self.generation = self.proxy.switch(&self.login);
                }
                Source::Video { .. } => self.load(),
                Source::None => {} // Still waiting for the catalog or content gate.
            }
        }
    }

    fn unload(&mut self) {
        self.next_seq();
        self.active_load = LoadId(0);
        self.loaded = false;
        self.pending.push(Cmd::Unload);
    }

    pub fn in_break(&self) -> bool {
        self.proxy.in_break()
    }

    /// The commercial break the viewer waits out: every way has it (a recording has none).
    pub fn waiting(&self) -> Option<ot_core::live::Wait> {
        if self.is_vod() {
            return None;
        }
        self.proxy.waiting()
    }

    /// True once per ad break left behind (bolli's "commercial break skipped" notice).
    pub fn skipped_break(&mut self) -> bool {
        let b = self.proxy.skipped();
        if b > self.seen_skipped {
            self.seen_skipped = b;
            return true;
        }
        false
    }

    pub fn tick(&mut self, p: &mut dyn Platform) {
        if !self.background && self.source == Source::Live {
            self.tick_live();
        }
        self.flush(p);
    }

    pub fn flush(&mut self, p: &mut dyn Platform) {
        for cmd in std::mem::take(&mut self.pending) {
            match cmd {
                Cmd::Unload => p.unload(),
                Cmd::Load { id, url, kind, start_s, muted } => {
                    let src = match kind {
                        LoadKind::Live => PlatSource::Live { url: &url },
                        LoadKind::Hls => PlatSource::Hls { url: &url, start_s },
                        LoadKind::File => PlatSource::File { url: &url, start_s },
                    };
                    if let Err(e) = p.load(id, src, muted) {
                        log(&format!("player: {e:#}"));
                        self.loaded = false;
                        self.error = "This video could not be played.".into();
                        self.phase = Phase::Failed;
                    }
                }
                Cmd::SetPaused(paused) => p.set_paused(paused),
                Cmd::Seek(to) => p.seek(to),
            }
        }
        let awake = !self.background && !self.paused && self.loaded && matches!(self.phase, Phase::Playing | Phase::Loading);
        if awake != self.awake_sent {
            self.awake_sent = awake;
            p.keep_awake(awake);
        }
    }

    fn tick_live(&mut self) {
        if matches!(self.phase, Phase::Loading | Phase::Playing) && self.proxy.offline() {
            log(&format!("player: stream ended: {}", self.login));
            self.unload();
            self.proxy.stop();
            self.phase = Phase::Ended;
        }
        // The proxy found no session for the channel (usher refused it): the app tells why (bolli session.ts classify).
        if self.phase == Phase::Loading && !self.proxy.offline() {
            if let Some(e) = self.proxy.error() {
                log(&format!("player: live failed: {e}"));
                self.error = e;
                self.unload();
                self.proxy.stop();
                self.phase = Phase::Failed;
                return;
            }
        }
        let gen = self.proxy.generation();
        if self.phase == Phase::Loading && !self.hold && gen != self.generation && !self.loaded {
            self.generation = gen;
            self.load();
        }
    }

    pub fn on_media(&mut self, id: LoadId, ev: Media) {
        if self.background || id != self.active_load {
            return;
        }
        self.last_event_at = Some(Instant::now());
        match ev {
            Media::Size { w, h, fps } => {
                if (fps - fps.round()).abs() < 0.01 {
                    self.video = format!("{w}x{h}@{}", fps.round() as u32);
                } else {
                    self.video = format!("{w}x{h}@{fps:.2}");
                }
            }
            Media::Playing => {
                if self.phase == Phase::Loading {
                    self.phase = Phase::Playing;
                    self.first_frame_ms = self.load_sent.map(|t| t.elapsed().as_millis());
                    log(&format!("player: playing after {:?} ms", self.first_frame_ms));
                }
            }
            Media::Paused => {
                if self.paused && self.phase == Phase::Loading {
                    self.phase = Phase::Playing;
                }
            }
            Media::Buffering(true) => {
                self.buffering += 1;
            }
            Media::Buffering(false) => {}
            Media::SeekDone => {
                self.seek_wait = None;
            }
            Media::Clock { position_s, duration_s } => {
                if self.is_vod() {
                    let waiting = self.seek_wait.is_some_and(|t| t.elapsed().as_secs() < 8);
                    if position_s.is_finite() && !waiting {
                        self.position = position_s;
                    }
                    if let Some(d) = duration_s {
                        if d > 0.0 {
                            self.duration = d;
                        }
                    }
                } else if position_s.is_finite() && (!self.seen_time || (position_s - self.position).abs() > 0.01) {
                    self.seen_time = true;
                    self.position = position_s;
                    self.last_pos_at = Some(Instant::now());
                }
            }
            Media::Ended => {
                if self.is_vod() {
                    log("player: video ended");
                    self.unload();
                    self.phase = Phase::Ended;
                } else {
                    self.live_fatal = Some("endOfStream".into());
                }
            }
            Media::Failed(msg) => {
                if self.is_vod() {
                    if self.phase == Phase::Loading {
                        self.error = msg;
                        self.unload();
                        self.phase = Phase::Failed;
                    }
                } else if self.phase == Phase::Loading {
                    self.error = msg;
                    self.unload();
                    self.phase = Phase::Failed;
                } else {
                    self.live_fatal = Some(msg);
                }
            }
        }
    }
}
