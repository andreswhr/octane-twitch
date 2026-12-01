//! Complete Twitch chat IRCv3 parser, message segmenter (Twitch + 7TV/BTTV/FFZ emotes, links,
//! badges, replies, `/me` ACTION, bits, system events) and reconnection state machine, ported from
//! bolli-twitch: `src/twitch/chat/parse.ts`, `irc.ts`, `types.ts`, `emote-kinds.ts`,
//! `connection.ts` and `emotes.ts`.

use crate::emotes::{Emote, Provider};
use std::collections::{HashMap, HashSet};

/// Twitch's default username color when a sender has none (`chat/parse.ts` `DEFAULT_COLOR`).
pub const DEFAULT_COLOR: &str = "#efeff1";
/// Twitch's TV app dark background (`#0f0e11`) against which username colors are made readable.
const PAGE_RGB: [f64; 3] = [15.0, 14.0, 17.0];
const MIN_CONTRAST: f64 = 4.5;
const DARK_THRESHOLD: u8 = 36;
const DARK_GREY: &str = "#7a7a7a";
const LIGHTNESS_STEPS: usize = 51;

/// Reconnection & keepalive timings from bolli `chat/connection.ts`.
pub const PING_MS: u64 = 300_000;
pub const PING_JITTER_MS: u64 = 10_000;
pub const PONG_MS: u64 = 10_000;
pub const CONNECT_MS: u64 = 15_000;
pub const RETRY_MS: u64 = 1_000;
pub const RETRY_STEP_MS: u64 = 2_000;
pub const RETRY_MAX_MS: u64 = 30_000;
pub const RETRY_JITTER_MS: u64 = 5_000;
/// Silence threshold without any IRC frame before proactively sending a PING.
pub const SILENCE_MS: u64 = 310_000;

/// Common TLDs recognized as bare links without a scheme (`chat/parse.ts` `LINK`).
const LINK_TLDS: &[&str] = &[
    "com", "net", "org", "tv", "gg", "io", "me", "co", "uk", "de", "fr", "es", "it", "nl", "se", "no", "dk", "fi",
    "pl", "ru", "jp", "kr", "br", "ca", "au", "ly", "be", "gl", "to", "app", "dev", "xyz", "info",
];

/// Twitch global emotes whose camelCase spelling looks like a channel-prefix emote (`emote-kinds.ts`).
const GLOBAL_LIKE_EMOTES: &[&str] = &[
    "imGlitch", "pastaThat", "copyThis", "cmonBruh", "twitchRaid", "bleedPurple", "duDudu", "riPepperonis", "mcaT",
    "panicBasket",
];

// ---------------------------------------------------------------------------
// IRCv3 line parser (`chat/irc.ts`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrcLine {
    pub tags: HashMap<String, String>,
    pub prefix: String,
    pub command: String,
    pub params: Vec<String>,
}

