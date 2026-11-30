//! The ad-free live playlist the TV's player (or our own feeder) reads.
//!
//! Each refresh brings the new segments of the main upstream (best quality, guest token) and of a
//! backup upstream (a player type that came without ads, lower quality). The broadcast's own main
//! segments are appended; while main carries a stitched break, the backup's clean segments stand in.
//! Every change of source or init segment becomes `#EXT-X-DISCONTINUITY` (+ `#EXT-X-MAP`), and the
//! media / discontinuity sequence numbers are ours and only move forward, so the player sees one
//! well-formed live playlist. Measured on webOS 10.3 (OLED55C5): the TV's player crosses such a switch
//! (360p30 backup -> 1080p60 main) with no buffering event.
//!
//! A segment is never handed out twice: one dated no later than the last one appended is dropped. A re-resolve
//! joins a new usher session at its edge, and two of the three segments it joins with were already played (the
//! same picture, same date, measured 30-11); the backup and main ways carry the same dates, so a switch between
//! them overlaps the same way. Without this the TV plays those seconds again (issue 1: a short stretch replayed).

use crate::hls::Segment;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Main,
    Backup,
}

#[derive(Debug, Clone)]
pub struct OutSeg {
    pub uri: String,
    pub duration: f64,
    pub map: Option<String>,
    pub discontinuity: bool,
    pub source: Source,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub main: u64,
    pub backup: u64,
    pub ads_dropped: u64,
    /// Refreshes during a break in which no clean segment was available (the player waits).
    pub starved: u64,
    pub breaks: u64,
    /// Segments dropped because their picture was handed out already (a rejoin, a switch of way).
    pub repeats: u64,
}

pub struct Timeline {
    window: usize,
    segs: Vec<OutSeg>,
    first_seq: u64,
    disc_seq: u64,
    last: Option<(Source, Option<String>)>,
    in_break: bool,
    /// When the last segment appended began (its program date, ms; 0: unknown).
    last_at: u64,
    /// A dropped repeat began a discontinuity: the next segment appended carries it.
    disc_pending: bool,
    /// Test hook (issue 1): repeats are appended as 0.1.0 did.
    pub allow_repeats: bool,
    pub stats: Stats,
}

impl Timeline {
    pub fn new(window: usize) -> Timeline {
        Timeline { window: window.max(3), segs: Vec::new(), first_seq: 0, disc_seq: 0, last: None, in_break: false, last_at: 0, disc_pending: false, allow_repeats: false, stats: Stats::default() }
    }

    pub fn in_break(&self) -> bool {
        self.in_break
    }

    /// Output media sequence number of `segments()[0]`.
    pub fn first_seq(&self) -> u64 {
        self.first_seq
    }

    pub fn segments(&self) -> &[OutSeg] {
        &self.segs
    }

    fn append(&mut self, s: &Segment, src: Source) {
        let at = s.program_date_time.as_deref().map(|d| crate::favorites::parse_iso_ms(d.trim_start_matches("#EXT-X-PROGRAM-DATE-TIME:"))).unwrap_or(0);
        if at > 0 && self.last_at > 0 && at <= self.last_at {
            self.stats.repeats += 1;
            // (the test hook keeps it, as 0.1.0 did: counted only)
            if !self.allow_repeats {
                self.disc_pending |= src == Source::Main && s.discontinuity;
                return;
            }
        }
        if at > self.last_at {
            self.last_at = at;
        }
        let pending = std::mem::take(&mut self.disc_pending);
        let disc = match &self.last {
            None => false,
            Some((ls, lm)) => *ls != src || *lm != s.map || (src == Source::Main && s.discontinuity) || pending,
        };
        self.segs.push(OutSeg { uri: s.uri.clone(), duration: s.duration, map: s.map.clone(), discontinuity: disc, source: src });
        self.last = Some((src, s.map.clone()));
        match src {
            Source::Main => self.stats.main += 1,
            Source::Backup => self.stats.backup += 1,
        }
        while self.segs.len() > self.window {
            self.segs.remove(0);
            self.first_seq += 1;
            if self.segs[0].discontinuity {
                // The tag leaves the playlist with the segment before it: count it (RFC 8216 6.2.2).
                self.disc_seq += 1;
                self.segs[0].discontinuity = false;
            }
        }
    }

    /// One refresh: the new segments of each upstream (oldest first). `live_title`: see hls::Segment::is_ad.
    pub fn push(&mut self, main_new: &[Segment], backup_new: &[Segment], live_title: &str) {
        let ads = main_new.iter().filter(|s| s.is_ad(live_title)).count();
        let lives: Vec<&Segment> = main_new.iter().filter(|s| !s.is_ad(live_title)).collect();
        if ads > 0 && !self.in_break {
            self.stats.breaks += 1;
        }
        self.stats.ads_dropped += ads as u64;
        for s in &lives {
            self.append(s, Source::Main);
        }
        // (main with nothing new during a break: still the break, and the backup's segments are its picture; the
        // backup's cursor has moved past them, so dropping them here would lose them: issue 1)
        if (ads > 0 && lives.is_empty()) || (main_new.is_empty() && self.in_break) {
            self.in_break = true;
            let clean: Vec<&Segment> = backup_new.iter().filter(|s| !s.is_ad(live_title)).collect();
            if clean.is_empty() && ads > 0 {
                self.stats.starved += 1;
            }
            for s in clean {
                self.append(s, Source::Backup);
            }
        } else if !lives.is_empty() {
            self.in_break = false;
        }
    }

