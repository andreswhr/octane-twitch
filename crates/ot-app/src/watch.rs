//! Watch time and channel points while a live stream plays for a signed-in viewer (bolli player/watch-time.ts,
//! api/points.ts): a minute-watched event to Twitch's analytics (spade) for every minute played, as Twitch's TV app
//! sends it (this is what Twitch counts watch time and points from), the balance shown, and, when Settings' Channel
//! Points Bonus is on, the bonus Twitch offers claimed (every BONUS_EVERY minutes until one is, then BONUS_AFTER_CLAIM
//! after each). Only time that plays counts. The token is never logged.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ot_core::points::{self, WatchTimeSchedule};
use ot_core::twitch::Twitch;

pub enum Up {
    Balance(u64),
    /// Points a claimed bonus gave.
    Claimed(u64),
}

pub struct Watch {
    stop: Arc<AtomicBool>,
    pub playing: Arc<AtomicBool>,
    pub claim: Arc<AtomicBool>,
    rx: Receiver<Up>,
    pub channel: String,
    pub balance: Option<u64>,
}

/// Spade takes the JSON list of events in base64 as a form's data field.
fn b64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

impl Watch {
    pub fn start(login: &str, token: String, claim: bool) -> Watch {
        let stop = Arc::new(AtomicBool::new(false));
        let playing = Arc::new(AtomicBool::new(false));
        let claim_on = Arc::new(AtomicBool::new(claim));
        let (tx, rx) = channel();
        let (st, pl, cl, ch) = (stop.clone(), playing.clone(), claim_on.clone(), login.to_string());
        if let Err(e) = std::thread::Builder::new()
            .name("ot-watch".into())
            .spawn(move || {
                let mut tw = Twitch::new(Default::default(), None);
                tw.auth = Some(token);
                let mut delay_s = 5u64;
                let (user_id, user_login) = loop {
                    if st.load(Relaxed) {
                        return;
                    }
                    if let Ok(d) = tw.gql("query { currentUser { id login } }", serde_json::json!({}), false) {
                        break (
                            d["currentUser"]["id"].as_str().unwrap_or_default().to_string(),
                            d["currentUser"]["login"].as_str().unwrap_or_default().to_string(),
                        );
                    }
                    let until = Instant::now() + Duration::from_secs(delay_s);
                    while Instant::now() < until {
                        if st.load(Relaxed) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    delay_s = (delay_s * 2).min(30);
                };
                let s = tw.gql("query($l: String) { user(login: $l) { id stream { id game { name } } } }", serde_json::json!({ "l": ch }), true).ok();
                let channel_id = s.as_ref().and_then(|d| d["user"]["id"].as_str()).unwrap_or_default().to_string();
                let broadcast_id = s.as_ref().and_then(|d| d["user"]["stream"]["id"].as_str()).map(str::to_string);
                let game = s.as_ref().and_then(|d| d["user"]["stream"]["game"]["name"].as_str()).map(str::to_string);
                if let Ok(p) = points::channel_points(&tw, &ch) {
                    let _ = tx.send(Up::Balance(p.balance));
                }
                let first_ms = (std::process::id() as u64 * 7919 + Instant::now().elapsed().subsec_nanos() as u64) % points::MINUTE_MS;
                let session = ot_core::twitch::random_id(32);
                let mut sched = WatchTimeSchedule::new(first_ms);
                let agent = ot_core::http::agent(&tw.cfg.user_agent);
                while !st.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(points::TICK_MS));
                    let tick = sched.step(points::TICK_MS, pl.load(Relaxed), cl.load(Relaxed));
                    let Some(minutes) = tick.report_minute else { continue };
                    let ev = serde_json::json!([{ "event": "minute-watched", "properties": {
                        "broadcast_id": broadcast_id, "channel": ch, "channel_id": channel_id,
                        "client_time": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0),
                        "content_mode": "live", "device_id": tw.device_id(), "game": game, "live": true, "logged_in": true,
                        "minutes_logged": minutes, "platform": tw.cfg.platform, "play_session_id": session, "player": points::PLAYER,
                        "seconds_offset": first_ms / 1000, "login": user_login, "user_id": user_id,
                    }}]);
                    let r = agent.post(points::SPADE_URL).send_form(&[("data", &b64(ev.to_string().as_bytes()))]);
                    crate::log(&format!("watch: minute {minutes} reported ({})", if r.is_ok() { "ok" } else { "failed" }));
                    if tick.check_bonus {
                        match points::claim_bonus(&tw, &ch) {
                            Ok(Some(c)) if c.points_earned > 0 => {
                                crate::log(&format!("watch: bonus claimed, +{}", c.points_earned));
                                sched.on_bonus_claimed(minutes);
                                let _ = tx.send(Up::Claimed(c.points_earned));
                            }
                            Ok(_) => {}
                            Err(e) => crate::log(&format!("watch: bonus: {e:#}")),
                        }
                    }
                    if let Ok(p) = points::channel_points(&tw, &ch) {
                        let _ = tx.send(Up::Balance(p.balance));
                    }
                }
            }) {
            crate::log(&format!("watch: spawn failed: {e}"));
        }
        Watch { stop, playing, claim: claim_on, rx, channel: login.to_string(), balance: None }
    }

    /// What came in; Some(points) when a bonus was claimed (the player's notice).
    pub fn tick(&mut self) -> Option<u64> {
        let mut claimed = None;
        while let Ok(u) = self.rx.try_recv() {
            match u {
                Up::Balance(b) => self.balance = Some(b),
                Up::Claimed(p) => claimed = Some(p),
            }
        }
        claimed
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn b64_matches_btoa() {
        assert_eq!(super::b64(b"hello"), "aGVsbG8=");
        assert_eq!(super::b64(b"hi!"), "aGkh");
        assert_eq!(super::b64(b"a"), "YQ==");
    }
}
