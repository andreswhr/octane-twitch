//! Browse (top categories), a category's live streams and search, as GQL queries in the shapes
//! Twitch's TV app uses (bolli-twitch's queries, trimmed to the fields a first UI needs).

use crate::twitch::{LiveStream, Twitch};
use anyhow::Context;
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct Category {
    pub name: String,
    pub display_name: String,
    pub viewers: u64,
    /// Box art URL template ({width}x{height}).
    pub box_art: String,
}

#[derive(Debug, Clone)]
pub struct ChannelHit {
    pub login: String,
    pub avatar: String,
    /// The stream when live.
    pub live: Option<LiveStream>,
}

#[derive(Debug, Clone, Default)]
pub struct SearchResults {
    pub channels: Vec<ChannelHit>,
    /// "People searching for x also watch".
    pub related: Vec<LiveStream>,
    pub categories: Vec<Category>,
    /// Past Videos (bolli api/search.ts).
    pub videos: Vec<crate::vod::Video>,
}

/// A row of Search's list while typing (bolli api/suggest.ts): a term, a category or a channel.
#[derive(Debug, Clone, PartialEq)]
pub enum SuggestKind {
    Term,
    Category,
    Channel { live: bool },
}

#[derive(Debug, Clone)]
pub struct Suggestion {
    pub text: String,
    pub kind: SuggestKind,
    /// The part of `text` the typed text matched: [start, end) in chars.
    pub start: usize,
    pub end: usize,
    pub image: String,
}

fn stream_of(node: &Value, login: &Value) -> LiveStream {
    LiveStream {
        login: login.as_str().unwrap_or_default().into(),
        viewers: node["viewersCount"].as_u64().unwrap_or(0),
        game: node["game"]["name"].as_str().unwrap_or_default().into(),
        title: node["title"].as_str().unwrap_or_default().into(),
    }
}

pub fn top_categories(tw: &Twitch, n: u32) -> anyhow::Result<Vec<Category>> {
    let q = "query($n: Int) { games(first: $n) { edges { node { name displayName viewersCount boxArtURL } } } }";
    let d = tw.gql(q, json!({ "n": n }), true)?;
    Ok(d["games"]["edges"]
        .as_array()
        .context("games.edges")?
        .iter()
        .map(|e| {
            let g = &e["node"];
            Category {
                name: g["name"].as_str().unwrap_or_default().into(),
                display_name: g["displayName"].as_str().unwrap_or_default().into(),
                viewers: g["viewersCount"].as_u64().unwrap_or(0),
                box_art: g["boxArtURL"].as_str().unwrap_or_default().into(),
            }
        })
        .collect())
}

pub fn category_streams(tw: &Twitch, name: &str, n: u32) -> anyhow::Result<Vec<LiveStream>> {
    let q = "query($name: String!, $n: Int) { game(name: $name) { streams(first: $n) { edges { node { title viewersCount game { name } broadcaster { login } } } } } }";
    let d = tw.gql(q, json!({ "name": name, "n": n }), true)?;
    Ok(d["game"]["streams"]["edges"]
        .as_array()
        .context("game.streams")?
        .iter()
        .map(|e| stream_of(&e["node"], &e["node"]["broadcaster"]["login"]))
        .collect())
}

pub fn search(tw: &Twitch, term: &str) -> anyhow::Result<SearchResults> {
    let me = tw.auth.is_some();
    let q = format!(
        "query($term: String!, $platform: String!, $me: Boolean!) {{ searchFor(userQuery: $term, platform: $platform) {{          channels {{ items {{ login profileImageURL(width: 150) stream {{ title viewersCount game {{ name }} }} }} }}          relatedLiveChannels {{ items {{ login stream {{ title viewersCount game {{ name }} }} }} }}          games {{ items {{ name displayName viewersCount boxArtURL }} }}          videos {{ items {{ {} owner {{ id login displayName }} {} {} }} }} }} }}",
        crate::vod::VIDEO_PICTURE,
        crate::vod::HISTORY_FIELDS,
        crate::vod::GATE_FIELDS
    );
    let d = tw.gql(&q, json!({ "term": term, "platform": tw.cfg.platform, "me": me }), !me)?;
    let s = &d["searchFor"];
    let items = |v: &Value| v["items"].as_array().cloned().unwrap_or_default();
    let mut r = SearchResults::default();
    for c in items(&s["channels"]) {
        r.channels.push(ChannelHit {
            login: c["login"].as_str().unwrap_or_default().into(),
            avatar: c["profileImageURL"].as_str().unwrap_or_default().into(),
            live: (!c["stream"].is_null()).then(|| stream_of(&c["stream"], &c["login"])),
        });
    }
    for c in items(&s["relatedLiveChannels"]) {
        if !c["stream"].is_null() {
            r.related.push(stream_of(&c["stream"], &c["login"]));
        }
    }
    r.categories = items(&s["games"])
        .iter()
        .map(|g| Category {
            name: g["name"].as_str().unwrap_or_default().into(),
            display_name: g["displayName"].as_str().or(g["name"].as_str()).unwrap_or_default().into(),
            viewers: g["viewersCount"].as_u64().unwrap_or(0),
            box_art: g["boxArtURL"].as_str().unwrap_or_default().into(),
        })
        .collect();
    r.videos = items(&s["videos"]).iter().filter_map(|v| crate::vod::to_video(v, None)).collect();
    Ok(r)
}

