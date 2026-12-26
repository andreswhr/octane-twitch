//! Local watch history list, noting/deduplication rules, live/recording status query and
//! Continue Watching / History day-bucket shelves, ported from bolli-twitch:
//! `src/twitch/api/history.ts`, `views/history.ts` and `views/player/player.ts`.
//!
//! `HistoryMode` already lives in `crates/ot-core/src/prefs.rs` and is intentionally not duplicated here.

use crate::favorites::{
    self, atomic_write_json, favorite_item, Favorite, FavoriteState, FeedItem, FeedShelf,
};
use crate::twitch::Twitch;
use crate::vod::{self, Video};
use crate::vodplay::{self, ResumeEntry};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// File name inside the app's data directory for watch history (`<dir>/history.json`).
pub const FILE_NAME: &str = "history.json";
/// File name inside the app's data directory for the cached status reply (`<dir>/history-answer.json`).
pub const ANSWER_CACHE_FILE: &str = "history-answer.json";

/// Maximum watch history entries kept on the device (bolli `api/history.ts` `KEPT`).
pub const KEPT: usize = 60;
/// Maximum live-broadcast recordings asked in one status query (bolli `api/history.ts` `RECORDINGS`).
pub const RECORDINGS: usize = 20;
/// Answer age threshold before refreshing (bolli `api/history.ts` `STALE_MS`).
pub const STALE_MS: u64 = 60 * 1000;

/// Maximum tiles in the "Continue Watching" row (`views/history.ts` `ROW_MAX`).
pub const CONTINUE_ROW_MAX: usize = 20;
/// Maximum tiles in "Recently Watched Channels" (`views/history.ts` `CHANNELS_MAX`).
pub const WATCHED_CHANNELS_MAX: usize = 30;
/// Milliseconds in one day (`views/history.ts` `DAY_MS`).
pub const DAY_MS: u64 = 24 * 3600 * 1000;
/// Minimum position delta (s) before updating a live broadcast's recording position (`views/player/player.ts` `KEPT_LIVE_S`).
pub const KEPT_LIVE_S: f64 = 5.0;

/// Past broadcast recording of a live stream, kept so its tile replaces the stream once offline
/// (bolli `api/types.ts` `Recording`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recording {
    pub id: String,
    #[serde(default, alias = "createdAt")]
    pub created_at: String,
}

/// One watched channel (live) or past broadcast, newest first (bolli `api/history.ts` `Watched`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watched {
    /// Epoch timestamp in milliseconds when it was watched.
    pub at: u64,
    pub channel: Favorite,
    /// Present for a past broadcast; `None` for a live channel.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "favorites::video_serde::opt")]
    pub video: Option<Video>,
    /// Recording of the live broadcast once known by the player (`video` is `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<Recording>,
}

/// Playback kind passed to [`should_note`] (bolli `views/player/player.ts` `note()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchKind {
    Live,
    Vod,
    Clip,
}

/// Pure rule deciding whether the player should note the current playback in Watch History
/// (bolli `views/player/player.ts` `note()`):
/// - Never notes twice (`already_noted`), before the first video frame moved (`!played`), or clips.
/// - Live streams are noted as soon as playback moves.
/// - Past broadcasts are noted once their length is known (`video_length_seconds > 0`).
pub fn should_note(kind: WatchKind, already_noted: bool, played: bool, video_length_seconds: u64) -> bool {
    if already_noted || !played {
        return false;
    }
    match kind {
        WatchKind::Live => true,
        WatchKind::Vod => video_length_seconds > 0,
        WatchKind::Clip => false,
    }
}

/// Pure rule deciding whether a live stream's recording position moved far enough (`KEPT_LIVE_S`)
/// to note/update the recording (bolli `views/player/player.ts` `keepLive()`).
pub fn should_note_recording(into_s: f64, last_kept_s: f64) -> bool {
    into_s > 0.0 && (into_s - last_kept_s).abs() >= KEPT_LIVE_S
}

