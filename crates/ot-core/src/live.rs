//! Upstream pollers and the session that keeps a [`Timeline`] fed.

use crate::config::Way;
use crate::delay::{date_of, Delay};
use crate::hls::{self, Segment};
use crate::i18n::{tr, trf};
use crate::timeline::{Source, Timeline};
use crate::twitch::Twitch;
use std::time::{Duration, Instant};

/// How many segments a fresh upstream hands out at once (joins near the live edge).
const JOIN_SEGMENTS: usize = 3;
/// No new segment for this long: the upstream is resolved again.
const STALL: Duration = Duration::from_secs(12);
/// Interval between polls of the live recording playlist (it can be thousands of lines long).
const RECORDING_POLL: Duration = Duration::from_secs(5);
/// Backoff after a recording lookup fails or the channel has no live recording.
const RECORDING_RETRY: Duration = Duration::from_secs(30);
/// The same for a delayed session: each second it is known sooner is one less of delay needed.
const RECORDING_POLL_DELAYED: Duration = Duration::from_secs(3);
/// How far (ms) the elapsed time of a playlist that begins with an ad is ahead of that ad's date.
const AD_ELAPSED_AHEAD: u64 = 2_000;

/// Which segments of a fetched playlist are new. Pure: see the tests.
///
/// Every re-resolve gives a new usher session whose numbering is its own (a fresh token that got a
/// preroll starts at MEDIA-SEQUENCE 0, a clean one carries the stream's), so the cursor is dropped then
/// and the next fetch joins at the edge, its first segment marked as a discontinuity. The same happens
/// when the newest sequence falls behind the cursor.
#[derive(Debug, Default, Clone)]
pub struct Cursor {
    pub next_seq: Option<u64>,
    /// Set when the cursor was dropped on a running upstream: the next join is a discontinuity.
    pub rejoin: bool,
    pub resets: u32,
    /// Joins take the whole playlist (a delayed session plays from further back).
    pub deep: bool,
}

impl Cursor {
    pub fn drop_cursor(&mut self) {
        if self.next_seq.is_some() {
            self.rejoin = true;
            self.resets += 1;
        }
        self.next_seq = None;
    }

    pub fn select(&mut self, segments: Vec<Segment>) -> Vec<Segment> {
        if let (Some(next), Some(last)) = (self.next_seq, segments.last()) {
            if last.seq + 1 < next {
                self.drop_cursor();
            }
        }
        let mut new: Vec<Segment> = match self.next_seq {
            None if self.deep => segments,
            None => {
                let n = segments.len();
                segments.into_iter().skip(n.saturating_sub(JOIN_SEGMENTS)).collect()
            }
            Some(next) => segments.into_iter().filter(|s| s.seq >= next).collect(),
        };
        new.retain(|s| !s.uri.is_empty());
        if let Some(last) = new.last() {
            self.next_seq = Some(last.seq + 1);
            if std::mem::take(&mut self.rejoin) {
                new[0].discontinuity = true;
            }
        }
        new
    }
}

pub struct Upstream {
    pub way: Way,
    pub max_height: u32,
    url: Option<String>,
    pub quality: String,
    /// The master's qualities (Twitch's name, height), best first: the player's quality menu.
    pub variants: Vec<(String, u32)>,
    pub cursor: Cursor,
    /// When the last new segment arrived (a playlist that stops moving is resolved again).
    last_new: Option<Instant>,
    /// Signed in, the signed-in viewer's list is asked beside the guest's for Twitch's 1440p (the main upstream).
    pub high: bool,
    /// How many of the variants only the account's list has (Twitch's 1440p).
    pub extra: usize,
    /// The picked variant as a master declares it (codecs, picture, frame rate): the TV sets its decoder up by it.
    pub inf: String,
    /// The picked variant is one only the account's list has (Twitch's 1440p, HEVC).
    pub playing_high: bool,
    /// Test hook (issue 1): between these instants the media playlist stays as it was when they began, as a Twitch
    /// edge that stops moving; at this instant one fetch fails, as the network does.
    pub fake_stuck: Option<(Instant, Instant)>,
    stuck_text: Option<String>,
    pub fake_error: Option<Instant>,
    /// When the commercial break in the playlist ends, as its newest segments told it.
    break_ends: Option<Instant>,
    /// When the broadcast began (ms), by the segments' dates and Twitch's elapsed time.
    origin: Option<u64>,
    /// The playing master was asked for with the account.
    pub by_account: bool,
}

/// A commercial break every way has, no clean picture meanwhile (bolli session.ts BreakLeft).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wait {
    /// None: Twitch does not tell.
    pub ends_at: Option<Instant>,
}

impl Wait {
    /// How long until the stream is back (bolli break-badge.ts tick).
    pub fn line(&self, now: Instant) -> String {
        match self.clock(now) {
            Some(c) => trf("Back in {0}", &[&c]),
            None => tr("Back in a moment").into(),
        }
    }

    /// The time left as m:ss, seconds rounded up (None: not told, or over).
    fn clock(&self, now: Instant) -> Option<String> {
        let s = self.ends_at?.saturating_duration_since(now).as_millis().div_ceil(1000);
        (s > 0).then(|| format!("{}:{:02}", s / 60, s % 60))
    }
}

