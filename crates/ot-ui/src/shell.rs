//! Shared main-loop turn (`Shell`) driven by both `ot-webos` (SDL2) and `ot-android` (GLSurfaceView).
//! Owns the proxy, catalog worker, player state machine, app screens, GLES2 renderer, text and image caches.

use crate::app::App;
#[cfg(feature = "test-hooks")]
use crate::app::Key;
use crate::catalog::Catalog;
use crate::platform::{Caps, Event, Platform};
use crate::player::Player;
use crate::ui::gfx::Gfx;
use crate::ui::images::Images;
use crate::ui::text::{Glyphs, Text};
use crate::{init_log, log};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const CURSOR_HIDE_AFTER: Duration = Duration::from_secs(3);

pub struct Start {
    pub data_dir: PathBuf,
    /// Launch parameters (webOS: argv[1]; Android: the intent's extras).
    pub params: serde_json::Value,
    pub log: ot_core::server::Log,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Turn {
    Drawn,
    Background,
    Quit,
}

#[cfg(feature = "test-hooks")]
enum Step {
    Key(Key, u8),
    Pointer(f32, f32, bool),
    Wait,
}

pub struct Shell {
    caps: Caps,
    w: i32,
    h: i32,
    gfx: Gfx,
    text: Text,
    images: Images,
    player: Player,
    catalog: Catalog,
    app: App,
    #[cfg(feature = "test-hooks")]
    _lanprobe: Option<ot_core::dlserve::DlServer>,
    #[cfg(feature = "test-hooks")]
    script: std::collections::VecDeque<Step>,
    #[cfg(feature = "test-hooks")]
    next_key: Instant,
    #[cfg(feature = "test-hooks")]
    key_ms: u64,
    t0: Instant,
    last: Instant,
    fps_n: u32,
    fps_t: Instant,
    fps: f32,
    visible: bool,
    cursor_visible: bool,
    last_pointer_at: Option<Instant>,
    motion: ot_core::pointer::PointerMotion,
    events: Vec<Event>,
}

impl Shell {
    /// Needs a current GLES2 context.
    pub fn new(start: Start, glyphs: Box<dyn Glyphs>, p: &mut dyn Platform, w: i32, h: i32) -> anyhow::Result<Shell> {
        init_log(start.log.clone());
        let params = start.params;
        log(&format!("start, params {params}"));

        let gfx = Gfx::new(w, h)?;
        let text = Text::new(glyphs);
        let images = Images::new(4);

        let cfg = ot_core::config::Config::default();
        let mut proxy = None;
        for port in 8089..8099 {
            match ot_core::server::Proxy::start(ot_core::twitch::Twitch::new(cfg.clone(), None), port, 1080, start.log.clone()) {
                Ok(px) => {
                    proxy = Some(px);
                    break;
                }
                Err(e) => log(&format!("port {port}: {e}")),
            }
        }
        let proxy = proxy.ok_or_else(|| anyhow::anyhow!("no free port for the proxy"))?;
        let mut player = Player::new(proxy);
        #[cfg(feature = "test-hooks")]
        {
            let secs_opt = |v: Option<f64>| Duration::from_secs_f64(v.filter(|x| x.is_finite() && *x >= 0.0).unwrap_or(0.0));
            if let Some(b) = params["fake_break"].as_array() {
                player.proxy.set_fake_break(secs_opt(b.first().and_then(|v| v.as_f64())), secs_opt(b.get(1).and_then(|v| v.as_f64())));
            }
            player.proxy.set_told_target(params["target"].as_u64());
            player.proxy.set_fake_all(params["fake_all"].as_bool() == Some(true));
            if let Some(b) = params["fake_stuck"].as_array() {
                player.proxy.set_fake_stuck(secs_opt(b.first().and_then(|v| v.as_f64())), secs_opt(b.get(1).and_then(|v| v.as_f64())));
            }
            if let Some(at) = params["fake_error"].as_f64().filter(|x| x.is_finite() && *x >= 0.0) {
                player.proxy.set_fake_error(Duration::from_secs_f64(at));
            }
            if params["allow_repeats"].as_bool() == Some(true) {
                player.proxy.set_allow_repeats(true);
            }
        }

        let _ = std::fs::create_dir_all(&start.data_dir);
        let saved = ot_core::profile::load(&start.data_dir);
        let restore_failed = saved.is_err();
        let (token, account) = match saved {
            Ok(Some(saved)) => (Some(saved.token), Some(saved.login)),
            Ok(None) => (None, None),
            Err(e) => {
                log(&format!("restoring saved sign-in failed: {:?}", e.kind()));
                (None, None)
            }
        };
        log(&format!("signed in: {}", token.is_some()));
        #[cfg(feature = "test-hooks")]
        {
            crate::catalog::FAIL_LISTS.store(params["fail_lists"].as_u64().unwrap_or(0) as u32, std::sync::atomic::Ordering::Relaxed);
            crate::catalog::FAIL_REFUSED.store(params["fail_refused"].as_bool().unwrap_or(false), std::sync::atomic::Ordering::Relaxed);
        }
        player.proxy.set_auth(token.clone());
        let catalog = Catalog::start(token.clone());
        #[cfg(feature = "test-hooks")]
        let _lanprobe = (params["lanprobe"].as_bool() == Some(true))
            .then(|| {
                match ot_core::dlserve::DlServer::start(token.clone(), Duration::from_secs(600), start.log.clone()) {
                    Ok(s) => {
                        log(&format!("lanprobe: {}", s.url));
                        Ok(s)
                    }
                    Err(e) => {
                        log(&format!("lanprobe: error: {e:#}"));
                        Err(e)
                    }
                }
            })
            .and_then(Result::ok);

        let caps = p.caps();
        let mut app = App::new(&catalog, &start.data_dir, account, token, caps);
        app.apply_lang();
        if restore_failed {
            app.toast(ot_core::i18n::tr("Octane couldn't read your saved sign-in. You can sign in again in Settings."));
        }
        player.silent = params["mute"].as_bool().unwrap_or(false);
        #[cfg(feature = "say-hook")]
        {
            app.say = params["say"].as_str().map(str::to_string);
        }
        #[cfg(feature = "test-hooks")]
        {
            if params["mature"].as_bool() == Some(true) {
                app.warn_mature();
            }
            if params["prefs"].is_object() {
                app.prefs_for_run(&params["prefs"]);
            }
            app.fake_stalls(params["stalls"].as_u64().unwrap_or(0) as u32);
            if params["chatsettings"].as_bool() == Some(true) {
                app.open_chat_settings();
            }
            if let Some(u) = params["manifest"].as_str() {
                app.set_manifest_url(u);
            }
        }
        app.apply_lang();
        app.set_ads(&player);
        app.tell_use_account(&catalog);
        let opens_something = ["channel", "profile", "search", "video", "clip", "tab"].iter().any(|k| !params[*k].is_null());
        app.update_start(&catalog, opens_something);
        if let Some(tab) = params["tab"].as_str() {
            app.open_tab(tab, &catalog);
        }
        if let Some(c) = params["channel"].as_str() {
            app.open_channel(c, &mut player, &catalog);
        }
        if let Some(c) = params["profile"].as_str() {
            app.open_page(c, &catalog);
        }
        if let Some(c) = params["search"].as_str() {
            app.open_search(c, &catalog);
        }
        if let Some(v) = params["video"].as_str() {
            app.open_video(v, params["login"].as_str().unwrap_or_default(), params["at"].as_u64().unwrap_or(0), &mut player, &catalog);
        }
        if let Some(c) = params["clip"].as_str() {
            app.open_clip(c, params["login"].as_str().unwrap_or_default(), &mut player, &catalog);
        }

        #[cfg(feature = "test-hooks")]
        let script: std::collections::VecDeque<Step> = params["keys"]
            .as_str()
            .unwrap_or_default()
            .split(',')
            .filter_map(|k| {
                let k = k.trim();
                if let Some(rest) = k.strip_prefix("move:").or_else(|| k.strip_prefix("click:")) {
                    let click = k.starts_with("click:");
                    let mut parts = rest.split(':');
                    let x: f32 = parts.next()?.parse().ok()?;
                    let y: f32 = parts.next()?.parse().ok()?;
                    return Some(Step::Pointer(x, y, click));
                }
                match k {
                    "up" => Some(Step::Key(Key::Up, 3)),
                    "down" => Some(Step::Key(Key::Down, 3)),
                    "left" => Some(Step::Key(Key::Left, 3)),
                    "right" => Some(Step::Key(Key::Right, 3)),
                    "ok" => Some(Step::Key(Key::Ok, 3)),
                    "okdown" => Some(Step::Key(Key::Ok, 1)),
                    "okup" => Some(Step::Key(Key::Ok, 2)),
                    "back" => Some(Step::Key(Key::Back, 3)),
                    "play" => Some(Step::Key(Key::Play, 3)),
                    "pause" => Some(Step::Key(Key::Pause, 3)),
                    "playpause" => Some(Step::Key(Key::PlayPause, 3)),
                    "ff" => Some(Step::Key(Key::FastForward, 3)),
                    "rew" => Some(Step::Key(Key::Rewind, 3)),
                    "wait" => Some(Step::Wait),
                    _ => None,
                }
            })
            .collect();

        Ok(Shell {
            caps,
            w,
            h,
            gfx,
            text,
            images,
            player,
            catalog,
            app,
            #[cfg(feature = "test-hooks")]
            _lanprobe,
            #[cfg(feature = "test-hooks")]
            script,
            #[cfg(feature = "test-hooks")]
            next_key: Instant::now() + Duration::from_secs(8),
            #[cfg(feature = "test-hooks")]
            key_ms: params["key_ms"].as_u64().unwrap_or(2500),
            t0: Instant::now(),
            last: Instant::now(),
            fps_n: 0,
            fps_t: Instant::now(),
            fps: 0.0,
            visible: true,
            cursor_visible: true,
            last_pointer_at: None,
            motion: ot_core::pointer::PointerMotion::default(),
            events: Vec::new(),
        })
    }

