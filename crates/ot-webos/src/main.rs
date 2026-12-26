//! octane-twitch (webOS): SDL2 + GLES2 host for `ot-ui`, with exported video window, legacy ACB
//! plane, Luna Service playback, screensaver veto and Homebrew Channel updates.
//! Logs: /tmp/octane-twitch/app.log; status: /tmp/octane-twitch/status.json.
//! Launch params (JSON, argv[1], under "parameters"): {"channel":"login"} opens that channel's player at once.

#[allow(dead_code)]
mod ffi;
mod glyphs;
mod legacy_plane;
mod luna;
mod media;
mod plane;

use ffi::*;
use ot_ui::app::Key;
use ot_ui::platform::{Caps, Event, LoadId, Platform, Source};
use ot_ui::shell::{Shell, Start, Turn};
use std::ffi::c_char;
use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const APP_ID: &str = "io.github.andreswhr.octane.twitch";
const DIR: &str = "/tmp/octane-twitch";
const LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;

static LOG: Mutex<Option<(std::fs::File, u64)>> = Mutex::new(None);
#[cfg(feature = "debug-log")]
const LOG_RING_MAX: usize = 1000;
#[cfg(feature = "debug-log")]
static LOG_RING: Mutex<std::collections::VecDeque<String>> = Mutex::new(std::collections::VecDeque::new());
#[cfg(feature = "debug-log")]
static LAST_STATUS: Mutex<String> = Mutex::new(String::new());

fn format_log_line(msg: &str) -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    format!("{:02}:{:02}:{:02}.{:03} {msg}\n", (t / 3_600_000) % 24, (t / 60_000) % 60, (t / 1000) % 60, t % 1000)
}

#[cfg(feature = "debug-log")]
fn push_ring(line: &str) {
    if let Ok(mut r) = LOG_RING.try_lock() {
        if r.len() >= LOG_RING_MAX {
            r.pop_front();
        }
        r.push_back(line.to_string());
    }
}

pub(crate) fn log(msg: &str) {
    let line = format_log_line(msg);
    eprint!("{line}");
    #[cfg(feature = "debug-log")]
    push_ring(&line);
    let mut g = LOG.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((f, written)) = g.as_mut() {
        if *written + line.len() as u64 > LOG_MAX_BYTES {
            let _ = f.flush();
            let _ = std::fs::rename(format!("{DIR}/app.log"), format!("{DIR}/app.log.1"));
            *g = std::fs::File::create(format!("{DIR}/app.log")).ok().map(|nf| (nf, 0));
        }
    }
    if let Some((f, written)) = g.as_mut() {
        if f.write_all(line.as_bytes()).is_ok() {
            *written += line.len() as u64;
        }
    }
}

fn main() {
    let _ = std::fs::create_dir_all(DIR);
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = std::fs::File::create(format!("{DIR}/app.log")).ok().map(|f| (f, 0));
    std::panic::set_hook(Box::new(|p| {
        let line = format_log_line(&format!("PANIC: {p}"));
        eprint!("{line}");
        #[cfg(feature = "debug-log")]
        push_ring(&line);
        if let Ok(mut g) = LOG.try_lock() {
            if let Some((f, written)) = g.as_mut() {
                if f.write_all(line.as_bytes()).is_ok() {
                    *written += line.len() as u64;
                }
            }
        }
    }));
    if let Err(e) = run() {
        log(&format!("fatal: {e:#}"));
        std::process::exit(1);
    }
}

/// The app's own folder (fonts, the saved sign-in).
fn app_dir() -> std::path::PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(|| ".".into())
}

fn key_of(ev: &SdlEvent) -> Option<Key> {
    // webOS: scancode at +20 (D-pad 82/81/80/79, OK 40, BACK 482), SDL keysym at +24. Media keys as Stremio Origin
    // plat_webos.c reads them: LG's own Play button 450, FF 451, REW 452; Pause is SDL's PAUSE; Play (web 415) and the
    // single play/pause key both arrive as AUDIOPLAY and cannot be told apart, so that one toggles.
    let (sc, sym) = (ev.u32_at(20), ev.u32_at(24));
    Some(match (sc, sym) {
        (82, _) | (_, 0x4000_0052) => Key::Up,
        (81, _) | (_, 0x4000_0051) => Key::Down,
        (80, _) | (_, 0x4000_0050) => Key::Left,
        (79, _) | (_, 0x4000_004F) => Key::Right,
        (40, _) | (_, 13) | (_, 0x4000_0058) => Key::Ok,
        (482, _) | (461, _) | (_, 0x4000_010E) | (_, 27) | (_, 8) => Key::Back,
        (450, _) => Key::Play,
        (72, _) | (_, 0x4000_0048) => Key::Pause,
        (261, _) | (_, 0x4000_0105) => Key::PlayPause,
        (451, _) | (286, _) | (_, 0x4000_011E) => Key::FastForward,
        (452, _) | (285, _) | (_, 0x4000_011D) => Key::Rewind,
        _ => return None,
    })
}