/// Entry deduplication key: `"v<video_id>"` for a past broadcast, `"c<channel_id>"` for a live
/// channel (bolli `api/history.ts` `keyOf`).
pub fn key_of(w: &Watched) -> String {
    match &w.video {
        Some(v) => format!("v{}", v.id),
        None => format!("c{}", w.channel.id),
    }
}

/// Locally persisted watch history list (`<dir>/history.json`), newest first, capped at [`KEPT`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatchHistory {
    items: Vec<Watched>,
}

impl WatchHistory {
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }

    /// Sanitizes raw entries: requires non-empty `channel.id` and `channel.login`, fills missing
    /// `display_name` with `login`, drops malformed `video`/`recording` sub-objects, deduplicates
    /// by [`key_of`] keeping the first (newest) occurrence, and caps at [`KEPT`].
    pub fn from_vec(raw: Vec<Watched>) -> Self {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for mut w in raw {
            if out.len() >= KEPT {
                break;
            }
            if w.channel.id.is_empty() || w.channel.login.is_empty() {
                continue;
            }
            if w.channel.display_name.is_empty() {
                w.channel.display_name = w.channel.login.clone();
            }
            if let Some(v) = &mut w.video {
                if v.id.is_empty() {
                    continue;
                }
                v.position = None;
            }
            if let Some(r) = &w.recording {
                if r.id.is_empty() {
                    w.recording = None;
                }
            }
            if !seen.insert(key_of(&w)) {
                continue;
            }
            out.push(w);
        }
        Self { items: out }
    }

    /// Returns `<dir>/history.json`.
    pub fn path(dir: &Path) -> PathBuf {
        dir.join(FILE_NAME)
    }

    /// Loads watch history from `<dir>/history.json`. Missing or malformed files yield an empty
    /// list; bad entries inside a valid JSON array are skipped individually.
    pub fn load(dir: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(Self::path(dir)) else {
            return Self::new();
        };
        let Ok(val) = serde_json::from_str::<Value>(&raw) else {
            return Self::new();
        };
        let Some(arr) = val.as_array() else {
            return Self::new();
        };
        let mut parsed = Vec::with_capacity(arr.len().min(KEPT));
        for entry in arr {
            if let Ok(w) = serde_json::from_value::<Watched>(entry.clone()) {
                parsed.push(w);
            }
        }
        Self::from_vec(parsed)
    }

    /// Atomically writes the sanitized history list to `<dir>/history.json` via a `.tmp` file.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let clean = Self::from_vec(self.items.clone());
        atomic_write_json(dir, FILE_NAME, &clean.items)
    }

    pub fn items(&self) -> &[Watched] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Empties the watch history list (bolli `clearHistory`).
    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Records a watched live channel (`video = None`) or past broadcast (`video = Some(v)`) at
    /// `at_ms`, moving it to the front, deduplicating by key, stripping `video.position` (local
    /// resume position decides what is left to continue), and capping at [`KEPT`] (bolli `noteWatched`).
    pub fn note_watched(&mut self, channel: Favorite, video: Option<&Video>, at_ms: u64) -> bool {
        if channel.id.is_empty() || channel.login.is_empty() {
            return false;
        }
        let clean_video = match video {
            Some(v) => {
                if v.id.is_empty() {
                    return false;
                }
                let mut copy = v.clone();
                copy.position = None;
                Some(copy)
            }
            None => None,
        };
        let entry = Watched {
            at: at_ms,
            channel: Favorite::new(channel.id, channel.login, channel.display_name, channel.avatar),
            video: clean_video,
            recording: None,
        };
        let key = key_of(&entry);
        self.items.retain(|w| key_of(w) != key);
        self.items.insert(0, entry);
        self.items.truncate(KEPT);
        true
    }

    /// Attaches the broadcast's recording to the channel's live entry (bolli `noteRecording`).
    /// Returns `true` if the entry was updated.
    pub fn note_recording(&mut self, channel_id: &str, recording: Recording) -> bool {
        if channel_id.is_empty() || recording.id.is_empty() {
            return false;
        }
        for w in &mut self.items {
            if w.video.is_none() && w.channel.id == channel_id {
                if w.recording.as_ref().map(|r| r.id.as_str()) != Some(recording.id.as_str()) {
                    w.recording = Some(recording);
                    return true;
                }
                return false;
            }
        }
        false
    }

    /// Removes the entry matching `key` (`"v<id>"` or `"c<id>"`), as well as any live entry whose
    /// recording tile matches `key` (bolli `forgetWatched`). Returns `true` if anything was removed.
    pub fn forget_watched(&mut self, key: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|w| {
            if key_of(w) == key {
                return false;
            }
            if let Some(rec) = &w.recording {
                if format!("v{}", rec.id) == key {
                    return false;
                }
            }
            true
        });
        self.items.len() != before
    }
}