    #[cfg(feature = "debug-log")]
    pub fn set_debug(
        &self,
        log_reader: std::sync::Arc<dyn Fn() -> String + Send + Sync>,
        status_reader: std::sync::Arc<dyn Fn() -> String + Send + Sync>,
    ) {
        self.player.proxy.set_debug(log_reader, status_reader);
        log(&format!("debug-log enabled: http://127.0.0.1:{}/debug/log and /debug/status", self.player.proxy.port));
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.gfx.resize(w, h);
    }

    /// Events, player, app, drawing. The platform swaps the buffers after it when `Turn::Drawn`.
    pub fn frame(&mut self, p: &mut dyn Platform) -> Turn {
        self.events.clear();
        p.poll(&mut self.events);
        let events = std::mem::take(&mut self.events);
        for ev in events {
            match ev {
                Event::Quit => self.app.quit = true,
                Event::Visible(active) => {
                    if active != self.visible {
                        self.visible = active;
                        if active {
                            self.player.return_to_foreground();
                            self.last = Instant::now();
                        } else {
                            self.app.enter_background(&self.player);
                            self.player.enter_background();
                            self.last_pointer_at = None;
                            self.motion = Default::default();
                            if self.caps.pointer && !self.cursor_visible {
                                p.show_cursor(true);
                                self.cursor_visible = true;
                            }
                        }
                    }
                }
                Event::ContextLost => {
                    if let Err(e) = self.rebuild_gl() {
                        log(&format!("gl rebuild failed: {e:#}"));
                    }
                }
                Event::Media(id, m) => self.player.on_media(id, m),
                Event::Locale(loc) => self.app.on_locale(&loc),
                Event::Installer(inst) => self.app.on_installer(inst),
                _ if !self.visible => {}
                Event::KeyDown(k) => {
                    if self.caps.pointer && self.app.can_hide_cursor() && self.cursor_visible && self.last_pointer_at.is_some() {
                        p.show_cursor(false);
                        self.cursor_visible = false;
                    }
                    self.app.key_down(k, &mut self.player, &self.catalog);
                }
                Event::KeyUp(k) => self.app.key_up(k, &mut self.player, &self.catalog),
                Event::Text(s) => self.app.text(&s),
                Event::Compose(v) => self.app.set_compose(v),
                Event::Pointer { x, y, click } => {
                    if !self.motion.accept(x, y, click) {
                        continue;
                    }
                    self.last_pointer_at = Some(Instant::now());
                    let wake_only = self.caps.pointer && click && !self.cursor_visible && self.app.can_hide_cursor();
                    if self.caps.pointer && !self.cursor_visible {
                        p.show_cursor(true);
                        self.cursor_visible = true;
                    }
                    if wake_only {
                        self.app.show_overlay();
                    } else {
                        self.app.pointer(x, y, click, &mut self.player, &self.catalog);
                    }
                }
                Event::Wheel { up } => {
                    self.last_pointer_at = Some(Instant::now());
                    if self.caps.pointer && !self.cursor_visible {
                        p.show_cursor(true);
                        self.cursor_visible = true;
                    }
                    self.app.wheel(up, &mut self.player, &self.catalog);
                }
            }
        }
        if self.app.quit {
            return Turn::Quit;
        }
        if !self.visible {
            self.background(p);
            return Turn::Background;
        }
        #[cfg(feature = "test-hooks")]
        if !self.script.is_empty() && Instant::now() >= self.next_key {
            self.next_key = Instant::now() + Duration::from_millis(self.key_ms);
            match self.script.pop_front() {
                Some(Step::Key(k, how)) => {
                    log(&format!("script key {k:?} ({})", ["", "down", "up", "tap"][how as usize]));
                    if how & 1 != 0 {
                        self.app.key_down(k, &mut self.player, &self.catalog);
                    }
                    if how & 2 != 0 {
                        self.app.key_up(k, &mut self.player, &self.catalog);
                    }
                    log(&format!("  -> {}", self.app.focus_state()));
                }
                Some(Step::Pointer(x, y, click)) => {
                    log(&format!("script pointer {x:.0},{y:.0} click {click}"));
                    self.app.pointer(x, y, click, &mut self.player, &self.catalog);
                    log(&format!("  -> {}", self.app.focus_state()));
                }
                Some(Step::Wait) | None => {}
            }
        }
        while let Ok(m) = self.catalog.rx.try_recv() {
            self.app.on_msg(m);
        }
        self.player.tick(p);
        let dt = self.last.elapsed().as_secs_f32().min(0.1);
        self.last = Instant::now();
        if let Some(t) = self.app.proxy_auth.take() {
            self.player.proxy.set_auth(t);
        }
        self.app.set_ads(&self.player);
        self.app.tick(&mut self.player, &self.catalog, p, dt);
        self.player.flush(p);
        if self.caps.pointer {
            if !self.app.can_hide_cursor() && !self.cursor_visible {
                p.show_cursor(true);
                self.cursor_visible = true;
            } else if self.app.can_hide_cursor() && self.cursor_visible && self.last_pointer_at.is_some_and(|t| t.elapsed() >= CURSOR_HIDE_AFTER) {
                p.show_cursor(false);
                self.cursor_visible = false;
            }
        }
        self.images.pump(3);

        self.gfx.begin(self.app.clear());
        self.app.draw(&mut self.gfx, &mut self.text, &mut self.images, &self.player);
        self.gfx.end();
        self.text.end_frame();

        self.fps_n += 1;
        if self.fps_t.elapsed() >= Duration::from_secs(1) {
            self.fps = self.fps_n as f32 / self.fps_t.elapsed().as_secs_f32();
            self.fps_n = 0;
            self.fps_t = Instant::now();
        }
        if self.app.quit {
            Turn::Quit
        } else {
            Turn::Drawn
        }
    }

