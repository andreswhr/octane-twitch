//! The local playlist server: a [`LiveSession`] refreshed every ~2 s on its own thread and served on
//! http://127.0.0.1:<port>/ (master.m3u8, live.m3u8, status). The TV's media pipeline reads it; the
//! segments themselves come straight from Twitch's CDN. `Proxy::switch` changes channel in place.

use crate::live::LiveSession;
use crate::twitch::Twitch;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

pub struct State {
    pub session: Option<LiveSession>,
    pub playlist: String,
    pub requests: u64,
    pub started: Instant,
    /// Channel to switch to (taken by the refresher).
    want: Option<String>,
    /// Bumped on every switch: the player must load the stream again.
    pub generation: u64,
    pub fake_break: Option<(Duration, Duration)>,
    pub error: Option<String>,
    /// Whether the published timeline is in a break (kept here: the session is lent to the refresher).
    pub in_break: bool,
    /// The channel is not live (usher: "Can not find channel", or no token): the app moves on.
    pub offline: bool,
    pub breaks: u64,
    /// Bumped by stop/switch: a session lent to the refresher before it is not published again.
    epoch: u64,
    /// The tallest quality the next session picks (bolli quality.ts: Auto is the best up to 1080p).
    pub max_height: u32,
    /// The playing session's qualities (name, height) and the one playing.
    pub qualities: Vec<(String, u32)>,
    pub quality: String,
    /// The signed-in account's token, used only for a subscribers-only stream (live.rs resolve).
    auth: Option<String>,
}

#[derive(Clone)]
pub struct Proxy {
    pub state: Arc<Mutex<State>>,
    pub port: u16,
}

impl Proxy {
    /// Binds 127.0.0.1:`port` and starts the refresher and the server threads.
    pub fn start(tw: Twitch, port: u16, max_height: u32, log: Log) -> anyhow::Result<Proxy> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let state = Arc::new(Mutex::new(State {
            session: None,
            playlist: String::new(),
            requests: 0,
            started: Instant::now(),
            want: None,
            generation: 0,
            fake_break: None,
            error: None,
            in_break: false,
            offline: false,
            breaks: 0,
            epoch: 0,
            max_height,
            qualities: Vec::new(),
            quality: String::new(),
            auth: None,
        }));
        let st = state.clone();
        let lg = log.clone();
        std::thread::Builder::new().name("ot-refresh".into()).spawn(move || refresher(tw, st, lg))?;
        let st = state.clone();
        std::thread::Builder::new().name("ot-http".into()).spawn(move || {
            for conn in listener.incoming() {
                let Ok(stream) = conn else { continue };
                let st = st.clone();
                let lg = log.clone();
                let _ = std::thread::Builder::new().name("ot-client".into()).spawn(move || {
                    if let Err(e) = serve(stream, &st, port) {
                        lg(&format!("http client: {e}"));
                    }
                });
            }
        })?;
        Ok(Proxy { state, port })
    }

    /// Play `login` from now on (the refresher builds the new session; `generation` moves on once it has
    /// segments).
    pub fn switch(&self, login: &str) {
        let mut g = self.state.lock().unwrap();
        g.want = Some(login.to_string());
        g.offline = false;
        g.error = None;
        g.epoch += 1;
    }

    /// Stop serving (leaving the player): no session, empty playlist.
    /// The account (None: signed out): a subscribers-only stream is asked again with it.
    pub fn set_auth(&self, token: Option<String>) {
        self.state.lock().unwrap().auth = token;
    }

    pub fn stop(&self) {
        let mut g = self.state.lock().unwrap();
        g.want = None;
        g.session = None;
        g.epoch += 1;
        g.playlist.clear();
        g.offline = false;
        g.in_break = false;
        g.error = None;
    }

    /// The tallest quality from the next switch on (the player switches again to apply it).
    pub fn set_max_height(&self, h: u32) {
        self.state.lock().unwrap().max_height = h;
    }

    pub fn max_height(&self) -> u32 {
        self.state.lock().unwrap().max_height
    }

    /// The playing stream's qualities (name, height), best first, and the one playing.
    pub fn qualities(&self) -> (Vec<(String, u32)>, String) {
        let g = self.state.lock().unwrap();
        (g.qualities.clone(), g.quality.clone())
    }

    /// Breaks seen in this session (the player's "ad break skipped" notice counts them).
    pub fn breaks(&self) -> u64 {
        self.state.lock().unwrap().breaks
    }

    pub fn master_url(&self) -> String {
        format!("http://127.0.0.1:{}/master.m3u8", self.port)
    }

    pub fn generation(&self) -> u64 {
        self.state.lock().unwrap().generation
    }

    pub fn offline(&self) -> bool {
        self.state.lock().unwrap().offline
    }

    /// Why the last switch found no session ('{login}: {error}'), until the next switch.
    pub fn error(&self) -> Option<String> {
        self.state.lock().unwrap().error.clone()
    }

    pub fn in_break(&self) -> bool {
        self.state.lock().unwrap().in_break
    }
}

fn is_offline(e: &anyhow::Error) -> bool {
    let m = format!("{e:#}");
    m.contains("Can not find channel") || m.contains("offline or no token")
}

