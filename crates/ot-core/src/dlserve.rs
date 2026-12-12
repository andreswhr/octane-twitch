//! LAN download helper server for phone downloads of Twitch VODs and clips.
//!
//! Runs only while the TV's download QR screen is open (or via `otctl dlserve`), bound to `0.0.0.0`
//! under a random 128-bit path token (`/<token>/`). Never writes media to disk: VOD playlists return
//! absolute CDN URLs (`hls::past_broadcast`), single-file VOD downloads relay segments socket-to-socket
//! with a 64 KB buffer, and clips redirect (302) directly to Twitch's signed MP4 URL.
//!
//! Tokens, usher URLs, and clip signed URLs are never logged.

use crate::gate;
use crate::hls;
use crate::i18n::{self, tr, trf, Lang};
use crate::server::Log;
use crate::twitch::Twitch;
use crate::vod;
use crate::vodplay;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_CLIENTS: usize = 4;
const MAX_HEADER_BYTES: usize = 4096;
const MAX_HEADERS: usize = 32;
const MAX_BODY_BYTES: usize = 2048;
const COPY_BUF_BYTES: usize = 64 * 1024;
const ACCEPT_POLL_MS: u64 = 200;
const SEGMENT_RETRIES: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Video(String),
    Clip(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Form,
    Submit,
    Video(String),
    VideoList(String, usize),
    VideoFile(String, usize),
    Clip(String),
    ClipFile(String, usize),
    NotFound,
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_slug(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A pasted Twitch link (or a bare numeric video id):
/// - `twitch.tv/videos/<id>`, `m.twitch.tv/videos/<id>?t=1h2m`, `www.`, `http(s)://` or none (`<id>` digits only)
/// - `clips.twitch.tv/<slug>`
/// - `twitch.tv/<login>/clip/<slug>`, `m.twitch.tv/clip/<slug>`
/// - `clips.twitch.tv/embed?clip=<slug>`
/// Returns `None` for anything else.
pub fn parse_link(s: &str) -> Option<Target> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if is_digits(s) {
        return Some(Target::Video(s.to_string()));
    }
    // Strip optional scheme (case-insensitive).
    let rest = if let Some(i) = s.find("://") {
        let scheme = &s[..i];
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return None;
        }
        &s[i + 3..]
    } else {
        s
    };
    let (host_port, path_q) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => return None,
    };
    let host = host_port.split(':').next().unwrap_or(host_port).to_ascii_lowercase();
    let (path_only, query) = match path_q.split_once('#').map(|(a, _)| a).unwrap_or(path_q).split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path_q.split_once('#').map(|(a, _)| a).unwrap_or(path_q), None),
    };
    let segs: Vec<&str> = path_only.split('/').filter(|p| !p.is_empty()).collect();

    match host.as_str() {
        "twitch.tv" | "www.twitch.tv" | "m.twitch.tv" => match segs.as_slice() {
            ["videos", id] if is_digits(id) => Some(Target::Video((*id).to_string())),
            ["clip", slug] if is_slug(slug) => Some(Target::Clip((*slug).to_string())),
            [login, "clip", slug] if !login.is_empty() && is_slug(slug) => Some(Target::Clip((*slug).to_string())),
            _ => None,
        },
        "clips.twitch.tv" => match segs.as_slice() {
            ["embed"] => {
                let q = query?;
                for pair in q.split('&') {
                    if let Some((k, v)) = pair.split_once('=') {
                        if k == "clip" && is_slug(v) {
                            return Some(Target::Clip(v.to_string()));
                        }
                    }
                }
                None
            }
            [slug] if is_slug(slug) => Some(Target::Clip((*slug).to_string())),
            _ => None,
        },
        _ => None,
    }
}