impl Upstream {
    pub fn new(way: Way, max_height: u32) -> Upstream {
        Upstream {
            way,
            max_height,
            url: None,
            quality: String::new(),
            variants: Vec::new(),
            cursor: Cursor::default(),
            last_new: None,
            high: false,
            extra: 0,
            inf: String::new(),
            playing_high: false,
            fake_stuck: None,
            stuck_text: None,
            fake_error: None,
            break_ends: None,
            origin: None,
            by_account: false,
        }
    }

    pub fn resets(&self) -> u32 {
        self.cursor.resets
    }

    pub fn resolve(&mut self, tw: &Twitch, login: &str) -> anyhow::Result<()> {
        // (the signed-in viewer's list for Twitch's 1440p, asked at the same time: bolli session.ts HighList)
        let high = self.high && tw.auth.is_some();
        let way = self.way.clone();
        let (vs, extra, by_account) = std::thread::scope(|sc| {
            let account = high.then(|| {
                sc.spawn(|| -> anyhow::Result<Vec<hls::Variant>> {
                    let t = tw.live_token_as(login, &way.player_type, &way.platform, false)?;
                    let url = tw.live_master_url_high(login, &t);
                    Ok(hls::parse_master(&tw.get(&url)?, &url))
                })
            });
            let guest = self.resolve_guest(tw, login);
            let account = account.and_then(|h| h.join().ok()).and_then(|r| r.ok()).unwrap_or_default();
            guest.map(|(vs, by_account)| {
                let extra = hls::extra_variants(&vs, &account);
                (hls::merged(&vs, &extra), extra.len(), by_account)
            })
        })?;
        let v = hls::pick(&vs, self.max_height).ok_or_else(|| anyhow::anyhow!("master without variants"))?;
        self.playing_high = extra > 0 && v.codecs.starts_with("hev");
        self.extra = extra;
        self.by_account = by_account;
        self.inf = format!("BANDWIDTH={},RESOLUTION={}x{},CODECS=\"{}\",FRAME-RATE={:.3}", v.bandwidth.max(1), v.width, v.height, v.codecs, v.fps);
        self.quality = v.name.clone();
        self.variants = vs.iter().filter(|v| v.height > 0).map(|v| (v.name.clone(), v.height)).collect();
        self.url = Some(v.uri.clone());
        // A new usher session numbers its own segments.
        self.cursor.drop_cursor();
        Ok(())
    }

    /// The guest's master (or the account's: asked for so, or for a subscribers-only stream): its variants, and whether it is the account's.
    fn resolve_guest(&self, tw: &Twitch, login: &str) -> anyhow::Result<(Vec<hls::Variant>, bool)> {
        let account = || -> anyhow::Result<(Vec<hls::Variant>, bool)> {
            let t = tw.live_token_as(login, &self.way.player_type, &self.way.platform, false)?;
            let url = tw.live_master_url(login, &t);
            Ok((hls::parse_master(&tw.get(&url)?, &url), true))
        };
        // (main only: a backup is there for the breaks, no account needed. Refused, say an old sign-in: as a guest)
        if self.high && tw.account_first() {
            if let Ok(vs) = account() {
                return Ok(vs);
            }
        }
        let t = tw.live_token(login, &self.way.player_type, &self.way.platform)?;
        let master_url = tw.live_master_url(login, &t);
        let (master_url, master) = match tw.get(&master_url) {
            Ok(m) => (master_url, m),
            // Subscribers only (usher 403 unauthorized_entitlements): the guest's token cannot have it, the
            // account's may (bolli session.ts: asked again signed in, as the past broadcasts are).
            Err(e) if tw.auth.is_some() && crate::gate::classify_error(&e, false) == crate::gate::Failure::SubOnly => {
                return account();
            }
            Err(e) => return Err(e),
        };
        Ok((hls::parse_master(&master, &master_url), false))
    }

    /// The segments not handed out before (oldest first). The URL is only asked again on an error or
    /// a stall: a periodic re-resolve would draw a fresh preroll each time.
    pub fn fetch_new(&mut self, tw: &Twitch, login: &str) -> anyhow::Result<Vec<Segment>> {
        if self.last_new.is_some_and(|t| t.elapsed() > STALL) {
            self.url = None; // no new segment for several target durations
            self.last_new = None;
        }
        if self.url.is_none() {
            self.resolve(tw, login)?;
        }
        let url = self.url.clone().unwrap_or_default();
        let now = Instant::now();
        if self.fake_error.is_some_and(|t| now >= t) {
            self.fake_error = None;
            self.url = None;
            anyhow::bail!("test: a made-up network error");
        }
        let stuck = self.fake_stuck.is_some_and(|(a, b)| now >= a && now < b);
        if !stuck {
            self.stuck_text = None;
        }
        let text = match self.stuck_text.clone().map(Ok).unwrap_or_else(|| tw.get(&url)) {
            Ok(t) => t,
            Err(e) => {
                self.url = None; // re-resolve next time (expired URL, moved edge)
                return Err(e);
            }
        };
        if stuck && self.stuck_text.is_none() {
            self.stuck_text = Some(text.clone());
        }
        let p = hls::parse_media(&text, &url, &tw.cfg.ad_class);
        self.origin = broadcast_began(&p, &tw.cfg.live_title, self.origin);
        let new = self.cursor.select(p.segments);
        // (only as segments come: a playlist asked twice would push the end back)
        if !new.is_empty() {
            self.break_ends = p.break_left.map(|s| Instant::now() + Duration::from_secs_f64(s.min(3600.0)));
        }
        if p.ended && new.is_empty() {
            // Stream ended normally (#EXT-X-ENDLIST): re-resolve on the next refresh instead of waiting STALL.
            self.url = None;
            self.last_new = None;
        } else if !new.is_empty() || self.last_new.is_none() {
            self.last_new = Some(Instant::now());
        }
        Ok(new)
    }
}

