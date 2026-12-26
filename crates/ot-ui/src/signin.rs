//! Sign In's device-code flow on a worker (bolli account/signin.ts): a code is asked, shown and polled while the
//! page shows; leaving the page stops the polling; a code that ran out is replaced by a new one. The code and the
//! token are never logged.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ot_core::auth::{self, Poll};
use ot_core::twitch::Twitch;

pub enum Event {
    /// A code to show (user code, address, the activate address with the code filled in for the QR).
    Code { code: String, uri: String, qr: String },
    SignedIn { token: String, login: String },
    Failed(String),
}

pub struct SignIn {
    stop: Arc<AtomicBool>,
    pub rx: Receiver<Event>,
}

impl SignIn {
    pub fn start() -> SignIn {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let st = stop.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("ot-signin".into())
            .spawn(move || {
                let tw = Twitch::new(Default::default(), None);
                while !st.load(Relaxed) {
                    let dc = match auth::device_start(&tw) {
                        Ok(d) => d,
                        Err(e) => {
                            let _ = tx.send(Event::Failed(format!("{e:#}")));
                            std::thread::sleep(Duration::from_secs(5));
                            continue;
                        }
                    };
                    // As Twitch's TV app makes the QR: the activate page with the code set.
                    let qr = format!("https://www.twitch.tv/activate?public=true&device-code={}&device-metadata=qr_code", dc.user_code);
                    let _ = tx.send(Event::Code { code: dc.user_code.clone(), uri: "twitch.tv/activate".into(), qr });
                    let t0 = Instant::now();
                    let mut every = Duration::from_secs(dc.interval.max(2));
                    loop {
                        // Sleep in small steps so leaving the page stops at once.
                        let until = Instant::now() + every;
                        while Instant::now() < until {
                            if st.load(Relaxed) {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        match auth::device_poll(&tw, &dc.device_code) {
                            Ok(Poll::Pending) => {}
                            Ok(Poll::SlowDown) => every += Duration::from_secs(2),
                            Ok(Poll::Token(token)) => {
                                let mut tw2 = Twitch::new(Default::default(), None);
                                tw2.auth = Some(token.clone());
                                let login = auth::current_user(&tw2).unwrap_or_default();
                                let _ = tx.send(Event::SignedIn { token, login });
                                return;
                            }
                            Err(_) => break, // refused or expired: a new code
                        }
                        if t0.elapsed().as_secs() + 5 > dc.expires_in {
                            break;
                        }
                    }
                }
            }) {
            crate::log(&format!("signin: spawn failed: {e}"));
        }
        SignIn { stop, rx }
    }
}

impl Drop for SignIn {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}