/// Twitch's search suggestions for a typed fragment (bolli api/suggest.ts's query).
pub fn suggest(tw: &Twitch, text: &str) -> anyhow::Result<Vec<Suggestion>> {
    let q = "query($text: String!) { searchSuggestions(queryFragment: $text) { edges { node { text matchingCharacters { start end }              content { __typename ... on SearchSuggestionChannel { isLive user { login profileImageURL(width: 50) } }              ... on SearchSuggestionCategory { game { name boxArtURL } } } } } } }";
    let d = tw.gql(q, json!({ "text": text }), true)?;
    let edges = d["searchSuggestions"]["edges"].as_array().cloned().unwrap_or_default();
    Ok(edges
        .iter()
        .map(|e| {
            let n = &e["node"];
            let c = &n["content"];
            let (kind, image, name) = match c["__typename"].as_str() {
                Some("SearchSuggestionChannel") => (
                    SuggestKind::Channel { live: c["isLive"].as_bool().unwrap_or(false) },
                    c["user"]["profileImageURL"].as_str().unwrap_or_default().to_string(),
                    c["user"]["login"].as_str().map(str::to_string),
                ),
                Some("SearchSuggestionCategory") => (
                    SuggestKind::Category,
                    c["game"]["boxArtURL"].as_str().unwrap_or_default().replace("{width}x{height}", "60x80"),
                    c["game"]["name"].as_str().map(str::to_string),
                ),
                _ => (SuggestKind::Term, String::new(), None),
            };
            Suggestion {
                text: name.unwrap_or_else(|| n["text"].as_str().unwrap_or_default().to_string()),
                kind,
                start: n["matchingCharacters"]["start"].as_u64().unwrap_or(0) as usize,
                end: n["matchingCharacters"]["end"].as_u64().unwrap_or(0) as usize,
                image,
            }
        })
        .collect())
}

/// A channel's page (bolli api/channel.ts, the fields its header draws).
#[derive(Debug, Clone, Default)]
pub struct ChannelInfo {
    /// Twitch's channel id (Favorites and Watch History keep channels by it).
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub description: String,
    pub avatar: String,
    pub followers: u64,
    pub live: Option<LiveStream>,
    /// Signed in: whether the viewer follows it.
    pub followed: Option<bool>,
}

pub fn channel(tw: &Twitch, login: &str) -> anyhow::Result<ChannelInfo> {
    let me = tw.auth.is_some();
    let q = "query($login: String!, $me: Boolean!) { user(login: $login) { id login displayName description profileImageURL(width: 300)              followers { totalCount } stream { title viewersCount game { name } }              self @include(if: $me) { follower { followedAt } } } }";
    let d = tw.gql(q, json!({ "login": login, "me": me }), !me)?;
    let u = &d["user"];
    anyhow::ensure!(!u.is_null(), "no such channel");
    Ok(ChannelInfo {
        id: u["id"].as_str().unwrap_or_default().into(),
        login: u["login"].as_str().unwrap_or(login).into(),
        display_name: u["displayName"].as_str().unwrap_or(login).into(),
        description: u["description"].as_str().unwrap_or_default().into(),
        avatar: u["profileImageURL"].as_str().unwrap_or_default().into(),
        followers: u["followers"]["totalCount"].as_u64().unwrap_or(0),
        live: (!u["stream"].is_null()).then(|| stream_of(&u["stream"], &u["login"])),
        // (Helix's answer: GQL's self { follower } comes back empty now and then, follow.rs is_following)
        followed: me.then(|| crate::follow::is_following(tw, login).unwrap_or_else(|_| !u["self"]["follower"].is_null())),
    })
}

/// Profile pictures of channels by login (Following's offline row; Helix's follow list has none), 100 per ask.
pub fn avatars(tw: &Twitch, logins: &[String]) -> anyhow::Result<std::collections::HashMap<String, String>> {
    let mut out = std::collections::HashMap::new();
    for chunk in logins.chunks(100) {
        let d = tw.gql("query($l: [String!]) { users(logins: $l) { login profileImageURL(width: 300) } }", json!({ "l": chunk }), true)?;
        for u in d["users"].as_array().into_iter().flatten() {
            if let (Some(l), Some(p)) = (u["login"].as_str(), u["profileImageURL"].as_str()) {
                out.insert(l.to_string(), p.to_string());
            }
        }
    }
    Ok(out)
}