/// When the broadcast began (ms), by the first segment's date and Twitch's elapsed time. `known`: as told before,
/// kept while the playlist carries ads. Joined during a break there is nothing to keep: such a playlist's elapsed
/// time is one live segment ahead of its first ad's date (2.0 s on every channel measured).
fn broadcast_began(p: &hls::MediaPlaylist, live_title: &str, known: Option<u64>) -> Option<u64> {
    let (Some(e), Some(first)) = (p.elapsed, p.segments.first()) else { return known };
    let at = date_of(first);
    if at == 0 {
        return known;
    }
    let ahead = match (p.segments.iter().any(|s| s.is_ad(live_title)), known) {
        (false, _) => 0,
        (true, None) if first.is_ad(live_title) => AD_ELAPSED_AHEAD,
        (true, _) => return known,
    };
    (at + ahead).checked_sub((e * 1000.0) as u64)
}

/// Last-resort live recording state: polled only during a break when no live/backup way is clean.
#[derive(Default)]
struct Recording {
    url: Option<String>,
    cursor: Option<u64>,
    next_poll: Option<Instant>,
    retry_at: Option<Instant>,
}

impl Recording {
    fn can_poll(&self, now: Instant) -> bool {
        if self.retry_at.is_some_and(|t| now < t) {
            return false;
        }
        if self.next_poll.is_some_and(|t| now < t) {
            return false;
        }
        true
    }

    fn note_poll(&mut self, now: Instant) {
        self.next_poll = Some(now + RECORDING_POLL);
    }

    fn note_unavailable(&mut self, now: Instant) {
        self.url = None;
        self.cursor = None;
        self.next_poll = None;
        self.retry_at = Some(now + RECORDING_RETRY);
    }

    fn leave_break(&mut self) {
        self.cursor = None;
        self.next_poll = None;
    }

    fn forget_url(&mut self) {
        self.url = None;
        self.cursor = None;
    }

    /// Fetches the recording playlist with one re-resolve when a previously cached URL fails.
    fn fetch_playlist<R, F>(&mut self, now: Instant, mut resolve: R, mut fetch: F) -> Result<(String, String), String>
    where
        R: FnMut() -> Result<String, String>,
        F: FnMut(&str) -> Result<String, String>,
    {
        let had_cached = self.url.is_some();
        let url = match self.url.clone() {
            Some(u) => u,
            None => match resolve() {
                Ok(u) => {
                    self.url = Some(u.clone());
                    u
                }
                Err(msg) => {
                    self.note_unavailable(now);
                    return Err(msg);
                }
            },
        };
        match fetch(&url) {
            Ok(text) => Ok((url, text)),
            Err(_) if had_cached => {
                // Cached URL expired between breaks: resolve once more before applying the 30 s backoff.
                self.url = None;
                let fresh = match resolve() {
                    Ok(u) => {
                        self.url = Some(u.clone());
                        u
                    }
                    Err(msg) => {
                        self.note_unavailable(now);
                        return Err(msg);
                    }
                };
                match fetch(&fresh) {
                    Ok(text) => Ok((fresh, text)),
                    Err(e2) => {
                        self.note_unavailable(now);
                        Err(e2)
                    }
                }
            }
            Err(e) => {
                self.note_unavailable(now);
                Err(e)
            }
        }
    }
}

/// Whether this refresh should consult the live recording: only during a break with no clean segment added,
/// and only when the backup carried an ad, the timeline is waiting, or the recording is already active.
/// A single empty refresh from a clean backup does not trigger it.
fn should_poll_recording(in_break: bool, clean_added: bool, backup_had_ad: bool, waiting: bool, recording_active: bool) -> bool {
    in_break && !clean_added && (backup_had_ad || waiting || recording_active)
}

