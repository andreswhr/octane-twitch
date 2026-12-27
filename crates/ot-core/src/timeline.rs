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
    Recording,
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
    pub recording: u64,
    pub ads_dropped: u64,
    /// Handed out as they came (breaks are not skipped).
    pub ads_shown: u64,
    /// Refreshes during a break in which no clean segment was available (the player waits).
    pub starved: u64,
    pub breaks: u64,
    /// Breaks left behind with a clean picture (not those the viewer had to wait out).
    pub skipped: u64,
    /// Segments dropped because their picture was handed out already (a rejoin, a switch of way).
    pub repeats: u64,
}

/// Maximum backward timestamp difference (ms) treated as a cross-source overlap rather than clock skew.
const MAX_CROSS_SKEW_MS: u64 = 10_000;

/// Refreshes (~2 s each) without a clean segment that make a break one to wait out.
const DRY: i32 = 2;

pub struct Timeline {
    window: usize,
    segs: Vec<OutSeg>,
    first_seq: u64,
    disc_seq: u64,
    target_duration: u64,
    last: Option<(Source, Option<String>)>,
    in_break: bool,
    /// Refreshes in a row of this break without a clean segment (negative while a long recording chunk plays out).
    dry: i32,
    /// This break is not counted in `stats.skipped` yet.
    unskipped: bool,
    /// When the last segment appended began (its program date, ms; 0: unknown). For a recording chunk, its end minus 1 ms.
    last_at: u64,
    /// When the last segment appended ended (`at + dur`, ms; 0: unknown). Used to drop already-watched recording chunks.
    last_end: u64,
    last_main_at: u64,
    last_backup_at: u64,
    last_recording_at: u64,
    /// Duration (ms) of the last recording chunk appended, so cross-overlap covers chunks longer than `MAX_CROSS_SKEW_MS`.
    last_recording_span_ms: u64,
    /// Whether the most recent `push()` incremented `stats.starved` (undone if `push_recording` fills the same refresh).
    starved_last: bool,
    /// A dropped repeat began a discontinuity: the next segment appended carries it.
    disc_pending: bool,
    /// A delayed session's break at the live edge (counted once).
    live_break: bool,
    /// Test hook (issue 1): repeats are appended as 0.1.0 did.
    pub allow_repeats: bool,
    /// Test hook: the target duration told, whatever the segments' (how often the player asks again).
    pub told_target: Option<u64>,
    pub stats: Stats,
}

impl Timeline {
    pub fn new(window: usize) -> Timeline {
        Timeline {
            window: window.max(3),
            segs: Vec::new(),
            first_seq: 0,
            disc_seq: 0,
            target_duration: 3,
            last: None,
            in_break: false,
            dry: 0,
            unskipped: false,
            last_at: 0,
            last_end: 0,
            last_main_at: 0,
            last_backup_at: 0,
            last_recording_at: 0,
            last_recording_span_ms: 0,
            starved_last: false,
            disc_pending: false,
            live_break: false,
            allow_repeats: false,
            told_target: None,
            stats: Stats::default(),
        }
    }

    pub fn in_break(&self) -> bool {
        self.in_break
    }

    /// Every way has the break and there is no clean picture: nothing handed out yet, or none for `DRY` refreshes (one
    /// alone may only be the backup's next segment coming a moment late).
    pub fn waiting(&self) -> bool {
        self.in_break && (self.segs.is_empty() || self.dry >= DRY)
    }

    /// Output media sequence number of `segments()[0]`.
    pub fn first_seq(&self) -> u64 {
        self.first_seq
    }

    pub fn segments(&self) -> &[OutSeg] {
        &self.segs
    }

    /// When the last segment appended ended (`at + dur`, ms; 0 if unknown).
    pub fn last_end(&self) -> u64 {
        self.last_end
    }