    /// Playback and chat only, with no GL (in the background).
    pub fn background(&mut self, p: &mut dyn Platform) {
        self.player.tick(p);
        self.app.drain_background_chat();
    }

    /// Stops playback and flushes the unload to the platform before exit.
    pub fn stop(&mut self, p: &mut dyn Platform) {
        self.player.stop();
        self.player.flush(p);
    }

    /// Updates mute state (used when Android relaunches the singleTask activity with a new intent).
    pub fn set_silent(&mut self, silent: bool) {
        self.player.silent = silent;
    }

    /// Stops playback and discards GL handles without calling `glDelete*` (for destruction off the GL thread).
    pub fn destroy_without_gl(&mut self, p: &mut dyn Platform) {
        self.stop(p);
        self.app.discard_gl();
        self.text.discard_gl();
        self.images.discard_gl();
        self.gfx.discard_gl_in_place();
    }

    /// Recreates all GLES2 objects after an EGL context loss without calling `glDelete*` on dead IDs.
    fn rebuild_gl(&mut self) -> anyhow::Result<()> {
        log("gl: rebuilding after context loss");
        self.app.discard_gl();
        self.text.discard_gl();
        self.images.discard_gl();
        let old_gfx = std::mem::replace(&mut self.gfx, Gfx::new(self.w, self.h)?);
        old_gfx.discard_without_delete();
        Ok(())
    }

    pub fn status_json(&self, rss_kb: u64) -> String {
        serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "debug": cfg!(feature = "debug-log"),
            "t_s": self.t0.elapsed().as_secs(),
            "screen": self.app.screen_name(),
            "phase": format!("{:?}", self.player.phase),
            "channel": self.player.login,
            "video": self.player.video,
            "first_frame_ms": self.player.first_frame_ms,
            "buffering": self.player.buffering,
            "in_break": self.player.in_break(),
            "behind_s": self.player.proxy.behind().as_secs_f64(),
            "waiting": self.player.waiting().map(|w| w.line(Instant::now())),
            "ui_fps": self.fps,
            "draw_calls": self.gfx.draw_calls,
            "rss_kb": rss_kb,
            "pos": self.player.position,
            "dur": self.player.duration,
            "paused": self.player.paused,
            "reloads": self.player.reloads,
            "seen_time": self.player.seen_time,
            "media_id": self.player.media_id_present(),
            "last_event_age_s": self.player.last_event_at.map(|t| t.elapsed().as_secs()),
            "last_pos_age_s": self.player.last_pos_at.map(|t| t.elapsed().as_secs()),
        })
        .to_string()
    }
}