/// Pure selection of chunks from a live recording playlist for the current break.
///
/// - Once `cursor` is set: follows by sequence number (`seq >= next`).
/// - Preroll (`!has_output`): last 2 chunks.
/// - Mid-stream with dates (`last_end > 0` and chunks carry PDT): chunks whose end (`at + dur`) passes `last_end`.
/// - Mid-stream without dates: arms `cursor` at `last.seq + 1` so the next newly published chunk is returned.
fn select_recording(segs: Vec<Segment>, cursor: &mut Option<u64>, has_output: bool, last_end: u64) -> Vec<Segment> {
    let segs: Vec<Segment> = segs.into_iter().filter(|s| !s.uri.is_empty()).collect();
    if segs.is_empty() {
        return Vec::new();
    }
    if let Some(next) = *cursor {
        let out: Vec<Segment> = segs.into_iter().filter(|s| s.seq >= next).collect();
        if let Some(last) = out.last() {
            *cursor = Some(last.seq + 1);
        }
        return out;
    }
    if !has_output {
        let n = segs.len();
        let out: Vec<Segment> = segs.into_iter().skip(n.saturating_sub(2)).collect();
        if let Some(last) = out.last() {
            *cursor = Some(last.seq + 1);
        }
        return out;
    }
    let has_dates = segs.iter().any(|s| s.program_date_time.is_some());
    if last_end > 0 && has_dates {
        let out: Vec<Segment> = segs
            .into_iter()
            .filter(|s| {
                let at = s
                    .program_date_time
                    .as_deref()
                    .map(|d| crate::favorites::parse_iso_ms(d.trim_start_matches("#EXT-X-PROGRAM-DATE-TIME:")))
                    .unwrap_or(0);
                let dur_ms = (s.duration.max(0.0) * 1000.0).round() as u64;
                at > 0 && at.saturating_add(dur_ms) > last_end
            })
            .collect();
        if let Some(last) = out.last() {
            *cursor = Some(last.seq + 1);
        }
        return out;
    }
    // Mid-stream without dates: start from the next newly published chunk.
    if let Some(last) = segs.last() {
        *cursor = Some(last.seq + 1);
    }
    Vec::new()
}