// ---------------------------------------------------------------------------
// Live status + recording metadata query (`api/history.ts` `refreshHistory`)
// ---------------------------------------------------------------------------

/// Twitch's last status reply for the watched channels and their live-stream recordings
/// (bolli `api/history.ts` `Answer`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryAnswer {
    #[serde(default)]
    pub states: HashMap<String, FavoriteState>,
    #[serde(default, with = "favorites::video_serde::map")]
    pub videos: HashMap<String, Video>,
}

impl HistoryAnswer {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join(ANSWER_CACHE_FILE)
    }

    pub fn load(dir: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(Self::path(dir)) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        atomic_write_json(dir, ANSWER_CACHE_FILE, self)
    }

    pub fn state(&self, channel_id: &str) -> Option<&FavoriteState> {
        self.states.get(channel_id)
    }

    pub fn video(&self, video_id: &str) -> Option<&Video> {
        self.videos.get(video_id)
    }
}

/// What a history status refresh needs to ask Twitch for: unique channel ids, up to [`RECORDINGS`]
/// `(recording_id, channel)` pairs (newest first), and the combined key set (`ids` + `"v<rec_id>"`).
pub fn history_query_targets(list: &[Watched]) -> (Vec<String>, Vec<(String, Favorite)>, Vec<String>) {
    let mut ids = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut recs = Vec::new();
    for w in list {
        if !w.channel.id.is_empty() && seen_ids.insert(w.channel.id.clone()) {
            ids.push(w.channel.id.clone());
        }
        if let Some(rec) = &w.recording {
            if !rec.id.is_empty() && recs.len() < RECORDINGS {
                recs.push((rec.id.clone(), w.channel.clone()));
            }
        }
    }
    let mut wanted = ids.clone();
    for (rid, _) in &recs {
        wanted.push(format!("v{rid}"));
    }
    (ids, recs, wanted)
}

/// Pure refresh decision matching bolli `refreshHistory`: asks when there is at least one channel
/// AND either some channel/recording was not asked for yet, or the previous reply is older than
/// [`STALE_MS`].
pub fn needs_refresh(list: &[Watched], asked_for: &HashSet<String>, answer_at_ms: u64, now_ms: u64) -> bool {
    let (ids, _, wanted) = history_query_targets(list);
    if ids.is_empty() {
        return false;
    }
    let unasked = wanted.iter().any(|k| !asked_for.contains(k));
    unasked || favorites::answer_age_ms(now_ms, answer_at_ms) >= STALE_MS
}

/// Parses the `data` object of `HistoryLive` (channels via [`favorites::parse_favorite_states`]
/// plus aliased recordings `r0`, `r1`, ...).
pub fn parse_history_answer(data: &Value, recordings: &[(String, Favorite)]) -> HistoryAnswer {
    let mut states = HashMap::new();
    for st in favorites::parse_favorite_states(data) {
        states.insert(st.channel.id.clone(), st);
    }
    let mut videos = HashMap::new();
    for (i, (_, ch)) in recordings.iter().enumerate() {
        let alias = format!("r{i}");
        let owner = (ch.login.as_str(), ch.display_name.as_str());
        if let Some(v) = vod::to_video(&data[&alias], Some(owner)) {
            videos.insert(v.id.clone(), v);
        }
    }
    HistoryAnswer { states, videos }
}