struct WebosPlatform {
    win: *mut std::ffi::c_void,
    caps: Caps,
    media: media::WebosMedia,
    visibility: Visibility,
    events: Vec<Event>,
}

impl WebosPlatform {
    fn new(win: *mut std::ffi::c_void, luna: luna::Luna, replies: std::sync::mpsc::Receiver<(u64, String)>, window_id: Option<String>) -> Self {
        Self {
            win,
            caps: Caps {
                movable_video: plane::available(),
                self_update: true,
                pointer: true,
            },
            media: media::WebosMedia::new(luna, replies, APP_ID, window_id),
            visibility: Visibility::default(),
            events: Vec::new(),
        }
    }

    fn poll_sdl(&mut self) {
        let mut ev = SdlEvent([0; 56]);
        while unsafe { SDL_PollEvent(&mut ev) } != 0 {
            if let Some(active) = self.visibility.update(&ev) {
                self.events.push(Event::Visible(active));
            }
            match ev.kind() {
                SDL_QUIT => self.events.push(Event::Quit),
                _ if !self.visibility.active() => {}
                SDL_KEYDOWN => {
                    if ev.u32_at(20) == 505 {
                        self.events.push(Event::Quit); // EXIT
                    } else if let Some(k) = key_of(&ev) {
                        self.events.push(Event::KeyDown(k));
                    }
                }
                SDL_KEYUP => {
                    if let Some(k) = key_of(&ev) {
                        self.events.push(Event::KeyUp(k));
                    }
                }
                SDL_MOUSEMOTION | SDL_MOUSEBUTTONDOWN => {
                    let (mut ww, mut wh) = (0, 0);
                    unsafe { SDL_GetWindowSize(self.win, &mut ww, &mut wh) };
                    let (sx, sy) = (1920.0 / ww.max(1) as f32, 1080.0 / wh.max(1) as f32);
                    let click = ev.kind() == SDL_MOUSEBUTTONDOWN;
                    if click && ev.0[16] != 1 {
                        continue; // the left button only
                    }
                    let (x, y) = (ev.i32_at(20) as f32 * sx, ev.i32_at(24) as f32 * sy);
                    self.events.push(Event::Pointer { x, y, click });
                }
                SDL_MOUSEWHEEL => {
                    let dy = ev.i32_at(20);
                    if dy != 0 {
                        self.events.push(Event::Wheel { up: dy < 0 });
                    }
                }
                SDL_TEXTINPUT => self.events.push(Event::Text(ev.text())),
                _ => {}
            }
        }
    }
}

impl Platform for WebosPlatform {
    fn caps(&self) -> Caps {
        self.caps
    }

    fn load(&mut self, id: LoadId, source: Source<'_>, muted: bool) -> anyhow::Result<()> {
        self.media.load(id, source, muted)
    }

    fn unload(&mut self) {
        self.media.unload();
    }

    fn set_paused(&mut self, paused: bool) {
        self.media.set_paused(paused);
    }

    fn seek(&mut self, to_s: f64) {
        self.media.seek(to_s);
    }

    fn place_video(&mut self, x: i32, y: i32, w: i32, h: i32) {
        plane::set(x, y, w, h);
    }

    fn keyboard(&mut self, open: bool) {
        unsafe {
            if open {
                SDL_StartTextInput();
            } else {
                SDL_StopTextInput();
            }
        }
    }

    fn show_cursor(&mut self, on: bool) {
        unsafe { SDL_ShowCursor(if on { SDL_ENABLE } else { SDL_DISABLE }) };
    }

    fn keep_awake(&mut self, on: bool) {
        self.media.keep_awake(on);
    }

    fn check_installer(&mut self) {
        self.media.check_installer(&mut self.events);
    }

    fn install(&mut self, rel: &ot_core::update::Release) -> anyhow::Result<()> {
        self.media.install(rel)
    }

    fn poll(&mut self, out: &mut Vec<Event>) {
        self.poll_sdl();
        self.media.poll(&mut self.events);
        out.append(&mut self.events);
    }
}

