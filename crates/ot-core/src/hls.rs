//! HLS playlists as Twitch serves them (live: fMP4/CMAF with one EXT-X-MAP, 2 s segments).

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub bandwidth: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub codecs: String,
    /// Twitch's quality name (VIDEO="1080p60"), else "<height>p".
    pub name: String,
    pub uri: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub seq: u64,
    pub duration: f64,
    /// EXTINF title: "live" for the broadcast's own segments, something else for stitched ones.
    pub title: String,
    pub uri: String,
    /// The EXT-X-MAP line in force (fMP4 init segment), as it came.
    pub map: Option<String>,
    pub program_date_time: Option<String>,
    pub discontinuity: bool,
}

#[derive(Debug, Clone, Default)]
pub struct MediaPlaylist {
    pub media_sequence: u64,
    pub target_duration: f64,
    pub segments: Vec<Segment>,
    pub ended: bool,
    /// Whether some DATERANGE carries the ad class.
    pub ad_daterange: bool,
}

/// Value of `name` in an attribute list (`A=1,B="x,y"`).
pub fn attr<'a>(list: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = list;
    while !rest.is_empty() {
        let eq = rest.find('=')?;
        let key = rest[..eq].trim_start_matches(',').trim();
        let after = &rest[eq + 1..];
        let (val, next) = if let Some(s) = after.strip_prefix('"') {
            let end = s.find('"')?;
            (&s[..end], &s[end + 1..])
        } else {
            let end = after.find(',').unwrap_or(after.len());
            (&after[..end], &after[end..])
        };
        if key == name {
            return Some(val);
        }
        rest = next.trim_start_matches(',');
    }
    None
}

fn resolve(base: &str, uri: &str) -> String {
    if uri.starts_with("http://") || uri.starts_with("https://") {
        return uri.to_string();
    }
    let cut = base.split('?').next().unwrap_or(base);
    match cut.rfind('/') {
        Some(i) => format!("{}/{}", &cut[..i], uri),
        None => uri.to_string(),
    }
}

/// Variants, best first (height, then fps, then bandwidth). Audio-only variants are skipped.
pub fn parse_master(text: &str, base: &str) -> Vec<Variant> {
    let mut out = Vec::new();
    let mut pending: Option<&str> = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(a) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending = Some(a);
        } else if let (Some(a), false) = (pending, line.is_empty() || line.starts_with('#')) {
            let (w, h) = attr(a, "RESOLUTION")
                .and_then(|r| r.split_once('x'))
                .map(|(w, h)| (w.parse().unwrap_or(0), h.parse().unwrap_or(0)))
                .unwrap_or((0, 0));
            if h > 0 {
                out.push(Variant {
                    bandwidth: attr(a, "BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0),
                    width: w,
                    height: h,
                    fps: attr(a, "FRAME-RATE").and_then(|f| f.parse().ok()).unwrap_or(30.0),
                    codecs: attr(a, "CODECS").unwrap_or_default().to_string(),
                    name: attr(a, "VIDEO").map(str::to_string).unwrap_or_else(|| format!("{h}p")),
                    uri: resolve(base, line),
                });
            }
            pending = None;
        }
    }
    out.sort_by(|a, b| {
        (b.height, b.fps as u32, b.bandwidth).cmp(&(a.height, a.fps as u32, a.bandwidth))
    });
    out
}

/// The best variant not taller than `max_height` (else the smallest one).
pub fn pick(variants: &[Variant], max_height: u32) -> Option<&Variant> {
    variants.iter().find(|v| v.height <= max_height).or(variants.last())
}

pub fn parse_media(text: &str, base: &str, ad_class: &str) -> MediaPlaylist {
    let mut p = MediaPlaylist::default();
    let mut seq = 0u64;
    let (mut dur, mut title) = (0.0, String::new());
    let mut map: Option<String> = None;
    let mut pdt: Option<String> = None;
    let mut disc = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            seq = v.parse().unwrap_or(0);
            p.media_sequence = seq;
        } else if let Some(v) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            p.target_duration = v.parse().unwrap_or(6.0);
        } else if let Some(v) = line.strip_prefix("#EXT-X-MAP:") {
            let uri = attr(v, "URI").map(|u| resolve(base, u)).unwrap_or_default();
            map = Some(format!("#EXT-X-MAP:URI=\"{uri}\""));
        } else if line.starts_with("#EXT-X-PROGRAM-DATE-TIME:") {
            pdt = Some(line.to_string());
        } else if line == "#EXT-X-DISCONTINUITY" {
            disc = true;
        } else if line == "#EXT-X-ENDLIST" {
            p.ended = true;
        } else if line.starts_with("#EXT-X-DATERANGE:") {
            if attr(&line[17..], "CLASS").is_some_and(|c| c.contains(ad_class)) {
                p.ad_daterange = true;
            }
        } else if let Some(v) = line.strip_prefix("#EXTINF:") {
            let (d, t) = v.split_once(',').unwrap_or((v, ""));
            dur = d.parse().unwrap_or(0.0);
            title = t.to_string();
        } else if !line.is_empty() && !line.starts_with('#') {
            p.segments.push(Segment {
                seq,
                duration: dur,
                title: std::mem::take(&mut title),
                uri: resolve(base, line),
                map: map.clone(),
                program_date_time: pdt.take(),
                discontinuity: std::mem::take(&mut disc),
            });
            seq += 1;
        }
    }
    p
}