/// 32 lowercase hex characters from 16 random bytes.
pub fn token_hex(bytes: [u8; 16]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Method and path (query cut off) to a route, only under `/<token>/`: anything else is `NotFound`.
pub fn route(method: &str, path: &str, token: &str) -> Route {
    if !matches!(method, "GET" | "HEAD" | "POST") || token.is_empty() {
        return Route::NotFound;
    }
    let clean = path.split(['?', '#']).next().unwrap_or(path);
    let Some(after_slash) = clean.strip_prefix('/') else {
        return Route::NotFound;
    };
    let Some(after_tok) = after_slash.strip_prefix(token) else {
        return Route::NotFound;
    };
    let Some(rest) = after_tok.strip_prefix('/') else {
        return Route::NotFound;
    };
    if rest.split('/').any(|s| s == "..") {
        return Route::NotFound;
    }
    if rest.is_empty() {
        return if method == "POST" { Route::Submit } else { Route::Form };
    }
    if method == "POST" {
        return Route::NotFound;
    }
    let segs: Vec<&str> = rest.split('/').collect();
    match segs.as_slice() {
        ["v", id] if is_digits(id) => Route::Video((*id).to_string()),
        ["v", id, file] if is_digits(id) => {
            if let Some(i) = file.strip_suffix(".m3u8").and_then(|n| n.parse::<usize>().ok()) {
                Route::VideoList((*id).to_string(), i)
            } else if let Some(i) = file
                .strip_suffix(".mp4")
                .or_else(|| file.strip_suffix(".ts"))
                .and_then(|n| n.parse::<usize>().ok())
            {
                Route::VideoFile((*id).to_string(), i)
            } else {
                Route::NotFound
            }
        }
        ["c", slug] if is_slug(slug) => Route::Clip((*slug).to_string()),
        ["c", slug, file] if is_slug(slug) => {
            if let Some(i) = file.strip_suffix(".mp4").and_then(|n| n.parse::<usize>().ok()) {
                Route::ClipFile((*slug).to_string(), i)
            } else {
                Route::NotFound
            }
        }
        _ => Route::NotFound,
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn form_decode(raw: &[u8]) -> Option<String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < raw.len() => {
                let hi = hex_val(raw[i + 1])?;
                let lo = hex_val(raw[i + 2])?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b'%' => return None,
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// `application/x-www-form-urlencoded` body: the value of `url` (percent and '+' decoded), at most 2 KB.
pub fn form_url(body: &[u8]) -> Option<String> {
    if body.len() > MAX_BODY_BYTES {
        return None;
    }
    for pair in body.split(|&b| b == b'&') {
        let mut it = pair.splitn(2, |&b| b == b'=');
        let k = it.next()?;
        let v = it.next().unwrap_or(&[]);
        if k == b"url" {
            return form_decode(v);
        }
    }
    None
}

/// Escapes HTML special characters (`&`, `<`, `>`, `"`, `'`).
pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn sanitize_part(s: &str) -> String {
    let mut clean = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.trim().chars() {
        if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            if !prev_space && !clean.is_empty() {
                clean.push(' ');
                prev_space = true;
            }
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space && !clean.is_empty() {
                clean.push(' ');
                prev_space = true;
            }
        } else {
            clean.push(ch);
            prev_space = false;
        }
    }
    clean.trim_matches(|c: char| c == ' ' || c == '.').to_string()
}

/// `"<channel> - <title> (<quality>)"` made safe for a file name: no `/ \ : * ? " < > |`, no control
/// characters, at most 120 characters (truncating only the title/channel part so `(<quality>)` stays
/// intact), with the extension added.
pub fn file_name(channel: &str, title: &str, quality: &str, ext: &str) -> String {
    let c = sanitize_part(channel);
    let t = sanitize_part(title);
    let q = sanitize_part(quality);
    let suffix = if q.is_empty() { String::new() } else { format!(" ({q})") };
    let budget = 120usize.saturating_sub(suffix.chars().count());
    let raw_head = match (c.as_str(), t.as_str()) {
        ("", "") => "twitch".to_string(),
        ("", t) => t.to_string(),
        (c, "") => c.to_string(),
        (c, t) => format!("{c} - {t}"),
    };
    let head: String = raw_head.chars().take(budget).collect();
    let head = head.trim_end_matches(|ch: char| ch == ' ' || ch == '.' || ch == '-').trim_end();
    let stem = if head.is_empty() {
        format!("twitch{suffix}")
    } else {
        format!("{head}{suffix}")
    };
    let ext = ext.trim_start_matches('.');
    format!("{stem}.{ext}")
}

/// Human-readable file size in `MB` or `GB` with 1 decimal place, decimal separator following the UI language.
pub fn size_text(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let (val, unit) = if (bytes as f64) >= GB {
        (bytes as f64 / GB, "GB")
    } else {
        ((bytes as f64 / MB).max(0.1), "MB")
    };
    let s = format!("{val:.1}");
    let sep = match i18n::get() {
        Lang::En => ".",
        Lang::EsEs | Lang::Ru | Lang::Fr => ",",
    };
    let s = if sep == "." { s } else { s.replace('.', sep) };
    format!("{s} {unit}")
}

fn lang_attr() -> &'static str {
    match i18n::get() {
        Lang::En => "en",
        Lang::EsEs => "es",
        Lang::Ru => "ru",
        Lang::Fr => "fr",
    }
}

fn html_shell(body: &str) -> String {
    let title = html_escape(tr("Download from Twitch"));
    let lang = lang_attr();
    format!(
        "<!DOCTYPE html><html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title}</title><style>\
         *{{box-sizing:border-box}}\
         body{{margin:0;padding:20px 16px 40px;background:#0e0d16;color:#f2f2f7;\
         font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif;line-height:1.45}}\
         main{{max-width:560px;margin:0 auto}}\
         h1{{font-size:1.35rem;margin:0 0 14px;color:#fff}}\
         h2{{font-size:1.1rem;margin:0 0 4px;color:#fff;word-break:break-word}}\
         .sub{{color:#a6a4b8;font-size:.95rem;margin:0 0 18px}}\
         .card{{background:#181626;border:1px solid #2b2740;border-radius:14px;padding:16px;margin-bottom:14px}}\
         label{{display:block;font-size:.95rem;color:#c7c5d6;margin-bottom:8px}}\
         input[type=url],input[type=text]{{width:100%;padding:14px;font-size:1rem;border-radius:10px;\
         border:1px solid #3c3659;background:#0e0d16;color:#fff;margin-bottom:12px}}\
         button,.btn{{display:block;width:100%;text-align:center;text-decoration:none;cursor:pointer;\
         padding:14px 16px;font-size:1rem;font-weight:600;border-radius:10px;border:0;\
         background:#7a34e6;color:#fff;margin-top:8px}}\
         .btn.alt{{background:#26223b;border:1px solid #3f3860}}\
         .hint{{color:#9e9cb3;font-size:.85rem;margin:6px 0 10px}}\
         .err{{background:#3a1724;border:1px solid #7d2944;color:#ffd4df;padding:12px 14px;\
         border-radius:10px;margin-bottom:14px;font-size:.95rem}}\
         .qhead{{display:flex;justify-content:space-between;align-items:baseline;margin-bottom:6px}}\
         .qname{{font-weight:700;font-size:1.05rem}}\
         .qsize{{color:#b6b4c9;font-size:.9rem}}\
         a.back{{display:inline-block;color:#b99aff;text-decoration:none;margin-bottom:14px;font-size:.95rem}}\
         </style></head><body><main><h1>{title}</h1>{body}</main></body></html>"
    )
}

/// The form page (`GET /<t>/`): one URL field and optional error line.
pub fn page_form(token: &str, error: Option<&str>) -> String {
    let err_html = match error {
        Some(e) => format!("<div class=\"err\">{}</div>", html_escape(e)),
        None => String::new(),
    };
    let label = html_escape(tr("Paste a Twitch video or clip link"));
    let btn = html_escape(tr("Show Qualities"));
    let body = format!(
        "{err_html}<form class=\"card\" method=\"post\" action=\"/{token}/\">\
         <label for=\"url\">{label}</label>\
         <input id=\"url\" name=\"url\" type=\"text\" inputmode=\"url\" autocomplete=\"off\" autocapitalize=\"off\" \
         placeholder=\"https://www.twitch.tv/videos/...\" required>\
         <button type=\"submit\">{btn}</button></form>"
    );
    html_shell(&body)
}

/// A VOD's qualities page (`GET /<t>/v/<id>`): playlist (.m3u8) and single-file (.mp4 / .ts) links per quality.
pub fn page_video(
    token: &str,
    id: &str,
    title: &str,
    channel: &str,
    qualities: &[(String, u64)],
    fmp4: bool,
) -> String {
    let ext = if fmp4 { "mp4" } else { "ts" };
    let back_lbl = html_escape(tr("Go Back"));
    let m3u8_lbl = html_escape(tr("Playlist (.m3u8)"));
    let file_lbl = html_escape(tr("Single file"));
    let m3u8_hint = html_escape(tr("Works in VLC or a download app; its parts come straight from Twitch."));
    let file_hint = html_escape(tr("Comes through your TV; keep the TV on its download page until it ends."));

    let mut body = format!(
        "<a class=\"back\" href=\"/{token}/\">&lsaquo; {back_lbl}</a>\
         <h2>{}</h2><p class=\"sub\">{}</p>",
        html_escape(title),
        html_escape(channel),
    );
    for (i, (qname, est_bytes)) in qualities.iter().enumerate() {
        let size_html = if *est_bytes > 0 {
            let sz = size_text(*est_bytes);
            format!("<span class=\"qsize\">{}</span>", html_escape(&trf("about {0}", &[&sz])))
        } else {
            String::new()
        };
        body.push_str(&format!(
            "<div class=\"card\">\
             <div class=\"qhead\"><span class=\"qname\">{}</span>{size_html}</div>\
             <a class=\"btn\" href=\"/{token}/v/{id}/{i}.{ext}\">{file_lbl} (.{ext})</a>\
             <p class=\"hint\">{file_hint}</p>\
             <a class=\"btn alt\" href=\"/{token}/v/{id}/{i}.m3u8\">{m3u8_lbl}</a>\
             <p class=\"hint\">{m3u8_hint}</p>\
             </div>",
            html_escape(qname),
        ));
    }
    html_shell(&body)
}

/// A clip's qualities page (`GET /<t>/c/<slug>`): direct MP4 download links per quality.
pub fn page_clip(token: &str, slug: &str, title: &str, qualities: &[String]) -> String {
    let back_lbl = html_escape(tr("Go Back"));
    let file_lbl = html_escape(tr("Single file"));
    let esc_slug = html_escape(slug);
    let mut body = format!(
        "<a class=\"back\" href=\"/{token}/\">&lsaquo; {back_lbl}</a><h2>{}</h2>",
        html_escape(title),
    );
    for (i, qname) in qualities.iter().enumerate() {
        body.push_str(&format!(
            "<div class=\"card\">\
             <div class=\"qhead\"><span class=\"qname\">{}</span></div>\
             <a class=\"btn\" href=\"/{token}/c/{esc_slug}/{i}.mp4\">{file_lbl} (.mp4)</a>\
             </div>",
            html_escape(qname),
        ));
    }
    html_shell(&body)
}

/// A simple message/error page with a link back to the form.
pub fn page_message(token: &str, text: &str) -> String {
    let back_lbl = html_escape(tr("Go Back"));
    let body = format!(
        "<a class=\"back\" href=\"/{token}/\">&lsaquo; {back_lbl}</a>\
         <div class=\"err\">{}</div>",
        html_escape(text),
    );
    html_shell(&body)
}

/// This TV's address on the local network: `UdpSocket::bind("0.0.0.0:0") + connect("192.0.2.1:9") + local_addr()`
/// (sends nothing). `None` without a network, or for a loopback or unspecified address.
pub fn local_ip() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:9").ok()?;
    match sock.local_addr().ok()? {
        SocketAddr::V4(v4) => {
            let ip = *v4.ip();
            if ip.is_loopback() || ip.is_unspecified() {
                None
            } else {
                Some(ip)
            }
        }
        SocketAddr::V6(_) => None,
    }
}

fn random_token() -> String {
    let mut bytes = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        if f.read_exact(&mut bytes).is_ok() {
            return token_hex(bytes);
        }
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let pid = std::process::id();
    let stack_addr = (&bytes as *const [u8; 16]) as usize;
    let rs1 = RandomState::new();
    let mut h1 = rs1.build_hasher();
    h1.write_u128(now);
    h1.write_u32(pid);
    h1.write_usize(stack_addr);
    let a = h1.finish().to_le_bytes();
    let rs2 = RandomState::new();
    let mut h2 = rs2.build_hasher();
    h2.write_u64(u64::from_le_bytes(a));
    h2.write_u128(now ^ 0x9e37_79b9_7f4a_7c15);
    let b = h2.finish().to_le_bytes();
    bytes[..8].copy_from_slice(&a);
    bytes[8..].copy_from_slice(&b);
    token_hex(bytes)
}

struct CounterGuard(Arc<AtomicUsize>);
impl Drop for CounterGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

struct Shared {
    token: String,
    auth: Option<String>,
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    clients: Arc<AtomicUsize>,
    active_streams: Arc<AtomicUsize>,
    stream_gen: Arc<AtomicU64>,
    last_activity: Mutex<Instant>,
    log: Log,
}

impl Shared {
    fn touch(&self) {
        if let Ok(mut t) = self.last_activity.lock() {
            *t = Instant::now();
        }
    }
}

/// Ephemeral LAN HTTP server for phone downloads. Stops on `Drop`, or after `idle` with no
/// requests and no active file relay.
pub struct DlServer {
    pub url: String,
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
}

impl DlServer {
    /// Binds `0.0.0.0` on a free port, generates a 128-bit token, and serves until stopped,
    /// dropped, or `idle` passes with no request and no file going out.
    pub fn start(auth: Option<String>, idle: Duration, log: Log) -> anyhow::Result<DlServer> {
        Self::start_on(0, auth, idle, log)
    }

    /// Like [`DlServer::start`], binding `0.0.0.0:<port>` (`0` picks an ephemeral port).
    pub fn start_on(port: u16, auth: Option<String>, idle: Duration, log: Log) -> anyhow::Result<DlServer> {
        let listener = TcpListener::bind(("0.0.0.0", port))?;
        let bound_port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let token = random_token();
        let host = local_ip().map(|ip| ip.to_string()).unwrap_or_else(|| "127.0.0.1".to_string());
        let url = format!("http://{host}:{bound_port}/{token}/");
        let stop = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(AtomicBool::new(true));
        let shared = Arc::new(Shared {
            token,
            auth,
            stop: stop.clone(),
            alive: alive.clone(),
            clients: Arc::new(AtomicUsize::new(0)),
            active_streams: Arc::new(AtomicUsize::new(0)),
            stream_gen: Arc::new(AtomicU64::new(0)),
            last_activity: Mutex::new(Instant::now()),
            log,
        });
        std::thread::Builder::new().name("ot-dl-accept".into()).spawn(move || {
            accept_loop(listener, shared, idle);
        })?;
        Ok(DlServer { url, stop, alive })
    }

    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }
}