fn run() -> anyhow::Result<()> {
    let launch: serde_json::Value = std::env::args().nth(1).and_then(|a| serde_json::from_str(&a).ok()).unwrap_or_default();
    let params = launch.get("parameters").cloned().unwrap_or(launch.clone());

    unsafe {
        SDL_SetHint(cstr("SDL_WEBOS_ACCESS_POLICY_KEYS_BACK").as_ptr(), cstr("true").as_ptr());
        SDL_SetHint(cstr("SDL_WEBOS_ACCESS_POLICY_KEYS_EXIT").as_ptr(), cstr("true").as_ptr());
        // SDL-webOS can also register with tvpower. Let our playback-aware client decide when to veto.
        SDL_SetHint(cstr("SDL_VIDEO_ALLOW_SCREENSAVER").as_ptr(), cstr("1").as_ptr());
        anyhow::ensure!(SDL_Init(SDL_INIT_VIDEO) == 0, "SDL_Init: {}", sdl_error());
        SDL_GL_SetAttribute(SDL_GL_CONTEXT_PROFILE_MASK, SDL_GL_CONTEXT_PROFILE_ES);
        SDL_GL_SetAttribute(SDL_GL_CONTEXT_MAJOR_VERSION, 2);
        SDL_GL_SetAttribute(SDL_GL_ALPHA_SIZE, 8);
    }
    let win = unsafe { SDL_CreateWindow(cstr("octane-twitch").as_ptr(), 0, 0, 1920, 1080, SDL_WINDOW_OPENGL | SDL_WINDOW_FULLSCREEN) };
    anyhow::ensure!(!win.is_null(), "SDL_CreateWindow: {}", sdl_error());
    let ctx = unsafe { SDL_GL_CreateContext(win) };
    anyhow::ensure!(!ctx.is_null(), "SDL_GL_CreateContext: {}", sdl_error());
    unsafe { SDL_GL_SetSwapInterval(1) };
    let window_id = exported_window();
    log(&format!("exported window: {window_id:?}"));

    let (lunah, replies) = luna::Luna::open(APP_ID)?;
    log(&format!("luna registered as {}", lunah.name));
    let mut plat = WebosPlatform::new(win, lunah, replies, window_id);

    let font = app_dir().join("inter.ttf");
    let glyphs = Box::new(glyphs::SdlGlyphs::new(&font.to_string_lossy())?);
    let data_dir = app_dir().join("data");
    let logger: ot_core::server::Log = std::sync::Arc::new(|m: &str| log(m));
    let mut shell = Shell::new(Start { data_dir, params, log: logger }, glyphs, &mut plat, 1920, 1080)?;

    #[cfg(feature = "debug-log")]
    {
        let log_reader = std::sync::Arc::new(|| {
            let r = LOG_RING.lock().unwrap_or_else(|e| e.into_inner());
            let mut out = String::new();
            for line in r.iter() {
                out.push_str(line);
            }
            out
        });
        let status_reader = std::sync::Arc::new(|| LAST_STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone());
        shell.set_debug(log_reader, status_reader);
    }

    let mut last_status = Instant::now();
    loop {
        match shell.frame(&mut plat) {
            Turn::Drawn => {
                unsafe { SDL_GL_SwapWindow(win) };
                if last_status.elapsed() >= Duration::from_secs(1) {
                    last_status = Instant::now();
                    let st_s = shell.status_json(rss_kb());
                    #[cfg(feature = "debug-log")]
                    {
                        *LAST_STATUS.lock().unwrap_or_else(|e| e.into_inner()) = st_s.clone();
                    }
                    let _ = std::fs::write(format!("{DIR}/status.json"), st_s);
                }
            }
            Turn::Background => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Turn::Quit => break,
        }
    }
    log("quit");
    shell.stop(&mut plat);
    std::thread::sleep(Duration::from_millis(300));
    unsafe { SDL_Quit() };
    Ok(())
}

/// webOS 5+: the exported window the media pipeline renders into, covering the whole screen.
fn exported_window() -> Option<String> {
    type Create = unsafe extern "C" fn(i32) -> *const c_char;
    type Set = unsafe extern "C" fn(*const c_char, *mut SdlRect, *mut SdlRect) -> u32;
    unsafe {
        let me = dlopen(std::ptr::null(), RTLD_NOW);
        let create: Create = sym(me, "SDL_webOSCreateExportedWindow")?;
        let set: Option<Set> = sym(me, "SDL_webOSSetExportedWindow");
        let id = create(0);
        if id.is_null() {
            return None;
        }
        let id_s = std::ffi::CStr::from_ptr(id).to_string_lossy().into_owned();
        if let Some(set) = set {
            let mut src = SdlRect { x: 0, y: 0, w: 1920, h: 1080 };
            let mut dst = SdlRect { x: 0, y: 0, w: 1920, h: 1080 };
            set(id, &mut src, &mut dst);
        }
        if let Some(set) = set {
            plane::init(&id_s, set);
        }
        Some(id_s).filter(|s| !s.is_empty())
    }
}

fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()))
        .unwrap_or(0)
}