impl Segment {
    pub fn is_ad(&self, live_title: &str) -> bool {
        self.title != live_title
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MASTER: &str = "#EXTM3U\n#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"chunked\",NAME=\"1080p60\"\n\
#EXT-X-STREAM-INF:BANDWIDTH=627900,RESOLUTION=640x360,CODECS=\"avc1.4D401F,mp4a.40.2\",VIDEO=\"360p30\",FRAME-RATE=30.000\nhttps://a/360.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=8042999,RESOLUTION=1920x1080,CODECS=\"avc1.4D401F,mp4a.40.2\",VIDEO=\"1080p60\",FRAME-RATE=60.000\nhttps://a/1080.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=3322199,RESOLUTION=1280x720,CODECS=\"avc1.4D401F,mp4a.40.2\",VIDEO=\"720p60\",FRAME-RATE=60.000\nhttps://a/720.m3u8\n";

    #[test]
    fn master_sorted_and_pick() {
        let v = parse_master(MASTER, "https://a/m.m3u8");
        assert_eq!(v.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["1080p60", "720p60", "360p30"]);
        assert_eq!(v[0].codecs, "avc1.4D401F,mp4a.40.2");
        assert_eq!(pick(&v, 720).unwrap().name, "720p60");
        assert_eq!(pick(&v, 100).unwrap().name, "360p30");
    }

    #[test]
    fn media_with_preroll() {
        let t = "#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXT-X-MEDIA-SEQUENCE:7\n\
#EXT-X-DATERANGE:ID=\"stitched-ad-1\",CLASS=\"twitch-stitched-ad\",START-DATE=\"x\",DURATION=20.3\n\
#EXT-X-DISCONTINUITY\n#EXT-X-MAP:URI=\"https://c/init-ad.mp4\"\n#EXT-X-PROGRAM-DATE-TIME:2026-11-27T18:32:33.317Z\n\
#EXTINF:2.002,Amazon|5909\nhttps://c/ad1.mp4\n#EXT-X-DISCONTINUITY\n#EXT-X-MAP:URI=\"https://c/init.mp4\"\n#EXTINF:2.000,live\nhttps://c/s8.mp4\n";
        let p = parse_media(t, "https://c/p.m3u8", "twitch-stitched-ad");
        assert!(p.ad_daterange);
        assert_eq!(p.segments.len(), 2);
        assert_eq!((p.segments[0].seq, p.segments[1].seq), (7, 8));
        assert!(p.segments[0].is_ad("live") && !p.segments[1].is_ad("live"));
        assert!(p.segments[0].discontinuity && p.segments[1].discontinuity);
        assert_eq!(p.segments[1].map.as_deref(), Some("#EXT-X-MAP:URI=\"https://c/init.mp4\""));
    }

    #[test]
    fn attr_quoted_commas() {
        assert_eq!(attr("A=1,CODECS=\"x,y\",B=2", "B"), Some("2"));
        assert_eq!(attr("A=1,CODECS=\"x,y\",B=2", "CODECS"), Some("x,y"));
    }
}

/// The stretches of a past broadcast Twitch muted for copyrighted audio (bolli player/master.ts mutedRanges: its
/// segments' addresses end in `-muted.`), as (start, end) seconds on the playlist's timeline, neighbours joined.
pub fn muted_ranges(text: &str) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    if !text.contains("-muted.") {
        return out;
    }
    let mut start = 0.0;
    let mut dur: Option<f64> = None;
    for l in text.lines() {
        let l = l.trim();
        if let Some(d) = l.strip_prefix("#EXTINF:") {
            dur = d.split(',').next().and_then(|x| x.trim().parse().ok());
        } else if !l.is_empty() && !l.starts_with('#') {
            let Some(d) = dur.take() else { continue };
            let end = start + d;
            if l.contains("-muted.") {
                match out.last_mut() {
                    Some(last) if (last.1 - start).abs() < 1e-6 => last.1 = end,
                    _ => out.push((start, end)),
                }
            }
            start = end;
        }
    }
    out
}

#[cfg(test)]
mod muted_tests {
    #[test]
    fn muted_ranges_join_neighbours() {
        let t = "#EXTM3U\n#EXTINF:10.000,\n0.ts\n#EXTINF:10.000,\n1-muted.ts\n#EXTINF:10.000,\n2-muted.ts\n#EXTINF:5.5,\n3.ts\n#EXTINF:10.000,\n4-muted.ts\n#EXT-X-ENDLIST\n";
        assert_eq!(super::muted_ranges(t), vec![(10.0, 30.0), (35.5, 45.5)]);
        assert!(super::muted_ranges("#EXTINF:10,\n0.ts\n").is_empty());
    }
}
