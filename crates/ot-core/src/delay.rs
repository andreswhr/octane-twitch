//! Watching a live stream a little behind, so its breaks can be left behind without a stop.
//!
//! The upstreams are read at the live edge as always, but what they bring is held here by broadcast date and handed
//! out `delay` later. A break is then known that long before the viewer reaches it, time enough for the broadcast's
//! recording (10 s chunks, published 0-25 s after they were live) to have the same seconds clean. Main's segments and
//! the recording's chunks sit on one grid of dates, so the recording is entered at a chunk's boundary before the
//! break and left at one after it: nothing is repeated and nothing is lost.
//!
//! Without a recording the seconds under the break cannot be had: they are jumped over as soon as main is back, and
//! the delay shrinks by as much (a break shorter than the delay does not stop the picture).

use crate::hls::Segment;
use crate::timeline::Source;
use std::time::{Duration, Instant};

/// Dates this close (ms) are the same instant: the recording's and the live playlist's differ by a few ms.
const EPS: u64 = 500;
/// A live segment's length (ms).
const SEG: u64 = 2_000;
/// The first playlist holds this much (ms), as a join at the live edge does (three segments).
const LEAD: u64 = 6_000;
/// The longest a recording's chunk is (ms).
const CHUNK: u64 = 10_000;
/// How far before its time (ms) a segment is handed out: with a 10 s chunk in the playlist the TV's player asks for it
/// only every 10 s, and has to hold that much. Never so far that a break is not seen a chunk before it is reached.
const AHEAD: u64 = 12_000;
/// How late (ms) a segment may be handed out before the player runs dry: what it holds, less a refresh.
const HOLD: u64 = 3_000;
/// How long (ms) a chunk of a recording known to be there is waited for before jumping over it.
const PATIENCE: u64 = 12_000;

#[derive(Debug, Clone)]
struct Part {
    at: u64,
    end: u64,
    seg: Segment,
}

/// When a segment began (its program date, ms; 0: not told).
pub fn date_of(s: &Segment) -> u64 {
    s.program_date_time.as_deref().map(|d| crate::favorites::parse_iso_ms(d.trim_start_matches("#EXT-X-PROGRAM-DATE-TIME:"))).unwrap_or(0)
}

fn ms(secs: f64) -> u64 {
    (secs.max(0.0) * 1000.0).round() as u64
}

fn add(to: &mut Vec<Part>, from: u64, at: u64, seg: Segment) {
    let end = at + ms(seg.duration);
    if at == 0 || end <= from + EPS || to.iter().any(|p| p.at.abs_diff(at) < EPS) {
        return;
    }
    let i = to.partition_point(|p| p.at < at);
    to.insert(i, Part { at, end, seg });
}

/// The part playing at `pos`: one beginning there, else one under way.
fn at_pos(v: &[Part], pos: u64) -> Option<&Part> {
    v.iter().find(|p| p.at.abs_diff(pos) <= EPS).or_else(|| v.iter().find(|p| p.at < pos && p.end > pos + EPS))
}

pub struct Delay {
    delay: u64,
    main: Vec<Part>,
    backup: Vec<Part>,
    recording: Vec<Part>,
    /// Where the next segment handed out begins (0: nothing handed out yet).
    pos: u64,
    /// The live edge: the newest date seen, and when.
    edge: Option<(u64, Instant)>,
    /// How much of the delay was spent jumping over what could not be had (ms).
    spent: u64,
    /// Main carries a break at the live edge.
    pub breaking: bool,
    /// The channel records (its playlist was read).
    pub records: bool,
    /// Where the recording read last ends: its next chunk begins there.
    recorded_to: u64,
    /// The next segment is so late that the player waits for it.
    pub waiting: bool,
    /// The most a segment was late so far, and all that was jumped over (ms).
    pub late: u64,
    pub jumped: u64,
}

impl Delay {
    pub fn new(delay: Duration) -> Delay {
        Delay {
            delay: delay.as_millis() as u64,
            main: Vec::new(),
            backup: Vec::new(),
            recording: Vec::new(),
            pos: 0,
            edge: None,
            spent: 0,
            breaking: false,
            records: false,
            recorded_to: 0,
            waiting: false,
            late: 0,
            jumped: 0,
        }
    }

    /// How far behind the live edge segments are handed out now.
    pub fn behind(&self) -> Duration {
        Duration::from_millis(self.delay - self.spent)
    }

