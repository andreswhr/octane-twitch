//! webOS platform backend for media playback (`com.webos.media`), legacy display binding (`libAcbAPI`),
//! screensaver veto (`com.webos.service.tvpower`), Homebrew Channel updates, and system locale over Luna.
//! Split out of `player.rs` so `ot-ui` carries only the platform-neutral playback state machine.

use crate::legacy_plane;
use crate::log;
use crate::luna::Luna;
use ot_ui::platform::{Event, Installer, LoadId, Media, Source};
use std::sync::mpsc::Receiver;
use std::time::Instant;

const TAG_OTHER: u64 = 1;
/// The TV's screensaver asking (bolli core/screensaver.ts).
const TAG_SAVER: u64 = 2;
/// The Homebrew Channel's replies: its configuration and an install's steps.
pub const TAG_HB: u64 = 3;
pub const TAG_UPDATE: u64 = 4;
/// System locale lookup (com.webos.settingsservice/getSystemSettings, localeInfo).
pub const TAG_LOCALE: u64 = 5;
const TAG_LOAD_BIT: u64 = 0x4000_0000;
const TAG_EVENTS_BIT: u64 = 0x8000_0000;
const TAG_SEQ_MASK: u64 = 0x3FFF_FFFF;
const POWER: &str = "luna://com.webos.service.tvpower/power/";
const HB: &str = "luna://org.webosbrew.hbchannel.service/";

pub struct WebosMedia {
    luna: Luna,
    replies: Receiver<(u64, String)>,
    app_id: String,
    window_id: Option<String>,
    media_id: Option<String>,
    /// webOS 3/4, where there is no exported window: the picture's plane, and the video data it waits for.
    plane: Option<legacy_plane::Plane>,
    video_info: Option<serde_json::Value>,
    load_id: LoadId,
    sub_tok: Option<std::ffi::c_ulong>,
    is_vod: bool,
    vod_playing: bool,
    start_s: f64,
    init_seek_wait: Option<Instant>,
    muted: bool,
    paused: bool,
    awake: bool,
    #[cfg(feature = "debug-log")]
    last_clock_log: Option<Instant>,
}

impl WebosMedia {
    pub fn new(luna: Luna, replies: Receiver<(u64, String)>, app_id: &str, window_id: Option<String>) -> Self {
        let m = Self {
            luna,
            replies,
            app_id: app_id.to_string(),
            window_id,
            media_id: None,
            plane: None,
            video_info: None,
            load_id: LoadId(0),
            sub_tok: None,
            is_vod: false,
            vod_playing: false,
            start_s: 0.0,
            init_seek_wait: None,
            muted: false,
            paused: false,
            awake: false,
            #[cfg(feature = "debug-log")]
            last_clock_log: None,
        };
        m.keep_screensaver_away();
        let _ = Luna::helper_call(
            "luna://com.webos.settingsservice/getSystemSettings",
            r#"{"keys":["localeInfo"]}"#,
            TAG_LOCALE,
            false,
        );
        m
    }