/// Strips any URL (which may carry signed tokens) from an error string before storing it in `last_error`.
fn redact_urls(msg: &str) -> String {
    msg.split_whitespace()
        .map(|w| if w.contains("://") { "<url>" } else { w })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The target duration a delayed session tells (s). webOS asks again every 1-3 s with it, where a recording's chunk makes
/// it 10 s. ExoPlayer gives a playlist up after 3.5 times this without a new segment, and those chunks come 10 s apart.
const TOLD_DELAYED: u64 = if cfg!(target_os = "android") { 5 } else { 3 };

/// Main + backup upstreams of one channel feeding one timeline.
pub struct LiveSession {
    pub login: String,
    pub main: Upstream,
    pub backups: Vec<Upstream>,
    pub timeline: Timeline,
    /// Index of the backup in use (the next one is tried when it carries ads too).
    backup_at: usize,
    /// Number of backup ways already tried in the current break due to ads.
    backup_ad_rotations: usize,
    recording: Recording,
    pub last_error: Option<String>,
    /// Test hook: main segments between these instants count as a stitched break.
    pub fake_break: Option<(Instant, Instant)>,
    /// Test hook: the made-up break is on every way.
    pub fake_all: bool,
    /// Watched a little behind live (delay.rs; None: as it comes).
    pub delay: Option<Delay>,
    /// Breaks are skipped (false: main as Twitch sends it, ads and all).
    block: bool,
}

impl LiveSession {
    pub fn new(tw: &Twitch, login: &str, max_height: u32) -> LiveSession {
        let mut main = Upstream::new(Way { player_type: tw.cfg.main_player_type.clone(), platform: tw.cfg.platform.clone() }, max_height);
        main.high = true;
        let backups = tw.cfg.backup.iter().map(|w| Upstream::new(w.clone(), max_height)).collect();
        LiveSession {
            login: login.to_lowercase(),
            main,
            backups,
            timeline: Timeline::new(8),
            backup_at: 0,
            backup_ad_rotations: 0,
            recording: Recording::default(),
            last_error: None,
            fake_break: None,
            fake_all: false,
            delay: None,
            block: true,
        }
    }

    /// Play the breaks too (before the first refresh): main alone, nothing dropped and nothing in its place.
    pub fn leave_ads(&mut self) {
        self.block = false;
        self.backups.clear();
    }

    /// Hand the stream out this much behind live (before the first refresh; zero: as it comes).
    pub fn set_delay(&mut self, by: Duration) {
        self.delay = (!by.is_zero()).then(|| Delay::new(by));
        self.main.cursor.deep = self.delay.is_some();
        // (the TV's player then asks every 1-3 s instead of every 10 s once a recording's chunk is in: measured on webOS)
        self.timeline.told_target = self.delay.as_ref().map(|_| TOLD_DELAYED);
        for b in &mut self.backups {
            b.cursor.deep = self.delay.is_some();
        }
    }

    fn resolve_recording_url(tw: &Twitch, login: &str, max_height: u32) -> Result<String, String> {
        let info = crate::vod::live_info(tw, login).map_err(|e| format!("recording: {}", redact_urls(&format!("{e:#}"))))?;
        let Some(archive) = info.and_then(|u| u.archive) else {
            return Err("recording: none".into());
        };
        let (master_url, master_text) = crate::vodplay::vod_master(tw, &archive.id).map_err(|(_, f)| format!("recording: {f:?}"))?;
        let variants = hls::parse_master(&master_text, &master_url);
        let v = hls::pick(&variants, max_height).ok_or_else(|| "recording: master without variants".to_string())?;
        Ok(v.uri.clone())
    }

    /// A delayed session's refresh: what came is held, and what is due goes to the timeline.
    fn refresh_delayed(&mut self, tw: &Twitch, main_new: Vec<Segment>, backup_new: Vec<Segment>) {
        let live_title = &tw.cfg.live_title;
        let Some(mut d) = self.delay.take() else { return };
        let ads = main_new.iter().filter(|s| s.is_ad(live_title)).count();
        self.timeline.stats.ads_dropped += ads as u64;
        d.feed(main_new, Source::Main, live_title, Instant::now());
        d.feed(backup_new, Source::Backup, live_title, Instant::now());
        let now = Instant::now();
        if d.wants_recording(now) && self.recording.can_poll(now) {
            let (login, max_height) = (self.login.clone(), self.main.max_height);
            let got = self.recording.fetch_playlist(
                now,
                || Self::resolve_recording_url(tw, &login, max_height),
                |u| tw.get(u).map_err(|e| format!("recording: {}", redact_urls(&format!("{e:#}")))),
            );
            match got {
                Ok((url, text)) => {
                    self.recording.next_poll = Some(now + RECORDING_POLL_DELAYED);
                    let p = hls::parse_media(&text, &url, &tw.cfg.ad_class);
                    if p.ended {
                        self.recording.forget_url();
                        d.records = false;
                    } else {
                        d.feed_recording(p.segments, self.main.origin, Instant::now());
                    }
                }
                Err(msg) => {
                    self.last_error = Some(msg);
                    d.records = false;
                }
            }
        }
        let due = d.due(Instant::now());
        self.timeline.put_due(&due, d.breaking, d.waiting);
        self.delay = Some(d);
    }

    /// Polls the live recording if due; returns true if recording chunks were added to the timeline.
    fn poll_recording(&mut self, tw: &Twitch) -> bool {
        let now = Instant::now();
        if !self.recording.can_poll(now) {
            return false;
        }
        let login = self.login.clone();
        let max_height = self.main.max_height;
        let (url, text) = match self.recording.fetch_playlist(
            now,
            || Self::resolve_recording_url(tw, &login, max_height),
            |u| tw.get(u).map_err(|e| format!("recording: {}", redact_urls(&format!("{e:#}")))),
        ) {
            Ok(v) => v,
            Err(msg) => {
                self.last_error = Some(msg);
                return false;
            }
        };
        self.recording.note_poll(now);
        let p = hls::parse_media(&text, &url, &tw.cfg.ad_class);
        if p.ended {
            // Stream restarted and this archive finished: forget the cached URL so the next poll resolves the new one.
            self.recording.forget_url();
            return false;
        }
        let has_output = !self.timeline.segments().is_empty();
        let last_end = self.timeline.last_end();
        let picked = select_recording(p.segments, &mut self.recording.cursor, has_output, last_end);
        if picked.is_empty() {
            return false;
        }
        let before = self.timeline.stats.recording;
        self.timeline.push_recording(&picked);
        self.timeline.stats.recording > before
    }

    fn rotate_backup(&mut self) {
        if self.backups.is_empty() {
            return;
        }
        self.backup_at = (self.backup_at + 1) % self.backups.len();
        // Reset idle stall timer and cursor so switching to a dormant backup joins cleanly at its edge.
        self.backups[self.backup_at].last_new = None;
        self.backups[self.backup_at].cursor.drop_cursor();
    }

    fn on_backup_result(&mut self, breaking: bool, had_ad: bool, had_clean: bool) {
        if !breaking {
            self.backup_ad_rotations = 0;
            return;
        }
        if had_ad {
            // Try each backup way at most once per break so we do not loop into STALL + fresh prerolls.
            if self.backup_ad_rotations < self.backups.len().saturating_sub(1) {
                self.backup_ad_rotations += 1;
                self.rotate_backup();
            }
        } else if had_clean {
            self.backup_ad_rotations = 0;
        }
    }

    /// One refresh of every upstream in use; then the timeline is current.
    pub fn refresh(&mut self, tw: &Twitch) -> anyhow::Result<()> {
        // Main and backup are fetched in parallel (a new session resolves two tokens: zapping time).
        let login = self.login.clone();
        let bi = if self.backups.is_empty() { None } else { Some(self.backup_at % self.backups.len()) };
        let (main_r, backup_r) = {
            let main = &mut self.main;
            let backup = bi.map(|i| &mut self.backups[i]);
            std::thread::scope(|sc| {
                let h = backup.map(|b| sc.spawn(|| b.fetch_new(tw, &login)));
                let m = main.fetch_new(tw, &login);
                (m, h.map(|h| h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("backup thread panicked")))))
            })
        };
        let (mut main_new, main_err) = match main_r {
            Ok(m) => (m, None),
            Err(e) => {
                let msg = format!("{e:#}");
                let off = msg.contains("Can not find channel") || msg.contains("offline or no token");
                if self.delay.as_ref().is_some_and(|d| !off || !d.over(Instant::now())) {
                    // What is held still plays: only the live edge is missing a turn.
                    self.last_error = Some(format!("main: {msg}"));
                    self.refresh_delayed(tw, Vec::new(), backup_r.unwrap_or_else(|| Ok(Vec::new())).unwrap_or_default());
                    return if self.timeline.segments().is_empty() { Err(e) } else { Ok(()) };
                }
                if !self.timeline.in_break() || off {
                    return Err(e);
                }
                (Vec::new(), Some(e))
            }
        };
        let live_title = tw.cfg.live_title.clone();
        let now = Instant::now();
        let faked = self.fake_break.is_some_and(|(from, to)| now >= from && now < to);
        if faked {
            for s in &mut main_new {
                s.title = "FAKE-AD".into(); // test hook: a simulated mid-roll
            }
        }
        if !self.block {
            self.timeline.stats.ads_shown += main_new.iter().filter(|s| s.is_ad(&live_title)).count() as u64;
            main_new.iter_mut().for_each(|s| s.title.clone_from(&live_title));
        }
        let breaking = self.main_breaking(&main_new, &live_title);
        let mut backup_new = Vec::new();
        let mut backup_had_ad = false;
        if let (Some(i), Some(r)) = (bi, backup_r) {
            // The backup is polled every refresh so it is warm (its edge known) when a break starts.
            match r {
                Ok(mut b) => {
                    if faked && self.fake_all {
                        b.iter_mut().for_each(|s| s.title = "FAKE-AD".into());
                    }
                    let had_ad = b.iter().any(|s| s.is_ad(&live_title));
                    let had_clean = b.iter().any(|s| !s.is_ad(&live_title));
                    backup_had_ad = had_ad;
                    self.on_backup_result(breaking, had_ad, had_clean);
                    backup_new = b;
                }
                Err(e) => {
                    self.last_error = Some(format!("backup {}: {e}", self.backups[i].way.player_type));
                    self.rotate_backup();
                }
            }
        }
        if self.delay.is_some() {
            self.refresh_delayed(tw, main_new, backup_new);
            return Ok(());
        }
        if let Some(e) = main_err {
            if backup_new.iter().any(|s| !s.is_ad(&live_title)) {
                self.last_error = Some(format!("main: {e:#}"));
                self.recording.leave_break();
                self.timeline.push(&[], &backup_new, &live_title);
                return Ok(());
            }
            if self.poll_recording(tw) {
                self.last_error = Some(format!("main: {e:#}"));
                return Ok(());
            }
            return Err(e);
        }
        let clean_before = self.timeline.stats.main + self.timeline.stats.backup;
        self.timeline.push(&main_new, &backup_new, &live_title);
        let clean_added = self.timeline.stats.main + self.timeline.stats.backup > clean_before;
        if !self.timeline.in_break() || clean_added {
            self.recording.leave_break();
        } else if should_poll_recording(
            self.timeline.in_break(),
            clean_added,
            backup_had_ad,
            self.timeline.waiting(),
            self.recording.cursor.is_some(),
        ) {
            self.poll_recording(tw);
        }
        Ok(())
    }

    fn main_breaking(&self, main_new: &[Segment], live_title: &str) -> bool {
        let under_way = self.delay.as_ref().map_or(self.timeline.in_break(), |d| d.breaking);
        main_new.iter().any(|s| s.is_ad(live_title)) || (main_new.is_empty() && under_way)
    }

    /// The break the viewer waits out (None: there is a picture).
    pub fn waiting(&self) -> Option<Wait> {
        let now = Instant::now();
        let fake = self.fake_break.filter(|(from, to)| self.fake_all && now >= *from && now < *to).map(|(_, to)| to);
        self.timeline.waiting().then(|| Wait { ends_at: fake.or(self.main.break_ends) })
    }

    pub fn backup_quality(&self) -> &str {
        if self.backups.is_empty() {
            return "";
        }
        &self.backups[self.backup_at % self.backups.len()].quality
    }

    pub fn backup_way(&self) -> String {
        if self.backups.is_empty() {
            return String::new();
        }
        let w = &self.backups[self.backup_at % self.backups.len()].way;
        format!("{}/{}", w.player_type, w.platform)
    }
}

