//! Twitch chat over IRC-on-WebSocket (wss://irc-ws.chat.twitch.tv), as Twitch's TV app connects:
//! CAP tags + commands, a dummy PASS and `justinfan<n>` for a guest (or the account's login + token).

use crate::chatmsg::{self, ChatEvent, ConnAction, ConnPhase, ConnState};
use crate::emotes::Emote;
use std::collections::HashMap;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};
use tungstenite::{stream::MaybeTlsStream, Message, WebSocket};

pub const SERVER: &str = "wss://irc-ws.chat.twitch.tv:443";
const WS_HOST: &str = "irc-ws.chat.twitch.tv";
const WS_PORT: u16 = 443;

fn connect_ws() -> anyhow::Result<WebSocket<MaybeTlsStream<TcpStream>>> {
    let addrs = (WS_HOST, WS_PORT).to_socket_addrs()?;
    let mut last_err = None;
    let mut tcp = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(8)) {
            Ok(s) => {
                tcp = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let tcp = match tcp {
        Some(s) => s,
        None => return Err(last_err.map(anyhow::Error::from).unwrap_or_else(|| anyhow::anyhow!("no address for {WS_HOST}"))),
    };
    tcp.set_read_timeout(Some(Duration::from_secs(8)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (mut ws, _) = tungstenite::client_tls(SERVER, tcp).map_err(|e| anyhow::anyhow!("ws handshake: {e}"))?;
    match ws.get_mut() {
        MaybeTlsStream::Rustls(s) => s.get_mut().set_read_timeout(Some(Duration::from_secs(1)))?,
        MaybeTlsStream::Plain(s) => s.set_read_timeout(Some(Duration::from_secs(1)))?,
        _ => {}
    }
    Ok(ws)
}

#[derive(Debug, Clone, PartialEq)]
pub struct EmoteRange {
    pub id: String,
    /// Character (not byte) offsets in the text, inclusive, as Twitch sends them.
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatLine {
    pub user: String,
    pub color: Option<String>,
    pub text: String,
    pub emotes: Vec<EmoteRange>,
    pub badges: Vec<String>,
}

pub enum Event {
    Line(ChatLine),
    /// The connection must be opened again (RECONNECT or closed).
    Reconnect,
    Other,
}

pub struct Chat {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
}

fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some(':') => out.push(';'),
                Some('s') => out.push(' '),
                Some('r') => out.push('\r'),
                Some('n') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// One IRC line -> a chat line (PRIVMSG only).
pub fn parse_privmsg(line: &str) -> Option<ChatLine> {
    let (tags, rest) = match line.strip_prefix('@') {
        Some(l) => l.split_once(' ')?,
        None => ("", line),
    };
    let rest = rest.strip_prefix(':')?;
    let (prefix, rest) = rest.split_once(' ')?;
    let rest = rest.strip_prefix("PRIVMSG ")?;
    let (_chan, text) = rest.split_once(" :")?;
    let mut user = prefix.split('!').next().unwrap_or_default().to_string();
    let mut color = None;
    let mut emotes = Vec::new();
    let mut badges = Vec::new();
    for kv in tags.split(';') {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        match k {
            "display-name" if !v.is_empty() => user = unescape(v),
            "color" if !v.is_empty() => color = Some(v.to_string()),
            "badges" if !v.is_empty() => badges = v.split(',').map(str::to_string).collect(),
            "emotes" if !v.is_empty() => {
                for e in v.split('/') {
                    let Some((id, ranges)) = e.split_once(':') else { continue };
                    for r in ranges.split(',') {
                        if let Some((a, b)) = r.split_once('-') {
                            if let (Ok(a), Ok(b)) = (a.parse(), b.parse()) {
                                emotes.push(EmoteRange { id: id.to_string(), start: a, end: b });
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    emotes.sort_by_key(|e| e.start);
    // ACTION (/me)
    let text = text.strip_prefix("\u{1}ACTION ").and_then(|t| t.strip_suffix('\u{1}')).unwrap_or(text);
    Some(ChatLine { user, color, text: text.to_string(), emotes, badges })
}

impl Chat {
    /// Connects and joins `#channel`. `account`: (login, oauth token) to sign in, else a guest.
    pub fn join(channel: &str, account: Option<(&str, &str)>) -> anyhow::Result<Chat> {
        let mut ws = connect_ws()?;
        let guest = format!("justinfan{}", 10000 + (std::process::id() % 80000));
        let (nick, pass) = match account {
            Some((l, t)) => (l.to_string(), format!("oauth:{t}")),
            None => (guest, "SCHMOOPIIE".to_string()),
        };
        for l in [
            "CAP REQ :twitch.tv/tags twitch.tv/commands".to_string(),
            format!("PASS {pass}"),
            format!("NICK {nick}"),
            format!("JOIN #{}", channel.to_lowercase()),
        ] {
            ws.send(Message::Text(l.into()))?;
        }
        Ok(Chat { ws })
    }

    /// Next events (blocks ≤ ~1 s). PINGs are answered here.
    pub fn poll(&mut self) -> anyhow::Result<Vec<Event>> {
        let msg = match self.ws.read() {
            Ok(m) => m,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Ok(Vec::new()),
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => return Ok(vec![Event::Reconnect]),
            Err(e) => return Err(e.into()),
        };
        let Message::Text(t) = msg else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for line in t.split("\r\n").filter(|l| !l.is_empty()) {
            if line.starts_with("PING") {
                self.ws.send(Message::Text(line.replacen("PING", "PONG", 1).into()))?;
            } else if line.contains(" RECONNECT") {
                out.push(Event::Reconnect);
            } else if let Some(c) = parse_privmsg(line) {
                out.push(Event::Line(c));
            } else {
                out.push(Event::Other);
            }
        }
        Ok(out)
    }
}

/// High-level output of [`ChatClient::poll`]: connection lifecycle transitions plus parsed [`ChatEvent`]s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientEvent {
    Connected,
    Disconnected(String),
    Event(ChatEvent),
}

/// Auto-reconnecting Twitch IRC client driven by [`chatmsg::ConnState`] (bolli `chat/connection.ts`):
/// handles CAP/PASS/NICK/USER, JOIN on 376, server PING/RECONNECT, periodic keepalive PING/PONG,
/// silence detection, auth-refused fallback to guest, and linear backoff reconnection.
pub struct ChatClient {
    channel: String,
    account: Option<(String, String)>,
    ws: Option<WebSocket<MaybeTlsStream<TcpStream>>>,
    state: ConnState,
    t0: Instant,
}

impl ChatClient {
    pub fn new(channel: &str, account: Option<(String, String)>) -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64)
            .unwrap_or(1337);
        Self {
            channel: channel.trim_start_matches('#').to_lowercase(),
            account,
            ws: None,
            state: ConnState::new(seed, seed.wrapping_mul(2654435761)),
            t0: Instant::now(),
        }
    }

    pub fn phase(&self) -> ConnPhase {
        self.state.phase
    }

    pub fn attempts(&self) -> u32 {
        self.state.attempts
    }

    /// Forces the underlying socket closed (useful for testing reconnection).
    pub fn drop_socket(&mut self, reason: &str) -> ClientEvent {
        let now = self.now_ms();
        self.close_ws();
        let delay = self.state.on_drop(now);
        ClientEvent::Disconnected(format!("{reason} (retry in {} ms)", delay))
    }

    fn now_ms(&self) -> u64 {
        self.t0.elapsed().as_millis() as u64
    }

    fn close_ws(&mut self) {
        if let Some(mut ws) = self.ws.take() {
            let _ = ws.close(None);
        }
    }

    fn connect(&mut self, force_guest: bool) -> anyhow::Result<()> {
        let mut ws = connect_ws()?;
        let guest = format!("justinfan{}", 10000 + ((std::process::id() as u64 + self.now_ms()) % 80000));
        let (nick, pass, with_account) = match (&self.account, force_guest) {
            (Some((l, t)), false) => (l.clone(), format!("oauth:{t}"), true),
            _ => (guest, "SCHMOOPIIE".to_string(), false),
        };
        for l in [
            "CAP REQ :twitch.tv/tags twitch.tv/commands".to_string(),
            format!("PASS {pass}"),
            format!("NICK {nick}"),
            format!("USER {nick} 8 * :{nick}"),
        ] {
            ws.send(Message::Text(l.into()))?;
        }
        self.ws = Some(ws);
        self.state.on_open(self.now_ms(), with_account);
        Ok(())
    }

    /// Joined with the account (not the guest fallback): what it sends is posted as the viewer.
    pub fn signed_in(&self) -> bool {
        self.account.is_some() && !self.state.auth_refused && self.ws.is_some()
    }

    /// Posts `text` to the channel's chat as the viewer (Twitch sends no echo: the caller shows it).
    pub fn send(&mut self, text: &str) -> anyhow::Result<()> {
        anyhow::ensure!(self.signed_in(), "not signed in to the chat");
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        let cmd = format!("PRIVMSG #{} :{}", self.channel, text.trim());
        self.send_line(&cmd)
    }

    fn send_line(&mut self, line: &str) -> anyhow::Result<()> {
        if let Some(ws) = &mut self.ws {
            ws.send(Message::Text(line.to_string().into()))?;
        }
        Ok(())
    }

    fn apply_action(&mut self, action: ConnAction, out: &mut Vec<ClientEvent>) {
        let now = self.now_ms();
        match action {
            ConnAction::Connect { force_guest } => {
                if let Err(e) = self.connect(force_guest) {
                    self.close_ws();
                    let delay = self.state.on_drop(now);
                    out.push(ClientEvent::Disconnected(format!("connect failed: {e} (retry in {delay} ms)")));
                }
            }
            ConnAction::SendJoin => {
                let cmd = format!("JOIN #{}", self.channel);
                if let Err(e) = self.send_line(&cmd) {
                    self.close_ws();
                    let delay = self.state.on_drop(now);
                    out.push(ClientEvent::Disconnected(format!("JOIN send error: {e} (retry in {delay} ms)")));
                }
            }
            ConnAction::SendPong(arg) => {
                if let Err(e) = self.send_line(&format!("PONG :{arg}")) {
                    self.close_ws();
                    let delay = self.state.on_drop(now);
                    out.push(ClientEvent::Disconnected(format!("PONG send error: {e} (retry in {delay} ms)")));
                }
            }
            ConnAction::SendPing => {
                if let Err(e) = self.send_line("PING") {
                    self.close_ws();
                    let delay = self.state.on_drop(now);
                    out.push(ClientEvent::Disconnected(format!("PING send error: {e} (retry in {delay} ms)")));
                }
            }
            ConnAction::DropAndReconnect { reason, immediate } => {
                self.close_ws();
                if immediate {
                    self.state.phase = ConnPhase::Disconnected;
                    out.push(ClientEvent::Disconnected(reason.to_string()));
                } else {
                    let delay = self.state.on_drop(now);
                    out.push(ClientEvent::Disconnected(format!("{reason} (retry in {delay} ms)")));
                }
            }
        }
    }

    /// Drives timers, reconnects if needed, reads up to one WebSocket frame (blocks ≤ ~1 s),
    /// and returns all lifecycle and parsed [`ChatEvent`] items.
    pub fn poll(&mut self, third_party: &HashMap<String, Emote>) -> Vec<ClientEvent> {
        let mut out = Vec::new();
        let now = self.now_ms();
        if let Some(action) = self.state.tick(now) {
            self.apply_action(action, &mut out);
        }
        if self.ws.is_none() {
            std::thread::sleep(Duration::from_millis(200));
            return out;
        }
        let read_res = self.ws.as_mut().unwrap().read();
        let now = self.now_ms();
        let msg = match read_res {
            Ok(m) => m,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                return out;
            }
            Err(e) => {
                self.close_ws();
                let delay = self.state.on_drop(now);
                out.push(ClientEvent::Disconnected(format!("socket error: {e} (retry in {delay} ms)")));
                return out;
            }
        };
        self.state.on_data(now);
        let Message::Text(text) = msg else {
            return out;
        };
        for raw in text.split("\r\n").filter(|l| !l.is_empty()) {
            let Some(ev) = chatmsg::parse_event(raw, third_party) else { continue };
            let was_joined = self.state.phase == ConnPhase::Joined;
            let action = self.state.on_event(&ev, now);
            let now_joined = self.state.phase == ConnPhase::Joined;
            if !was_joined && now_joined {
                out.push(ClientEvent::Connected);
            }
            let emit = !matches!(ev, ChatEvent::Ping(_) | ChatEvent::Pong(_) | ChatEvent::Welcome | ChatEvent::Joined(_));
            if emit {
                out.push(ClientEvent::Event(ev));
            }
            if let Some(a) = action {
                let drop = matches!(a, ConnAction::DropAndReconnect { .. });
                self.apply_action(a, &mut out);
                if drop {
                    break;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn privmsg_with_tags_and_emotes() {
        let l = "@badge-info=;badges=moderator/1,partner/1;color=#FF4500;display-name=Some\\sOne;emotes=25:0-4,12-16/1902:6-10;id=x :someone!someone@someone.tmi.twitch.tv PRIVMSG #nix :Kappa Keepo Kappa";
        let c = super::parse_privmsg(l).unwrap();
        assert_eq!(c.user, "Some One");
        assert_eq!(c.color.as_deref(), Some("#FF4500"));
        assert_eq!(c.text, "Kappa Keepo Kappa");
        assert_eq!(c.badges, ["moderator/1", "partner/1"]);
        assert_eq!(c.emotes.iter().map(|e| (e.id.as_str(), e.start, e.end)).collect::<Vec<_>>(), [("25", 0, 4), ("1902", 6, 10), ("25", 12, 16)]);
        assert!(super::parse_privmsg(":tmi.twitch.tv 001 justinfan1 :Welcome").is_none());
    }

    /// Live reconnect test: `cargo test -p ot-core live_chat_reconnect -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_chat_reconnect() {
        let empty = std::collections::HashMap::new();
        let mut c = super::ChatClient::new("channel_d", None);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut connected_count = 0;
        let mut dropped_once = false;
        while std::time::Instant::now() < deadline && connected_count < 2 {
            for ev in c.poll(&empty) {
                if matches!(ev, super::ClientEvent::Connected) {
                    connected_count += 1;
                    if connected_count == 1 && !dropped_once {
                        dropped_once = true;
                        let disc = c.drop_socket("simulated network drop");
                        assert!(matches!(disc, super::ClientEvent::Disconnected(_)));
                    }
                }
            }
        }
        assert_eq!(connected_count, 2, "expected ChatClient to connect, drop, wait backoff, and reconnect");
    }
}