fn refresher(mut tw: Twitch, st: Arc<Mutex<State>>, log: Log) {
    loop {
        tw.auth = st.lock().unwrap().auth.clone();
        let want = st.lock().unwrap().want.take();
        if let Some(login) = want {
            let max_height = st.lock().unwrap().max_height;
            let mut s = LiveSession::new(&tw, &login, max_height);
            if let Some((from, len)) = st.lock().unwrap().fake_break {
                let t = Instant::now() + from;
                s.fake_break = Some((t, t + len));
            }
            match s.refresh(&tw) {
                Ok(()) => {
                    log(&format!("session {login}: main {} {}, backup {}, [{}]", s.main.way.player_type, s.main.quality, s.backup_quality(), s.timeline.sketch()));
                    let mut g = st.lock().unwrap();
                    g.playlist = s.timeline.render();
                    g.in_break = s.timeline.in_break();
                    g.breaks = s.timeline.stats.breaks;
                    g.qualities = s.main.variants.clone();
                    g.quality = s.main.quality.clone();
                    g.session = Some(s);
                    g.generation += 1;
                    g.error = None;
                }
                Err(e) => {
                    log(&format!("session {login} failed: {e:#}"));
                    let mut g = st.lock().unwrap();
                    g.offline = is_offline(&e);
                    g.error = Some(format!("{login}: {e:#}"));
                }
            }
        }
        // ~2 s between refreshes (Twitch's segment length), but a channel switch is picked up at once.
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(1900) && st.lock().unwrap().want.is_none() {
            std::thread::sleep(Duration::from_millis(50));
        }
        if st.lock().unwrap().want.is_some() {
            continue;
        }
        // Refresh outside the lock (network), then publish.
        let (mut taken, lent_at) = {
            let mut g = st.lock().unwrap();
            (g.session.take(), g.epoch)
        };
        if let Some(s) = taken.as_mut() {
            let before = s.timeline.stats;
            let r = s.refresh(&tw);
            let after = s.timeline.stats;
            match r {
                Err(e) => {
                    log(&format!("refresh failed: {e:#}"));
                    if is_offline(&e) {
                        st.lock().unwrap().offline = true;
                    }
                }
                Ok(()) if after.main != before.main || after.backup != before.backup || after.ads_dropped != before.ads_dropped => log(&format!(
                    "[{}]{} main={} backup={} ads={} starved={} breaks={}",
                    s.timeline.sketch(),
                    if s.timeline.in_break() { " BREAK" } else { "" },
                    after.main,
                    after.backup,
                    after.ads_dropped,
                    after.starved,
                    after.breaks
                )),
                Ok(()) => {}
            }
        }
        let mut g = st.lock().unwrap();
        if g.session.is_none() && g.want.is_none() && g.epoch == lent_at {
            if let Some(s) = taken {
                g.playlist = s.timeline.render();
                g.in_break = s.timeline.in_break();
                g.breaks = s.timeline.stats.breaks;
                g.session = Some(s);
            }
        }
    }
}

fn serve(mut stream: TcpStream, st: &Arc<Mutex<State>>, port: u16) -> anyhow::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h)? == 0 || h == "\r\n" || h == "\n" {
                break;
            }
        }
        let (status, ctype, body) = if path.starts_with("/master.m3u8") {
            // One variant, declared at the main stream's 1080p60 so the decoder is set up for it
            // (the backup's 360p fits inside the same envelope).
            let b = format!(
                "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=8000000,RESOLUTION=1920x1080,CODECS=\"avc1.4D401F,mp4a.40.2\",FRAME-RATE=60.000\nhttp://127.0.0.1:{port}/live.m3u8\n"
            );
            ("200 OK", "application/vnd.apple.mpegurl", b)
        } else if path.starts_with("/live.m3u8") {
            let mut g = st.lock().unwrap();
            g.requests += 1;
            if g.playlist.is_empty() {
                ("503 Service Unavailable", "text/plain", "starting\n".to_string())
            } else {
                ("200 OK", "application/vnd.apple.mpegurl", g.playlist.clone())
            }
        } else if path.starts_with("/status") {
            let g = st.lock().unwrap();
            let b = match &g.session {
                Some(s) => {
                    let x = s.timeline.stats;
                    serde_json::json!({
                        "login": s.login, "uptime_s": g.started.elapsed().as_secs(), "requests": g.requests,
                        "generation": g.generation, "in_break": s.timeline.in_break(), "sketch": s.timeline.sketch(),
                        "main": x.main, "backup": x.backup, "ads_dropped": x.ads_dropped, "starved": x.starved,
                        "breaks": x.breaks, "main_quality": s.main.quality, "main_resets": s.main.resets(), "backup_quality": s.backup_quality(),
                        "last_error": s.last_error, "error": g.error, "qualities": g.qualities.len(), "max_height": g.max_height,
                    })
                }
                None => serde_json::json!({ "session": null, "error": g.error }),
            }
            .to_string();
            ("200 OK", "application/json", b)
        } else {
            ("404 Not Found", "text/plain", "not found\n".into())
        };
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n{body}",
            body.len()
        )?;
        stream.flush()?;
    }
}

impl Proxy {
    /// Test hook: a simulated break `from` after each session starts, lasting `len`.
    pub fn set_fake_break(&self, from: Duration, len: Duration) {
        self.state.lock().unwrap().fake_break = Some((from, len));
    }
}
