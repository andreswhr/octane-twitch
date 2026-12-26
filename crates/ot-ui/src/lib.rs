//! Shared UI library for Octane for Twitch (`ot-ui`): screens, GLES2 renderer, text layout over
//! `Glyphs`, async image/emote loader, chat, catalog worker, playback state machine, and `Shell`.
//! Platform crates (`ot-webos`, `ot-android`) provide `Platform`, `Glyphs`, and the GLES2 context.

pub mod app;
pub mod catalog;
pub mod chat;
pub mod chatset;
pub mod platform;
pub mod player;
pub mod shell;
pub mod signin;
pub mod ui;
pub mod watch;

pub use ot_core::{chatlayout, prefs};

use std::sync::OnceLock;

static LOG_FN: OnceLock<ot_core::server::Log> = OnceLock::new();

pub fn init_log(logger: ot_core::server::Log) {
    let _ = LOG_FN.set(logger);
}

pub fn log(msg: &str) {
    if let Some(f) = LOG_FN.get() {
        f(msg);
    } else {
        eprintln!("{msg}");
    }
}