    /// Nothing new for as long as the stream is behind: a broadcast that ended was watched to its end.
    pub fn over(&self, now: Instant) -> bool {
        self.edge.is_none_or(|(_, seen)| now.saturating_duration_since(seen) >= self.behind())
    }

    fn see(&mut self, end: u64, now: Instant) {
        if self.live(now).is_none_or(|e| end > e || e - end > 60_000) {
            self.edge = Some((end, now));
        }
    }

    fn live(&self, now: Instant) -> Option<u64> {
        self.edge.map(|(e, t)| e + now.saturating_duration_since(t).as_millis() as u64)
    }

    /// What a live way brought (its ads only tell the time).
    pub fn feed(&mut self, new: Vec<Segment>, src: Source, live_title: &str, now: Instant) {
        for s in new {
            let at = date_of(&s);
            if at == 0 {
                continue;
            }
            self.see(at + ms(s.duration), now);
            let ad = s.is_ad(live_title);
            if src == Source::Main {
                self.breaking = ad;
            }
            if !ad {
                let pos = self.pos;
                add(if src == Source::Main { &mut self.main } else { &mut self.backup }, pos, at, s);
            }
        }
    }

    /// The recording's whole playlist. `origin`: when the broadcast began (ms), for one without dates.
    pub fn feed_recording(&mut self, segs: Vec<Segment>, origin: Option<u64>, now: Instant) {
        self.records = true;
        let from = self.pos.max(self.live(now).unwrap_or(0).saturating_sub(self.delay + LEAD + 2 * CHUNK));
        let mut next = origin.unwrap_or(0);
        for s in segs {
            let at = match date_of(&s) {
                0 => next,
                d => d,
            };
            if at == 0 {
                continue;
            }
            next = at + ms(s.duration);
            self.recorded_to = next;
            add(&mut self.recording, from, at, s);
        }
        if self.edge.is_none() && next > 0 {
            self.see(next, now);
        }
    }

    /// The first instant from `from` on that main does not have, when it is known not to come: a break under way
    /// at the live edge, or main going on after it.
    fn hole(&self, from: u64) -> Option<u64> {
        let mut to = from;
        for p in &self.main {
            if p.at > to + EPS {
                return Some(to);
            }
            to = to.max(p.end);
        }
        self.breaking.then_some(to)
    }

    /// A chunk of the recording, not read yet, will begin at `at` (they come one after another, 10 s each).
    fn chunk_to_come(&self, at: u64) -> bool {
        let past = (at + EPS).checked_sub(self.recorded_to);
        self.recorded_to > 0 && past.is_some_and(|p| p % CHUNK <= 2 * EPS)
    }

    fn start_at(&self, now: Instant) -> Option<u64> {
        Some(self.live(now)?.saturating_sub(self.delay + LEAD))
    }

    /// The recording is worth asking for now.
    pub fn wants_recording(&self, now: Instant) -> bool {
        let from = match self.pos {
            0 => match self.start_at(now) {
                Some(want) if at_pos(&self.main, want).is_none() => return at_pos(&self.recording, want).is_none(),
                Some(want) => want,
                None => return true,
            },
            p => p,
        };
        let mut from = from;
        // Every hole held, not only the first: the recording has to reach the end of each.
        while let Some(h) = self.hole(from) {
            let Some(back) = self.main.iter().map(|p| p.at).find(|at| *at > h + EPS) else { return true };
            if self.recorded_to + EPS < back {
                return true;
            }
            from = back;
        }
        false
    }