    /// Keeps the screensaver away while a picture runs (bolli core/screensaver.ts): LG's screensaver blacks out
    /// everything but a playing video (the chat, the overlay) after a few minutes without a key.
    fn keep_screensaver_away(&self) {
        let p = format!(r#"{{"subscribe":true,"clientName":"{}"}}"#, self.app_id);
        if let Err(e) = Luna::helper_call(&format!("{POWER}registerScreenSaverRequest"), &p, TAG_SAVER, true) {
            log(&format!("screensaver: {e}"));
        }
    }

    fn saver_asked(&mut self, payload: &str) {
        let Some(ts) = ot_core::screensaver::active_timestamp(payload) else {
            if payload.contains("\"returnValue\":false") || !payload.contains("\"state\"") {
                log(&format!("screensaver: {}", payload.replace('\n', "")));
            }
            return;
        };
        let watching = self.awake && self.media_id.is_some();
        let p = format!(r#"{{"clientName":"{}","ack":{},"timestamp":{ts}}}"#, self.app_id, !watching);
        log(&format!("screensaver: asked, {}", if watching { "held (a picture runs)" } else { "let through" }));
        if let Err(e) = Luna::helper_call(&format!("{POWER}responseScreenSaverRequest"), &p, TAG_OTHER, false) {
            log(&format!("screensaver: {e}"));
        }
    }

    pub fn keep_awake(&mut self, on: bool) {
        self.awake = on;
    }

    pub fn check_installer(&mut self, out: &mut Vec<Event>) {
        if Luna::helper_call(&format!("{HB}getConfiguration"), "{}", TAG_HB, false).is_err() {
            out.push(Event::Installer(Installer::Available(false)));
        }
    }

    pub fn install(&mut self, rel: &ot_core::update::Release) -> anyhow::Result<()> {
        let p = serde_json::json!({ "id": self.app_id, "ipkUrl": rel.ipk_url, "ipkHash": rel.sha256, "subscribe": true }).to_string();
        Luna::helper_call(&format!("{HB}install"), &p, TAG_UPDATE, true)
    }

    pub fn load(&mut self, id: LoadId, source: Source<'_>, muted: bool) -> anyhow::Result<()> {
        self.load_id = id;
        self.muted = muted;
        self.paused = false;
        self.plane = None;
        self.video_info = None;
        let (uri, hls, is_vod, start_s) = match source {
            Source::Live { url } => (url, true, false, 0.0),
            Source::Hls { url, start_s } => (url, true, true, start_s),
            Source::File { url, start_s } => (url, false, true, start_s),
        };
        self.is_vod = is_vod;
        self.vod_playing = false;
        self.start_s = start_s;
        self.init_seek_wait = None;
        let seq = id.0 & (TAG_SEQ_MASK as u32);
        #[cfg(feature = "debug-log")]
        log(&format!("player: load seq={seq} hls={hls}"));
        let window_id = self.window_id.as_deref().or_else(|| legacy_plane::Plane::available().then_some("window_id_dummy"));
        let win = window_id.map(|w| format!(r#","windowId":"{w}""#)).unwrap_or_default();
        // As Stremio Origin loads it: the HLS name beside "option" (webOS 5+), none for a file.
        let tr = if hls { r#""mediaTransportType":"HLS","# } else { "" };
        let load = format!(
            r#"{{"uri":{},"type":"media","payload":{{{tr}"option":{{"appId":"{}"{win},"useSeekableRanges":true,"bufferControl":{{"userBufferCtrl":false}}}}}}}}"#,
            serde_json::Value::String(uri.to_string()),
            self.app_id
        );
        self.luna.call("luna://com.webos.media/load", &load, TAG_LOAD_BIT | seq as u64).map(|_| ())
    }

    pub fn unload(&mut self) {
        self.load_id = LoadId(0);
        self.vod_playing = false;
        self.init_seek_wait = None;
        self.plane = None;
        self.video_info = None;
        if let Some(mid) = self.media_id.take() {
            let _ = self.luna.call("luna://com.webos.media/unload", &format!(r#"{{"mediaId":"{mid}"}}"#), TAG_OTHER);
        }
        if let Some(tok) = self.sub_tok.take() {
            self.luna.cancel(tok);
        }
    }

    fn simple(&self, method: &str) {
        if let Some(mid) = &self.media_id {
            let _ = self.luna.call(&format!("luna://com.webos.media/{method}"), &format!(r#"{{"mediaId":"{mid}"}}"#), TAG_OTHER);
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        self.simple(if paused { "pause" } else { "play" });
    }

    pub fn seek(&mut self, to_s: f64) {
        if let Some(mid) = &self.media_id {
            let _ = self.luna.call("luna://com.webos.media/seek", &format!(r#"{{"mediaId":"{mid}","position":{}}}"#, (to_s * 1000.0) as u64), TAG_OTHER);
        } else {
            self.start_s = to_s;
        }
    }

    pub fn poll(&mut self, out: &mut Vec<Event>) {
        while let Ok((tag, payload)) = self.replies.try_recv() {
            match tag {
                tag if tag & TAG_LOAD_BIT != 0 => {
                    let seq = (tag & TAG_SEQ_MASK) as u32;
                    let v: serde_json::Value = serde_json::from_str(&payload).unwrap_or_default();
                    match v["mediaId"].as_str() {
                        Some(mid) if seq != 0 && seq == self.load_id.0 && self.media_id.is_none() => {
                            self.media_id = Some(mid.to_string());
                            self.sub_tok = self.luna.call("luna://com.webos.media/subscribe", &format!(r#"{{"mediaId":"{mid}","subscribe":true}}"#), TAG_EVENTS_BIT | seq as u64).ok();
                            let _ = self.luna.call("luna://com.webos.media/notifyForeground", &format!(r#"{{"connectionId":"{mid}"}}"#), TAG_OTHER);
                            if self.muted {
                                let _ = self.luna.call("luna://com.webos.media/setVolume", &format!(r#"{{"mediaId":"{mid}","volume":0}}"#), TAG_OTHER);
                            }
                            if !self.paused {
                                self.simple("play");
                            }
                            if self.is_vod && self.start_s > 0.0 {
                                self.init_seek_wait = Some(Instant::now());
                                let _ = self.luna.call("luna://com.webos.media/seek", &format!(r#"{{"mediaId":"{mid}","position":{}}}"#, (self.start_s * 1000.0) as u64), TAG_OTHER);
                            }
                            if self.paused {
                                self.simple("pause");
                            }
                        }
                        Some(mid) => {
                            // Left or superseded while it loaded: nobody's pipeline.
                            let _ = self.luna.call("luna://com.webos.media/unload", &format!(r#"{{"mediaId":"{mid}"}}"#), TAG_OTHER);
                        }
                        None => {
                            log(&format!("player: load refused: {}", sanitize_luna_log(&payload)));
                            if seq != 0 && seq == self.load_id.0 {
                                out.push(Event::Media(LoadId(seq), Media::Refused("This video could not be played.".into())));
                            }
                        }
                    }
                }
                tag if tag & TAG_EVENTS_BIT != 0 => {
                    let seq = (tag & TAG_SEQ_MASK) as u32;
                    if seq == 0 || seq != self.load_id.0 {
                        continue;
                    }
                    let v: serde_json::Value = serde_json::from_str(&payload).unwrap_or_default();
                    if v["mediaId"].as_str().is_some_and(|m| Some(m) != self.media_id.as_deref()) {
                        continue;
                    }
                    let id = LoadId(seq);
                    #[cfg(feature = "debug-log")]
                    {
                        let is_clock = (payload.contains("\"currentTime\"")
                            || payload.contains("\"bufferRange\"")
                            || payload.contains("streamingInfo")
                            || payload.contains("subtitlePosition"))
                            && !payload.contains("\"error\"")
                            && !payload.contains("\"errorText\"")
                            && !payload.contains("\"returnValue\":false");
                        let due = !is_clock || self.last_clock_log.is_none_or(|t| t.elapsed().as_secs() >= 10);
                        if due {
                            if is_clock {
                                self.last_clock_log = Some(Instant::now());
                            }
                            let clean: String = sanitize_luna_log(&payload).replace('\n', " ").chars().take(400).collect();
                            log(&format!("ev[{seq}]: {clean}"));
                        }
                    }
                    if let Some(vi) = v.get("videoInfo") {
                        let w = vi["width"].as_u64().unwrap_or(0) as u32;
                        let h = vi["height"].as_u64().unwrap_or(0) as u32;
                        let fps = vi["frameRate"].as_f64().unwrap_or(0.0) as f32;
                        out.push(Event::Media(id, Media::Size { w, h, fps }));
                        if let (Some(plane), Some(mid)) = (&mut self.plane, &self.media_id) {
                            plane.update(mid, vi);
                        }
                        self.video_info = Some(vi.clone());
                    }
                    // ACB refuses the loaded state (errorCode 12) until the pipeline itself has loaded.
                    if v.get("loadCompleted").is_some() && self.window_id.is_none() && self.plane.is_none() {
                        if let Some(mid) = &self.media_id {
                            self.plane = legacy_plane::Plane::attach(&self.app_id, mid);
                            if let (Some(plane), Some(vi)) = (&mut self.plane, &self.video_info) {
                                plane.update(mid, vi);
                            }
                        }
                    }
                    if v.get("playing").is_some() {
                        if self.is_vod {
                            self.vod_playing = true;
                        }
                        out.push(Event::Media(id, Media::Playing));
                    }
                    if self.paused && (v.get("loadCompleted").is_some() || v.get("paused").is_some()) {
                        if self.is_vod {
                            self.vod_playing = true;
                        }
                        out.push(Event::Media(id, Media::Paused));
                    }
                    if v.get("bufferingStart").is_some() {
                        out.push(Event::Media(id, Media::Buffering(true)));
                    }
                    if v.get("bufferingEnd").is_some() {
                        out.push(Event::Media(id, Media::Buffering(false)));
                    }
                    if v.get("error").is_some() {
                        log(&format!("player: event {}", sanitize_luna_log(&payload)));
                    }
                    if self.is_vod {
                        if v["returnValue"] == serde_json::Value::Bool(false) && payload.contains("is not running") {
                            log(&format!("player: video pipeline stopped: {}", sanitize_luna_log(&payload)));
                        }
                        if payload.contains("seekDone") {
                            self.init_seek_wait = None;
                            out.push(Event::Media(id, Media::SeekDone));
                        }
                        let mask_pos = self.init_seek_wait.is_some_and(|t| t.elapsed().as_secs() < 8);
                        let pos = if mask_pos {
                            None
                        } else {
                            ot_core::watchdog::parse_json_num(&payload, "\"currentTime\":").map(|ms| ms / 1000.0)
                        };
                        let dur = ot_core::watchdog::parse_json_num(&payload, "\"duration\":").filter(|&d| d > 0.0).map(|ms| ms / 1000.0);
                        if pos.is_some() || dur.is_some() {
                            out.push(Event::Media(id, Media::Clock { position_s: pos.unwrap_or(f64::NAN), duration_s: dur }));
                        }
                        if payload.contains("endOfStream") {
                            out.push(Event::Media(id, Media::Ended));
                        }
                        if payload.contains("errorText") && !payload.contains("\"No Error\"") && !self.vod_playing {
                            log(&format!("player: video error: {}", sanitize_luna_log(&payload).chars().take(300).collect::<String>()));
                            out.push(Event::Media(id, Media::Failed("This video could not be played.".into())));
                        }
                    } else {
                        if let Some(ms) = ot_core::watchdog::parse_json_num(&payload, "\"currentTime\":") {
                            out.push(Event::Media(id, Media::Clock { position_s: ms / 1000.0, duration_s: None }));
                        }
                        use ot_core::watchdog::{classify_live_event, LiveMediaEvent};
                        match classify_live_event(&payload) {
                            LiveMediaEvent::PipelineDied(msg) | LiveMediaEvent::FatalError(msg) => {
                                let clean = sanitize_luna_log(&msg);
                                log(&format!("player: live error: {clean}"));
                                out.push(Event::Media(id, Media::Failed(clean)));
                            }
                            LiveMediaEvent::Ended => {
                                log("player: live endOfStream");
                                out.push(Event::Media(id, Media::Ended));
                            }
                            LiveMediaEvent::Paused => {
                                log("player: live paused unexpectedly");
                            }
                            _ => {}
                        }
                    }
                }
                TAG_SAVER => self.saver_asked(&payload),
                TAG_LOCALE => {
                    let v: serde_json::Value = serde_json::from_str(&payload).unwrap_or_default();
                    if let Some(loc) = v["settings"]["localeInfo"]["locales"]["UI"].as_str() {
                        out.push(Event::Locale(loc.to_string()));
                    }
                }
                TAG_HB => {
                    let v: serde_json::Value = serde_json::from_str(&payload).unwrap_or_default();
                    let ok = v["returnValue"].as_bool() == Some(true);
                    if !ok {
                        log(&format!("update: no Homebrew Channel: {}", v["errorText"].as_str().unwrap_or("")));
                    }
                    out.push(Event::Installer(Installer::Available(ok)));
                }
                TAG_UPDATE => {
                    let v: serde_json::Value = serde_json::from_str(&payload).unwrap_or_default();
                    let ok = v["returnValue"].as_bool() == Some(true);
                    log(&format!("update: {}", payload.chars().take(200).collect::<String>()));
                    if !ok {
                        let why = match v["errorText"].as_str() {
                            Some(e) if e.starts_with("Invalid file checksum") => ot_core::i18n::tr("The download did not match the release's checksum.").to_string(),
                            Some(e) if !e.is_empty() => e.chars().take(120).collect(),
                            _ => ot_core::i18n::tr("The Homebrew Channel did not install it.").into(),
                        };
                        out.push(Event::Installer(Installer::Failed(why)));
                    } else if v["finished"].as_bool() == Some(true) {
                        out.push(Event::Installer(Installer::Done));
                    } else if let Some(s) = v["statusText"].as_str() {
                        let share = if let Some(p) = v["progress"].as_f64() {
                            Some((p as f32 / 100.0).clamp(0.0, 1.0))
                        } else if s.starts_with("Verifying") || s.starts_with("Installing") {
                            Some(1.0)
                        } else {
                            None
                        };
                        out.push(Event::Installer(Installer::Progress { text: s.to_string(), share }));
                    }
                }
                _ => {
                    if payload.contains("\"returnValue\":false") && !payload.contains("\"No Error\"") {
                        log(&format!("player: call failed: {}", sanitize_luna_log(&payload)));
                    }
                }
            }
        }
        if let Some(plane) = &mut self.plane {
            plane.tick();
        }
    }
}

/// Strips query strings from any HTTP(S) URLs embedded in Luna payloads before logging.
fn sanitize_luna_log(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("http://").or_else(|| rest.find("https://")) {
        out.push_str(&rest[..i]);
        let url_part = &rest[i..];
        let end = url_part.find(|c: char| c.is_whitespace() || matches!(c, '"' | '}' | '\\')).unwrap_or(url_part.len());
        let url = &url_part[..end];
        out.push_str(ot_core::http::strip_query(url));
        rest = &url_part[end..];
    }
    out.push_str(rest);
    out
}