impl Drop for DlServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>, idle: Duration) {
    while !shared.stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                shared.touch();
                let prev = shared.clients.fetch_add(1, Ordering::Relaxed);
                if prev >= MAX_CLIENTS {
                    shared.clients.fetch_sub(1, Ordering::Relaxed);
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                    let _ = write_simple(&mut stream, 503, "Service Unavailable", "text/plain; charset=utf-8", b"Busy", false);
                    let _ = stream.shutdown(std::net::Shutdown::Write);
                    continue;
                }
                let s = shared.clone();
                let guard = CounterGuard(shared.clients.clone());
                if std::thread::Builder::new()
                    .name("ot-dl-client".into())
                    .spawn(move || {
                        let _g = guard;
                        handle_client(stream, &s);
                    })
                    .is_err()
                {
                    // guard drops here
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                let busy = shared.active_streams.load(Ordering::Relaxed) > 0;
                let idle_elapsed = shared.last_activity.lock().map(|t| t.elapsed()).unwrap_or_default();
                if !busy && idle_elapsed >= idle {
                    (shared.log)("dl: idle timeout, stopping");
                    break;
                }
                std::thread::sleep(Duration::from_millis(ACCEPT_POLL_MS));
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(ACCEPT_POLL_MS));
            }
        }
    }
    shared.stop.store(true, Ordering::Relaxed);
    shared.alive.store(false, Ordering::Relaxed);
}