/// Queries live status for all channels in `list` (using Favorites' `STATE_FIELDS`) and video
/// metadata for up to [`RECORDINGS`] recorded broadcasts in one GQL request (`HistoryLive`).
pub fn fetch_history_answer(tw: &Twitch, list: &[Watched]) -> anyhow::Result<HistoryAnswer> {
    let (ids, recordings, _) = history_query_targets(list);
    if ids.is_empty() {
        return Ok(HistoryAnswer::default());
    }
    let mut params = String::from("$ids: [ID!]");
    let mut parts = format!("users(ids: $ids) {{ {} }}", favorites::state_fields());
    let mut vars = serde_json::Map::new();
    vars.insert("ids".into(), json!(ids));
    for (i, (rec_id, _)) in recordings.iter().enumerate() {
        params.push_str(&format!(", $r{i}: ID!"));
        parts.push_str(&format!(" r{i}: video(id: $r{i}) {{ {} }}", vod::VIDEO_PICTURE));
        vars.insert(format!("r{i}"), json!(rec_id));
    }
    let query = format!("query HistoryLive({params}) {{ {parts} }}");
    let data = tw.gql(&query, Value::Object(vars), true)?;
    Ok(parse_history_answer(&data, &recordings))
}

// ---------------------------------------------------------------------------
// Continue Watching & History page rows (`views/history.ts`)
// ---------------------------------------------------------------------------

/// Turns one watched entry into its display tile, or `None` if it is a past broadcast with nothing
/// left to continue (bolli `views/history.ts` `historyItem`).
pub fn history_item(
    w: &Watched,
    answer: &HistoryAnswer,
    fav_states: &HashMap<String, FavoriteState>,
    resume: &[ResumeEntry],
) -> Option<FeedItem> {
    if let Some(v) = &w.video {
        return (vodplay::watched_part(resume, &v.id, v.position, v.length_seconds) > 0.0)
            .then(|| FeedItem::Video(v.clone()));
    }
    let state = answer.state(&w.channel.id).or_else(|| fav_states.get(&w.channel.id));
    if let Some(stream) = state.and_then(|s| s.stream.as_ref()) {
        return Some(FeedItem::Stream(stream.clone()));
    }
    if let Some(rec) = &w.recording {
        if let Some(v) = answer.video(&rec.id) {
            if vodplay::watched_part(resume, &v.id, v.position, v.length_seconds) > 0.0 {
                return Some(FeedItem::Video(v.clone()));
            }
        }
    }
    let mut ghost = favorite_item(&w.channel, state);
    ghost.ghost = true;
    Some(FeedItem::Channel(ghost))
}

/// The Watch History entry key a tile stands for (bolli `views/history.ts` `historyKeyOf`).
pub fn history_key_of_item(item: &FeedItem) -> String {
    match item {
        FeedItem::Video(v) => format!("v{}", v.id),
        FeedItem::Stream(s) => format!("c{}", s.channel.id),
        FeedItem::Channel(c) => format!("c{}", c.channel.id),
    }
}

/// Returns the entry key to remove if `shelf.forget` is true, else `None` (bolli `forgetKey`).
pub fn forget_key(shelf: &FeedShelf, item: &FeedItem) -> Option<String> {
    shelf.forget.then(|| history_key_of_item(item))
}

fn history_tiles(
    list: &[Watched],
    answer: &HistoryAnswer,
    fav_states: &HashMap<String, FavoriteState>,
    resume: &[ResumeEntry],
) -> Vec<Option<FeedItem>> {
    let mut seen = HashSet::new();
    list.iter()
        .map(|w| {
            let item = history_item(w, answer, fav_states, resume)?;
            let key = history_key_of_item(&item);
            if seen.insert(key) {
                Some(item)
            } else {
                None
            }
        })
        .collect()
}