    pub fn render(&self) -> String {
        let target = self.segs.iter().map(|s| s.duration.ceil() as u64).max().unwrap_or(2).max(2);
        let mut out = format!(
            "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:{target}\n#EXT-X-MEDIA-SEQUENCE:{}\n#EXT-X-DISCONTINUITY-SEQUENCE:{}\n",
            self.first_seq, self.disc_seq
        );
        let mut cur_map: Option<&String> = None;
        for (i, s) in self.segs.iter().enumerate() {
            if s.discontinuity && i > 0 {
                out.push_str("#EXT-X-DISCONTINUITY\n");
            }
            if let Some(m) = &s.map {
                if cur_map != Some(m) || (s.discontinuity && i > 0) {
                    out.push_str(m);
                    out.push('\n');
                    cur_map = Some(m);
                }
            }
            out.push_str(&format!("#EXTINF:{:.3},live\n{}\n", s.duration, s.uri));
        }
        out
    }

    /// Compact view for logs: M = main, b = backup, | = discontinuity.
    pub fn sketch(&self) -> String {
        self.segs
            .iter()
            .map(|s| format!("{}{}", if s.discontinuity { "|" } else { "" }, if s.source == Source::Main { 'M' } else { 'b' }))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(seq: u64, title: &str, map: &str) -> Segment {
        Segment {
            seq,
            duration: 2.0,
            title: title.into(),
            uri: format!("https://c/{map}/{seq}.mp4"),
            map: Some(format!("#EXT-X-MAP:URI=\"https://c/{map}/init.mp4\"")),
            program_date_time: None,
            discontinuity: false,
        }
    }

    #[test]
    fn preroll_then_live_then_midroll() {
        let mut t = Timeline::new(6);
        // Preroll: main has ads, backup stands in.
        t.push(&[seg(0, "Amazon|1", "ad"), seg(1, "Amazon|1", "ad")], &[seg(50, "live", "b"), seg(51, "live", "b")], "live");
        assert!(t.in_break());
        assert_eq!(t.sketch(), "bb");
        // Main goes live: one discontinuity, back to main.
        t.push(&[seg(2, "live", "m"), seg(3, "live", "m")], &[seg(52, "live", "b")], "live");
        assert!(!t.in_break());
        assert_eq!(t.sketch(), "bb|MM");
        // Mid-roll.
        t.push(&[seg(4, "Amazon|2", "ad")], &[seg(53, "live", "b")], "live");
        t.push(&[seg(5, "live", "m")], &[seg(54, "live", "b")], "live");
        assert_eq!(t.sketch(), "bb|MM|b|M");
        assert_eq!(t.stats.breaks, 2);
        // Window slides: 6 kept, the tags that leave are counted.
        t.push(&[seg(6, "live", "m"), seg(7, "live", "m")], &[], "live");
        assert_eq!(t.sketch(), "MM|b|MMM");
        let r = t.render();
        assert!(r.contains("#EXT-X-MEDIA-SEQUENCE:2\n"));
        assert!(r.contains("#EXT-X-DISCONTINUITY-SEQUENCE:1\n"));
        assert_eq!(r.matches("#EXT-X-DISCONTINUITY\n").count(), 2);
        assert!(!r.contains("/ad/"));
        // Each discontinuity re-states its MAP.
        assert_eq!(r.matches("#EXT-X-MAP").count(), 3);
    }

    #[test]
    fn break_without_backup_starves() {
        let mut t = Timeline::new(6);
        t.push(&[seg(0, "live", "m")], &[], "live");
        t.push(&[seg(1, "Amazon|1", "ad")], &[seg(9, "Amazon|1", "ad")], "live");
        assert_eq!(t.stats.starved, 1);
        assert_eq!(t.sketch(), "M");
    }

    #[test]
    fn a_break_keeps_the_backup_when_main_brings_nothing() {
        let mut t = Timeline::new(8);
        t.push(&[seg(0, "Amazon|1", "ad")], &[seg(50, "live", "b")], "live");
        // Main's playlist did not move this refresh: the backup's segment is still the break's picture.
        t.push(&[], &[seg(51, "live", "b")], "live");
        t.push(&[], &[seg(52, "live", "b")], "live");
        t.push(&[seg(1, "Amazon|1", "ad")], &[seg(53, "live", "b")], "live");
        assert!(t.in_break());
        assert_eq!(t.sketch(), "bbbb");
        assert_eq!(t.stats.starved, 0);
        // Out of the break, an empty main adds nothing (the backup is only polled to stay warm).
        t.push(&[seg(2, "live", "m")], &[seg(54, "live", "b")], "live");
        t.push(&[], &[seg(55, "live", "b")], "live");
        assert!(!t.in_break());
        assert_eq!(t.sketch(), "bbbb|M");
    }

    #[test]
    fn a_rejoin_does_not_hand_out_a_segment_twice() {
        let dated = |seq: u64, sec: u64| Segment {
            program_date_time: Some(format!("#EXT-X-PROGRAM-DATE-TIME:2026-11-29T23:12:{sec:02}.296Z")),
            ..seg(seq, "live", "")
        };
        let mut t = Timeline::new(8);
        t.push(&[dated(10, 23), dated(11, 25), dated(12, 27)], &[], "live");
        // A re-resolve joins the new session's edge: two of its three segments were handed out already.
        let mut again = vec![dated(11, 25), dated(12, 27), dated(13, 29)];
        again[0].discontinuity = true;
        t.push(&again, &[], "live");
        assert_eq!(t.segments().iter().map(|s| s.uri.as_str()).collect::<Vec<_>>(), ["https://c//10.mp4", "https://c//11.mp4", "https://c//12.mp4", "https://c//13.mp4"]);
        assert_eq!(t.stats.repeats, 2);
        // (the rejoin's discontinuity moves to the first segment kept)
        assert!(t.segments()[3].discontinuity);
        // Undated segments are never dropped.
        t.push(&[seg(14, "live", "")], &[], "live");
        assert_eq!(t.segments().len(), 5);
    }
}