struct Request {
    method: String,
    path: String,
    body: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
enum ReadErr {
    BadRequest,
    TooLarge,
    Io,
}

fn read_request(stream: &mut TcpStream) -> Result<Request, ReadErr> {
    read_request_from(&mut *stream)
}

fn read_request_from<R: Read>(r: R) -> Result<Request, ReadErr> {
    let cap = MAX_HEADER_BYTES + MAX_BODY_BYTES + 1;
    let mut reader = BufReader::with_capacity(cap, r.take(cap as u64));
    let mut first = String::new();
    let mut total = 0usize;
    let n = reader.read_line(&mut first).map_err(|e| {
        if e.kind() == std::io::ErrorKind::InvalidData {
            ReadErr::BadRequest
        } else {
            ReadErr::Io
        }
    })?;
    if n == 0 {
        return Err(ReadErr::Io);
    }
    total += n;
    if total > MAX_HEADER_BYTES {
        return Err(ReadErr::TooLarge);
    }
    let mut parts = first.trim_end_matches(['\r', '\n']).split_whitespace();
    let method = parts.next().ok_or(ReadErr::BadRequest)?.to_string();
    let path = parts.next().ok_or(ReadErr::BadRequest)?.to_string();
    let _version = parts.next().ok_or(ReadErr::BadRequest)?;

    let mut content_len: usize = 0;
    let mut headers = 0usize;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).map_err(|e| {
            if e.kind() == std::io::ErrorKind::InvalidData {
                ReadErr::BadRequest
            } else {
                ReadErr::Io
            }
        })?;
        if n == 0 {
            break;
        }
        total += n;
        if total > MAX_HEADER_BYTES {
            return Err(ReadErr::TooLarge);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        headers += 1;
        if headers > MAX_HEADERS {
            return Err(ReadErr::BadRequest);
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().map_err(|_| ReadErr::BadRequest)?;
                if content_len > MAX_BODY_BYTES {
                    return Err(ReadErr::TooLarge);
                }
            }
        }
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body).map_err(|_| ReadErr::Io)?;
    }
    Ok(Request { method, path, body })
}

fn write_simple(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    ctype: &str,
    body: &[u8],
    head: bool,
) -> std::io::Result<()> {
    let hdr = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(hdr.as_bytes())?;
    if !head {
        stream.write_all(body)?;
    }
    stream.flush()
}

fn write_redirect(stream: &mut TcpStream, code: u16, reason: &str, location: &str) -> std::io::Result<()> {
    let hdr = format!(
        "HTTP/1.1 {code} {reason}\r\nLocation: {location}\r\nContent-Length: 0\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(hdr.as_bytes())?;
    stream.flush()
}

fn rfc5987_encode(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn ascii_filename(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() && !c.is_control() && c != '"' && c != '\\' {
            out.push(c);
        } else if !c.is_ascii() {
            out.push('_');
        }
    }
    if out.is_empty() {
        "twitch.mp4".to_string()
    } else {
        out
    }
}

fn content_disposition(fname: &str) -> String {
    format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{}",
        ascii_filename(fname),
        rfc5987_encode(fname)
    )
}

fn make_twitch(auth: &Option<String>) -> Twitch {
    let mut tw = Twitch::new(Default::default(), None);
    tw.auth = auth.clone();
    tw
}

fn is_fmp4_media(media: &hls::MediaPlaylist) -> bool {
    media.segments.iter().any(|s| s.map.is_some())
        || media.segments.first().is_some_and(|s| s.uri.contains(".mp4") || s.uri.contains(".m4s"))
}

fn map_uri_from_tag(tag: &str) -> Option<&str> {
    let attrs = tag.strip_prefix("#EXT-X-MAP:")?;
    hls::attr(attrs, "URI")
}