/// Unescapes an IRCv3 tag value (`\:` -> `;`, `\s` -> `' '`, `\\` -> `\`, `\r`, `\n`).
pub fn unescape_tag(raw: &str) -> String {
    if !raw.contains('\\') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(':') => out.push(';'),
                Some('s') => out.push(' '),
                Some('\\') => out.push('\\'),
                Some('r') => out.push('\r'),
                Some('n') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Parses one IRCv3 line into tags, prefix, command and params (port of `chat/irc.ts` `parseLine`).
pub fn parse_irc_line(data: &str) -> Option<IrcLine> {
    let data = data.trim_end_matches(['\r', '\n']);
    let bytes = data.as_bytes();
    let mut pos = 0usize;
    let mut tags = HashMap::new();

    if bytes.first() == Some(&b'@') {
        let sp = data.find(' ')?;
        for tag in data[1..sp].split(';') {
            if tag.is_empty() {
                continue;
            }
            match tag.split_once('=') {
                Some((k, v)) => {
                    tags.insert(k.to_string(), v.to_string());
                }
                None => {
                    tags.insert(tag.to_string(), String::new());
                }
            }
        }
        pos = sp + 1;
    }

    while bytes.get(pos) == Some(&b' ') {
        pos += 1;
    }

    let mut prefix = String::new();
    if bytes.get(pos) == Some(&b':') {
        let rel = data[pos..].find(' ')?;
        prefix = data[pos + 1..pos + rel].to_string();
        pos += rel + 1;
        while bytes.get(pos) == Some(&b' ') {
            pos += 1;
        }
    }

    if pos >= data.len() {
        return None;
    }

    let command;
    match data[pos..].find(' ') {
        None => {
            command = data[pos..].to_string();
            return Some(IrcLine { tags, prefix, command, params: Vec::new() });
        }
        Some(rel) => {
            command = data[pos..pos + rel].to_string();
            pos += rel + 1;
        }
    }

    while bytes.get(pos) == Some(&b' ') {
        pos += 1;
    }

    let mut params = Vec::new();
    while pos < data.len() {
        if bytes[pos] == b':' {
            params.push(data[pos + 1..].to_string());
            break;
        }
        match data[pos..].find(' ') {
            None => {
                params.push(data[pos..].to_string());
                break;
            }
            Some(rel) => {
                params.push(data[pos..pos + rel].to_string());
                pos += rel + 1;
                while bytes.get(pos) == Some(&b' ') {
                    pos += 1;
                }
            }
        }
    }

    Some(IrcLine { tags, prefix, command, params })
}

impl IrcLine {
    /// Returns the unescaped value of tag `name`, or empty string when missing.
    pub fn tag_value(&self, name: &str) -> String {
        self.tags.get(name).map(|v| unescape_tag(v)).unwrap_or_default()
    }

    /// Raw (un-unescaped) tag slice when present and non-empty.
    pub fn raw_tag(&self, name: &str) -> Option<&str> {
        self.tags.get(name).map(String::as_str).filter(|s| !s.is_empty())
    }

    /// Sender's login: `login` tag, else nick in `nick!user@host` (`chat/parse.ts` `loginOf`).
    pub fn login(&self) -> String {
        if let Some(l) = self.raw_tag("login") {
            return l.to_string();
        }
        match self.prefix.find('!') {
            Some(i) if i > 0 => self.prefix[..i].to_string(),
            _ => self.prefix.clone(),
        }
    }

    /// Channel name without leading `#`.
    pub fn channel(&self) -> String {
        self.params.first().map(|c| c.trim_start_matches('#').to_string()).unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// Message segments, badges, replies, notices, events (`chat/types.ts` + `parse.ts`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmoteProvider {
    Twitch,
    SevenTv,
    Bttv,
    Ffz,
}

impl From<Provider> for EmoteProvider {
    fn from(p: Provider) -> Self {
        match p {
            Provider::SevenTv => EmoteProvider::SevenTv,
            Provider::Bttv => EmoteProvider::Bttv,
            Provider::Ffz => EmoteProvider::Ffz,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmoteSegment {
    pub name: String,
    pub url: String,
    pub animated: bool,
    /// Twitch emote id when placed by the IRC `emotes=` tag; `None` for 7TV/BTTV/FFZ word emotes.
    pub twitch_id: Option<String>,
    pub provider: EmoteProvider,
}

/// One renderable piece of a chat message or system notice (`chat/types.ts` `Part`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    Text(String),
    Emote(EmoteSegment),
    Link(String),
    /// Words highlighted in accent/link color (e.g. `"Prime"` in a sub notice).
    Highlight(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    pub set_id: String,
    pub version: String,
}

impl Badge {
    pub fn key(&self) -> String {
        format!("{}/{}", self.set_id, self.version)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub parent_msg_id: String,
    pub parent_user_login: String,
    pub parent_display_name: String,
    pub parent_msg_body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub id: String,
    pub channel: String,
    pub login: String,
    pub display_name: String,
    /// Sender as drawn on screen: `display_name`, or `display_name (login)` when written in another script.
    pub shown_name: String,
    /// Username color adjusted for readability on `#0f0e11` (or `DEFAULT_COLOR`).
    pub color: String,
    /// Raw valid `#rrggbb` color from Twitch, if provided.
    pub raw_color: Option<String>,
    pub badges: Vec<Badge>,
    pub parts: Vec<Segment>,
    pub is_action: bool,
    /// Text color for `/me` ACTION messages (raw valid color or `DEFAULT_COLOR`, per bolli).
    pub action_color: Option<String>,
    pub reply: Option<Reply>,
    pub bits: Option<u64>,
    pub user_id: Option<String>,
    pub tmi_sent_ts: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticeKind {
    Sub,
    Resub,
    SubGift,
    AnonSubGift,
    SubMysteryGift,
    AnonSubMysteryGift,
    Raid,
    Announcement,
    Other(String),
}

impl NoticeKind {
    fn from_msg_id(s: &str) -> Self {
        match s {
            "sub" => NoticeKind::Sub,
            "resub" => NoticeKind::Resub,
            "subgift" => NoticeKind::SubGift,
            "anonsubgift" => NoticeKind::AnonSubGift,
            "submysterygift" => NoticeKind::SubMysteryGift,
            "anonsubmysterygift" => NoticeKind::AnonSubMysteryGift,
            "raid" => NoticeKind::Raid,
            "announcement" => NoticeKind::Announcement,
            other => NoticeKind::Other(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserNotice {
    pub id: String,
    pub channel: String,
    pub kind: NoticeKind,
    pub login: String,
    pub shown_name: String,
    pub color: String,
    pub system_msg: String,
    /// Formatted header words (bolli's sub/resub wording with `Prime` highlight, else `system_msg`).
    pub notice_parts: Vec<Segment>,
    /// Optional sender message attached to the notice (e.g. resub text), segmented with emotes.
    pub parts: Vec<Segment>,
    pub cumulative_months: Option<u64>,
    pub sub_plan: Option<String>,
    pub viewer_count: Option<u64>,
    pub announcement_color: Option<String>,
    /// True for single `subgift`/`anonsubgift` lines that belong to a `submysterygift` gift bomb.
    pub part_of_gift_bomb: bool,
    pub user_id: Option<String>,
    pub tmi_sent_ts: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClearChat {
    pub channel: String,
    /// `None` when the entire chat was cleared.
    pub target_login: Option<String>,
    /// `Some(secs)` for a timeout, `None` for a permanent ban (when `target_login` is `Some`).
    pub ban_duration: Option<u64>,
    /// Human-readable status text matching bolli `banOf` (empty when whole chat cleared).
    pub status_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClearMsg {
    pub channel: String,
    pub target_msg_id: String,
    pub login: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomState {
    pub channel: String,
    pub room_id: Option<String>,
    pub emote_only: Option<bool>,
    pub followers_only: Option<i64>,
    pub r9k: Option<bool>,
    pub slow: Option<u64>,
    pub subs_only: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub channel: String,
    pub msg_id: Option<String>,
    pub message: String,
    /// True when Twitch rejected the OAuth token before joining (`connection.ts` `AUTH_REFUSED`).
    pub auth_refused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatEvent {
    Message(ChatMessage),
    UserNotice(UserNotice),
    ClearChat(ClearChat),
    ClearMsg(ClearMsg),
    RoomState(RoomState),
    Notice(Notice),
    Reconnect,
    Ping(String),
    Pong(String),
    Welcome,
    Joined(String),
}

/// Emote classification from bolli `chat/emote-kinds.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmoteKind {
    Twitch,
    Channel,
    Other,
    Word,
}

/// Classifies a Twitch emote given the watched channel's own emote ids (`emote-kinds.ts` `twitchKind`).
pub fn twitch_emote_kind(id: &str, name: &str, own_ids: Option<&HashSet<String>>) -> EmoteKind {
    let Some(own) = own_ids else {
        return EmoteKind::Twitch;
    };
    if own.contains(id) {
        return EmoteKind::Channel;
    }
    // Channel-points modified emote: `<base_id>_XX`
    if id.len() > 3 && id.as_bytes()[id.len() - 3] == b'_' && own.contains(&id[..id.len() - 3]) {
        return EmoteKind::Channel;
    }
    if is_channel_emote_name(name) && !GLOBAL_LIKE_EMOTES.contains(&name) {
        EmoteKind::Other
    } else {
        EmoteKind::Twitch
    }
}

/// Matches `^[0-9]*[a-z][a-z0-9]*[A-Z0-9]` (`emote-kinds.ts` `CHANNEL_NAME`).
fn is_channel_emote_name(name: &str) -> bool {
    let mut bytes = name.bytes().peekable();
    while bytes.peek().is_some_and(|b| b.is_ascii_digit()) {
        bytes.next();
    }
    if !bytes.next().is_some_and(|b| b.is_ascii_lowercase()) {
        return false;
    }
    while bytes.peek().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) {
        let b = bytes.next().unwrap();
        if b.is_ascii_digit() {
            return true;
        }
    }
    bytes.peek().is_some_and(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// Twitch v2 CDN URL for a Twitch emote id (bolli uses `/static/dark/2.0` to avoid TV CPU load;
/// pass `animated = true` for `/default/dark/2.0`).
pub fn twitch_emote_url(id: &str, animated: bool) -> String {
    let kind = if animated { "default" } else { "static" };
    format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/{kind}/dark/2.0")
}

/// Splits `text` into [`Segment`]s: Twitch emotes at Unicode code-point offsets from `emotes_tag`,
/// whole-word 7TV/BTTV/FFZ emotes from `third_party`, links, and plain text (`chat/parse.ts` `partsOf`).
pub fn segment_text(text: &str, emotes_tag: &str, third_party: &HashMap<String, Emote>) -> Vec<Segment> {
    let mut parts = Vec::new();
    if emotes_tag.is_empty() {
        add_text_segments(&mut parts, text, third_party);
        return parts;
    }

    let mut ranges: Vec<(usize, usize, &str)> = Vec::new();
    for group in emotes_tag.split('/') {
        let Some((id, spans)) = group.split_once(':') else { continue };
        if id.is_empty() {
            continue;
        }
        for span in spans.split(',') {
            let Some((a, b)) = span.split_once('-') else { continue };
            if let (Ok(start), Ok(end)) = (a.parse::<usize>(), b.parse::<usize>()) {
                if end >= start {
                    ranges.push((start, end, id));
                }
            }
        }
    }
    ranges.sort_by_key(|r| r.0);

    // Map Unicode scalar value indices (as Twitch counts them) -> UTF-8 byte offsets.
    let mut cp_bytes: Vec<usize> = text.char_indices().map(|(b, _)| b).collect();
    cp_bytes.push(text.len());

    let mut byte_pos = 0usize;
    for (start, end, id) in ranges {
        let Some(&from) = cp_bytes.get(start) else { continue };
        let Some(&to) = end.checked_add(1).and_then(|e| cp_bytes.get(e)) else { continue };
        if from < byte_pos || to <= from || to > text.len() {
            continue;
        }
        if from > byte_pos {
            add_text_segments(&mut parts, &text[byte_pos..from], third_party);
        }
        let name = &text[from..to];
        parts.push(Segment::Emote(EmoteSegment {
            name: name.to_string(),
            url: twitch_emote_url(id, true),
            animated: false,
            twitch_id: Some(id.to_string()),
            provider: EmoteProvider::Twitch,
        }));
        byte_pos = to;
    }
    if byte_pos < text.len() {
        add_text_segments(&mut parts, &text[byte_pos..], third_party);
    }
    parts
}

fn add_text_segments(parts: &mut Vec<Segment>, words: &str, third_party: &HashMap<String, Emote>) {
    if words.is_empty() {
        return;
    }
    if third_party.is_empty() && !words.contains('.') {
        parts.push(Segment::Text(words.to_string()));
        return;
    }
    let mut plain_start = 0usize;
    let mut i = 0usize;
    let bytes = words.as_bytes();
    while i < words.len() {
        // Advance over whitespace or over a single non-whitespace word.
        let ch = words[i..].chars().next().unwrap();
        let is_ws = ch.is_whitespace();
        let start = i;
        i += ch.len_utf8();
        while i < words.len() {
            let c = words[i..].chars().next().unwrap();
            if c.is_whitespace() != is_ws {
                break;
            }
            i += c.len_utf8();
        }
        if is_ws {
            continue;
        }
        let word = &words[start..i];
        if let Some(e) = third_party.get(word) {
            if start > plain_start {
                parts.push(Segment::Text(words[plain_start..start].to_string()));
            }
            parts.push(Segment::Emote(EmoteSegment {
                name: word.to_string(),
                url: e.url.clone(),
                animated: e.animated,
                twitch_id: None,
                provider: e.provider.clone().into(),
            }));
            plain_start = i;
        } else if bytes[start..i].contains(&b'.') && is_link(word) {
            if start > plain_start {
                parts.push(Segment::Text(words[plain_start..start].to_string()));
            }
            parts.push(Segment::Link(word.to_string()));
            plain_start = i;
        }
    }
    if plain_start < words.len() {
        parts.push(Segment::Text(words[plain_start..].to_string()));
    }
}

/// Port of bolli `chat/parse.ts` `LINK` detector.
fn is_link(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return word.len() > 8;
    }
    if let Some(rest) = lower.strip_prefix("www.") {
        return rest.split('.').filter(|s| !s.is_empty()).count() >= 2;
    }
    let host = lower.split('/').next().unwrap_or("");
    let mut labels = host.split('.').peekable();
    let mut count = 0usize;
    let mut last = "";
    while let Some(lbl) = labels.next() {
        if lbl.is_empty() || !lbl.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return false;
        }
        count += 1;
        last = lbl;
    }
    count >= 2 && LINK_TLDS.contains(&last)
}

fn parse_badges(line: &IrcLine) -> Vec<Badge> {
    let Some(raw) = line.raw_tag("badges") else {
        return Vec::new();
    };
    raw.split(',')
        .filter_map(|b| {
            let (set_id, version) = b.split_once('/')?;
            if set_id.is_empty() {
                return None;
            }
            Some(Badge { set_id: set_id.to_string(), version: version.to_string() })
        })
        .collect()
}

fn parse_reply(line: &IrcLine) -> Option<Reply> {
    let parent_msg_id = line.raw_tag("reply-parent-msg-id")?.to_string();
    let parent_user_login = line.tag_value("reply-parent-user-login");
    let parent_display_name = {
        let d = line.tag_value("reply-parent-display-name");
        if d.trim().is_empty() { parent_user_login.clone() } else { d.trim().to_string() }
    };
    let parent_msg_body = line.tag_value("reply-parent-msg-body");
    Some(Reply { parent_msg_id, parent_user_login, parent_display_name, parent_msg_body })
}

fn names_of(line: &IrcLine, login: &str) -> (String, String) {
    let display = {
        let d = line.tag_value("display-name");
        let t = d.trim();
        if t.is_empty() { login.to_string() } else { t.to_string() }
    };
    let shown = if display.to_lowercase() != login.to_lowercase() && !login.is_empty() {
        format!("{display} ({login})")
    } else {
        display.clone()
    };
    (display, shown)
}

/// Parses one raw IRC line into a [`ChatEvent`] (returns `None` for lines such as `CAP`, `002..375`, `PART`).
pub fn parse_event(raw_line: &str, third_party: &HashMap<String, Emote>) -> Option<ChatEvent> {
    let line = parse_irc_line(raw_line)?;
    parse_irc_event(&line, third_party)
}

/// Parses an already-split [`IrcLine`] into a [`ChatEvent`].
pub fn parse_irc_event(line: &IrcLine, third_party: &HashMap<String, Emote>) -> Option<ChatEvent> {
    match line.command.as_str() {
        "PING" => Some(ChatEvent::Ping(line.params.first().cloned().unwrap_or_else(|| "tmi.twitch.tv".into()))),
        "PONG" => Some(ChatEvent::Pong(line.params.first().cloned().unwrap_or_default())),
        "RECONNECT" => Some(ChatEvent::Reconnect),
        "376" => Some(ChatEvent::Welcome),
        "JOIN" => Some(ChatEvent::Joined(line.channel())),
        "PRIVMSG" => Some(ChatEvent::Message(parse_privmsg_event(line, third_party)?)),
        "USERNOTICE" => Some(ChatEvent::UserNotice(parse_usernotice(line, third_party))),
        "CLEARCHAT" => Some(ChatEvent::ClearChat(parse_clearchat(line))),
        "CLEARMSG" => Some(ChatEvent::ClearMsg(parse_clearmsg(line)?)),
        "ROOMSTATE" => Some(ChatEvent::RoomState(parse_roomstate(line))),
        "NOTICE" => Some(ChatEvent::Notice(parse_notice(line))),
        _ => None,
    }
}

fn parse_privmsg_event(line: &IrcLine, third_party: &HashMap<String, Emote>) -> Option<ChatMessage> {
    let raw_text = line.params.get(1)?.as_str();
    let (is_action, text) = if let Some(inner) = raw_text.strip_prefix("\u{1}ACTION ") {
        (true, inner.strip_suffix('\u{1}').unwrap_or(inner))
    } else {
        (false, raw_text)
    };
    let login = line.login();
    let (display_name, shown_name) = names_of(line, &login);
    let raw_color = line.raw_tag("color").and_then(valid_color);
    let color = readable_color(raw_color.as_deref().unwrap_or(""));
    let action_color = is_action.then(|| raw_color.clone().unwrap_or_else(|| DEFAULT_COLOR.to_string()));
    let emotes_tag = line.raw_tag("emotes").unwrap_or("");
    let parts = segment_text(text, emotes_tag, third_party);

    Some(ChatMessage {
        id: line.raw_tag("id").unwrap_or_default().to_string(),
        channel: line.channel(),
        login,
        display_name,
        shown_name,
        color,
        raw_color,
        badges: parse_badges(line),
        parts,
        is_action,
        action_color,
        reply: parse_reply(line),
        bits: line.raw_tag("bits").and_then(|b| b.parse().ok()),
        user_id: line.raw_tag("user-id").map(str::to_string),
        tmi_sent_ts: line.raw_tag("tmi-sent-ts").and_then(|t| t.parse().ok()),
    })
}

fn parse_usernotice(line: &IrcLine, third_party: &HashMap<String, Emote>) -> UserNotice {
    let msg_id = line.raw_tag("msg-id").unwrap_or_default();
    let kind = NoticeKind::from_msg_id(msg_id);
    let login = line.login();
    let (_, shown_name) = names_of(line, &login);
    let color = readable_color(line.raw_tag("color").unwrap_or(""));
    let system_msg = line.tag_value("system-msg");
    let cumulative_months = line.raw_tag("msg-param-cumulative-months").and_then(|m| m.parse().ok());
    let sub_plan = line.raw_tag("msg-param-sub-plan").map(unescape_tag);
    let viewer_count = line.raw_tag("msg-param-viewerCount").and_then(|v| v.parse().ok());
    let announcement_color = line.raw_tag("msg-param-color").map(str::to_string);
    let part_of_gift_bomb = line.raw_tag("msg-param-community-gift-id").is_some()
        && matches!(kind, NoticeKind::SubGift | NoticeKind::AnonSubGift);

    // Exact bolli `noticeOf` wording for subs/resubs; Twitch's `system-msg` for gifts, raids, announcements.
    let notice_parts = match kind {
        NoticeKind::Sub | NoticeKind::Resub => {
            if sub_plan.as_deref() == Some("Prime") {
                vec![
                    Segment::Text(format!("{login} just subscribed with ")),
                    Segment::Highlight("Prime".to_string()),
                    Segment::Text("!".to_string()),
                ]
            } else if matches!(kind, NoticeKind::Resub) && cumulative_months.unwrap_or(0) > 1 {
                vec![Segment::Text(format!("{login} subscribed for {} months in a row!", cumulative_months.unwrap()))]
            } else {
                vec![Segment::Text(format!("{login} just subscribed!"))]
            }
        }
        NoticeKind::Announcement if system_msg.is_empty() => vec![Segment::Text("Announcement".to_string())],
        _ => {
            if system_msg.is_empty() {
                Vec::new()
            } else {
                vec![Segment::Text(system_msg.clone())]
            }
        }
    };

    let parts = match line.params.get(1).filter(|s| !s.is_empty()) {
        Some(text) => segment_text(text, line.raw_tag("emotes").unwrap_or(""), third_party),
        None => Vec::new(),
    };

    UserNotice {
        id: line.raw_tag("id").unwrap_or_default().to_string(),
        channel: line.channel(),
        kind,
        login,
        shown_name,
        color,
        system_msg,
        notice_parts,
        parts,
        cumulative_months,
        sub_plan,
        viewer_count,
        announcement_color,
        part_of_gift_bomb,
        user_id: line.raw_tag("user-id").map(str::to_string),
        tmi_sent_ts: line.raw_tag("tmi-sent-ts").and_then(|t| t.parse().ok()),
    }
}

fn parse_clearchat(line: &IrcLine) -> ClearChat {
    let target_login = line.params.get(1).filter(|s| !s.is_empty()).cloned();
    let ban_duration = line.raw_tag("ban-duration").and_then(|d| d.parse().ok());
    let status_text = match (&target_login, ban_duration) {
        (Some(u), Some(d)) => format!("{u} has been timed out for {d} seconds."),
        (Some(u), None) => format!("{u} has been banned."),
        (None, _) => String::new(),
    };
    ClearChat { channel: line.channel(), target_login, ban_duration, status_text }
}

fn parse_clearmsg(line: &IrcLine) -> Option<ClearMsg> {
    let target_msg_id = line.raw_tag("target-msg-id")?.to_string();
    Some(ClearMsg { channel: line.channel(), target_msg_id, login: line.raw_tag("login").unwrap_or_default().to_string() })
}

fn parse_roomstate(line: &IrcLine) -> RoomState {
    let bool_tag = |k: &str| line.raw_tag(k).map(|v| v == "1");
    RoomState {
        channel: line.channel(),
        room_id: line.raw_tag("room-id").map(str::to_string),
        emote_only: bool_tag("emote-only"),
        followers_only: line.raw_tag("followers-only").and_then(|v| v.parse().ok()),
        r9k: bool_tag("r9k"),
        slow: line.raw_tag("slow").and_then(|v| v.parse().ok()),
        subs_only: bool_tag("subs-only"),
    }
}

fn parse_notice(line: &IrcLine) -> Notice {
    let message = line.params.get(1).cloned().unwrap_or_default();
    let auth_refused = matches!(message.as_str(), "Login authentication failed" | "Improperly formatted auth");
    Notice { channel: line.channel(), msg_id: line.raw_tag("msg-id").map(str::to_string), message, auth_refused }
}

// ---------------------------------------------------------------------------
// Username color readability (`chat/parse.ts` `readableColor`)
// ---------------------------------------------------------------------------

/// Validates `#rrggbb` and returns lowercase `#rrggbb`.
pub fn valid_color(color: &str) -> Option<String> {
    let b = color.as_bytes();
    if b.len() == 7 && b[0] == b'#' && b[1..].iter().all(|c| c.is_ascii_hexdigit()) {
        Some(color.to_ascii_lowercase())
    } else {
        None
    }
}

/// Adjusts a Twitch username color for ≥ 4.5:1 WCAG contrast on `#0f0e11` (exact port of bolli
/// `chat/parse.ts` `readableColor`). Missing or invalid colors return `DEFAULT_COLOR` (`#efeff1`).
pub fn readable_color(color: &str) -> String {
    let Some(sent) = valid_color(color) else {
        return DEFAULT_COLOR.to_string();
    };
    let r = u8::from_str_radix(&sent[1..3], 16).unwrap_or(0);
    let g = u8::from_str_radix(&sent[3..5], 16).unwrap_or(0);
    let b = u8::from_str_radix(&sent[5..7], 16).unwrap_or(0);
    if r < DARK_THRESHOLD && g < DARK_THRESHOLD && b < DARK_THRESHOLD {
        return DARK_GREY.to_string();
    }
    let mut rgb = [r as f64, g as f64, b as f64];
    let page_lum = luminance(PAGE_RGB);
    for _ in 0..LIGHTNESS_STEPS {
        if contrast(rgb, page_lum) >= MIN_CONTRAST {
            break;
        }
        let mut lab = to_lab(rgb);
        lab[0] *= 1.1;
        rgb = from_lab(lab);
    }
    format!("#{:02x}{:02x}{:02x}", rgb[0].round() as u8, rgb[1].round() as u8, rgb[2].round() as u8)
}

fn wcag_linear(c: f64) -> f64 {
    let v = c / 255.0;
    if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn srgb_linear(c: f64) -> f64 {
    let v = c / 255.0;
    if v > 0.04045 { ((v + 0.055) / 1.055).powf(2.4) } else { v / 12.92 }
}

fn luminance(rgb: [f64; 3]) -> f64 {
    0.2126 * wcag_linear(rgb[0]) + 0.7152 * wcag_linear(rgb[1]) + 0.0722 * wcag_linear(rgb[2])
}

fn contrast(rgb: [f64; 3], page_lum: f64) -> f64 {
    let a = luminance(rgb) + 0.05;
    let b = page_lum + 0.05;
    if a > b { a / b } else { b / a }
}

fn lab_f(t: f64) -> f64 {
    if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 }
}

fn to_lab(rgb: [f64; 3]) -> [f64; 3] {
    let (r, g, b) = (srgb_linear(rgb[0]), srgb_linear(rgb[1]), srgb_linear(rgb[2]));
    let x = lab_f((0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047);
    let y = lab_f(0.2126 * r + 0.7152 * g + 0.0722 * b);
    let z = lab_f((0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883);
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

fn gamma(v: f64) -> f64 {
    let g = if v > 0.0031308 { 1.055 * v.powf(1.0 / 2.4) - 0.055 } else { 12.92 * v };
    255.0 * g.clamp(0.0, 1.0)
}

fn from_lab(lab: [f64; 3]) -> [f64; 3] {
    let (y, fy) = if lab[0] <= 8.0 {
        let y = lab[0] / 903.3;
        (y, 7.787 * y + 16.0 / 116.0)
    } else {
        let fy = (lab[0] + 16.0) / 116.0;
        (fy * fy * fy, fy)
    };
    let x = 0.95047 * (lab[1] / 500.0 + fy).powi(3);
    let z = 1.08883 * (fy - lab[2] / 200.0).powi(3);
    [
        gamma(3.2406 * x - 1.5372 * y - 0.4986 * z),
        gamma(-0.9689 * x + 1.8758 * y + 0.0415 * z),
        gamma(0.0557 * x - 0.2040 * y + 1.0570 * z),
    ]
}

// ---------------------------------------------------------------------------
// Reconnection & keepalive state machine (`chat/connection.ts`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnPhase {
    Disconnected,
    Connecting,
    Joined,
    WaitingRetry { retry_at_ms: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnAction {
    /// Open a new WebSocket connection (as guest when `force_guest` is true).
    Connect { force_guest: bool },
    /// Send `JOIN #<channel>` after receiving IRC `376`.
    SendJoin,
    /// Send `PONG :<arg>` in reply to a server `PING`.
    SendPong(String),
    /// Send our own keepalive `PING`.
    SendPing,
    /// Drop the current socket and reconnect according to backoff (or immediately when `immediate`).
    DropAndReconnect { reason: &'static str, immediate: bool },
}

/// Pure, time-driven IRC connection state machine ported from bolli `chat/connection.ts`:
/// - `CONNECT_MS` (15 s) timeout waiting for `JOIN`
/// - `PING_MS` (~5 min) + `SILENCE_MS` keepalive, `PONG_MS` (10 s) response deadline
/// - `RECONNECT` handling
/// - `NOTICE` auth failure fallback to guest
/// - linear backoff `min(1 s + 2 s * attempts, 30 s) + jitter`
#[derive(Debug, Clone)]
pub struct ConnState {
    pub phase: ConnPhase,
    pub attempts: u32,
    pub with_account: bool,
    pub auth_refused: bool,
    retry_jitter_ms: u64,
    ping_jitter_ms: u64,
    connect_deadline_ms: Option<u64>,
    next_ping_ms: Option<u64>,
    pong_deadline_ms: Option<u64>,
    last_data_ms: u64,
}

impl ConnState {
    pub fn new(retry_jitter_ms: u64, ping_jitter_ms: u64) -> Self {
        Self {
            phase: ConnPhase::Disconnected,
            attempts: 0,
            with_account: false,
            auth_refused: false,
            retry_jitter_ms: retry_jitter_ms % (RETRY_JITTER_MS + 1),
            ping_jitter_ms: ping_jitter_ms % (PING_JITTER_MS + 1),
            connect_deadline_ms: None,
            next_ping_ms: None,
            pong_deadline_ms: None,
            last_data_ms: 0,
        }
    }

    /// Computes the backoff delay for the current `attempts` count (`connection.ts` line 350).
    pub fn backoff_ms(&self) -> u64 {
        (RETRY_MS + RETRY_STEP_MS * (self.attempts as u64)).min(RETRY_MAX_MS) + self.retry_jitter_ms
    }

    /// Call once a WebSocket connection has opened and CAP/PASS/NICK/USER have been sent.
    pub fn on_open(&mut self, now_ms: u64, with_account: bool) {
        self.phase = ConnPhase::Connecting;
        self.with_account = with_account;
        self.connect_deadline_ms = Some(now_ms + CONNECT_MS);
        self.next_ping_ms = None;
        self.pong_deadline_ms = None;
        self.last_data_ms = now_ms;
    }

    /// Call whenever any frame arrives from the server.
    pub fn on_data(&mut self, now_ms: u64) {
        self.last_data_ms = now_ms;
    }

    /// Call on socket close / I/O error / connect failure; transitions to `WaitingRetry`.
    pub fn on_drop(&mut self, now_ms: u64) -> u64 {
        self.connect_deadline_ms = None;
        self.next_ping_ms = None;
        self.pong_deadline_ms = None;
        self.attempts = self.attempts.saturating_add(1);
        let delay = self.backoff_ms();
        self.phase = ConnPhase::WaitingRetry { retry_at_ms: now_ms + delay };
        delay
    }

    /// Processes a parsed [`ChatEvent`] and returns any protocol/connection action required.
    pub fn on_event(&mut self, ev: &ChatEvent, now_ms: u64) -> Option<ConnAction> {
        self.last_data_ms = now_ms;
        match ev {
            ChatEvent::Ping(arg) => Some(ConnAction::SendPong(arg.clone())),
            ChatEvent::Pong(_) => {
                self.pong_deadline_ms = None;
                self.next_ping_ms = Some(now_ms + PING_MS + self.ping_jitter_ms);
                None
            }
            ChatEvent::Welcome => Some(ConnAction::SendJoin),
            ChatEvent::Joined(_) => {
                if self.phase != ConnPhase::Joined {
                    self.phase = ConnPhase::Joined;
                    self.attempts = 0;
                    self.connect_deadline_ms = None;
                    self.pong_deadline_ms = None;
                    self.next_ping_ms = Some(now_ms + PING_MS + self.ping_jitter_ms);
                }
                None
            }
            ChatEvent::Reconnect => Some(ConnAction::DropAndReconnect { reason: "server RECONNECT", immediate: false }),
            ChatEvent::Notice(n) if n.auth_refused && self.phase == ConnPhase::Connecting => {
                if self.with_account {
                    self.auth_refused = true;
                    Some(ConnAction::DropAndReconnect { reason: "auth refused, falling back to guest", immediate: true })
                } else {
                    Some(ConnAction::DropAndReconnect { reason: "guest auth refused", immediate: false })
                }
            }
            _ => None,
        }
    }

    /// Periodic tick (e.g. every ~1 s) to drive retry timers, connect timeout, PING and PONG deadlines.
    pub fn tick(&mut self, now_ms: u64) -> Option<ConnAction> {
        match self.phase {
            ConnPhase::Disconnected => Some(ConnAction::Connect { force_guest: self.auth_refused }),
            ConnPhase::WaitingRetry { retry_at_ms } => {
                if now_ms >= retry_at_ms {
                    Some(ConnAction::Connect { force_guest: self.auth_refused })
                } else {
                    None
                }
            }
            ConnPhase::Connecting => {
                if self.connect_deadline_ms.is_some_and(|d| now_ms >= d) {
                    Some(ConnAction::DropAndReconnect { reason: "connect timeout", immediate: false })
                } else {
                    None
                }
            }
            ConnPhase::Joined => {
                if self.pong_deadline_ms.is_some_and(|d| now_ms >= d) {
                    self.pong_deadline_ms = None;
                    return Some(ConnAction::DropAndReconnect { reason: "PONG timeout", immediate: false });
                }
                let due_ping = self.next_ping_ms.is_some_and(|t| now_ms >= t);
                let silent = now_ms.saturating_sub(self.last_data_ms) >= SILENCE_MS;
                if self.pong_deadline_ms.is_none() && (due_ping || silent) {
                    self.next_ping_ms = None;
                    self.pong_deadline_ms = Some(now_ms + PONG_MS);
                    return Some(ConnAction::SendPing);
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_third_party() -> HashMap<String, Emote> {
        let mut m = HashMap::new();
        m.insert(
            "KEKW".into(),
            Emote { provider: Provider::SevenTv, url: "https://cdn.7tv.app/emote/abc/2x.webp".into(), animated: false },
        );
        m.insert(
            "catJAM".into(),
            Emote { provider: Provider::Bttv, url: "https://cdn.betterttv.net/emote/def/2x.webp".into(), animated: true },
        );
        m
    }

    #[test]
    fn emoji_before_twitch_emote_uses_code_point_offsets() {
        let third = sample_third_party();
        // 🔥 = 1 code point (4 UTF-8 bytes), 😂 = 1 code point (4 UTF-8 bytes), ' ' = cp 2, "Kappa" = cp 3..=7
        let parts = segment_text("🔥🔥 Kappa KEKW https://twitch.tv", "25:3-7", &third);
        assert_eq!(
            parts,
            vec![
                Segment::Text("🔥🔥 ".into()),
                Segment::Emote(EmoteSegment {
                    name: "Kappa".into(),
                    url: "https://static-cdn.jtvnw.net/emoticons/v2/25/default/dark/2.0".into(),
                    animated: false,
                    twitch_id: Some("25".into()),
                    provider: EmoteProvider::Twitch,
                }),
                Segment::Text(" ".into()),
                Segment::Emote(EmoteSegment {
                    name: "KEKW".into(),
                    url: "https://cdn.7tv.app/emote/abc/2x.webp".into(),
                    animated: false,
                    twitch_id: None,
                    provider: EmoteProvider::SevenTv,
                }),
                Segment::Text(" ".into()),
                Segment::Link("https://twitch.tv".into()),
            ]
        );
    }

    #[test]
    fn readable_color_defaults_dark_and_lifts_low_contrast() {
        assert_eq!(readable_color(""), DEFAULT_COLOR);
        assert_eq!(readable_color("notacolor"), DEFAULT_COLOR);
        assert_eq!(readable_color("#000000"), DARK_GREY);
        assert_eq!(readable_color("#1a1a1a"), DARK_GREY);
        // Dark blue #0000ff has very low contrast against #0f0e11 -> must be lightened to >= 4.5:1.
        let lifted = readable_color("#0000ff");
        assert_ne!(lifted, "#0000ff");
        let r = u8::from_str_radix(&lifted[1..3], 16).unwrap() as f64;
        let g = u8::from_str_radix(&lifted[3..5], 16).unwrap() as f64;
        let b = u8::from_str_radix(&lifted[5..7], 16).unwrap() as f64;
        assert!(contrast([r, g, b], luminance(PAGE_RGB)) >= MIN_CONTRAST - 0.1);
        // Bright green #00ff00 already passes contrast -> unchanged.
        assert_eq!(readable_color("#00ff00"), "#00ff00");
    }

    #[test]
    fn connection_state_machine_backoff_ping_pong_reconnect_and_auth() {
        let mut st = ConnState::new(0, 0);
        assert_eq!(st.tick(0), Some(ConnAction::Connect { force_guest: false }));
        st.on_open(100, true);
        assert_eq!(st.phase, ConnPhase::Connecting);

        // Welcome -> JOIN, JOIN -> Joined.
        assert_eq!(st.on_event(&ChatEvent::Welcome, 200), Some(ConnAction::SendJoin));
        assert_eq!(st.on_event(&ChatEvent::Joined("channel_d".into()), 300), None);
        assert_eq!(st.phase, ConnPhase::Joined);
        assert_eq!(st.attempts, 0);

        // Server PING -> PONG.
        assert_eq!(st.on_event(&ChatEvent::Ping("tmi.twitch.tv".into()), 5_000), Some(ConnAction::SendPong("tmi.twitch.tv".into())));

        // Our keepalive PING after PING_MS (300_000 ms from join at 300 -> 300_300).
        assert_eq!(st.tick(300_299), None);
        assert_eq!(st.tick(300_300), Some(ConnAction::SendPing));
        // PONG arrives in time -> clears pong deadline.
        assert_eq!(st.on_event(&ChatEvent::Pong("tmi.twitch.tv".into()), 300_500), None);
        assert_eq!(st.tick(315_000), None);

        // Next PING has no PONG -> drops after PONG_MS (10_000 ms).
        assert_eq!(st.tick(600_500), Some(ConnAction::SendPing));
        assert_eq!(
            st.tick(610_500),
            Some(ConnAction::DropAndReconnect { reason: "PONG timeout", immediate: false })
        );

        // Linear backoff: attempt 1 -> 3s, attempt 2 -> 5s, capped at 30s.
        assert_eq!(st.on_drop(610_500), 3_000);
        assert_eq!(st.tick(613_499), None);
        assert_eq!(st.tick(613_500), Some(ConnAction::Connect { force_guest: false }));
        assert_eq!(st.on_drop(613_500), 5_000);
        for _ in 0..20 {
            st.on_drop(700_000);
        }
        assert_eq!(st.backoff_ms(), RETRY_MAX_MS);

        // RECONNECT from server triggers DropAndReconnect.
        st.on_open(800_000, false);
        st.on_event(&ChatEvent::Joined("x".into()), 800_100);
        assert_eq!(
            st.on_event(&ChatEvent::Reconnect, 801_000),
            Some(ConnAction::DropAndReconnect { reason: "server RECONNECT", immediate: false })
        );

        // Auth refused with account -> falls back to guest immediately.
        let mut st2 = ConnState::new(0, 0);
        st2.on_open(0, true);
        let notice = ChatEvent::Notice(Notice {
            channel: "*".into(),
            msg_id: None,
            message: "Login authentication failed".into(),
            auth_refused: true,
        });
        assert_eq!(
            st2.on_event(&notice, 100),
            Some(ConnAction::DropAndReconnect { reason: "auth refused, falling back to guest", immediate: true })
        );
        assert!(st2.auth_refused);
    }

    #[test]
    fn parse_real_irc_fixture_suite() {
        let third = sample_third_party();
        let raw = include_str!("../tests/fixtures/irc_real.txt");
        let lines: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')).collect();
        assert!(lines.len() >= 10, "expected at least 10 IRC lines, got {}", lines.len());

        let (mut msgs, mut with_emote, mut emoji_before_emote, mut replies, mut actions, mut bits_n) = (0, 0, 0, 0, 0, 0);
        let (mut subs, mut raids, mut announcements, mut clearmsgs, mut clearchats, mut roomstates, mut notices) = (0, 0, 0, 0, 0, 0, 0);

        for l in lines {
            let ev = parse_event(l, &third).unwrap_or_else(|| panic!("failed to parse line: {l}"));
            match ev {
                ChatEvent::Message(m) => {
                    msgs += 1;
                    assert!(!m.login.is_empty());
                    assert!(m.color.starts_with('#'));
                    let has_tw_emote = m.parts.iter().any(|p| matches!(p, Segment::Emote(e) if e.provider == EmoteProvider::Twitch));
                    if has_tw_emote {
                        with_emote += 1;
                        if let Some(Segment::Text(t)) = m.parts.first() {
                            if t.chars().any(|c| (c as u32) > 0xFFFF) {
                                emoji_before_emote += 1;
                            }
                        }
                    }
                    if m.reply.is_some() {
                        replies += 1;
                    }
                    if m.is_action {
                        actions += 1;
                    }
                    if m.bits.is_some() {
                        bits_n += 1;
                    }
                }
                ChatEvent::UserNotice(u) => match u.kind {
                    NoticeKind::Sub | NoticeKind::Resub => {
                        subs += 1;
                        assert!(!u.notice_parts.is_empty());
                    }
                    NoticeKind::Raid => {
                        raids += 1;
                        assert!(!u.notice_parts.is_empty());
                    }
                    NoticeKind::Announcement => {
                        announcements += 1;
                    }
                    _ => {}
                },
                ChatEvent::ClearMsg(c) => {
                    clearmsgs += 1;
                    assert!(!c.target_msg_id.is_empty());
                }
                ChatEvent::ClearChat(c) => {
                    clearchats += 1;
                    if c.target_login.is_some() {
                        assert!(!c.status_text.is_empty());
                    }
                }
                ChatEvent::RoomState(_) => roomstates += 1,
                ChatEvent::Notice(_) => notices += 1,
                _ => {}
            }
        }
        assert!(msgs >= 5, "msgs={msgs}");
        assert!(with_emote >= 2, "with_emote={with_emote}");
        assert!(emoji_before_emote >= 1, "emoji_before_emote={emoji_before_emote}");
        assert!(replies >= 1, "replies={replies}");
        assert!(actions >= 1, "actions={actions}");
        assert!(bits_n >= 1, "bits_n={bits_n}");
        assert!(subs >= 1, "subs={subs}");
        assert!(raids >= 1, "raids={raids}");
        assert!(announcements >= 1, "announcements={announcements}");
        assert!(clearmsgs >= 1, "clearmsgs={clearmsgs}");
        assert!(clearchats >= 1, "clearchats={clearchats}");
        assert!(roomstates >= 1, "roomstates={roomstates}");
        assert!(notices >= 1, "notices={notices}");
    }

    #[test]
    fn malformed_max_usize_emote_span_does_not_panic() {
        let tag = format!("25:1-{}", usize::MAX);
        let parts = segment_text("hi Kappa", &tag, &HashMap::new());
        assert!(!parts.is_empty());
    }
}