#[cfg(test)]
mod tests {
    use super::Cursor;
    use crate::hls::Segment;

    fn segs(from: u64, n: u64) -> Vec<Segment> {
        (from..from + n)
            .map(|q| Segment { seq: q, duration: 2.0, title: "live".into(), uri: format!("u{q}"), map: None, program_date_time: None, discontinuity: false })
            .collect()
    }

    #[test]
    fn wait_counts_down() {
        // (the clock, not the line: another test changes the language meanwhile)
        let now = std::time::Instant::now();
        let at = |ms: u64| super::Wait { ends_at: Some(now + std::time::Duration::from_millis(ms)) }.clock(now);
        assert_eq!(at(20_000).as_deref(), Some("0:20"));
        assert_eq!(at(19_001).as_deref(), Some("0:20"));
        assert_eq!(at(65_000).as_deref(), Some("1:05"));
        assert_eq!(at(0), None);
        assert_eq!(super::Wait { ends_at: None }.clock(now), None);
    }

    #[test]
    fn broadcast_began_is_known_when_joined_during_a_break() {
        let list = |sec: u32, elapsed: &str, titles: &[&str]| {
            let mut t = format!("#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-TWITCH-ELAPSED-SECS:{elapsed}\n");
            for (i, title) in titles.iter().enumerate() {
                t += &format!("#EXT-X-PROGRAM-DATE-TIME:2026-12-29T12:00:{:02}.000Z\n#EXTINF:2.000,{title}\nhttps://x.test/{i}.ts\n", sec + 2 * i as u32);
            }
            crate::hls::parse_media(&t, "https://x.test/p.m3u8", "twitch-stitched-ad")
        };
        let began = Some(crate::favorites::parse_iso_ms("2026-12-29T11:00:00.000Z"));
        // The same broadcast, joined clean and joined during a break.
        assert_eq!(super::broadcast_began(&list(0, "3600.000", &["live", "live"]), "live", None), began);
        assert_eq!(super::broadcast_began(&list(0, "3602.000", &["ad", "ad"]), "live", None), began);
        assert_eq!(super::broadcast_began(&list(0, "3602.000", &["ad", "live"]), "live", None), began);
        // Known from before, a break does not move it; a clean playlist corrects it.
        assert_eq!(super::broadcast_began(&list(4, "3600.000", &["ad", "ad"]), "live", began), began);
        assert_eq!(super::broadcast_began(&list(0, "3600.000", &["live"]), "live", Some(1)), began);
        // A break further on in the first playlist: not told.
        assert_eq!(super::broadcast_began(&list(0, "3600.000", &["live", "ad"]), "live", None), None);
    }