fn handle_client(mut stream: TcpStream, shared: &Shared) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));

    let req = match read_request(&mut stream) {
        Ok(r) => r,
        Err(ReadErr::TooLarge) => {
            let _ = write_simple(&mut stream, 413, "Payload Too Large", "text/plain; charset=utf-8", b"Payload too large", false);
            return;
        }
        Err(ReadErr::BadRequest) => {
            let _ = write_simple(&mut stream, 400, "Bad Request", "text/plain; charset=utf-8", b"Bad request", false);
            return;
        }
        Err(ReadErr::Io) => return,
    };

    shared.touch();
    let head = req.method == "HEAD";
    let r = route(&req.method, &req.path, &shared.token);

    match r {
        Route::NotFound => {
            let _ = write_simple(&mut stream, 404, "Not Found", "text/plain; charset=utf-8", b"", head);
        }
        Route::Form => {
            let html = page_form(&shared.token, None);
            let _ = write_simple(&mut stream, 200, "OK", "text/html; charset=utf-8", html.as_bytes(), head);
            (shared.log)("dl: / 200");
        }
        Route::Submit => {
            let parsed = form_url(&req.body).and_then(|u| parse_link(&u));
            match parsed {
                Some(Target::Video(id)) => {
                    let loc = format!("/{}/v/{id}", shared.token);
                    let _ = write_redirect(&mut stream, 303, "See Other", &loc);
                    (shared.log)(&format!("dl: submit -> v/{id} 303"));
                }
                Some(Target::Clip(slug)) => {
                    let loc = format!("/{}/c/{slug}", shared.token);
                    let _ = write_redirect(&mut stream, 303, "See Other", &loc);
                    (shared.log)(&format!("dl: submit -> c/{slug} 303"));
                }
                None => {
                    let html = page_form(&shared.token, Some(tr("That doesn't look like a Twitch video or clip link.")));
                    let _ = write_simple(&mut stream, 200, "OK", "text/html; charset=utf-8", html.as_bytes(), false);
                    (shared.log)("dl: submit invalid 200");
                }
            }
        }
        Route::Video(id) => handle_video(&mut stream, shared, &id, head),
        Route::VideoList(id, idx) => handle_video_list(&mut stream, shared, &id, idx, head),
        Route::VideoFile(id, idx) => handle_video_file(&mut stream, shared, &id, idx, head),
        Route::Clip(slug) => handle_clip(&mut stream, shared, &slug, head),
        Route::ClipFile(slug, idx) => handle_clip_file(&mut stream, shared, &slug, idx, head),
    }
}

fn handle_video(stream: &mut TcpStream, shared: &Shared, id: &str, head: bool) {
    let tw = make_twitch(&shared.auth);
    let meta = vod::video(&tw, id).ok();
    let (title, channel, duration_s) = match &meta {
        Some(v) => (
            v.title.clone(),
            if v.channel_name.is_empty() { v.channel_login.clone() } else { v.channel_name.clone() },
            v.length_seconds,
        ),
        None => (format!("Video {id}"), String::new(), 0),
    };
    let (master_url, master_text) = match vodplay::vod_master(&tw, id) {
        Ok(m) => m,
        Err((e, f)) => {
            (shared.log)(&format!("dl: v/{id} {f:?}: {e:#}"));
            let (ptitle, lines, _) = gate::failure_prompt(f, false, &channel);
            let msg = if lines.is_empty() {
                ptitle.to_string()
            } else {
                format!("{ptitle} {}", lines.join(" "))
            };
            let html = page_message(&shared.token, &msg);
            let _ = write_simple(stream, 403, "Forbidden", "text/html; charset=utf-8", html.as_bytes(), head);
            return;
        }
    };
    let variants = hls::parse_master(&master_text, &master_url);
    let Some(probe_v) = hls::pick(&variants, 1080) else {
        let html = page_message(&shared.token, tr("An error occurred while playing this content"));
        let _ = write_simple(stream, 404, "Not Found", "text/html; charset=utf-8", html.as_bytes(), head);
        (shared.log)(&format!("dl: v/{id} 404 no variants"));
        return;
    };
    let media_text = match tw.get(&probe_v.uri) {
        Ok(t) => t,
        Err(e) => {
            (shared.log)(&format!("dl: v/{id} media error: {e:#}"));
            let html = page_message(&shared.token, tr("An error occurred while playing this content"));
            let _ = write_simple(stream, 502, "Bad Gateway", "text/html; charset=utf-8", html.as_bytes(), head);
            return;
        }
    };
    let (_, recording) = hls::past_broadcast(&media_text, &probe_v.uri);
    if recording {
        let html = page_message(&shared.token, tr("This broadcast is still live. Download it once it ends."));
        let _ = write_simple(stream, 409, "Conflict", "text/html; charset=utf-8", html.as_bytes(), head);
        (shared.log)(&format!("dl: v/{id} 409 still live"));
        return;
    }
    let media = hls::parse_media(&media_text, &probe_v.uri, &tw.cfg.ad_class);
    let fmp4 = is_fmp4_media(&media);
    let dur = if duration_s > 0 {
        duration_s as f64
    } else {
        media.segments.iter().map(|s| s.duration).sum()
    };
    let qualities: Vec<(String, u64)> = variants
        .iter()
        .map(|v| {
            let est = ((v.bandwidth as f64) * dur / 8.0) as u64;
            (v.name.clone(), est)
        })
        .collect();
    let html = page_video(&shared.token, id, &title, &channel, &qualities, fmp4);
    let _ = write_simple(stream, 200, "OK", "text/html; charset=utf-8", html.as_bytes(), head);
    (shared.log)(&format!("dl: v/{id} 200 ({} qualities, fmp4={fmp4})", qualities.len()));
}