/// Builds Favorites' "Continue Watching" row, or `None` if nothing can be continued
/// (bolli `views/history.ts` `continueRow`).
pub fn continue_row(
    list: &[Watched],
    answer: &HistoryAnswer,
    fav_states: &HashMap<String, FavoriteState>,
    resume: &[ResumeEntry],
) -> Option<FeedShelf> {
    let items: Vec<FeedItem> = history_tiles(list, answer, fav_states, resume)
        .into_iter()
        .flatten()
        .take(CONTINUE_ROW_MAX)
        .collect();
    (!items.is_empty()).then(|| FeedShelf {
        id: "history".into(),
        title: "Continue Watching".into(),
        items,
        forget: true,
    })
}

/// Builds the History page's day rows (`Today`, `Yesterday`, `This Week`, `Earlier`), omitting
/// empty rows. `today_start_ms` is the local midnight timestamp (ms) of today (bolli `historyDays`).
pub fn history_days(
    list: &[Watched],
    answer: &HistoryAnswer,
    fav_states: &HashMap<String, FavoriteState>,
    resume: &[ResumeEntry],
    today_start_ms: u64,
) -> Vec<FeedShelf> {
    let yesterday = today_start_ms.saturating_sub(DAY_MS);
    let week = today_start_ms.saturating_sub(6 * DAY_MS);
    let mut buckets: [(&str, &str, u64, Vec<FeedItem>); 4] = [
        ("history-today", "Today", today_start_ms, Vec::new()),
        ("history-yesterday", "Yesterday", yesterday, Vec::new()),
        ("history-week", "This Week", week, Vec::new()),
        ("history-earlier", "Earlier", 0, Vec::new()),
    ];
    let tiles = history_tiles(list, answer, fav_states, resume);
    for (w, maybe_item) in list.iter().zip(tiles.into_iter()) {
        let Some(item) = maybe_item else {
            continue;
        };
        for bucket in &mut buckets {
            if w.at >= bucket.2 {
                bucket.3.push(item);
                break;
            }
        }
    }
    buckets
        .into_iter()
        .filter(|b| !b.3.is_empty())
        .map(|(id, title, _, items)| FeedShelf {
            id: id.into(),
            title: title.into(),
            items,
            forget: true,
        })
        .collect()
}

