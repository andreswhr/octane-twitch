//! Local favorites list, batched live/VOD feed, disk cache helpers and paginated
//! "Latest Broadcasts" merge, ported from bolli-twitch:
//! `src/twitch/api/favorites.ts`, `api/favorites-feed.ts`, `api/favorites-latest.ts`,
//! `api/parse.ts`, `api/shapes.ts`, `api/pictures.ts` and `api/types.ts`.
//!
//! Reuse notes against existing `ot-core` types:
//! - [`crate::vod::Video`] is reused directly for past broadcasts (`videos` in [`FavoriteState`],
//!   [`LatestPage`], and [`crate::history::Watched`]), using an internal serde adapter here because
//!   `vod.rs` cannot be modified in this round and `Video` does not derive `Serialize`/`Deserialize`.
//! - [`crate::twitch::LiveStream`] and [`crate::browse::ChannelInfo`] do not carry channel `id`,
//!   stream `id`, preview URL, `started_at`, content-gate flags, `vertical`, or `Serialize`/`Deserialize`,
//!   so [`Favorite`] and [`FavoriteStream`] model bolli's full shapes (with [`FavoriteStream::to_live_stream`]
//!   for interop with existing UI code).
//! - [`crate::vod::Shelf`] only accepts `Video | Clip` (`ShelfItem`), whereas Favorites and History
//!   rows also contain live stream tiles and offline/ghost channel tiles (plus `forget` on History),
//!   so [`FeedItem`] / [`FeedShelf`] are defined here.

use crate::twitch::{LiveStream, Twitch};
use crate::vod::{self, Video, VideoKind};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Maximum number of local favorite channels (bolli `api/favorites.ts` `MAX_FAVORITES`).
pub const MAX_FAVORITES: usize = 1000;
/// File name inside the app's data directory for the favorites list (`<dir>/favorites.json`).
pub const FILE_NAME: &str = "favorites.json";
/// File name inside the app's data directory for the cached front batch (`<dir>/favorites-feed.json`).
pub const FEED_CACHE_FILE: &str = "favorites-feed.json";
/// Disk cache format version (bolli `api/favorites-feed.ts` `KEPT_VERSION`).
pub const FEED_CACHE_VERSION: u32 = 1;

/// Answer age threshold before refreshing (`api/favorites-feed.ts` `STALE_MS`).
pub const STALE_MS: u64 = 60 * 1000;
/// Maximum channels per `users(ids:)` query (`api/favorites-feed.ts` `BATCH`).
pub const BATCH: usize = 100;
/// Delay between consecutive batches during a multi-batch refresh (`api/favorites-feed.ts` `PAUSE_MS`).
pub const PAUSE_MS: u64 = 300;
/// Target total initial past broadcasts across all loaded favorites (`api/favorites-feed.ts` `LATEST`).
pub const LATEST_TOTAL: usize = 25;
/// Maximum initial past broadcasts asked per channel (`api/favorites-feed.ts` `PER_CHANNEL`).
pub const PER_CHANNEL: usize = 10;

/// Channels queried per page request in Latest Broadcasts (`api/favorites-latest.ts` `CHANNELS`).
pub const LATEST_CHANNELS: usize = 6;
/// Past broadcasts asked per channel per page (`api/favorites-latest.ts` `PAGE`).
pub const LATEST_PAGE: usize = 10;
/// Minimum new past broadcasts added per `fetch_more_latest` call (`api/favorites-latest.ts` `MORE`).
pub const LATEST_MORE: usize = 12;

/// Stream preview tile width (`api/pictures.ts` `PREVIEW_WIDTH`, 16:9 -> 276x155).
pub const PREVIEW_WIDTH: u32 = 276;
/// Category box art tile width (`api/pictures.ts` `BOX_ART_WIDTH`, 3:4 -> 138x184).
pub const BOX_ART_WIDTH: u32 = 138;

const BOX_ART_404: &str = "https://static-cdn.jtvnw.net/ttv-static/404_boxart-{width}x{height}.jpg";
const PREVIEW_404: &str = "https://static-cdn.jtvnw.net/ttv-static/404_preview-{width}x{height}.jpg";

const USER_FIELDS: &str = "id login displayName profileImageURL(width: 50)";
const GAME_FIELDS: &str = "id name displayName boxArtURL";

/// Live channel + last broadcast fields shared by Favorites and Watch History (`api/favorites-feed.ts` `STATE_FIELDS`).
pub(crate) fn state_fields() -> String {
    format!(
        "{USER_FIELDS} stream {{ id title viewersCount previewImageURL width height isDualFormat createdAt {} game {{ {GAME_FIELDS} }} }} \
         lastBroadcast {{ startedAt game {{ {GAME_FIELDS} }} }}",
        vod::GATE_FIELDS
    )
}

/// Paginated archive video fields (`api/favorites-feed.ts` `VIDEOS_PAGE`).
pub(crate) fn videos_page_fields() -> String {
    format!(
        "edges {{ cursor node {{ {} {} {} }} }} pageInfo {{ hasNextPage }}",
        vod::VIDEO_PICTURE,
        vod::HISTORY_FIELDS,
        vod::GATE_FIELDS
    )
}

// ---------------------------------------------------------------------------
// Serde adapters for `vod::Video` (without modifying `vod.rs`)
// ---------------------------------------------------------------------------

pub(crate) mod video_serde {
    use super::*;
    use serde::{Deserializer, Serializer};

    #[derive(Serialize, Deserialize)]
    struct VideoWire {
        id: String,
        title: String,
        channel_login: String,
        channel_name: String,
        #[serde(default)]
        game: String,
        #[serde(default)]
        preview: String,
        #[serde(default)]
        length_seconds: u64,
        #[serde(default)]
        views: u64,
        #[serde(default)]
        published_at: String,
        #[serde(default = "default_kind")]
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        position: Option<u64>,
        #[serde(default)]
        mature: bool,
        #[serde(default)]
        restricted: bool,
    }

    fn default_kind() -> String {
        "archive".to_string()
    }

    fn to_wire(v: &Video) -> VideoWire {
        VideoWire {
            id: v.id.clone(),
            title: v.title.clone(),
            channel_login: v.channel_login.clone(),
            channel_name: v.channel_name.clone(),
            game: v.game.clone(),
            preview: v.preview.clone(),
            length_seconds: v.length_seconds,
            views: v.views,
            published_at: v.published_at.clone(),
            kind: v.kind.as_str().to_string(),
            position: v.position,
            mature: v.mature,
            restricted: v.restricted,
        }
    }

    fn from_wire(w: VideoWire) -> Video {
        let kind = match w.kind.as_str() {
            "highlight" | "HIGHLIGHT" => VideoKind::Highlight,
            "upload" | "UPLOAD" => VideoKind::Upload,
            _ => VideoKind::Archive,
        };
        Video {
            id: w.id,
            title: w.title,
            channel_login: w.channel_login,
            channel_name: w.channel_name,
            game: w.game,
            preview: w.preview,
            length_seconds: w.length_seconds,
            views: w.views,
            published_at: w.published_at,
            kind,
            position: w.position,
            mature: w.mature,
            restricted: w.restricted,
        }
    }

    pub mod vec {
        use super::*;