fn handle_video_list(stream: &mut TcpStream, shared: &Shared, id: &str, idx: usize, head: bool) {
    let tw = make_twitch(&shared.auth);
    let meta = vod::video(&tw, id).ok();
    let (title, channel) = match &meta {
        Some(v) => (
            v.title.clone(),
            if v.channel_name.is_empty() { v.channel_login.clone() } else { v.channel_name.clone() },
        ),
        None => (format!("Video {id}"), String::new()),
    };
    let (master_url, master_text) = match vodplay::vod_master(&tw, id) {
        Ok(m) => m,
        Err((e, f)) => {
            (shared.log)(&format!("dl: v/{id}/{idx}.m3u8 {f:?}: {e:#}"));
            let _ = write_simple(stream, 403, "Forbidden", "text/plain; charset=utf-8", b"Forbidden", head);
            return;
        }
    };
    let variants = hls::parse_master(&master_text, &master_url);
    let Some(v) = variants.get(idx) else {
        let _ = write_simple(stream, 404, "Not Found", "text/plain; charset=utf-8", b"Not found", head);
        return;
    };
    let media_text = match tw.get(&v.uri) {
        Ok(t) => t,
        Err(e) => {
            (shared.log)(&format!("dl: v/{id}/{idx}.m3u8 media error: {e:#}"));
            let _ = write_simple(stream, 502, "Bad Gateway", "text/plain; charset=utf-8", b"Upstream error", head);
            return;
        }
    };
    let (playlist, recording) = hls::past_broadcast(&media_text, &v.uri);
    if recording {
        let html = page_message(&shared.token, tr("This broadcast is still live. Download it once it ends."));
        let _ = write_simple(stream, 409, "Conflict", "text/html; charset=utf-8", html.as_bytes(), head);
        (shared.log)(&format!("dl: v/{id}/{idx}.m3u8 409 still live"));
        return;
    }
    let fname = file_name(&channel, &title, &v.name, "m3u8");
    let cd = content_disposition(&fname);
    let bytes = playlist.as_bytes();
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Disposition: {cd}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    if !head {
        let _ = stream.write_all(bytes);
    }
    let _ = stream.flush();
    (shared.log)(&format!("dl: v/{id}/{idx}.m3u8 200 ({} bytes)", bytes.len()));
}

enum StreamErr {
    /// Client write failed or relay was cancelled (stop immediately).
    Cancelled,
    /// Upstream failed before any bytes of this segment were written to the client (safe to retry).
    UpstreamBeforeBytes,
    /// Upstream failed after partial bytes were already written to the client (abort to avoid corruption).
    UpstreamAfterBytes,
}

fn stream_url_to_socket(
    tw: &Twitch,
    url: &str,
    stream: &mut TcpStream,
    buf: &mut [u8],
    shared: &Shared,
    my_gen: u64,
) -> Result<(), StreamErr> {
    let resp = tw.agent().get(url).call().map_err(|_| StreamErr::UpstreamBeforeBytes)?;
    let mut reader = resp.into_reader();
    let mut sent_bytes: u64 = 0;
    loop {
        if shared.stop.load(Ordering::Relaxed) || shared.stream_gen.load(Ordering::Relaxed) != my_gen {
            return Err(StreamErr::Cancelled);
        }
        let n = reader.read(buf).map_err(|_| {
            if sent_bytes == 0 {
                StreamErr::UpstreamBeforeBytes
            } else {
                StreamErr::UpstreamAfterBytes
            }
        })?;
        if n == 0 {
            break;
        }
        if write!(stream, "{n:X}\r\n").is_err()
            || stream.write_all(&buf[..n]).is_err()
            || stream.write_all(b"\r\n").is_err()
        {
            return Err(StreamErr::Cancelled);
        }
        sent_bytes += n as u64;
    }
    Ok(())
}

fn handle_video_file(stream: &mut TcpStream, shared: &Shared, id: &str, idx: usize, head: bool) {
    let tw = make_twitch(&shared.auth);
    let meta = vod::video(&tw, id).ok();
    let (title, channel) = match &meta {
        Some(v) => (
            v.title.clone(),
            if v.channel_name.is_empty() { v.channel_login.clone() } else { v.channel_name.clone() },
        ),
        None => (format!("Video {id}"), String::new()),
    };
    let (master_url, master_text) = match vodplay::vod_master(&tw, id) {
        Ok(m) => m,
        Err((e, f)) => {
            (shared.log)(&format!("dl: v/{id}/{idx} {f:?}: {e:#}"));
            let _ = write_simple(stream, 403, "Forbidden", "text/plain; charset=utf-8", b"Forbidden", head);
            return;
        }
    };
    let variants = hls::parse_master(&master_text, &master_url);
    let Some(v) = variants.get(idx) else {
        let _ = write_simple(stream, 404, "Not Found", "text/plain; charset=utf-8", b"Not found", head);
        return;
    };
    let media_text = match tw.get(&v.uri) {
        Ok(t) => t,
        Err(e) => {
            (shared.log)(&format!("dl: v/{id}/{idx} media error: {e:#}"));
            let _ = write_simple(stream, 502, "Bad Gateway", "text/plain; charset=utf-8", b"Upstream error", head);
            return;
        }
    };
    let (_, recording) = hls::past_broadcast(&media_text, &v.uri);
    if recording {
        let html = page_message(&shared.token, tr("This broadcast is still live. Download it once it ends."));
        let _ = write_simple(stream, 409, "Conflict", "text/html; charset=utf-8", html.as_bytes(), head);
        (shared.log)(&format!("dl: v/{id}/{idx} 409 still live"));
        return;
    }
    let media = hls::parse_media(&media_text, &v.uri, &tw.cfg.ad_class);
    let fmp4 = is_fmp4_media(&media);
    let (ext, ctype) = if fmp4 { ("mp4", "video/mp4") } else { ("ts", "video/mp2t") };
    let fname = file_name(&channel, &title, &v.name, ext);
    let cd = content_disposition(&fname);

    let hdr = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Disposition: {cd}\r\nTransfer-Encoding: chunked\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(hdr.as_bytes()).is_err() {
        return;
    }
    let _ = stream.flush();
    if head {
        (shared.log)(&format!("dl: v/{id}/{idx}.{ext} 200 HEAD"));
        return;
    }

    // Last-wins single relay.
    let my_gen = shared.stream_gen.fetch_add(1, Ordering::Relaxed) + 1;
    shared.active_streams.fetch_add(1, Ordering::Relaxed);
    let _active_guard = CounterGuard(shared.active_streams.clone());

    let mut buf = vec![0u8; COPY_BUF_BYTES];
    let mut last_map: Option<String> = None;
    let total = media.segments.len();
    let mut sent = 0usize;

    for seg in &media.segments {
        if shared.stop.load(Ordering::Relaxed) || shared.stream_gen.load(Ordering::Relaxed) != my_gen {
            (shared.log)(&format!("dl: v/{id}/{idx}.{ext} stopped at {sent}/{total} segs"));
            return;
        }
        if let Some(tag) = &seg.map {
            if last_map.as_deref() != Some(tag.as_str()) {
                if let Some(init_uri) = map_uri_from_tag(tag) {
                    let mut ok = false;
                    for _ in 0..=SEGMENT_RETRIES {
                        match stream_url_to_socket(&tw, init_uri, stream, &mut buf, shared, my_gen) {
                            Ok(()) => {
                                ok = true;
                                break;
                            }
                            Err(StreamErr::Cancelled) => {
                                (shared.log)(&format!("dl: v/{id}/{idx}.{ext} stopped at init ({sent}/{total} segs)"));
                                return;
                            }
                            Err(StreamErr::UpstreamAfterBytes) => {
                                (shared.log)(&format!("dl: v/{id}/{idx}.{ext} init aborted mid-stream at {sent}/{total} segs"));
                                return;
                            }
                            Err(StreamErr::UpstreamBeforeBytes) => {}
                        }
                    }
                    if !ok {
                        (shared.log)(&format!("dl: v/{id}/{idx}.{ext} init failed at {sent}/{total} segs"));
                        return;
                    }
                }
                last_map = Some(tag.clone());
            }
        }
        let mut ok = false;
        for _ in 0..=SEGMENT_RETRIES {
            match stream_url_to_socket(&tw, &seg.uri, stream, &mut buf, shared, my_gen) {
                Ok(()) => {
                    ok = true;
                    break;
                }
                Err(StreamErr::Cancelled) => {
                    (shared.log)(&format!("dl: v/{id}/{idx}.{ext} stopped at {sent}/{total} segs"));
                    return;
                }
                Err(StreamErr::UpstreamAfterBytes) => {
                    (shared.log)(&format!("dl: v/{id}/{idx}.{ext} segment aborted mid-stream at {sent}/{total} segs"));
                    return;
                }
                Err(StreamErr::UpstreamBeforeBytes) => {}
            }
        }
        if !ok {
            (shared.log)(&format!("dl: v/{id}/{idx}.{ext} segment failed at {sent}/{total} segs"));
            return;
        }
        sent += 1;
        shared.touch();
    }
    let _ = stream.write_all(b"0\r\n\r\n");
    let _ = stream.flush();
    (shared.log)(&format!("dl: v/{id}/{idx}.{ext} 200 {sent} segs"));
}

