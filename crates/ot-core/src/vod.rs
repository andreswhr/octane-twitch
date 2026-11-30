//! Channel videos, shelves, single video metadata and popular clips, ported from bolli-twitch:
//! `src/twitch/api/channel.ts`, `api/video.ts`, `api/clip.ts`, `api/parse.ts` and `api/pictures.ts`.
//!
//! Twitch's TV app builds a channel page's rows from `user.videoShelves` (in Twitch's order and
//! wording: e.g. "Recent broadcasts", "Recent highlights and uploads", "Featured Clips", "All
//! videos") plus `user.videos(first: 1, sort: TIME)` for the offline "Watch Latest Video" button.
//! Direct `user.videos(type: ...)` and `user.clips(criteria: ...)` queries are also provided.

use crate::twitch::Twitch;
use anyhow::{ensure, Context};
use serde_json::{json, Value};

/// Past broadcast and clip tile preview width (16:9 -> 320x180), as Twitch's TV app asks (`api/pictures.ts`).
pub const VIDEO_PREVIEW_WIDTH: u32 = 320;

const GAME_FIELDS: &str = "id name displayName boxArtURL";
pub(crate) const GATE_FIELDS: &str = "contentClassificationLabelPolicyProperties { contentGateProperties { contentGate } signPostProperties { signPost } }";
pub(crate) const VIDEO_PICTURE: &str = "id title previewThumbnailURL lengthSeconds viewCount createdAt broadcastType game { id name displayName boxArtURL }";
pub(crate) const HISTORY_FIELDS: &str = "self @include(if: $me) { viewingHistory { position } }";
// Clip and Video type title, viewCount and createdAt differently (String! vs String), which GraphQL
// refuses in one inline union list, so bolli aliases them in videoShelves (api/channel.ts CLIP_IN_ROW).
// `curator` is added to expose the clip creator alongside bolli's fields.
const CLIP_IN_ROW: &str = "slug clipTitle: title thumbnailURL durationSeconds clipViews: viewCount clipCreatedAt: createdAt curator { login displayName } videoOffsetSeconds video { id } game { id name displayName boxArtURL }";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoKind {
    Archive,
    Highlight,
    Upload,
}

impl VideoKind {
    pub fn as_gql(self) -> &'static str {
        match self {
            VideoKind::Archive => "ARCHIVE",
            VideoKind::Highlight => "HIGHLIGHT",
            VideoKind::Upload => "UPLOAD",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            VideoKind::Archive => "archive",
            VideoKind::Highlight => "highlight",
            VideoKind::Upload => "upload",
        }
    }

    fn from_gql(s: &str) -> Self {
        match s {
            "HIGHLIGHT" => VideoKind::Highlight,
            "UPLOAD" => VideoKind::Upload,
            _ => VideoKind::Archive,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipPeriod {
    LastDay,
    LastWeek,
    LastMonth,
    AllTime,
}

impl ClipPeriod {
    pub fn as_gql(self) -> &'static str {
        match self {
            ClipPeriod::LastDay => "LAST_DAY",
            ClipPeriod::LastWeek => "LAST_WEEK",
            ClipPeriod::LastMonth => "LAST_MONTH",
            ClipPeriod::AllTime => "ALL_TIME",
        }
    }
}

/// A past broadcast, highlight or upload (bolli `api/types.ts` `Video`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Video {
    pub id: String,
    pub title: String,
    pub channel_login: String,
    pub channel_name: String,
    pub game: String,
    /// Preview picture URL resolved to 320x180 (resize with [`sized`]).
    pub preview: String,
    pub length_seconds: u64,
    pub views: u64,
    /// ISO timestamp Twitch created the video (`createdAt` in GQL, `publishedAt` in bolli).
    pub published_at: String,
    pub kind: VideoKind,
    /// Signed in: where the account stopped watching in seconds (Twitch's viewing history).
    pub position: Option<u64>,
    pub mature: bool,
    pub restricted: bool,
}

/// A channel clip (bolli `api/types.ts` `Clip`, plus curator).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub slug: String,
    pub title: String,
    pub channel_login: String,
    pub channel_name: String,
    pub curator_login: String,
    pub curator_name: String,
    pub game: String,
    /// Preview picture URL resolved to 320x180 (resize with [`sized`]).
    pub thumbnail: String,
    pub duration_seconds: u64,
    pub views: u64,
    pub created_at: String,
    /// The past broadcast it was cut from and offset ("Watch Full Video"), when still available.
    pub video_id: Option<String>,
    pub video_offset: Option<u64>,
    pub mature: bool,
    pub restricted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShelfItem {
    Video(Video),
    Clip(Clip),
}