    fn append(&mut self, s: &Segment, src: Source) -> bool {
        let at = s.program_date_time.as_deref().map(|d| crate::favorites::parse_iso_ms(d.trim_start_matches("#EXT-X-PROGRAM-DATE-TIME:"))).unwrap_or(0);
        let dur_ms = (s.duration.max(0.0) * 1000.0).round() as u64;
        let end_at = at.saturating_add(dur_ms);
        let same_src_last = match src {
            Source::Main => self.last_main_at,
            Source::Backup => self.last_backup_at,
            Source::Recording => self.last_recording_at,
        };
        let same_src_repeat = at > 0 && same_src_last > 0 && at <= same_src_last;
        let skew_limit = MAX_CROSS_SKEW_MS.max(self.last_recording_span_ms);
        let cross_overlap = match src {
            Source::Recording => at > 0 && self.last_end > 0 && end_at <= self.last_end,
            Source::Main | Source::Backup => at > 0 && self.last_at > 0 && at <= self.last_at && (self.last_at - at) <= skew_limit,
        };
        if same_src_repeat || cross_overlap {
            self.stats.repeats += 1;
            // (the test hook keeps it, as 0.1.0 did: counted only)
            if !self.allow_repeats {
                self.disc_pending |= s.discontinuity;
                return false;
            }
        }
        if at > 0 {
            match src {
                Source::Recording => {
                    let rec_end = end_at.saturating_sub(1);
                    if rec_end > self.last_at {
                        self.last_at = rec_end;
                    }
                    if end_at > self.last_end {
                        self.last_end = end_at;
                    }
                    if at > self.last_recording_at {
                        self.last_recording_at = at;
                    }
                    self.last_recording_span_ms = dur_ms;
                }
                Source::Main | Source::Backup => {
                    if at > self.last_at || self.last_at - at > skew_limit {
                        self.last_at = at;
                        self.last_end = end_at;
                        self.last_recording_span_ms = 0;
                    }
                    match src {
                        Source::Main if at > self.last_main_at => self.last_main_at = at,
                        Source::Backup if at > self.last_backup_at => self.last_backup_at = at,
                        _ => {}
                    }
                }
            }
        }
        self.put(s, src);
        true
    }

    fn put(&mut self, s: &Segment, src: Source) {
        let pending = std::mem::take(&mut self.disc_pending);
        let disc = match &self.last {
            None => false,
            Some((ls, lm)) => *ls != src || *lm != s.map || s.discontinuity || pending,
        };
        self.target_duration = self.target_duration.max(s.duration.ceil() as u64);
        self.segs.push(OutSeg { uri: s.uri.clone(), duration: s.duration, map: s.map.clone(), discontinuity: disc, source: src });
        self.last = Some((src, s.map.clone()));
        match src {
            Source::Main => self.stats.main += 1,
            Source::Backup => self.stats.backup += 1,
            Source::Recording => self.stats.recording += 1,
        }
        while self.segs.len() > self.window {
            let remaining_dur: f64 = self.segs[1..].iter().map(|seg| seg.duration).sum();
            if remaining_dur + 1e-6 < (self.target_duration * 3) as f64 {
                break;
            }
            self.segs.remove(0);
            self.first_seq += 1;
            if self.segs[0].discontinuity {
                // The tag leaves the playlist with the segment before it: count it (RFC 8216 6.2.2).
                self.disc_seq += 1;
                self.segs[0].discontinuity = false;
            }
        }
    }

    /// What a delayed session hands out (delay.rs: put in order there, nothing is dropped here).
    pub fn put_due(&mut self, due: &[(Segment, Source)], breaking: bool, waiting: bool) {
        if breaking && !std::mem::replace(&mut self.live_break, breaking) {
            self.stats.breaks += 1;
            self.unskipped = true;
        }
        self.live_break = breaking;
        for (s, src) in due {
            self.put(s, *src);
            self.in_break = *src != Source::Main;
            if self.in_break {
                self.skip();
            }
        }
        self.in_break |= waiting;
        self.dry = if waiting { DRY } else { 0 };
        if waiting {
            self.stats.starved += 1;
        }
    }

    /// One refresh: the new segments of each upstream (oldest first). `live_title`: see hls::Segment::is_ad.
    pub fn push(&mut self, main_new: &[Segment], backup_new: &[Segment], live_title: &str) {
        let ads = main_new.iter().filter(|s| s.is_ad(live_title)).count();
        let lives: Vec<&Segment> = main_new.iter().filter(|s| !s.is_ad(live_title)).collect();
        let ends_in_ad = main_new.last().is_some_and(|s| s.is_ad(live_title));
        if ads > 0 && !self.in_break {
            self.stats.breaks += 1;
            self.unskipped = true;
        }
        let waited = self.waiting();
        self.stats.ads_dropped += ads as u64;
        for s in &lives {
            self.append(s, Source::Main);
        }
        self.starved_last = false;
        // (main with nothing new during a break: still the break, and the backup's segments are its picture; the
        // backup's cursor has moved past them, so dropping them here would lose them: issue 1)
        if ends_in_ad || (main_new.is_empty() && self.in_break) {
            self.in_break = true;
            let clean: Vec<&Segment> = backup_new.iter().filter(|s| !s.is_ad(live_title)).collect();
            if clean.is_empty() && ads > 0 && self.dry >= 0 {
                self.stats.starved += 1;
                self.starved_last = true;
            }
            if clean.is_empty() {
                self.dry = self.dry.saturating_add(1);
            } else {
                self.dry = 0;
                self.skip();
            }
            for s in clean {
                self.append(s, Source::Backup);
            }
        } else if !lives.is_empty() {
            self.in_break = false;
            self.dry = 0;
            if waited {
                self.unskipped = false;
            }
            self.skip();
        }
    }