        pub fn serialize<S: Serializer>(items: &[Video], s: S) -> Result<S::Ok, S::Error> {
            let wires: Vec<VideoWire> = items.iter().map(to_wire).collect();
            wires.serialize(s)
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Video>, D::Error> {
            let wires = Vec::<VideoWire>::deserialize(d)?;
            Ok(wires.into_iter().map(from_wire).collect())
        }
    }

    pub mod opt {
        use super::*;

        pub fn serialize<S: Serializer>(item: &Option<Video>, s: S) -> Result<S::Ok, S::Error> {
            item.as_ref().map(to_wire).serialize(s)
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Video>, D::Error> {
            let wire = Option::<VideoWire>::deserialize(d)?;
            Ok(wire.map(from_wire))
        }
    }

    pub mod map {
        use super::*;

        pub fn serialize<S: Serializer>(items: &HashMap<String, Video>, s: S) -> Result<S::Ok, S::Error> {
            let wires: HashMap<&String, VideoWire> = items.iter().map(|(k, v)| (k, to_wire(v))).collect();
            wires.serialize(s)
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<HashMap<String, Video>, D::Error> {
            let wires = HashMap::<String, VideoWire>::deserialize(d)?;
            Ok(wires.into_iter().map(|(k, v)| (k, from_wire(v))).collect())
        }
    }
}

// ---------------------------------------------------------------------------
// Picture URL helpers (`api/pictures.ts`)
// ---------------------------------------------------------------------------

/// Stream preview at `width` (16:9), falling back to Twitch's 404 stand-in when empty or processing.
pub fn stream_preview_at(url: &str, width: u32) -> String {
    let h = (width * 9 + 8) / 16;
    if url.is_empty() || url.contains("/_404/") || url.contains("404_processing") {
        vod::sized(PREVIEW_404, width, h)
    } else {
        vod::sized(url, width, h)
    }
}

/// Stream preview for a tile, 276x155 (bolli `api/pictures.ts` `preview`).
pub fn stream_preview(url: &str) -> String {
    stream_preview_at(url, PREVIEW_WIDTH)
}

/// Category box art at `width` (3:4), falling back to Twitch's 404 stand-in when empty.
pub fn box_art_at(url: &str, width: u32) -> String {
    let h = (width * 4 + 1) / 3;
    let src = if url.is_empty() { BOX_ART_404 } else { url };
    vod::sized(src, width, h)
}

/// Category box art for a tile, 138x184 (bolli `api/pictures.ts` `boxArt`).
pub fn box_art(url: &str) -> String {
    box_art_at(url, BOX_ART_WIDTH)
}

// ---------------------------------------------------------------------------
// Local favorites list (`api/favorites.ts`)
// ---------------------------------------------------------------------------

/// A channel saved in the local favorites list (and minimal channel identity for feeds/history).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Favorite {
    pub id: String,
    pub login: String,
    #[serde(default, alias = "displayName")]
    pub display_name: String,
    #[serde(default)]
    pub avatar: String,
}

impl Favorite {
    pub fn new(id: impl Into<String>, login: impl Into<String>, display_name: impl Into<String>, avatar: impl Into<String>) -> Self {
        let login = login.into();
        let display_name = display_name.into();
        let display_name = if display_name.is_empty() { login.clone() } else { display_name };
        Self { id: id.into(), login, display_name, avatar: avatar.into() }
    }
}

/// Ordered, locally persisted list of favorite channels (`<dir>/favorites.json`).
/// Pure data structure without global state or listeners.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FavoritesList {
    items: Vec<Favorite>,
}

impl FavoritesList {
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }

    /// Builds a sanitized list from raw entries (drops bad/empty entries, deduplicates by `id`,
    /// caps at [`MAX_FAVORITES`]).
    pub fn from_vec(raw: Vec<Favorite>) -> Self {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for mut f in raw {
            if out.len() >= MAX_FAVORITES {
                break;
            }
            if f.id.is_empty() || f.login.is_empty() || !seen.insert(f.id.clone()) {
                continue;
            }
            if f.display_name.is_empty() {
                f.display_name = f.login.clone();
            }
            out.push(f);
        }
        Self { items: out }
    }

    /// Returns `<dir>/favorites.json`.
    pub fn path(dir: &Path) -> PathBuf {
        dir.join(FILE_NAME)
    }

    /// Loads favorites from `<dir>/favorites.json`. Missing or malformed files yield an empty list;
    /// invalid, duplicate or excess entries inside a valid JSON array are silently discarded.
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
        let mut parsed = Vec::with_capacity(arr.len().min(MAX_FAVORITES));
        for entry in arr {
            let Some(id) = entry.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(login) = entry.get("login").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                continue;
            };
            let display_name = entry
                .get("display_name")
                .or_else(|| entry.get("displayName"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(login);
            let avatar = entry.get("avatar").and_then(Value::as_str).unwrap_or_default();
            parsed.push(Favorite {
                id: id.to_string(),
                login: login.to_string(),
                display_name: display_name.to_string(),
                avatar: avatar.to_string(),
            });
        }
        Self::from_vec(parsed)
    }

    /// Atomically writes the sanitized favorites list to `<dir>/favorites.json` via a `.tmp` file.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let clean = Self::from_vec(self.items.clone());
        atomic_write_json(dir, FILE_NAME, &clean.items)
    }

    pub fn items(&self) -> &[Favorite] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.items.iter().position(|f| f.id == id)
    }

    pub fn contains(&self, id: &str) -> bool {
        self.index_of(id).is_some()
    }

    /// Adds `channel` at the end of the list (bolli `addFavorite`).
    /// Returns `false` if `id`/`login` is empty or the list is already at [`MAX_FAVORITES`].
    /// If the channel is already a favorite, leaves it in place and returns `true`.
    pub fn add(&mut self, channel: Favorite) -> bool {
        if channel.id.is_empty() || channel.login.is_empty() {
            return false;
        }
        if self.contains(&channel.id) {
            return true;
        }
        if self.items.len() >= MAX_FAVORITES {
            return false;
        }
        self.items.push(Favorite::new(channel.id, channel.login, channel.display_name, channel.avatar));
        true
    }

    /// Removes the favorite with `id`. Returns `true` if it was present.
    pub fn remove(&mut self, id: &str) -> bool {
        if let Some(i) = self.index_of(id) {
            self.items.remove(i);
            true
        } else {
            false
        }
    }

    /// Moves a favorite to index `to` (clamped to `len - 1`), shifting intermediate elements
    /// (bolli `moveFavorite`). Returns `true` if its position actually changed.
    pub fn move_to(&mut self, id: &str, to: usize) -> bool {
        let Some(i) = self.index_of(id) else {
            return false;
        };
        let at = to.min(self.items.len().saturating_sub(1));
        if i == at {
            return false;
        }
        let item = self.items.remove(i);
        self.items.insert(at, item);
        true
    }

    /// Moves a favorite before all the others (bolli `favoriteToFront`).
    pub fn move_to_front(&mut self, id: &str) -> bool {
        self.move_to(id, 0)
    }

    /// Updates cached `login`, `display_name` and `avatar` from fresh Twitch channel replies
    /// (bolli `noteFavorites`). Returns `true` if any entry changed.
    pub fn note(&mut self, channels: &[Favorite]) -> bool {
        let mut dirty = false;
        for c in channels {
            if c.login.is_empty() {
                continue;
            }
            if let Some(i) = self.index_of(&c.id) {
                let name = if c.display_name.is_empty() { &c.login } else { &c.display_name };
                let f = &mut self.items[i];
                if f.login != c.login || f.display_name != *name || f.avatar != c.avatar {
                    f.login = c.login.clone();
                    f.display_name = name.to_string();
                    f.avatar = c.avatar.clone();
                    dirty = true;
                }
            }
        }
        dirty
    }
}