    /// What is due now, oldest first.
    pub fn due(&mut self, now: Instant) -> Vec<(Segment, Source)> {
        let mut out = Vec::new();
        let Some(live) = self.live(now) else { return out };
        let first = self.pos == 0;
        if first {
            let want = self.start_at(now).unwrap_or(0);
            let ways = [&self.main, &self.recording, &self.backup];
            let Some(at) = ways
                .iter()
                .find_map(|v| at_pos(v, want).map(|p| p.at))
                .or_else(|| ways.iter().flat_map(|v| v.iter().map(|p| p.at)).filter(|at| *at > want).min())
            else {
                return out;
            };
            self.pos = at;
            // (the playlist reaches back less than asked and there is no recording: as far behind as there is)
            self.spent = at.saturating_sub(want).min(self.delay);
        }
        loop {
            let head = (live + self.spent).saturating_sub(self.delay);
            let ahead = AHEAD.min((self.delay - self.spent).saturating_sub(CHUNK + SEG));
            // (the first playlist: three segments, as a join starts at the third from the end)
            let due = if first { out.len() < 3 } else { self.pos + SEG <= head + ahead + EPS };
            let late = head.saturating_sub(self.pos + SEG);
            let main = at_pos(&self.main, self.pos);
            let chunk = at_pos(&self.recording, self.pos);
            let hole = self.hole(self.pos);
            let near = hole.is_some_and(|h| h < self.pos + CHUNK - EPS);
            let begins = chunk.is_some_and(|c| c.at.abs_diff(self.pos) <= EPS);
            let pick = if near && begins && chunk.is_some_and(|c| Some(c.end) > hole.map(|h| h + EPS)) {
                chunk.map(|c| (c, Source::Recording))
            } else if near && main.is_some() && self.records && self.chunk_to_come(self.pos) && late < HOLD {
                break; // the chunk that takes over here is not published yet
            } else {
                main.map(|p| (p, Source::Main))
                    .or(chunk.map(|p| (p, Source::Recording)))
                    .or(at_pos(&self.backup, self.pos).map(|p| (p, Source::Backup)))
            };
            // (a chunk as soon as it is there)
            let early = !first && pick.as_ref().is_some_and(|(_, src)| *src == Source::Recording);
            if !due && !early {
                self.waiting = false;
                break;
            }
            if let Some((p, src)) = pick {
                self.late = self.late.max(late);
                self.waiting = false;
                self.pos = p.end;
                out.push((p.seg.clone(), src));
                continue;
            }
            let next = [&self.main, &self.recording, &self.backup].iter().flat_map(|v| v.iter().map(|p| p.at)).filter(|at| *at > self.pos).min();
            match next {
                // (a recording that will have these seconds is given its time)
                Some(at) if !self.records || late >= PATIENCE => {
                    let gap = at - self.pos;
                    self.spent = (self.spent + gap.saturating_sub(late)).min(self.delay);
                    self.jumped += gap;
                    self.pos = at;
                }
                _ => {
                    self.waiting = late >= HOLD;
                    break;
                }
            }
        }
        let pos = self.pos;
        for v in [&mut self.main, &mut self.backup, &mut self.recording] {
            v.retain(|p| p.end > pos + EPS);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broadcast_that_ends_is_watched_to_its_end() {
        let (t0, mut d) = (Instant::now(), Delay::new(Duration::from_secs(20)));
        assert!(d.over(t0));
        d.feed((0..15).map(|i| seg(3600 + 2 * i, 2, "live", true)).collect(), Source::Main, "live", t0);
        let (mut last, mut t) = (0, t0);
        while !d.over(t) {
            last = d.due(t).last().map_or(last, |(s, _)| s.seq);
            t += Duration::from_secs(2);
        }
        assert_eq!((last, t - t0), (3628, Duration::from_secs(20)));
    }

    fn seg(sec: u64, dur: u64, title: &str, dated: bool) -> Segment {
        let at = sec % 86_400;
        let date = format!("#EXT-X-PROGRAM-DATE-TIME:2026-12-27T{:02}:{:02}:{:02}.000Z", at / 3600, at / 60 % 60, at % 60);
        Segment { seq: sec, duration: dur as f64, title: title.into(), uri: format!("{title}{sec}"), map: None, program_date_time: dated.then_some(date), discontinuity: false }
    }

    /// Plays `len` seconds of a stream whose main way carries a break in `ads`; the recording's chunks come `lag` s
    /// after they end (None: the channel does not record). What was handed out, in order: (second, length, source),
    /// and the longest the player (which began with what the first playlist held) had nothing to play.
    fn play(delay: u64, len: u64, ads: std::ops::Range<u64>, lag: Option<u64>, dated: bool) -> (Vec<(u64, u64, Source)>, i64, Delay) {
        let base = 13 * 3600;
        let origin = crate::favorites::parse_iso_ms("2026-12-27T13:00:00.000Z");
        let (t0, mut d) = (Instant::now(), Delay::new(Duration::from_secs(delay)));
        let (mut out, mut given, mut began, mut dry) = (Vec::new(), 0i64, None, 0i64);
        // (the TV's player asks for the playlist every target duration: 10 s once a chunk was in it)
        let (mut has, mut polled, mut every) = (0i64, i64::MIN / 2, 3i64);
        for t in (60..60 + len).step_by(2) {
            let now = t0 + Duration::from_secs(t);
            let title = |s: u64| if ads.contains(&s) { "ad" } else { "live" };
            let new = if t == 60 { (30..60).step_by(2).map(|s| seg(base + s, 2, title(s), true)).collect() } else { vec![seg(base + t - 2, 2, title(t - 2), true)] };
            d.feed(new, Source::Main, "live", now);
            if let (Some(lag), true) = (lag, d.wants_recording(now)) {
                let chunks = (0..).step_by(10).take_while(|s| s + 10 + lag <= t).map(|s| seg(base + s, 10, "", dated)).collect();
                d.feed_recording(chunks, Some(origin), now);
            }
            for (s, src) in d.due(now) {
                given += s.duration as i64;
                every = every.max(s.duration as i64);
                out.push((s.seq - base, s.duration as u64, src));
            }
            if given > 0 {
                let began = *began.get_or_insert(t as i64);
                if t as i64 - polled >= every {
                    (has, polled) = (given, t as i64);
                }
                dry = dry.max(t as i64 - began - has);
            }
        }
        (out, dry, d)
    }

    fn whole(out: &[(u64, u64, Source)]) -> bool {
        out.windows(2).all(|w| w[0].0 + w[0].1 == w[1].0)
    }

    #[test]
    fn a_break_is_covered_by_the_recording_without_a_stop_a_repeat_or_a_gap() {
        for dated in [true, false] {
            for delay in [20, 30, 40] {
                let (out, dry, d) = play(delay, 300, 104..194, Some(8), dated);
                assert!(whole(&out), "{delay} {out:?}");
                assert!(dry <= 0, "{delay}: dry {dry}");
                assert!(out.contains(&(100, 10, Source::Recording)) && out.contains(&(190, 10, Source::Recording)), "{out:?}");
                assert!(out.iter().any(|o| *o == (200, 2, Source::Main)));
                assert_eq!((d.jumped, d.behind()), (0, Duration::from_secs(delay)));
            }
        }
    }

    #[test]
    fn a_slow_recording_needs_the_longer_delay() {
        let (_, dry20, _) = play(20, 300, 104..194, Some(24), true);
        let (out, dry30, _) = play(30, 300, 104..194, Some(24), true);
        assert!(dry20 > dry30 && dry30 <= 0, "{dry20} {dry30}");
        assert!(whole(&out), "{out:?}");
    }

    #[test]
    fn without_a_recording_a_short_break_is_jumped_over_and_the_delay_shrinks() {
        let (out, dry, d) = play(20, 200, 104..118, None, true);
        assert!(dry <= 0, "dry {dry}");
        assert!(out.windows(2).any(|w| w[0].0 == 102 && w[1].0 == 118), "{out:?}");
        assert_eq!(d.jumped, 14_000);
        assert!(d.behind() < Duration::from_secs(20));
    }

    #[test]
    fn without_a_recording_a_long_break_is_waited_out() {
        let (out, dry, d) = play(20, 120, 104..400, None, true);
        assert!(d.waiting && dry > 0);
        assert!(out.iter().all(|o| o.0 < 104));
    }

    #[test]
    fn starts_as_far_behind_as_the_playlist_reaches() {
        let (out, ..) = play(20, 4, 0..0, None, true);
        assert_eq!(out.first().map(|o| o.0), Some(34)); // 60 - 20 - 6
        let (out, _, d) = play(40, 4, 0..0, None, true);
        assert_eq!(out.first().map(|o| o.0), Some(30));
        assert_eq!(d.behind(), Duration::from_secs(24));
        let (out, _, d) = play(40, 4, 0..0, Some(8), true);
        assert_eq!(out.first(), Some(&(10, 10, Source::Recording)));
        assert_eq!(d.behind(), Duration::from_secs(40));
    }

    #[test]
    fn a_preroll_is_covered_from_the_first_picture() {
        let (out, dry, _) = play(30, 120, 0..90, Some(8), true);
        assert!(whole(&out) && dry <= 0, "{dry} {out:?}");
        assert_eq!(out.first().map(|o| o.2), Some(Source::Recording));
    }
}