    /// Chunks from the broadcast's live recording as a last resort during a break (no `is_ad` filter:
    /// VOD playlists have empty EXTINF titles). Ignored outside a break.
    pub fn push_recording(&mut self, segs: &[Segment]) {
        if !self.in_break {
            return;
        }
        let mut added_dur = 0.0;
        let mut added = 0usize;
        for s in segs {
            if self.append(s, Source::Recording) {
                added_dur += s.duration.max(0.0);
                added += 1;
            }
        }
        if added > 0 {
            if std::mem::take(&mut self.starved_last) {
                self.stats.starved = self.stats.starved.saturating_sub(1);
            }
            self.dry = -((added_dur / 2.0).ceil() as i32);
            self.skip();
        }
    }

    /// The break under way was left behind: counted once.
    fn skip(&mut self) {
        if std::mem::take(&mut self.unskipped) {
            self.stats.skipped += 1;
        }
    }

    pub fn render(&self) -> String {
        let mut out = format!(
            "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:{}\n#EXT-X-DISCONTINUITY-SEQUENCE:{}\n",
            self.told_target.unwrap_or(self.target_duration), self.first_seq, self.disc_seq
        );
        let mut cur_map: Option<&String> = None;
        for (i, s) in self.segs.iter().enumerate() {
            if s.discontinuity && i > 0 {
                out.push_str("#EXT-X-DISCONTINUITY\n");
                cur_map = None;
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

    /// Compact view for logs: M = main, b = backup, r = recording, | = discontinuity.
    pub fn sketch(&self) -> String {
        self.segs
            .iter()
            .map(|s| {
                let c = match s.source {
                    Source::Main => 'M',
                    Source::Backup => 'b',
                    Source::Recording => 'r',
                };
                format!("{}{c}", if s.discontinuity { "|" } else { "" })
            })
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
    fn a_break_every_way_has_is_waited_out_not_skipped() {
        let ad = |q| [seg(q, "Amazon|1", "ad")];
        // At the start: nothing to show from the first refresh until main is live.
        let mut t = Timeline::new(6);
        t.push(&ad(0), &ad(0), "live");
        assert!(t.waiting());
        t.push(&[], &[], "live");
        assert!(t.waiting());
        t.push(&[seg(1, "live", "m")], &ad(1), "live");
        assert!(!t.waiting());
        assert_eq!((t.stats.breaks, t.stats.skipped), (1, 0));
        // Mid-stream: one refresh without a segment is not a wait, two are; a way without the break ends it.
        t.push(&ad(2), &[], "live");
        assert!(t.in_break() && !t.waiting());
        t.push(&ad(3), &ad(3), "live");
        assert!(t.waiting());
        t.push(&ad(4), &[seg(50, "live", "b")], "live");
        assert!(t.in_break() && !t.waiting());
        assert_eq!((t.stats.breaks, t.stats.skipped), (2, 1));
        t.push(&[seg(5, "live", "m")], &[], "live");
        assert_eq!(t.stats.skipped, 1);
        // Over within a refresh: skipped.
        t.push(&[seg(6, "Amazon|2", "ad"), seg(7, "live", "m")], &[], "live");
        assert_eq!((t.stats.breaks, t.stats.skipped), (3, 2));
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

    #[test]
    fn break_starting_mid_refresh_keeps_backup_and_counts_once() {
        let dated = |seq: u64, sec: u64, title: &str, map: &str| Segment {
            program_date_time: Some(format!("#EXT-X-PROGRAM-DATE-TIME:2026-11-30T12:00:{sec:02}.000Z")),
            ..seg(seq, title, map)
        };
        let mut t = Timeline::new(8);
        t.push(
            &[dated(10, 20, "live", "m"), dated(11, 22, "Amazon|1", "ad")],
            &[dated(50, 20, "live", "b"), dated(51, 22, "live", "b")],
            "live",
        );
        assert!(t.in_break());
        assert_eq!(t.sketch(), "M|b");
        assert_eq!(t.stats.breaks, 1);

        t.push(&[dated(12, 24, "Amazon|1", "ad")], &[dated(52, 24, "live", "b")], "live");
        assert_eq!(t.stats.breaks, 1);
        assert_eq!(t.sketch(), "M|bb");
    }

    #[test]
    fn clock_skew_on_backup_does_not_freeze_main_after_break() {
        let dated_min = |seq: u64, min: u64, sec: u64, title: &str, map: &str| Segment {
            program_date_time: Some(format!("#EXT-X-PROGRAM-DATE-TIME:2026-11-30T12:{min:02}:{sec:02}.000Z")),
            ..seg(seq, title, map)
        };
        let mut t = Timeline::new(8);
        t.push(&[dated_min(1, 0, 10, "live", "m")], &[], "live");
        // Backup clock is skewed +60 s ahead during the break.
        t.push(&[dated_min(2, 0, 12, "Amazon|1", "ad")], &[dated_min(50, 1, 10, "live", "b")], "live");
        // Main returns at 12:00:14 (more than 10 s behind the skewed backup): must not be dropped.
        t.push(&[dated_min(3, 0, 14, "live", "m")], &[], "live");
        assert_eq!(t.sketch(), "M|b|M");
        assert_eq!(t.stats.repeats, 0);

        // A real rejoin repeat on main at 12:00:14 is still dropped.
        t.push(&[dated_min(3, 0, 14, "live", "m")], &[], "live");
        assert_eq!(t.stats.repeats, 1);
    }

    #[test]
    fn backup_discontinuity_is_emitted_even_without_map_change() {
        let ts = |seq: u64, disc: bool| Segment {
            seq, duration: 2.0, title: "live".into(), uri: format!("https://c/{seq}.ts"),
            map: None, program_date_time: None, discontinuity: disc,
        };
        let mut t = Timeline::new(8);
        t.push(&[seg(0, "Amazon|1", "ad")], &[ts(10, false)], "live");
        t.push(&[seg(1, "Amazon|1", "ad")], &[ts(500, true)], "live");
        assert_eq!(t.sketch(), "b|b");
    }

    #[test]
    fn target_duration_is_monotonic_and_does_not_oscillate() {
        let mut t = Timeline::new(3);
        let seg_d = |seq: u64, duration: f64| Segment { duration, ..seg(seq, "live", "m") };
        t.push(&[seg_d(1, 2.000), seg_d(2, 2.002)], &[], "live");
        assert!(t.render().contains("#EXT-X-TARGETDURATION:3\n"));
        t.push(&[seg_d(3, 2.000), seg_d(4, 2.000)], &[], "live");
        assert!(t.render().contains("#EXT-X-TARGETDURATION:3\n"));
        t.push(&[seg_d(5, 6.0)], &[], "live");
        assert!(t.render().contains("#EXT-X-TARGETDURATION:6\n"));
        // Even after the 6.0 s segment slides out of the 3-segment window, TARGETDURATION stays 6.
        t.push(&[seg_d(6, 2.000), seg_d(7, 2.000), seg_d(8, 2.000)], &[], "live");
        assert!(t.render().contains("#EXT-X-TARGETDURATION:6\n"));
    }

    #[test]
    fn map_resets_across_discontinuity_without_map() {
        let ts = |seq: u64| Segment {
            seq, duration: 2.0, title: "live".into(), uri: format!("https://c/{seq}.ts"),
            map: None, program_date_time: None, discontinuity: false,
        };
        let mut t = Timeline::new(6);
        t.push(&[seg(1, "live", "m")], &[], "live");
        t.push(&[seg(2, "Amazon|1", "ad")], &[ts(10)], "live");
        t.push(&[seg(3, "live", "m")], &[], "live");
        let r = t.render();
        assert_eq!(r.matches("#EXT-X-DISCONTINUITY\n").count(), 2);
        assert_eq!(r.matches("#EXT-X-MAP:URI=\"https://c/m/init.mp4\"").count(), 2);
    }

    #[test]
    fn recording_chunk_delivered_in_break_and_ignored_outside() {
        let rec = |seq: u64, dur: f64| Segment {
            seq,
            duration: dur,
            title: String::new(),
            uri: format!("https://c/vod/{seq}.ts"),
            map: None,
            program_date_time: None,
            discontinuity: false,
        };
        let mut t = Timeline::new(8);
        t.push(&[seg(0, "live", "m")], &[], "live");
        // Outside a break: ignored completely.
        t.push_recording(&[rec(10, 10.0)]);
        assert_eq!(t.stats.recording, 0);
        assert_eq!(t.sketch(), "M");

        // During a break: delivered even with empty EXTINF title, and counts as skipped.
        t.push(&[seg(1, "Amazon|1", "ad")], &[seg(9, "Amazon|1", "ad")], "live");
        t.push_recording(&[rec(11, 10.0)]);
        assert_eq!(t.stats.recording, 1);
        assert_eq!(t.stats.skipped, 1);
        assert_eq!(t.sketch(), "M|r");
    }

    #[test]
    fn return_to_live_after_recording_skips_covered_segments_and_keeps_next() {
        let dated_live = |seq: u64, sec: u64| Segment {
            duration: 2.0,
            program_date_time: Some(format!("#EXT-X-PROGRAM-DATE-TIME:2026-12-26T12:00:{sec:02}.000Z")),
            ..seg(seq, "live", "m")
        };
        let dated_ad = |seq: u64, sec: u64| Segment {
            duration: 2.0,
            program_date_time: Some(format!("#EXT-X-PROGRAM-DATE-TIME:2026-12-26T12:00:{sec:02}.000Z")),
            ..seg(seq, "Amazon|1", "ad")
        };
        let dated_rec = |seq: u64, sec: u64, dur: f64| Segment {
            seq,
            duration: dur,
            title: String::new(),
            uri: format!("https://c/vod/{seq}.ts"),
            map: None,
            program_date_time: Some(format!("#EXT-X-PROGRAM-DATE-TIME:2026-12-26T12:00:{sec:02}.000Z")),
            discontinuity: false,
        };

        for rec_dur in [10.0, 12.0] {
            let mut t = Timeline::new(8);
            // Main live segment at :08..:10 (last_at = :08, last_end = :10).
            t.push(&[dated_live(1, 8)], &[], "live");
            // Break starts at :10.
            t.push(&[dated_ad(2, 10)], &[dated_ad(50, 10)], "live");
            // An already-watched recording chunk :00..:10 ends right at last_end (:10, past last_at :08): must be dropped.
            t.push_recording(&[dated_rec(100, 0, 10.0)]);
            assert_eq!(t.stats.recording, 0);
            // Recording chunk starting at :10 of length 10 s (:10..:20) or 12 s (:10..:22).
            t.push_recording(&[dated_rec(101, 10, rec_dur)]);
            assert_eq!(t.stats.recording, 1);
            assert_eq!(t.stats.starved, 0);

            let end_sec = 10 + rec_dur as u64;
            // Main returns with segments inside the recording chunk (:10, end_sec - 2) and the first after (end_sec).
            t.push(&[dated_live(3, 10), dated_live(4, end_sec - 2), dated_live(5, end_sec)], &[], "live");
            assert!(!t.in_break());
            assert_eq!(t.sketch(), "M|r|M");
            assert_eq!(t.segments().last().unwrap().uri, "https://c/m/5.mp4");
        }
    }

    #[test]
    fn waiting_stays_false_between_recording_chunks_then_returns_if_dry() {
        let rec = |seq: u64| Segment {
            seq,
            duration: 10.0,
            title: String::new(),
            uri: format!("https://c/vod/{seq}.ts"),
            map: None,
            program_date_time: None,
            discontinuity: false,
        };
        let ad = |q| [seg(q, "Amazon|1", "ad")];
        let mut t = Timeline::new(8);
        t.push(&[seg(0, "live", "m")], &[], "live");
        t.push(&ad(1), &ad(1), "live");
        t.push_recording(&[rec(10)]);
        assert!(!t.waiting());
        // 10 s chunk sets dry = -5; 6 empty refreshes take dry to +1 (< DRY=2): still not waiting.
        for q in 2..8 {
            t.push(&ad(q), &ad(q), "live");
            assert!(!t.waiting(), "unexpected waiting at refresh {q}");
        }
        // 7th empty refresh reaches dry = 2 (>= DRY): waiting returns if chunks stopped arriving.
        t.push(&ad(8), &ad(8), "live");
        assert!(t.waiting());
    }

    #[test]
    fn window_keeps_three_target_durations_after_recording_chunk() {
        let rec = Segment {
            seq: 10,
            duration: 10.0,
            title: String::new(),
            uri: "https://c/vod/10.ts".into(),
            map: None,
            program_date_time: None,
            discontinuity: false,
        };
        let mut t = Timeline::new(8);
        t.push(&[seg(0, "Amazon|1", "ad")], &[seg(0, "Amazon|1", "ad")], "live");
        t.push_recording(&[rec]);
        assert!(t.render().contains("#EXT-X-TARGETDURATION:10\n"));
        // Push 20 live segments of 2 s each: window must keep >= 3 * 10 = 30 s.
        for q in 1..=20 {
            t.push(&[seg(q, "live", "m")], &[], "live");
        }
        let total_dur: f64 = t.segments().iter().map(|s| s.duration).sum();
        assert!(total_dur >= 30.0, "expected >= 30 s in window, got {total_dur}");
        assert!(t.segments().len() >= 15);
    }
}