    #[test]
    fn joins_then_follows() {
        let mut c = Cursor::default();
        let a = c.select(segs(100, 10));
        assert_eq!(a.iter().map(|s| s.seq).collect::<Vec<_>>(), [107, 108, 109]);
        assert!(!a[0].discontinuity);
        assert!(c.select(segs(101, 10)).iter().map(|s| s.seq).eq([110]));
        assert!(c.select(segs(101, 10)).is_empty());
    }

    #[test]
    fn renumbered_playlist_rejoins_with_discontinuity() {
        let mut c = Cursor::default();
        c.select(segs(15900, 10));
        // A new usher session (e.g. a re-resolve that drew a preroll) numbers from 0.
        let b = c.select(segs(0, 3));
        assert_eq!(b.iter().map(|s| s.seq).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(b[0].discontinuity && !b[1].discontinuity);
        assert_eq!(c.resets, 1);
        assert!(c.select(segs(1, 3)).iter().map(|s| s.seq).eq([3]));
    }

    #[test]
    fn resolve_drops_cursor_even_when_numbers_go_up() {
        let mut c = Cursor::default();
        c.select(segs(10, 5));
        c.drop_cursor(); // what Upstream::resolve does
        let b = c.select(segs(500, 8));
        assert_eq!(b.first().map(|s| (s.seq, s.discontinuity)), Some((505, true)));
    }

    #[test]
    fn backup_rotation_stops_after_trying_all_ways_with_ads() {
        let tw = crate::twitch::Twitch::new(Default::default(), None);
        let mut s = super::LiveSession::new(&tw, "ch", 1080);
        let n = s.backups.len();
        assert_eq!(n, 7);
        assert_eq!(s.backup_at, 0);

        for expected in 1..n {
            s.on_backup_result(true, true, false);
            assert_eq!(s.backup_at, expected);
        }
        // After trying all backup ways, stay on the last instead of wrapping back to 0.
        s.on_backup_result(true, true, false);
        assert_eq!(s.backup_at, n - 1);
        s.on_backup_result(true, true, false);
        assert_eq!(s.backup_at, n - 1);

        // Once the break ends, rotation budget resets.
        s.on_backup_result(false, false, true);
        assert_eq!(s.backup_ad_rotations, 0);
    }

    fn rec_seg(seq: u64, sec: Option<u64>, dur: f64) -> Segment {
        Segment {
            seq,
            duration: dur,
            title: String::new(),
            uri: format!("https://c/vod/{seq}.ts"),
            map: None,
            program_date_time: sec.map(|s| format!("#EXT-X-PROGRAM-DATE-TIME:2026-12-26T12:00:{s:02}.000Z")),
            discontinuity: false,
        }
    }

    #[test]
    fn select_recording_preroll_takes_last_two_then_follows_seq() {
        let mut cursor = None;
        let list = vec![rec_seg(10, None, 10.0), rec_seg(11, None, 10.0), rec_seg(12, None, 10.0), rec_seg(13, None, 10.0)];
        let a = super::select_recording(list, &mut cursor, false, 0);
        assert_eq!(a.iter().map(|s| s.seq).collect::<Vec<_>>(), [12, 13]);
        assert_eq!(cursor, Some(14));

        let next_list = vec![rec_seg(12, None, 10.0), rec_seg(13, None, 10.0), rec_seg(14, None, 10.0)];
        let b = super::select_recording(next_list, &mut cursor, true, 0);
        assert_eq!(b.iter().map(|s| s.seq).collect::<Vec<_>>(), [14]);
        assert_eq!(cursor, Some(15));
    }

    #[test]
    fn select_recording_midstream_dated_picks_chunks_past_last_end() {
        let mut cursor = None;
        // Last live segment was :18..:20, so last_at = :18 and last_end = :20.
        let last_end = crate::favorites::parse_iso_ms("2026-12-26T12:00:20.000Z");
        let list = vec![
            rec_seg(10, Some(0), 10.0),  // ends :10 (<= :20) -> skipped
            rec_seg(11, Some(10), 10.0), // ends :20 (== :20, already watched!) -> skipped
            rec_seg(12, Some(18), 10.0), // ends :28 (> :20)  -> picked
            rec_seg(13, Some(28), 10.0), // ends :38 (> :20)  -> picked
        ];
        let a = super::select_recording(list, &mut cursor, true, last_end);
        assert_eq!(a.iter().map(|s| s.seq).collect::<Vec<_>>(), [12, 13]);
        assert_eq!(cursor, Some(14));

        // Subsequent polls follow by sequence number.
        let b = super::select_recording(vec![rec_seg(13, Some(28), 10.0), rec_seg(14, Some(38), 10.0)], &mut cursor, true, last_end);
        assert_eq!(b.iter().map(|s| s.seq).collect::<Vec<_>>(), [14]);
    }

    #[test]
    fn should_poll_recording_ignores_single_empty_refresh_from_clean_backup() {
        // Clean backup had an empty refresh: in_break=true, waiting=false, backup_had_ad=false, recording_active=false.
        assert!(!super::should_poll_recording(true, false, false, false, false));
        // Clean backup delivered a segment: never poll recording.
        assert!(!super::should_poll_recording(true, true, false, false, true));
        // Backup carried an ad: poll recording at once.
        assert!(super::should_poll_recording(true, false, true, false, false));
        // Preroll or dry >= DRY (waiting): poll recording.
        assert!(super::should_poll_recording(true, false, false, true, false));
        // Recording already active during break: keep polling on its 5 s cadence.
        assert!(super::should_poll_recording(true, false, false, false, true));
        // Outside a break: never.
        assert!(!super::should_poll_recording(false, false, true, true, true));
    }

    #[test]
    fn cached_recording_url_re_resolves_once_before_backoff() {
        let now = std::time::Instant::now();
        let mut r = super::Recording { url: Some("https://old/p.m3u8".into()), ..Default::default() };
        let mut resolves = 0;
        let res = r.fetch_playlist(
            now,
            || {
                resolves += 1;
                Ok("https://fresh/p.m3u8".into())
            },
            |u| {
                if u == "https://old/p.m3u8" {
                    Err("recording: 403".into())
                } else {
                    Ok("#EXTM3U\n".into())
                }
            },
        );
        assert_eq!(resolves, 1);
        assert_eq!(res.unwrap().0, "https://fresh/p.m3u8");
        assert!(r.can_poll(now));
        assert_eq!(r.url.as_deref(), Some("https://fresh/p.m3u8"));
    }

    #[test]
    fn ended_recording_playlist_forgets_cached_url() {
        let mut r = super::Recording { url: Some("https://vod/old.m3u8".into()), cursor: Some(42), ..Default::default() };
        let p = crate::hls::parse_media("#EXTM3U\n#EXTINF:10.0,\n0.ts\n#EXT-X-ENDLIST\n", "https://vod/old.m3u8", "twitch-stitched-ad");
        assert!(p.ended);
        if p.ended {
            r.forget_url();
        }
        assert!(r.url.is_none());
        assert!(r.cursor.is_none());
    }

    #[test]
    fn select_recording_midstream_undated_waits_for_next_new_chunk() {
        let mut cursor = None;
        let first = vec![rec_seg(20, None, 10.0), rec_seg(21, None, 10.0)];
        let a = super::select_recording(first, &mut cursor, true, 0);
        assert!(a.is_empty());
        assert_eq!(cursor, Some(22));

        let second = vec![rec_seg(20, None, 10.0), rec_seg(21, None, 10.0), rec_seg(22, None, 10.0)];
        let b = super::select_recording(second, &mut cursor, true, 0);
        assert_eq!(b.iter().map(|s| s.seq).collect::<Vec<_>>(), [22]);
        assert_eq!(cursor, Some(23));
    }

    #[test]
    fn recording_unavailable_waits_30s_before_retrying() {
        let now = std::time::Instant::now();
        let mut r = super::Recording::default();
        assert!(r.can_poll(now));
        r.note_unavailable(now);
        assert!(!r.can_poll(now + std::time::Duration::from_secs(1)));
        assert!(!r.can_poll(now + std::time::Duration::from_secs(29)));
        assert!(r.can_poll(now + std::time::Duration::from_secs(30)));
        // Normal poll rate limit is 5 s.
        let t = now + std::time::Duration::from_secs(30);
        r.note_poll(t);
        assert!(!r.can_poll(t + std::time::Duration::from_secs(4)));
        assert!(r.can_poll(t + std::time::Duration::from_secs(5)));
    }

    #[test]
    fn redact_urls_hides_signed_links() {
        let s = super::redact_urls("GET https://usher.ttvnw.net/vod/1.m3u8?nauth=secret&nauthsig=sig failed: 403");
        assert!(!s.contains("nauth"));
        assert!(!s.contains("secret"));
        assert!(s.contains("<url>"));
        assert!(s.contains("403"));
    }
}