// ---------------------------------------------------------------------------
// Favorites feed types, shelves & disk cache (`api/favorites-feed.ts`)
// ---------------------------------------------------------------------------

/// Category metadata carried on streams and last broadcasts (bolli `Game` minimal fields).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameInfo {
    pub id: String,
    pub name: String,
    #[serde(default, alias = "displayName")]
    pub display_name: String,
    #[serde(default, alias = "boxArt")]
    pub box_art: String,
}

/// Live stream tile data from `LIVE_CHANNEL` (bolli `api/types.ts` `Stream`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteStream {
    pub id: String,
    pub channel: Favorite,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<GameInfo>,
    pub viewers: u64,
    pub preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "startedAt")]
    pub started_at: Option<String>,
    #[serde(default)]
    pub mature: bool,
    #[serde(default)]
    pub restricted: bool,
    #[serde(default)]
    pub vertical: bool,
}

impl FavoriteStream {
    /// Converts to the simpler [`LiveStream`] used elsewhere in `ot-core` / `ot-app`.
    pub fn to_live_stream(&self) -> LiveStream {
        LiveStream {
            login: self.channel.login.clone(),
            viewers: self.viewers,
            game: self.game.as_ref().map(|g| g.name.clone()).unwrap_or_default(),
            title: self.title.clone(),
        }
    }
}

/// What Twitch last reported about one favorite channel (bolli `FavoriteState`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteState {
    pub channel: Favorite,
    pub stream: Option<FavoriteStream>,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "lastLive")]
    pub last_live: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "lastGame")]
    pub last_game: Option<GameInfo>,
    #[serde(default, with = "video_serde::vec")]
    pub videos: Vec<Video>,
    /// Cursor for older archive videos of this channel, if `hasNextPage` was true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<String>,
}

/// Channel card shown in "All Favorites", "Recently Watched Channels", or as a ghost in "Live Now"
/// / Watch History (bolli `Item` variant `{ kind: 'channel', ... }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelTile {
    pub channel: Favorite,
    pub live: bool,
    pub last_live: Option<String>,
    pub last_game: Option<GameInfo>,
    /// True when rendered as a greyed placeholder tile while reordering Live Now or for offline
    /// channels without a recording in Watch History.
    pub ghost: bool,
}

/// One tile in a Favorites or Watch History shelf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedItem {
    Stream(FavoriteStream),
    Channel(ChannelTile),
    Video(Video),
}

/// One row of the Favorites or Watch History screen (bolli `Shelf`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedShelf {
    pub id: String,
    pub title: String,
    pub items: Vec<FeedItem>,
    /// True on Watch History rows where hold-OK offers "Remove from History".
    pub forget: bool,
}

/// Cached front batch stored on disk (`<dir>/favorites-feed.json`, bolli `Kept`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedCache {
    pub v: u32,
    pub at: u64,
    pub ids: Vec<String>,
    pub states: Vec<FavoriteState>,
}

impl FeedCache {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join(FEED_CACHE_FILE)
    }

    /// Captures the front [`BATCH`] favorites in list order for disk persistence (bolli `keep()`).
    pub fn build(
        list: &[Favorite],
        answered: &HashSet<String>,
        known: &HashMap<String, FavoriteState>,
        at_ms: u64,
    ) -> Self {
        let mut ids = Vec::new();
        let mut states = Vec::new();
        for f in list.iter().take(BATCH) {
            if answered.contains(&f.id) {
                ids.push(f.id.clone());
            }
            if let Some(st) = known.get(&f.id) {
                states.push(st.clone());
            }
        }
        Self { v: FEED_CACHE_VERSION, at: at_ms, ids, states }
    }

    /// Validates that every entry has the shape drawn by the UI (bolli `fits()` + `shapes.ts`).
    pub fn is_valid(&self) -> bool {
        if self.v != FEED_CACHE_VERSION {
            return false;
        }
        for s in &self.states {
            if !is_valid_channel(&s.channel) {
                return false;
            }
            if let Some(st) = &s.stream {
                if st.id.is_empty() || !is_valid_channel(&st.channel) {
                    return false;
                }
                if let Some(g) = &st.game {
                    if !is_valid_game(g) {
                        return false;
                    }
                }
            }
            if let Some(g) = &s.last_game {
                if !is_valid_game(g) {
                    return false;
                }
            }
            for v in &s.videos {
                if v.id.is_empty() || v.channel_login.is_empty() {
                    return false;
                }
            }
        }
        true
    }

    /// Loads `<dir>/favorites-feed.json`, returning `None` if missing, corrupt or wrong version/shape.
    pub fn load(dir: &Path) -> Option<Self> {
        let raw = fs::read_to_string(Self::path(dir)).ok()?;
        let cache: Self = serde_json::from_str(&raw).ok()?;
        cache.is_valid().then_some(cache)
    }

    /// Atomically saves the front-batch cache to `<dir>/favorites-feed.json`.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        atomic_write_json(dir, FEED_CACHE_FILE, self)
    }

    /// Restores `(at_ms, answered_ids, states_by_id)` filtered to the current front [`BATCH`] of `list`
    /// (bolli `favoriteStates()`).
    pub fn restore(&self, list: &[Favorite]) -> (u64, HashSet<String>, HashMap<String, FavoriteState>) {
        let front: HashSet<&str> = list.iter().take(BATCH).map(|f| f.id.as_str()).collect();
        let mut states = HashMap::new();
        for st in &self.states {
            if front.contains(st.channel.id.as_str()) {
                states.insert(st.channel.id.clone(), st.clone());
            }
        }
        let mut answered = HashSet::new();
        for id in &self.ids {
            if front.contains(id.as_str()) {
                answered.insert(id.clone());
            }
        }
        (self.at, answered, states)
    }
}

fn is_valid_channel(c: &Favorite) -> bool {
    !c.id.is_empty() && !c.login.is_empty()
}

fn is_valid_game(g: &GameInfo) -> bool {
    !g.id.is_empty() && !g.name.is_empty()
}

/// How many past broadcasts to request per channel for `loaded_count` loaded favorites
/// (bolli `favorites-feed.ts` `ask`: `Math.max(1, Math.min(PER_CHANNEL, Math.ceil(LATEST / loaded)))`).
pub fn videos_per_channel(loaded_count: usize) -> u32 {
    if loaded_count == 0 {
        return PER_CHANNEL as u32;
    }
    let ceil = (LATEST_TOTAL + loaded_count - 1) / loaded_count;
    ceil.clamp(1, PER_CHANNEL) as u32
}

/// Age in ms of an answer received at `at_ms` relative to `now_ms` (bolli `answerAge`).
/// Returns `u64::MAX` when `at_ms == 0` (never fetched) or `now_ms < at_ms` (clock moved backwards).
pub fn answer_age_ms(now_ms: u64, at_ms: u64) -> u64 {
    if at_ms == 0 || now_ms < at_ms {
        u64::MAX
    } else {
        now_ms - at_ms
    }
}