fn handle_clip(stream: &mut TcpStream, shared: &Shared, slug: &str, head: bool) {
    let tw = make_twitch(&shared.auth);
    let clip = match vodplay::clip_playback(&tw, slug) {
        Ok(c) => c,
        Err(e) => {
            (shared.log)(&format!("dl: c/{slug} error: {e:#}"));
            let html = page_message(&shared.token, tr("An error occurred while playing this content"));
            let _ = write_simple(stream, 404, "Not Found", "text/html; charset=utf-8", html.as_bytes(), head);
            return;
        }
    };
    let qualities: Vec<String> = clip.files.iter().map(|f| f.name.clone()).collect();
    let html = page_clip(&shared.token, slug, &clip.title, &qualities);
    let _ = write_simple(stream, 200, "OK", "text/html; charset=utf-8", html.as_bytes(), head);
    (shared.log)(&format!("dl: c/{slug} 200 ({} qualities)", qualities.len()));
}

fn handle_clip_file(stream: &mut TcpStream, shared: &Shared, slug: &str, idx: usize, head: bool) {
    let tw = make_twitch(&shared.auth);
    let clip = match vodplay::clip_playback(&tw, slug) {
        Ok(c) => c,
        Err(e) => {
            (shared.log)(&format!("dl: c/{slug}/{idx}.mp4 error: {e:#}"));
            let _ = write_simple(stream, 404, "Not Found", "text/plain; charset=utf-8", b"Not found", head);
            return;
        }
    };
    let Some(file) = clip.files.get(idx) else {
        let _ = write_simple(stream, 404, "Not Found", "text/plain; charset=utf-8", b"Not found", head);
        return;
    };
    let _ = write_redirect(stream, 302, "Found", &file.signed_url);
    (shared.log)(&format!("dl: c/{slug}/{idx}.mp4 302"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_link_variants() {
        assert_eq!(parse_link("2955606853"), Some(Target::Video("2955606853".into())));
        assert_eq!(parse_link("  2955606853 \n"), Some(Target::Video("2955606853".into())));
        assert_eq!(parse_link("twitch.tv/videos/2955606853"), Some(Target::Video("2955606853".into())));
        assert_eq!(parse_link("https://www.twitch.tv/videos/2955606853"), Some(Target::Video("2955606853".into())));
        assert_eq!(parse_link("http://m.twitch.tv/videos/2955606853?t=1h2m3s"), Some(Target::Video("2955606853".into())));
        assert_eq!(parse_link("HTTPS://WWW.TWITCH.TV/videos/12345#frag"), Some(Target::Video("12345".into())));

        assert_eq!(parse_link("https://clips.twitch.tv/AwkwardHelplessSalamanderSwiftRage"), Some(Target::Clip("AwkwardHelplessSalamanderSwiftRage".into())));
        assert_eq!(parse_link("clips.twitch.tv/My_Clip-123?foo=bar"), Some(Target::Clip("My_Clip-123".into())));
        assert_eq!(parse_link("https://www.twitch.tv/someuser/clip/My_Clip-123"), Some(Target::Clip("My_Clip-123".into())));
        assert_eq!(parse_link("https://m.twitch.tv/clip/My_Clip-123"), Some(Target::Clip("My_Clip-123".into())));
        assert_eq!(parse_link("https://clips.twitch.tv/embed?clip=My_Clip-123&parent=example.com"), Some(Target::Clip("My_Clip-123".into())));

        assert_eq!(parse_link("https://www.twitch.tv/someuser"), None);
        assert_eq!(parse_link("https://www.twitch.tv/videos/abc123"), None);
        assert_eq!(parse_link("https://example.com/videos/12345"), None);
        assert_eq!(parse_link("ftp://twitch.tv/videos/12345"), None);
        assert_eq!(parse_link("clips.twitch.tv/embed"), None);
        assert_eq!(parse_link(""), None);
    }

    #[test]
    fn token_hex_formats_32_lowercase_chars() {
        let h = token_hex([0x00, 0x01, 0x0a, 0x1f, 0x20, 0x3b, 0x4c, 0x5d, 0x6e, 0x7f, 0x80, 0x99, 0xaa, 0xbb, 0xcc, 0xff]);
        assert_eq!(h, "00010a1f203b4c5d6e7f8099aabbccff");
        assert_eq!(h.len(), 32);
    }

    #[test]
    fn route_checks_token_method_and_traversal() {
        let t = "0123456789abcdef0123456789abcdef";
        assert_eq!(route("GET", &format!("/{t}/"), t), Route::Form);
        assert_eq!(route("HEAD", &format!("/{t}/?x=1"), t), Route::Form);
        assert_eq!(route("POST", &format!("/{t}/"), t), Route::Submit);
        assert_eq!(route("GET", &format!("/{t}/v/12345"), t), Route::Video("12345".into()));
        assert_eq!(route("GET", &format!("/{t}/v/12345/0.m3u8"), t), Route::VideoList("12345".into(), 0));
        assert_eq!(route("GET", &format!("/{t}/v/12345/2.mp4"), t), Route::VideoFile("12345".into(), 2));
        assert_eq!(route("HEAD", &format!("/{t}/v/12345/2.ts"), t), Route::VideoFile("12345".into(), 2));
        assert_eq!(route("GET", &format!("/{t}/c/Cool_Slug-1"), t), Route::Clip("Cool_Slug-1".into()));
        assert_eq!(route("GET", &format!("/{t}/c/Cool_Slug-1/0.mp4"), t), Route::ClipFile("Cool_Slug-1".into(), 0));

        assert_eq!(route("GET", "/wrongtoken/", t), Route::NotFound);
        assert_eq!(route("GET", &format!("/{t}"), t), Route::NotFound);
        assert_eq!(route("GET", &format!("/{t}/v/../etc/passwd"), t), Route::NotFound);
        assert_eq!(route("GET", &format!("/{t}/v/12345/abc.m3u8"), t), Route::NotFound);
        assert_eq!(route("DELETE", &format!("/{t}/"), t), Route::NotFound);
        assert_eq!(route("PUT", &format!("/{t}/v/12345"), t), Route::NotFound);
        assert_eq!(route("POST", &format!("/{t}/v/12345"), t), Route::NotFound);
    }

    #[test]
    fn form_url_decodes_and_enforces_limit() {
        assert_eq!(
            form_url(b"url=https%3A%2F%2Fwww.twitch.tv%2Fvideos%2F123+"),
            Some("https://www.twitch.tv/videos/123 ".into())
        );
        assert_eq!(form_url(b"other=1&url=2955606853"), Some("2955606853".into()));
        assert_eq!(form_url(b"other=1"), None);
        let big = vec![b'a'; MAX_BODY_BYTES + 1];
        assert_eq!(form_url(&big), None);
    }

    #[test]
    fn html_escape_escapes_all_five() {
        assert_eq!(html_escape(r#"<a href="x">&'test'</a>"#), "&lt;a href=&quot;x&quot;&gt;&amp;&#39;test&#39;&lt;/a&gt;");
    }

    #[test]
    fn file_name_sanitizes_and_truncates_utf8() {
        assert_eq!(file_name("ch:a/n", "hi*world?", "1080p60", "mp4"), "ch a n - hi world (1080p60).mp4");
        let long = "ñ".repeat(150);
        let f = file_name("chan", &long, "720p", "ts");
        assert!(f.ends_with(" (720p).ts"), "quality suffix lost: {f}");
        assert!(f.chars().count() <= 123);
    }

    #[test]
    fn page_clip_escapes_slug_and_title() {
        i18n::set(Lang::En);
        let html = page_clip("tok", "bad\"slug", "<b>clip</b>", &["1080p60".into()]);
        assert!(!html.contains("bad\"slug"));
        assert!(html.contains("/tok/c/bad&quot;slug/0.mp4"));
        assert!(html.contains("&lt;b&gt;clip&lt;/b&gt;"));
    }

    #[test]
    fn size_text_formats_mb_and_gb() {
        i18n::set(Lang::En);
        assert_eq!(size_text(500 * 1024 * 1024), "500.0 MB");
        assert_eq!(size_text(3 * 1024 * 1024 * 1024), "3.0 GB");
        i18n::set(Lang::EsEs);
        assert_eq!(size_text(1610612736), "1,5 GB");
        i18n::set(Lang::En);
    }

    #[test]
    fn page_video_escapes_title_and_channel() {
        i18n::set(Lang::En);
        let html = page_video("tok", "123", "<script>alert(1)</script>", "ch&1", &[("1080p60".into(), 1024 * 1024 * 100)], true);
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("ch&amp;1"));
        assert!(html.contains("/tok/v/123/0.mp4"));
        assert!(html.contains("/tok/v/123/0.m3u8"));
    }

    #[test]
    fn read_request_bounds_unterminated_line_and_large_body() {
        let zeros = vec![0u8; 100_000];
        let mut cursor = std::io::Cursor::new(zeros);
        assert_eq!(read_request_from(&mut cursor).err(), Some(ReadErr::TooLarge));
        assert!(cursor.position() <= (MAX_HEADER_BYTES + MAX_BODY_BYTES + 1) as u64);

        let big_post = b"POST /t/ HTTP/1.1\r\nContent-Length: 3000\r\n\r\n";
        assert_eq!(read_request_from(&big_post[..]).err(), Some(ReadErr::TooLarge));

        let ok_post = b"POST /t/ HTTP/1.1\r\nContent-Length: 7\r\n\r\nurl=123";
        let req = read_request_from(&ok_post[..]).unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/t/");
        assert_eq!(req.body, b"url=123");
    }
}