/// One row of a channel's video page in Twitch's order and wording (`api/types.ts` `Shelf`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shelf {
    pub id: String,
    pub title: String,
    pub items: Vec<ShelfItem>,
}

/// The video/clip data of a channel page (bolli `api/channel.ts` `ChannelPage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelVideos {
    pub login: String,
    pub display_name: String,
    /// Newest video: what "Watch Latest Video" plays on an offline channel.
    pub latest: Option<Video>,
    /// Non-empty video/clip rows in Twitch's order.
    pub shelves: Vec<Shelf>,
}

/// Fills `{width}x{height}` in a Twitch template URL, or swaps an existing `-WxH.ext` suffix
/// (bolli `api/pictures.ts` `sized`).
pub fn sized(url: &str, width: u32, height: u32) -> String {
    if url.is_empty() {
        return String::new();
    }
    let dim = format!("{width}x{height}");
    if url.contains("{width}x{height}") {
        return url.replace("{width}x{height}", &dim);
    }
    if let Some(dot) = url.rfind('.') {
        let (stem, ext) = url.split_at(dot);
        if ext.len() >= 2 && ext[1..].bytes().all(|b| b.is_ascii_alphanumeric()) {
            if let Some(dash) = stem.rfind('-') {
                let maybe_dim = &stem[dash + 1..];
                if let Some((w, h)) = maybe_dim.split_once('x') {
                    if !w.is_empty() && !h.is_empty() && w.bytes().all(|b| b.is_ascii_digit()) && h.bytes().all(|b| b.is_ascii_digit()) {
                        return format!("{}-{dim}{ext}", &stem[..dash]);
                    }
                }
            }
        }
    }
    url.to_string()
}

/// Past broadcast or clip thumbnail at 320x180 (bolli `api/pictures.ts` `videoPreview`).
pub fn video_preview(url: &str) -> String {
    sized(url, VIDEO_PREVIEW_WIDTH, (VIDEO_PREVIEW_WIDTH * 9 + 8) / 16)
}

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

fn game_name(v: &Value) -> String {
    let g = &v["game"];
    g["displayName"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| g["name"].as_str())
        .unwrap_or_default()
        .to_string()
}

pub(crate) fn to_video(v: &Value, owner: Option<(&str, &str)>) -> Option<Video> {
    let id = v["id"].as_str().filter(|s| !s.is_empty())?;
    let (login, name) = match owner {
        Some((l, n)) => (l, n),
        None => {
            let l = v["owner"]["login"].as_str().filter(|s| !s.is_empty())?;
            let n = v["owner"]["displayName"].as_str().filter(|s| !s.is_empty()).unwrap_or(l);
            (l, n)
        }
    };
    let (mature, restricted) = parse_gate(v);
    Some(Video {
        id: id.to_string(),
        title: v["title"].as_str().unwrap_or_default().to_string(),
        channel_login: login.to_string(),
        channel_name: name.to_string(),
        game: game_name(v),
        preview: video_preview(v["previewThumbnailURL"].as_str().unwrap_or_default()),
        length_seconds: v["lengthSeconds"].as_u64().unwrap_or(0),
        views: v["viewCount"].as_u64().unwrap_or(0),
        published_at: v["createdAt"].as_str().unwrap_or_default().to_string(),
        kind: VideoKind::from_gql(v["broadcastType"].as_str().unwrap_or("ARCHIVE")),
        position: v["self"]["viewingHistory"]["position"].as_u64(),
        mature,
        restricted,
    })
}