/// True when the cached answer should be refreshed (`answer_age_ms >= STALE_MS`).
pub fn is_stale(now_ms: u64, at_ms: u64) -> bool {
    answer_age_ms(now_ms, at_ms) >= STALE_MS
}

/// Whether every favorite in the loaded prefix (`..reach.min(list.len())`) has been asked about
/// (bolli `favoritesAnswered`).
pub fn favorites_answered(list: &[Favorite], answered: &HashSet<String>, reach: usize) -> bool {
    list.iter().take(reach).all(|f| answered.contains(&f.id))
}

/// Builds a favorite's channel tile for "All Favorites" (bolli `favoriteItem`).
pub fn favorite_item(fav: &Favorite, state: Option<&FavoriteState>) -> ChannelTile {
    let Some(st) = state else {
        return ChannelTile {
            channel: fav.clone(),
            live: false,
            last_live: None,
            last_game: None,
            ghost: false,
        };
    };
    let live = st.stream.is_some();
    let last_game = st.stream.as_ref().and_then(|s| s.game.clone()).or_else(|| st.last_game.clone());
    let last_live = if live { None } else { st.last_live.clone() };
    ChannelTile {
        channel: st.channel.clone(),
        live,
        last_live,
        last_game,
        ghost: false,
    }
}

/// Builds the Favorites tab rows (`Live Now` and `All Favorites`) in the list's order, omitting
/// empty rows (bolli `favoriteShelves`).
pub fn favorite_shelves(list: &[Favorite], known: &HashMap<String, FavoriteState>) -> Vec<FeedShelf> {
    let mut live = Vec::new();
    let mut all = Vec::new();
    for fav in list {
        let st = known.get(&fav.id);
        if let Some(stream) = st.and_then(|s| s.stream.as_ref()) {
            live.push(FeedItem::Stream(stream.clone()));
        }
        all.push(FeedItem::Channel(favorite_item(fav, st)));
    }
    let mut shelves = Vec::new();
    if !live.is_empty() {
        shelves.push(FeedShelf { id: "favorites-live".into(), title: "Live Now".into(), items: live, forget: false });
    }
    if !all.is_empty() {
        shelves.push(FeedShelf { id: "favorites-all".into(), title: "All Favorites".into(), items: all, forget: false });
    }
    shelves
}

/// "Live Now" tiles while reordering a favorite: live channels as stream tiles, offline/unloaded
/// channels as ghost channel tiles, preserving the list's exact order (bolli `liveWithGhosts`).
pub fn live_with_ghosts(list: &[Favorite], known: &HashMap<String, FavoriteState>) -> Vec<FeedItem> {
    list.iter()
        .map(|fav| {
            let st = known.get(&fav.id);
            if let Some(stream) = st.and_then(|s| s.stream.as_ref()) {
                FeedItem::Stream(stream.clone())
            } else {
                let mut tile = favorite_item(fav, st);
                tile.ghost = true;
                FeedItem::Channel(tile)
            }
        })
        .collect()
}

/// Merges past broadcasts from multiple channels into one newest-first deduplicated list, capped
/// at `max` (bolli `latestVideos`). Ties on timestamp break by larger `id` first.
pub fn latest_videos<'a>(video_lists: impl IntoIterator<Item = &'a [Video]>, max: usize) -> Vec<Video> {
    let mut all = Vec::new();
    let mut seen = HashSet::new();
    for vids in video_lists {
        for v in vids {
            if seen.insert(v.id.as_str()) {
                all.push(v.clone());
            }
        }
    }
    all.sort_by(|a, b| {
        let ta = parse_iso_ms(&a.published_at);
        let tb = parse_iso_ms(&b.published_at);
        tb.cmp(&ta).then_with(|| b.id.cmp(&a.id))
    });
    if all.len() > max {
        all.truncate(max);
    }
    all
}

// ---------------------------------------------------------------------------
// GQL parsing & fetching (`api/favorites-feed.ts`)
// ---------------------------------------------------------------------------

fn parse_gate(item: &Value) -> (bool, bool) {
    let p = &item["contentClassificationLabelPolicyProperties"];
    if p.is_null() {
        return (false, false);
    }
    let gate = p["contentGateProperties"]["contentGate"].as_str().unwrap_or_default();
    let sign = p["signPostProperties"]["signPost"].as_str().unwrap_or_default();
    if !gate.is_empty() && gate != "CONTENT_GATE_NOT_REQUIRED" {
        (true, true)
    } else if sign == "SIGN_POST_TYPE_MATURE" {
        (true, false)
    } else {
        (false, false)
    }
}

fn to_channel(u: &Value) -> Option<Favorite> {
    let id = u["id"].as_str().filter(|s| !s.is_empty())?;
    let login = u["login"].as_str().filter(|s| !s.is_empty())?;
    let display_name = u["displayName"].as_str().filter(|s| !s.is_empty()).unwrap_or(login);
    let avatar = u["profileImageURL"].as_str().unwrap_or_default();
    Some(Favorite {
        id: id.to_string(),
        login: login.to_string(),
        display_name: display_name.to_string(),
        avatar: avatar.to_string(),
    })
}

fn to_game(g: &Value) -> Option<GameInfo> {
    let id = g["id"].as_str().filter(|s| !s.is_empty())?;
    let name = g["name"].as_str().filter(|s| !s.is_empty())?;
    let display_name = g["displayName"].as_str().filter(|s| !s.is_empty()).unwrap_or(name);
    let box_art = box_art(g["boxArtURL"].as_str().unwrap_or_default());
    Some(GameInfo {
        id: id.to_string(),
        name: name.to_string(),
        display_name: display_name.to_string(),
        box_art,
    })
}

fn to_stream(s: &Value, channel: &Favorite) -> Option<FavoriteStream> {
    if s.is_null() {
        return None;
    }
    let id = s["id"].as_str().filter(|v| !v.is_empty())?;
    let (mature, restricted) = parse_gate(s);
    let width = s["width"].as_u64().unwrap_or(0);
    let height = s["height"].as_u64().unwrap_or(0);
    let vertical = height > width && s["isDualFormat"].as_bool() == Some(false);
    Some(FavoriteStream {
        id: id.to_string(),
        channel: channel.clone(),
        title: s["title"].as_str().unwrap_or_default().to_string(),
        game: to_game(&s["game"]),
        viewers: s["viewersCount"].as_u64().unwrap_or(0),
        preview: stream_preview(s["previewImageURL"].as_str().unwrap_or_default()),
        started_at: s["createdAt"].as_str().filter(|v| !v.is_empty()).map(str::to_string),
        mature,
        restricted,
        vertical,
    })
}