/// Builds the "Recently Watched Channels" row (unique channels newest first, capped at
/// [`WATCHED_CHANNELS_MAX`], bolli `watchedChannels`).
pub fn watched_channels(
    list: &[Watched],
    answer: &HistoryAnswer,
    fav_states: &HashMap<String, FavoriteState>,
) -> Option<FeedShelf> {
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for w in list {
        if items.len() >= WATCHED_CHANNELS_MAX {
            break;
        }
        if !seen.insert(w.channel.id.as_str()) {
            continue;
        }
        let state = answer.state(&w.channel.id).or_else(|| fav_states.get(&w.channel.id));
        items.push(FeedItem::Channel(favorite_item(&w.channel, state)));
    }
    (!items.is_empty()).then(|| FeedShelf {
        id: "history-channels".into(),
        title: "Recently Watched Channels".into(),
        items,
        forget: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vod::VideoKind;

    fn temp_dir(tag: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("ot_history_test_{}_{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        p
    }

    fn fav(id: &str, login: &str) -> Favorite {
        Favorite::new(id, login, login, format!("https://cdn/{login}.png"))
    }

    fn sample_video(id: &str, login: &str, pos: Option<u64>) -> Video {
        Video {
            id: id.into(),
            title: format!("Broadcast {id}"),
            channel_login: login.into(),
            channel_name: login.into(),
            game: "Just Chatting".into(),
            preview: "https://cdn/v-320x180.jpg".into(),
            length_seconds: 3600,
            views: 500,
            published_at: "2026-11-27T18:00:00Z".into(),
            kind: VideoKind::Archive,
            position: pos,
            mature: false,
            restricted: false,
        }
    }

    #[test]
    fn noting_rules_match_bolli_player() {
        // Clips are never noted; nothing is noted before picture moves or twice.
        assert!(!should_note(WatchKind::Clip, false, true, 30));
        assert!(!should_note(WatchKind::Live, false, false, 0));
        assert!(!should_note(WatchKind::Live, true, true, 0));
        assert!(should_note(WatchKind::Live, false, true, 0));
        // VOD waits until length is known.
        assert!(!should_note(WatchKind::Vod, false, true, 0));
        assert!(should_note(WatchKind::Vod, false, true, 120));
        // Recording position delta threshold.
        assert!(!should_note_recording(0.0, 0.0));
        assert!(!should_note_recording(4.9, 0.0));
        assert!(should_note_recording(5.0, 0.0));
        assert!(!should_note_recording(12.0, 10.0));
        assert!(should_note_recording(15.0, 10.0));
    }

    #[test]
    fn deduplicate_cap_recording_and_forget() {
        let mut h = WatchHistory::new();
        let a = fav("1", "alpha");
        let b = fav("2", "beta");
        let v1 = sample_video("100", "alpha", Some(420));

        assert!(h.note_watched(a.clone(), None, 1000));
        assert!(h.note_watched(b.clone(), None, 2000));
        assert!(h.note_watched(a.clone(), Some(&v1), 3000));
        // Channel entry and VOD entry have distinct keys (c1 vs v100).
        assert_eq!(h.len(), 3);
        // Stored VOD strips Twitch's old position.
        assert_eq!(h.items()[0].video.as_ref().unwrap().position, None);

        // Re-watching live channel moves c1 to front without duplicating.
        assert!(h.note_watched(a.clone(), None, 4000));
        assert_eq!(h.len(), 3);
        assert_eq!(key_of(&h.items()[0]), "c1");
        assert_eq!(h.items()[0].at, 4000);

        // Attaching recording to live entry c1.
        assert!(h.note_recording("1", Recording { id: "999".into(), created_at: "2026-11-28T00:00:00Z".into() }));
        assert!(!h.note_recording("1", Recording { id: "999".into(), created_at: "2026-11-28T00:00:00Z".into() }));
        assert_eq!(h.items()[0].recording.as_ref().unwrap().id, "999");

        // Forgetting by the recording's video key ("v999") removes the live channel entry too!
        assert!(h.forget_watched("v999"));
        assert_eq!(h.len(), 2);
        assert!(h.items().iter().all(|w| key_of(w) != "c1"));

        // Cap at KEPT (60).
        let mut big = WatchHistory::new();
        for i in 0..(KEPT + 15) {
            big.note_watched(fav(&i.to_string(), &format!("u{i}")), None, i as u64);
        }
        assert_eq!(big.len(), KEPT);
        assert_eq!(big.items()[0].channel.id, (KEPT + 14).to_string());
    }

    #[test]
    fn load_save_sanitize_and_fixture_example() {
        let dir = temp_dir("persist");
        assert!(WatchHistory::load(&dir).is_empty());

        // Load example fixture JSON directly via temp dir.
        fs::create_dir_all(&dir).unwrap();
        fs::write(WatchHistory::path(&dir), include_str!("../tests/fixtures/history.json")).unwrap();
        let loaded = WatchHistory::load(&dir);
        assert_eq!(loaded.len(), 3);
        assert!(loaded.items()[0].video.is_none());
        assert!(loaded.items()[1].video.is_some());
        assert!(loaded.items()[2].recording.is_some());

        // Atomic save + reload roundtrip.
        loaded.save(&dir).unwrap();
        assert_eq!(WatchHistory::load(&dir), loaded);

        // Bad entries and duplicates are sanitized out.
        fs::write(
            WatchHistory::path(&dir),
            r#"[
                {"at": 200, "channel": {"id": "1", "login": "ok"}},
                {"at": 100, "channel": {"id": "1", "login": "dup"}},
                {"at": 50, "channel": {"id": "", "login": "bad"}},
                "garbage"
            ]"#,
        )
        .unwrap();
        let cleaned = WatchHistory::load(&dir);
        assert_eq!(cleaned.len(), 1);
        assert_eq!(cleaned.items()[0].at, 200);
        assert_eq!(cleaned.items()[0].channel.display_name, "ok");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_history_answer_and_build_shelves() {
        let raw: Value = serde_json::from_str(include_str!("../tests/fixtures/favorites_feed_real.json")).unwrap();
        let mut data = raw["data"].clone();
        // Add a synthetic aliased recording `r0` using the first video from the fixture.
        let rec_video = data["users"][0]["videos"]["edges"][0]["node"].clone();
        let rec_id = rec_video["id"].as_str().unwrap().to_string();
        let ch0 = Favorite::new(
            data["users"][0]["id"].as_str().unwrap(),
            data["users"][0]["login"].as_str().unwrap(),
            data["users"][0]["displayName"].as_str().unwrap(),
            data["users"][0]["profileImageURL"].as_str().unwrap_or_default(),
        );
        data["r0"] = rec_video;

        let answer = parse_history_answer(&data, &[(rec_id.clone(), ch0.clone())]);
        assert_eq!(answer.states.len(), 3);
        assert!(answer.video(&rec_id).is_some());

        // Build history list: offline channel with recording + VOD part-watched + VOD finished (excluded).
        let offline_ch = answer
            .states
            .values()
            .find(|s| s.stream.is_none())
            .map(|s| s.channel.clone())
            .unwrap_or_else(|| ch0.clone());
        let today = 10 * DAY_MS;
        let mut hist = WatchHistory::new();
        hist.note_watched(offline_ch.clone(), None, today + 5000);
        hist.note_recording(&offline_ch.id, Recording { id: rec_id.clone(), created_at: "2026-11-27T00:00:00Z".into() });
        let vod_part = sample_video("555", "vodch", None);
        let vod_done = sample_video("556", "vodch", None);
        hist.note_watched(fav("90", "vodch"), Some(&vod_part), today - DAY_MS + 10);
        hist.note_watched(fav("90", "vodch"), Some(&vod_done), today - 10 * DAY_MS);

        let resume = vec![
            ResumeEntry { id: rec_id.clone(), seconds: 300 },
            ResumeEntry { id: "555".into(), seconds: 600 },
            ResumeEntry { id: "556".into(), seconds: 3590 }, // within 30s of 3600 -> watched, omitted
        ];
        let empty_favs = HashMap::new();
        let row = continue_row(hist.items(), &answer, &empty_favs, &resume).expect("continue row");
        assert_eq!(row.id, "history");
        assert!(row.forget);
        // Should contain 555 (part-watched) and offline_ch's recording (or live stream if live), not 556.
        assert_eq!(row.items.len(), 2);

        let days = history_days(hist.items(), &answer, &empty_favs, &resume, today);
        assert_eq!(days.len(), 2);
        assert_eq!(days[0].id, "history-today");
        assert_eq!(days[1].id, "history-yesterday");

        let ch_row = watched_channels(hist.items(), &answer, &empty_favs).expect("channels row");
        assert_eq!(ch_row.id, "history-channels");
        assert!(!ch_row.forget);
        assert_eq!(ch_row.items.len(), 2);

        // Refresh staleness check.
        let (_, _, wanted) = history_query_targets(hist.items());
        let asked: HashSet<String> = wanted.into_iter().collect();
        assert!(!needs_refresh(hist.items(), &asked, 1000, 1000 + STALE_MS - 1));
        assert!(needs_refresh(hist.items(), &asked, 1000, 1000 + STALE_MS));
        assert!(needs_refresh(hist.items(), &HashSet::new(), 1000, 1001));
    }
}