fn to_clip(c: &Value, owner: Option<(&str, &str)>, aliased: bool) -> Option<Clip> {
    let slug = c["slug"].as_str().filter(|s| !s.is_empty())?;
    let (login, name) = match owner {
        Some((l, n)) => (l, n),
        None => {
            let l = c["broadcaster"]["login"].as_str().filter(|s| !s.is_empty())?;
            let n = c["broadcaster"]["displayName"].as_str().filter(|s| !s.is_empty()).unwrap_or(l);
            (l, n)
        }
    };
    let title = if aliased { c["clipTitle"].as_str() } else { c["title"].as_str() }.unwrap_or_default();
    let views = if aliased { c["clipViews"].as_u64() } else { c["viewCount"].as_u64() }.unwrap_or(0);
    let created_at = if aliased { c["clipCreatedAt"].as_str() } else { c["createdAt"].as_str() }.unwrap_or_default();
    let curator_login = c["curator"]["login"].as_str().unwrap_or_default().to_string();
    let curator_name = c["curator"]["displayName"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(&curator_login)
        .to_string();
    let video_id = c["video"]["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let video_offset = video_id.as_ref().map(|_| c["videoOffsetSeconds"].as_u64().unwrap_or(0));
    let (mature, restricted) = parse_gate(c);
    Some(Clip {
        slug: slug.to_string(),
        title: title.to_string(),
        channel_login: login.to_string(),
        channel_name: name.to_string(),
        curator_login,
        curator_name,
        game: game_name(c),
        thumbnail: video_preview(c["thumbnailURL"].as_str().unwrap_or_default()),
        duration_seconds: c["durationSeconds"].as_u64().unwrap_or(0),
        views,
        created_at: created_at.to_string(),
        video_id,
        video_offset,
        mature,
        restricted,
    })
}

/// Parses the `data` object returned by [`channel_videos`].
pub fn parse_channel_videos(data: &Value) -> anyhow::Result<ChannelVideos> {
    let u = &data["user"];
    ensure!(!u.is_null(), "no such channel");
    let login = u["login"].as_str().context("user.login")?.to_string();
    let display_name = u["displayName"].as_str().filter(|s| !s.is_empty()).unwrap_or(&login).to_string();
    let owner = (login.as_str(), display_name.as_str());

    let latest = u["videos"]["edges"]
        .as_array()
        .and_then(|e| e.first())
        .and_then(|e| to_video(&e["node"], Some(owner)));

    let mut shelves = Vec::new();
    for edge in u["videoShelves"]["edges"].as_array().into_iter().flatten() {
        let node = &edge["node"];
        let id = node["id"].as_str().unwrap_or_default().to_string();
        let title = node["title"].as_str().unwrap_or_default().to_string();
        let mut items = Vec::new();
        for raw in node["items"].as_array().into_iter().flatten() {
            match raw["__typename"].as_str() {
                Some("Video") => {
                    if let Some(v) = to_video(raw, Some(owner)) {
                        items.push(ShelfItem::Video(v));
                    }
                }
                Some("Clip") => {
                    if let Some(c) = to_clip(raw, Some(owner), true) {
                        items.push(ShelfItem::Clip(c));
                    }
                }
                _ => {}
            }
        }
        // Bolli `addShelf`: Twitch's TV app omits empty rows.
        if !items.is_empty() {
            shelves.push(Shelf { id, title, items });
        }
    }

    Ok(ChannelVideos { login, display_name, latest, shelves })
}

/// Parses the `data` object returned by [`video`].
pub fn parse_video(data: &Value) -> anyhow::Result<Video> {
    to_video(&data["video"], None).context("video not found")
}

/// Parses the `data` object returned by [`videos`].
pub fn parse_videos(data: &Value) -> anyhow::Result<Vec<Video>> {
    let u = &data["user"];
    ensure!(!u.is_null(), "no such channel");
    let login = u["login"].as_str().context("user.login")?;
    let name = u["displayName"].as_str().filter(|s| !s.is_empty()).unwrap_or(login);
    let out = u["videos"]["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| to_video(&e["node"], Some((login, name))))
        .collect();
    Ok(out)
}

/// Parses the `data` object returned by [`clips`].
pub fn parse_clips(data: &Value) -> anyhow::Result<Vec<Clip>> {
    let u = &data["user"];
    ensure!(!u.is_null(), "no such channel");
    let login = u["login"].as_str().context("user.login")?;
    let name = u["displayName"].as_str().filter(|s| !s.is_empty()).unwrap_or(login);
    let out = u["clips"]["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| to_clip(&e["node"], Some((login, name)), false))
        .collect();
    Ok(out)
}

/// A channel's latest video ("Watch Latest Video") and its video/clip shelves in Twitch's order
/// (bolli `api/channel.ts` `ChannelPage`).
pub fn channel_videos(tw: &Twitch, login: &str) -> anyhow::Result<ChannelVideos> {
    let me = tw.auth.is_some();
    let q = format!(
        "query ChannelPage($login: String!, $me: Boolean!) {{ user(login: $login) {{ \
         id login displayName \
         videos(first: 1, sort: TIME) {{ edges {{ node {{ {VIDEO_PICTURE} {GATE_FIELDS} }} }} }} \
         videoShelves {{ edges {{ node {{ id title items {{ __typename \
           ... on Video {{ {VIDEO_PICTURE} {HISTORY_FIELDS} {GATE_FIELDS} }} \
           ... on Clip {{ {CLIP_IN_ROW} {GATE_FIELDS} }} \
         }} }} }} }} \
         }} }}"
    );
    let d = tw.gql(&q, json!({ "login": login, "me": me }), !me)?;
    parse_channel_videos(&d)
}

/// One past broadcast, highlight or upload by id (bolli `api/video.ts`).
pub fn video(tw: &Twitch, id: &str) -> anyhow::Result<Video> {
    let me = tw.auth.is_some();
    let q = format!(
        "query Video($id: ID!, $me: Boolean!) {{ video(id: $id) {{ \
         {VIDEO_PICTURE} {GATE_FIELDS} {HISTORY_FIELDS} \
         owner {{ id login displayName }} \
         }} }}"
    );
    let d = tw.gql(&q, json!({ "id": id, "me": me }), !me)?;
    parse_video(&d)
}

/// Recent videos of a channel, optionally filtered by `kind` (Archive / Highlight / Upload).
pub fn videos(tw: &Twitch, login: &str, kind: Option<VideoKind>, first: u32) -> anyhow::Result<Vec<Video>> {
    let me = tw.auth.is_some();
    let (vars, filter) = match kind {
        Some(k) => (json!({ "login": login, "first": first, "type": k.as_gql(), "me": me }), "type: $type, "),
        None => (json!({ "login": login, "first": first, "me": me }), ""),
    };
    let type_decl = if kind.is_some() { ", $type: BroadcastType" } else { "" };
    let q = format!(
        "query ChannelVideos($login: String!, $first: Int!, $me: Boolean!{type_decl}) {{ \
         user(login: $login) {{ id login displayName \
         videos(first: $first, {filter}sort: TIME) {{ edges {{ node {{ {VIDEO_PICTURE} {HISTORY_FIELDS} {GATE_FIELDS} }} }} }} \
         }} }}"
    );
    let d = tw.gql(&q, vars, !me)?;
    parse_videos(&d)
}

/// Popular clips of a channel for `period` (bolli's `CLIP_PICTURE` fields + curator).
pub fn clips(tw: &Twitch, login: &str, period: ClipPeriod, first: u32) -> anyhow::Result<Vec<Clip>> {
    let q = format!(
        "query ChannelClips($login: String!, $first: Int!, $period: ClipsPeriod!) {{ \
         user(login: $login) {{ id login displayName \
         clips(first: $first, criteria: {{ period: $period }}) {{ edges {{ node {{ \
           slug title thumbnailURL durationSeconds viewCount createdAt \
           curator {{ login displayName }} videoOffsetSeconds video {{ id }} \
           game {{ {GAME_FIELDS} }} {GATE_FIELDS} \
         }} }} }} \
         }} }}"
    );
    let d = tw.gql(&q, json!({ "login": login, "first": first, "period": period.as_gql() }), true)?;
    parse_clips(&d)
}

/// What changed on the player's live line (bolli api/channel.ts liveInfo): the stream's id, title, viewers, when it
/// began, its category, and its recording as it goes (the channel's newest past broadcast still recording: the
/// stream's own archiveVideo answers a signed-in request with a server error). None: the channel is offline.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveUpdate {
    pub id: String,
    pub title: String,
    pub viewers: u64,
    pub started_at: String,
    pub game: String,
    pub archive: Option<crate::history::Recording>,
}

const LIVE_INFO: &str = "query LiveInfo($login: String!) { user(login: $login) { stream { id title viewersCount createdAt game { id name displayName } } videos(first: 1, type: ARCHIVE, sort: TIME) { edges { node { id createdAt status } } } } }";

pub fn parse_live_info(data: &Value) -> Option<LiveUpdate> {
    let user = &data["user"];
    let s = &user["stream"];
    let id = s["id"].as_str().filter(|v| !v.is_empty())?;
    let a = &user["videos"]["edges"][0]["node"];
    let archive = match (a["id"].as_str(), a["createdAt"].as_str(), a["status"].as_str()) {
        (Some(id), Some(at), Some("RECORDING")) if !id.is_empty() && !at.is_empty() => {
            Some(crate::history::Recording { id: id.to_string(), created_at: at.to_string() })
        }
        _ => None,
    };
    Some(LiveUpdate {
        id: id.to_string(),
        title: s["title"].as_str().unwrap_or_default().to_string(),
        viewers: s["viewersCount"].as_u64().unwrap_or(0),
        started_at: s["createdAt"].as_str().unwrap_or_default().to_string(),
        game: s["game"]["displayName"].as_str().or(s["game"]["name"].as_str()).unwrap_or_default().to_string(),
        archive,
    })
}

pub fn live_info(tw: &Twitch, login: &str) -> anyhow::Result<Option<LiveUpdate>> {
    let d = tw.gql(LIVE_INFO, json!({ "login": login }), tw.auth.is_none())?;
    Ok(parse_live_info(&d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sized_template_and_already_sized() {
        assert_eq!(
            sized("https://static-cdn.jtvnw.net/cf_vods/x/thumb/thumb0-{width}x{height}.jpg", 320, 180),
            "https://static-cdn.jtvnw.net/cf_vods/x/thumb/thumb0-320x180.jpg"
        );
        assert_eq!(
            sized("https://static-cdn.jtvnw.net/cf_vods/x/thumb/thumb0-320x180.jpg", 1280, 720),
            "https://static-cdn.jtvnw.net/cf_vods/x/thumb/thumb0-1280x720.jpg"
        );
        assert_eq!(video_preview("https://a/img-{width}x{height}.jpg"), "https://a/img-320x180.jpg");
        assert_eq!(video_preview(""), "");
    }

    #[test]
    fn parse_real_channel_videos_fixture() {
        let raw: Value = serde_json::from_str(include_str!("../tests/fixtures/channel_videos.json")).unwrap();
        let page = parse_channel_videos(&raw["data"]).unwrap();
        assert_eq!(page.login, "channel_d");
        let latest = page.latest.expect("latest video");
        assert!(!latest.id.is_empty());
        assert!(!latest.title.is_empty());
        assert!(latest.preview.contains("320x180"), "preview was {}", latest.preview);
        assert!(!latest.preview.contains("{width}"), "unresolved template: {}", latest.preview);
        assert!(latest.length_seconds > 0);
        assert!(!latest.published_at.is_empty());

        assert!(!page.shelves.is_empty());
        let has_videos = page.shelves.iter().any(|s| s.items.iter().any(|i| matches!(i, ShelfItem::Video(_))));
        let has_clips = page.shelves.iter().any(|s| s.items.iter().any(|i| matches!(i, ShelfItem::Clip(_))));
        assert!(has_videos, "expected at least one video shelf");
        assert!(has_clips, "expected at least one clip shelf");

        for s in &page.shelves {
            for item in &s.items {
                if let ShelfItem::Clip(c) = item {
                    assert!(!c.slug.is_empty());
                    assert!(!c.title.is_empty());
                    assert!(c.duration_seconds > 0);
                    assert!(!c.created_at.is_empty());
                }
            }
        }
    }

    #[test]
    fn parse_real_channel_clips_fixture() {
        let raw: Value = serde_json::from_str(include_str!("../tests/fixtures/channel_clips.json")).unwrap();
        let list = parse_clips(&raw["data"]).unwrap();
        assert_eq!(list.len(), 5);
        assert_eq!(list[0].channel_login, "channel_d");
        assert!(!list[0].slug.is_empty());
        assert!(!list[0].curator_name.is_empty());
        assert!(list[0].views > 0);
        assert!(list[0].duration_seconds > 0);
        assert!(list[0].thumbnail.contains("320x180") || list[0].thumbnail.starts_with("https://"));
    }

    #[test]
    fn live_info_recording_only_while_it_records() {
        let d = json!({ "user": { "stream": { "id": "5", "title": "t", "viewersCount": 7, "createdAt": "2026-11-29T10:00:00Z", "game": { "name": "dota", "displayName": "Dota 2" } },
            "videos": { "edges": [ { "node": { "id": "99", "createdAt": "2026-11-29T10:00:05Z", "status": "RECORDING" } } ] } } });
        let u = parse_live_info(&d).unwrap();
        assert_eq!(u.game, "Dota 2");
        assert_eq!(u.archive.as_ref().map(|a| a.id.as_str()), Some("99"));
        let mut d2 = d.clone();
        d2["user"]["videos"]["edges"][0]["node"]["status"] = json!("RECORDED");
        assert!(parse_live_info(&d2).unwrap().archive.is_none());
        assert!(parse_live_info(&json!({ "user": { "stream": null } })).is_none());
    }
}