fn last_cursor(connection: &Value) -> Option<String> {
    if connection["pageInfo"]["hasNextPage"].as_bool() != Some(true) {
        return None;
    }
    let edges = connection["edges"].as_array()?;
    let last = edges.last()?;
    last["cursor"].as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

fn parse_videos_connection(connection: &Value, channel: &Favorite) -> (Vec<Video>, Option<String>) {
    let owner = (channel.login.as_str(), channel.display_name.as_str());
    let videos: Vec<Video> = connection["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| vod::to_video(&e["node"], Some(owner)))
        .collect();
    let more = last_cursor(connection);
    (videos, more)
}

/// Parses `data.users` returned by `Favorites` or `HistoryLive` GQL queries (bolli `toFavoriteStates`).
pub fn parse_favorite_states(data: &Value) -> Vec<FavoriteState> {
    let mut out = Vec::new();
    for u in data["users"].as_array().into_iter().flatten() {
        let Some(channel) = to_channel(u) else {
            continue;
        };
        let stream = to_stream(&u["stream"], &channel);
        let last_live = u["lastBroadcast"]["startedAt"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let last_game = to_game(&u["lastBroadcast"]["game"]);
        let (videos, more) = parse_videos_connection(&u["videos"], &channel);
        out.push(FavoriteState { channel, stream, last_live, last_game, videos, more });
    }
    out
}

/// Queries one batch of up to [`BATCH`] favorite channel ids (bolli `favorites-feed.ts` `QUERY`).
pub fn fetch_batch(tw: &Twitch, ids: &[String], per_channel: u32) -> anyhow::Result<Vec<FavoriteState>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let me = tw.auth.is_some();
    let q = format!(
        "query Favorites($ids: [ID!], $videos: Int!, $me: Boolean!) {{ users(ids: $ids) {{ {} videos(first: $videos, type: ARCHIVE, sort: TIME) {{ {} }} }} }}",
        state_fields(),
        videos_page_fields()
    );
    let d = tw.gql(&q, json!({ "ids": ids, "videos": per_channel, "me": me }), !me)?;
    Ok(parse_favorite_states(&d))
}

/// Queries all favorites in `list` in batches of [`BATCH`] channels, returning a map by channel id.
pub fn fetch_feed(tw: &Twitch, list: &[Favorite]) -> anyhow::Result<HashMap<String, FavoriteState>> {
    let mut out = HashMap::new();
    let per = videos_per_channel(list.len());
    for chunk in list.chunks(BATCH) {
        let ids: Vec<String> = chunk.iter().map(|f| f.id.clone()).collect();
        for st in fetch_batch(tw, &ids, per)? {
            out.insert(st.channel.id.clone(), st);
        }
    }
    Ok(out)
}

/// Resolves Twitch channel logins into [`Favorite`] records via `users(logins:)` (in chunks of 100),
/// preserving the requested login order and skipping unknown channels.
pub fn resolve_logins(tw: &Twitch, logins: &[String]) -> anyhow::Result<Vec<Favorite>> {
    let mut by_login: HashMap<String, Favorite> = HashMap::new();
    for chunk in logins.chunks(BATCH) {
        let q = format!("query($logins: [String!]) {{ users(logins: $logins) {{ {USER_FIELDS} }} }}");
        let d = tw.gql(&q, json!({ "logins": chunk }), true)?;
        for u in d["users"].as_array().into_iter().flatten() {
            if let Some(fav) = to_channel(u) {
                by_login.insert(fav.login.to_lowercase(), fav);
            }
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for login in logins {
        let key = login.trim().to_lowercase();
        if let Some(fav) = by_login.get(&key) {
            if seen.insert(fav.id.clone()) {
                out.push(fav.clone());
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Paginated "Latest Broadcasts" merge (`api/favorites-latest.ts`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct LatestSource {
    channel: Favorite,
    videos: Vec<Video>,
    next: Option<String>,
    pages: usize,
    wave: usize,
}

/// Current certified "Latest Broadcasts" slice and whether older ones remain (bolli `Latest`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestPage {
    pub videos: Vec<Video>,
    pub more: bool,
}

/// Pure, testable pagination state for "Latest Broadcasts" across all favorites
/// (ported from bolli `api/favorites-latest.ts`).
#[derive(Debug, Clone, Default)]
pub struct LatestFeed {
    sources: HashMap<String, LatestSource>,
    joining: usize,
}

impl LatestFeed {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resets every channel (e.g. when the signed-in account changes).
    pub fn reset(&mut self) {
        self.sources.clear();
        self.joining = 0;
    }

    /// Seeds or updates the per-channel sources from the favorites list and latest feed states
    /// (bolli `seedLatest`). Channels already paged beyond the initial answer retain their older
    /// pages with newly arrived videos prepended when they overlap.
    pub fn seed(&mut self, list: &[Favorite], known: &HashMap<String, FavoriteState>) {
        let mut now = HashMap::new();
        for fav in list {
            let Some(state) = known.get(&fav.id) else {
                continue;
            };
            let mut source = self.sources.remove(&fav.id).unwrap_or_else(|| LatestSource {
                channel: state.channel.clone(),
                videos: Vec::new(),
                next: None,
                pages: 0,
                wave: self.joining,
            });
            source.channel = state.channel.clone();
            if source.pages > 0 {
                let held: HashSet<&str> = source.videos.iter().map(|v| v.id.as_str()).collect();
                let fresh: Vec<Video> = state.videos.iter().filter(|v| !held.contains(v.id.as_str())).cloned().collect();
                if fresh.len() < state.videos.len() {
                    let mut merged = fresh;
                    merged.extend(source.videos);
                    source.videos = merged;
                } else {
                    source.videos = state.videos.clone();
                    source.next = state.more.clone();
                    source.pages = 0;
                }
            } else {
                source.videos = state.videos.clone();
                source.next = state.more.clone();
                source.pages = 0;
            }
            now.insert(fav.id.clone(), source);
        }
        self.sources = now;
    }

    /// Advances the wave so newly added/loaded favorites follow earlier waves instead of inserting
    /// ahead of already-scrolled broadcasts (bolli `latestJoin`).
    pub fn join_wave(&mut self) {
        for s in self.sources.values() {
            self.joining = self.joining.max(s.wave + 1);
        }
    }

    /// True if any tracked channel still has a next-page cursor (bolli `latestHasMore`).
    pub fn has_more(&self) -> bool {
        self.sources.values().any(|s| s.next.is_some())
    }

    /// Returns the channels in the earliest incomplete wave that block the horizon, ordered by
    /// newest oldest-held broadcast first (bolli `waiting()`).
    pub fn next_due(&self, max_channels: usize) -> Vec<(Favorite, String)> {
        let mut w = self.waiting();
        w.truncate(max_channels);
        w.into_iter()
            .filter_map(|s| s.next.clone().map(|cur| (s.channel.clone(), cur)))
            .collect()
    }

    /// Computes the certain, newest-first broadcast list wave by wave (bolli `latest()`).
    /// Within the first wave that still has unrequested pages, broadcasts older than the horizon
    /// (the newest oldest-held broadcast among that wave's waiting channels) are withheld until
    /// those blocking channels are paged further.
    pub fn latest(&self) -> LatestPage {
        let mut waves: HashMap<usize, Vec<&LatestSource>> = HashMap::new();
        for s in self.sources.values() {
            waves.entry(s.wave).or_default().push(s);
        }
        let mut wave_ids: Vec<usize> = waves.keys().copied().collect();
        wave_ids.sort_unstable();

        let first_waiting = self.waiting().into_iter().next();
        let mut out = Vec::new();
        for w in wave_ids {
            let group = &waves[&w];
            let sorted = latest_videos(group.iter().map(|s| s.videos.as_slice()), usize::MAX);
            if let Some(blocker) = first_waiting {
                if blocker.wave == w {
                    let horizon = oldest_ms(blocker);
                    let take_n = sorted.iter().take_while(|v| parse_iso_ms(&v.published_at) >= horizon).count();
                    out.extend(sorted.into_iter().take(take_n));
                    return LatestPage { videos: out, more: true };
                }
            }
            out.extend(sorted);
        }
        LatestPage { videos: out, more: false }
    }

    /// Applies one fetched page for `channel_id` if its cursor still matches `expected_cursor`
    /// (bolli `take()`). A page yielding zero new broadcasts terminates pagination for that channel.
    pub fn apply_page(
        &mut self,
        channel_id: &str,
        expected_cursor: &str,
        fresh_videos: Vec<Video>,
        next_cursor: Option<String>,
    ) {
        let Some(source) = self.sources.get_mut(channel_id) else {
            return;
        };
        if source.next.as_deref() != Some(expected_cursor) {
            return;
        }
        let held: HashSet<String> = source.videos.iter().map(|v| v.id.clone()).collect();
        let fresh: Vec<Video> = fresh_videos.into_iter().filter(|v| !held.contains(&v.id)).collect();
        let got_any = !fresh.is_empty();
        source.videos.extend(fresh);
        source.next = if got_any { next_cursor } else { None };
        source.pages += 1;
    }

    fn waiting(&self) -> Vec<&LatestSource> {
        let Some(min_wave) = self.sources.values().filter(|s| s.next.is_some()).map(|s| s.wave).min() else {
            return Vec::new();
        };
        let mut out: Vec<&LatestSource> = self
            .sources
            .values()
            .filter(|s| s.next.is_some() && s.wave == min_wave)
            .collect();
        out.sort_by(|a, b| oldest_ms(b).cmp(&oldest_ms(a)).then_with(|| a.channel.id.cmp(&b.channel.id)));
        out
    }
}

fn oldest_ms(s: &LatestSource) -> u64 {
    s.videos.last().map(|v| parse_iso_ms(&v.published_at)).unwrap_or(u64::MAX)
}

/// Parses the aliased `c0`, `c1`, ... response of `FavoriteVideos` (bolli `favorites-latest.ts`).
pub fn parse_latest_pages(data: &Value, channels: &[Favorite]) -> Vec<(String, Vec<Video>, Option<String>)> {
    let mut out = Vec::with_capacity(channels.len());
    for (i, ch) in channels.iter().enumerate() {
        let key = format!("c{i}");
        let (vids, next) = parse_videos_connection(&data[&key]["videos"], ch);
        out.push((ch.id.clone(), vids, next));
    }
    out
}

/// Fetches the next page of archive broadcasts for up to [`LATEST_CHANNELS`] channels in one GQL call.
pub fn fetch_latest_pages(tw: &Twitch, due: &[(Favorite, String)]) -> anyhow::Result<Vec<(String, Vec<Video>, Option<String>)>> {
    if due.is_empty() {
        return Ok(Vec::new());
    }
    let me = tw.auth.is_some();
    let vpage = videos_page_fields();
    let mut declared = String::from("$first: Int!, $me: Boolean!");
    let mut fields = String::new();
    let mut vars = serde_json::Map::new();
    vars.insert("first".into(), json!(LATEST_PAGE));
    vars.insert("me".into(), json!(me));
    for (i, (ch, cursor)) in due.iter().enumerate() {
        declared.push_str(&format!(", $id{i}: ID!, $after{i}: Cursor"));
        fields.push_str(&format!(
            " c{i}: user(id: $id{i}) {{ id videos(first: $first, after: $after{i}, type: ARCHIVE, sort: TIME) {{ {vpage} }} }}"
        ));
        vars.insert(format!("id{i}"), json!(ch.id));
        vars.insert(format!("after{i}"), json!(cursor));
    }
    let query = format!("query FavoriteVideos({declared}) {{{fields} }}");
    let data = tw.gql(&query, Value::Object(vars), !me)?;
    let channels: Vec<Favorite> = due.iter().map(|(c, _)| c.clone()).collect();
    Ok(parse_latest_pages(&data, &channels))
}

/// Pages blocking channels until `feed.latest()` grows by at least [`LATEST_MORE`] broadcasts or
/// all channels are exhausted (bolli `moreLatest`).
pub fn fetch_more_latest(tw: &Twitch, feed: &mut LatestFeed) -> anyhow::Result<LatestPage> {
    const MAX_LATEST_ITERS: usize = 20;
    let target = feed.latest().videos.len() + LATEST_MORE;
    for _ in 0..MAX_LATEST_ITERS {
        if feed.latest().videos.len() >= target {
            break;
        }
        let due = feed.next_due(LATEST_CHANNELS);
        if due.is_empty() {
            break;
        }
        let replies = fetch_latest_pages(tw, &due)?;
        for ((ch, cur), (id, vids, next)) in due.iter().zip(replies.into_iter()) {
            debug_assert_eq!(ch.id, id);
            feed.apply_page(&id, cur, vids, next);
        }
    }
    Ok(feed.latest())
}

// ---------------------------------------------------------------------------
// Saving
// ---------------------------------------------------------------------------

/// Writes `value` as JSON to `<dir>/<file_name>` through a `.tmp` file and a rename, so a power cut mid-write
/// leaves the previous file, never a truncated one.
pub fn atomic_write_json<T: Serialize>(dir: &Path, file_name: &str, value: &T) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let json = serde_json::to_string_pretty(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let dest = dir.join(file_name);
    let tmp = dir.join(format!("{file_name}.tmp"));
    // A .tmp left by a crash may belong to an older install's user (webOS gives each install its own uid): remove
    // it first, as the folder allows, since writing over it would fail.
    let _ = fs::remove_file(&tmp);
    fs::write(&tmp, json)?;
    match fs::rename(&tmp, &dest) {
        Ok(()) => Ok(()),
        Err(_) => {
            // On Windows, `rename` fails if destination exists; remove and retry cleanly.
            let _ = fs::remove_file(&dest);
            fs::rename(&tmp, &dest)
        }
    }
}

/// Twitch's relative dates (bolli `views/tiles.ts` `ago`): 4 hours ago, Yesterday, Last month, Just now; empty when
/// Relative time string for a channel's last stream (e.g. "4 hours ago", "Yesterday", "Just now"),
/// translated for `lang`. Returns empty string when the date does not parse.
pub fn ago_for(lang: crate::i18n::Lang, iso: &str, now_ms: u64) -> String {
    use crate::i18n::{tr_for, trn_for};
    let then = parse_iso_ms(iso);
    if then == 0 {
        return String::new();
    }
    let secs = now_ms.saturating_sub(then) / 1000;
    let years = secs / 31_536_000;
    if years == 1 {
        return tr_for(lang, "Last year").into();
    } else if years > 1 {
        let s = years.to_string();
        return trn_for(lang, "{0} year ago", "{0} years ago", years, &[&s]);
    }
    let months = secs / 2_592_000;
    if months == 1 {
        return tr_for(lang, "Last month").into();
    } else if months > 1 {
        let s = months.to_string();
        return trn_for(lang, "{0} month ago", "{0} months ago", months, &[&s]);
    }
    let weeks = secs / 604_800;
    if weeks == 1 {
        return tr_for(lang, "Last week").into();
    } else if weeks > 1 {
        let s = weeks.to_string();
        return trn_for(lang, "{0} week ago", "{0} weeks ago", weeks, &[&s]);
    }
    let days = secs / 86_400;
    if days == 1 {
        return tr_for(lang, "Yesterday").into();
    } else if days > 1 {
        let s = days.to_string();
        return trn_for(lang, "{0} day ago", "{0} days ago", days, &[&s]);
    }
    let hours = secs / 3600;
    if hours >= 1 {
        let s = hours.to_string();
        return trn_for(lang, "{0} hour ago", "{0} hours ago", hours, &[&s]);
    }
    let minutes = secs / 60;
    if minutes >= 1 {
        let s = minutes.to_string();
        return trn_for(lang, "{0} minute ago", "{0} minutes ago", minutes, &[&s]);
    }
    tr_for(lang, "Just now").into()
}

/// Relative time string for the active UI language.
pub fn ago(iso: &str, now_ms: u64) -> String {
    ago_for(crate::i18n::get(), iso, now_ms)
}

/// Parses an ISO-8601 / RFC-3339 timestamp (`YYYY-MM-DDTHH:MM:SS(.sss)?(Z|±HH:MM)`) into
/// milliseconds since Unix epoch (returns `0` on invalid input, matching `Date.parse(s) || 0`).
pub fn parse_iso_ms(s: &str) -> u64 {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') || b[13] != b':' || b[16] != b':' {
        return 0;
    }
    let (Some(y), Some(m), Some(d), Some(hh), Some(mm), Some(ss)) = (
        parse_digits(&b[0..4]),
        parse_digits(&b[5..7]),
        parse_digits(&b[8..10]),
        parse_digits(&b[11..13]),
        parse_digits(&b[14..16]),
        parse_digits(&b[17..19]),
    ) else {
        return 0;
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return 0;
    }
    let mut idx = 19;
    let mut frac_ms: i64 = 0;
    if idx < b.len() && b[idx] == b'.' {
        idx += 1;
        let start = idx;
        while idx < b.len() && b[idx].is_ascii_digit() {
            idx += 1;
        }
        let digits = &b[start..idx];
        let mut scale = 100i64;
        for &ch in digits.iter().take(3) {
            frac_ms += ((ch - b'0') as i64) * scale;
            scale /= 10;
        }
    }
    let mut tz_offset_secs: i64 = 0;
    if idx < b.len() {
        match b[idx] {
            b'Z' | b'z' => {}
            b'+' | b'-' if idx + 6 <= b.len() && b[idx + 3] == b':' => {
                let sign = if b[idx] == b'+' { 1 } else { -1 };
                let (Some(oh), Some(om)) = (parse_digits(&b[idx + 1..idx + 3]), parse_digits(&b[idx + 4..idx + 6])) else {
                    return 0;
                };
                tz_offset_secs = sign * ((oh as i64) * 3600 + (om as i64) * 60);
            }
            _ => return 0,
        }
    }
    let days = days_from_civil(y as i64, m as i64, d as i64);
    let secs = days * 86_400 + (hh as i64) * 3600 + (mm as i64) * 60 + (ss as i64) - tz_offset_secs;
    let ms = secs * 1000 + frac_ms;
    if ms < 0 { 0 } else { ms as u64 }
}

fn parse_digits(slice: &[u8]) -> Option<u32> {
    let mut n = 0u32;
    for &c in slice {
        if !c.is_ascii_digit() {
            return None;
        }
        n = n * 10 + (c - b'0') as u32;
    }
    Some(n)
}

/// Howard Hinnant's civil-to-days algorithm (days since 1970-01-01).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("ot_favorites_test_{}_{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        p
    }

    fn fav(id: &str, login: &str) -> Favorite {
        Favorite::new(id, login, login, format!("https://cdn/{login}.png"))
    }

    fn video(id: &str, login: &str, at: &str) -> Video {
        Video {
            id: id.into(),
            title: format!("VOD {id}"),
            channel_login: login.into(),
            channel_name: login.into(),
            game: "Just Chatting".into(),
            preview: "https://cdn/p-320x180.jpg".into(),
            length_seconds: 3600,
            views: 100,
            published_at: at.into(),
            kind: VideoKind::Archive,
            position: None,
            mature: false,
            restricted: false,
        }
    }

    #[test]
    fn list_add_remove_move_and_cap() {
        let mut list = FavoritesList::new();
        assert!(!list.add(Favorite::new("", "a", "a", "")));
        assert!(!list.add(Favorite::new("1", "", "a", "")));
        assert!(list.add(fav("1", "alpha")));
        assert!(list.add(fav("2", "beta")));
        assert!(list.add(fav("3", "gamma")));
        // Adding an existing favorite keeps its position and returns true.
        assert!(list.add(fav("1", "alpha")));
        assert_eq!(list.items().iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), vec!["1", "2", "3"]);

        // Move to front and arbitrary index.
        assert!(list.move_to_front("3"));
        assert_eq!(list.items().iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), vec!["3", "1", "2"]);
        assert!(!list.move_to_front("3"));
        assert!(list.move_to("3", 99)); // clamped to end
        assert_eq!(list.items().iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), vec!["1", "2", "3"]);
        assert!(list.move_to("1", 1));
        assert_eq!(list.items().iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), vec!["2", "1", "3"]);

        // Remove.
        assert!(list.remove("1"));
        assert!(!list.remove("1"));
        assert_eq!(list.items().iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), vec!["2", "3"]);

        // Note updates changed metadata only.
        assert!(!list.note(&[fav("2", "beta")]));
        assert!(list.note(&[Favorite::new("2", "beta2", "Beta Two", "https://cdn/new.png")]));
        assert_eq!(list.items()[0].login, "beta2");
        assert_eq!(list.items()[0].display_name, "Beta Two");

        // Cap at MAX_FAVORITES.
        let mut full = FavoritesList::new();
        for i in 0..MAX_FAVORITES {
            assert!(full.add(fav(&i.to_string(), &format!("u{i}"))));
        }
        assert_eq!(full.len(), MAX_FAVORITES);
        assert!(!full.add(fav("overflow", "overflow")));
        assert!(full.add(fav("0", "u0"))); // already present -> true
    }

    #[test]
    fn list_save_load_and_sanitize() {
        let dir = temp_dir("persist");
        assert!(FavoritesList::load(&dir).is_empty());

        fs::create_dir_all(&dir).unwrap();
        // Corrupt JSON -> empty.
        fs::write(FavoritesList::path(&dir), "{broken").unwrap();
        assert!(FavoritesList::load(&dir).is_empty());

        // Mix of valid, camelCase, missing display_name, duplicates, bad shapes.
        fs::write(
            FavoritesList::path(&dir),
            r#"[
                {"id": "10", "login": "one", "displayName": "One", "avatar": "https://a/1.png"},
                {"id": "10", "login": "dup", "display_name": "Dup"},
                {"id": "", "login": "no_id"},
                {"id": "20", "login": ""},
                42,
                null,
                {"id": "30", "login": "three"}
            ]"#,
        )
        .unwrap();
        let loaded = FavoritesList::load(&dir);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded.items()[0], Favorite::new("10", "one", "One", "https://a/1.png"));
        assert_eq!(loaded.items()[1], Favorite::new("30", "three", "three", ""));

        // Atomic save & reload roundtrip.
        loaded.save(&dir).unwrap();
        assert_eq!(FavoritesList::load(&dir), loaded);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_real_favorites_feed_fixture_and_shelves() {
        let raw: Value = serde_json::from_str(include_str!("../tests/fixtures/favorites_feed_real.json")).unwrap();
        let states = parse_favorite_states(&raw["data"]);
        assert_eq!(states.len(), 3);

        let list: Vec<Favorite> = states.iter().map(|s| s.channel.clone()).collect();
        let map: HashMap<String, FavoriteState> = states.into_iter().map(|s| (s.channel.id.clone(), s)).collect();

        let live_count = map.values().filter(|s| s.stream.is_some()).count();
        assert!(live_count >= 1, "expected at least one live channel in fixture");

        for st in map.values() {
            assert!(!st.channel.id.is_empty());
            assert!(!st.channel.login.is_empty());
            if let Some(stream) = &st.stream {
                assert!(!stream.id.is_empty());
                assert!(stream.preview.contains("276x155"), "preview was {}", stream.preview);
                assert_eq!(stream.to_live_stream().login, st.channel.login);
            } else {
                assert!(st.last_live.is_some());
            }
            for v in &st.videos {
                assert!(!v.id.is_empty());
                assert!(v.preview.contains("320x180") || v.preview.is_empty());
            }
        }

        // Shelves: Live Now + All Favorites.
        let shelves = favorite_shelves(&list, &map);
        assert_eq!(shelves.len(), 2);
        assert_eq!(shelves[0].id, "favorites-live");
        assert_eq!(shelves[0].title, "Live Now");
        assert_eq!(shelves[0].items.len(), live_count);
        assert_eq!(shelves[1].id, "favorites-all");
        assert_eq!(shelves[1].title, "All Favorites");
        assert_eq!(shelves[1].items.len(), list.len());

        // Live with ghosts preserves full list length.
        let ghosts = live_with_ghosts(&list, &map);
        assert_eq!(ghosts.len(), list.len());
        let ghost_count = ghosts
            .iter()
            .filter(|i| matches!(i, FeedItem::Channel(c) if c.ghost))
            .count();
        assert_eq!(ghost_count, list.len() - live_count);

        // Disk cache roundtrip of front batch.
        let dir = temp_dir("cache");
        let answered: HashSet<String> = list.iter().map(|f| f.id.clone()).collect();
        let cache = FeedCache::build(&list, &answered, &map, 1_700_000_000_000);
        assert!(cache.is_valid());
        cache.save(&dir).unwrap();
        let loaded_cache = FeedCache::load(&dir).expect("cache should load");
        assert_eq!(loaded_cache, cache);
        let (at, ans, restored) = loaded_cache.restore(&list);
        assert_eq!(at, 1_700_000_000_000);
        assert_eq!(ans.len(), list.len());
        assert_eq!(restored.len(), map.len());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn staleness_batch_sizing_and_latest_pagination_horizon() {
        assert_eq!(videos_per_channel(1), 10);
        assert_eq!(videos_per_channel(3), 9);
        assert_eq!(videos_per_channel(100), 1);
        assert_eq!(answer_age_ms(1000, 0), u64::MAX);
        assert_eq!(answer_age_ms(1000, 2000), u64::MAX);
        assert!(!is_stale(59_999, 1));
        assert!(is_stale(60_001, 1));

        // LatestFeed horizon: channel A has videos at T=100, T=80 (more="curA");
        // channel B has videos at T=90, T=50 (no more).
        // Horizon is A's oldest held (T=80), so T=50 from B must be withheld until A pages past it.
        let a = fav("1", "a");
        let b = fav("2", "b");
        let mut map = HashMap::new();
        map.insert(
            "1".into(),
            FavoriteState {
                channel: a.clone(),
                stream: None,
                last_live: None,
                last_game: None,
                videos: vec![
                    video("a1", "a", "2026-11-27T10:00:00Z"),
                    video("a2", "a", "2026-11-26T10:00:00Z"),
                ],
                more: Some("curA".into()),
            },
        );
        map.insert(
            "2".into(),
            FavoriteState {
                channel: b.clone(),
                stream: None,
                last_live: None,
                last_game: None,
                videos: vec![
                    video("b1", "b", "2026-11-26T20:00:00Z"),
                    video("b2", "b", "2026-11-20T10:00:00Z"),
                ],
                more: None,
            },
        );
        let list = vec![a.clone(), b.clone()];
        let mut feed = LatestFeed::new();
        feed.seed(&list, &map);
        assert!(feed.has_more());

        let page1 = feed.latest();
        assert!(page1.more);
        assert_eq!(page1.videos.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(), vec!["a1", "b1", "a2"]);

        let due = feed.next_due(LATEST_CHANNELS);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].0.id, "1");
        assert_eq!(due[0].1, "curA");

        // Stale cursor is ignored.
        feed.apply_page("1", "wrong", vec![video("a3", "a", "2026-11-19T10:00:00Z")], None);
        assert_eq!(feed.latest().videos.len(), 3);

        // Matching cursor reveals b2 and a3, finishing pagination.
        feed.apply_page("1", "curA", vec![video("a3", "a", "2026-11-19T10:00:00Z")], None);
        assert!(!feed.has_more());
        let page2 = feed.latest();
        assert!(!page2.more);
        assert_eq!(page2.videos.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(), vec!["a1", "b1", "a2", "b2", "a3"]);

        // Wave joining: a new channel added after join_wave comes after earlier wave's videos.
        feed.join_wave();
        let c = fav("3", "c");
        map.insert(
            "3".into(),
            FavoriteState {
                channel: c.clone(),
                stream: None,
                last_live: None,
                last_game: None,
                videos: vec![video("c1", "c", "2026-11-28T10:00:00Z")],
                more: None,
            },
        );
        feed.seed(&[a, b, c], &map);
        let page3 = feed.latest();
        assert_eq!(
            page3.videos.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(),
            vec!["a1", "b1", "a2", "b2", "a3", "c1"]
        );
    }

    #[test]
    fn ago_as_twitch_says_it() {
        let now = parse_iso_ms("2026-11-28T12:00:00Z");
        assert_eq!(ago("2026-11-28T08:00:00Z", now), "4 hours ago");
        assert_eq!(ago("2026-11-28T11:00:00Z", now), "1 hour ago");
        assert_eq!(ago("2026-11-27T10:00:00Z", now), "Yesterday");
        assert_eq!(ago("2026-10-20T10:00:00Z", now), "Last month");
        assert_eq!(ago("2026-11-28T11:59:30Z", now), "Just now");
        assert_eq!(ago("nope", now), "");

        assert_eq!(ago_for(crate::i18n::Lang::EsEs, "2026-11-28T08:00:00Z", now), "hace 4 horas");
        assert_eq!(ago_for(crate::i18n::Lang::Ru, "2026-11-28T08:00:00Z", now), "4 часа назад");
        assert_eq!(ago_for(crate::i18n::Lang::Ru, "2026-11-28T07:00:00Z", now), "5 часов назад");
        assert_eq!(ago_for(crate::i18n::Lang::Fr, "2026-11-28T11:00:00Z", now), "il y a 1 heure");
    }

    #[test]
    fn parse_iso_ms_handles_z_millis_and_offsets() {
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00Z"), 0);
        assert_eq!(parse_iso_ms("1970-01-01T00:00:01.250Z"), 1250);
        assert_eq!(parse_iso_ms("2026-11-27T12:00:00+02:00"), parse_iso_ms("2026-11-27T10:00:00Z"));
        assert!(parse_iso_ms("2026-11-27T10:00:00Z") > parse_iso_ms("2026-11-26T23:59:59Z"));
        assert_eq!(parse_iso_ms("not-a-date"), 0);
    }
}
