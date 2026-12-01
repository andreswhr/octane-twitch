//! Emoji as Twemoji pictures (CC-BY 4.0, by URL like the emotes: nothing in the ipk), the way twemoji names them:
//! the code points of the sequence in hex, U+FE0F left out unless the sequence has a joiner. The chat and every
//! other text (titles, names) split their strings with this.

pub fn is_emoji(c: char) -> bool {
    let u = c as u32;
    (0x1F000..=0x1FAFF).contains(&u) || (0x2600..=0x27BF).contains(&u) || (0x2300..=0x23FF).contains(&u) || (0x2B00..=0x2BFF).contains(&u)
}

pub fn has_emoji(s: &str) -> bool {
    s.chars().any(is_emoji)
}

#[derive(Debug, PartialEq)]
pub enum Piece {
    /// Text as it came (spaces kept).
    Text(String),
    /// A Twemoji picture's address.
    Emoji(String),
}

pub fn twemoji_url(seq: &[char]) -> String {
    const ZWJ: char = '\u{200D}';
    const VS16: char = '\u{FE0F}';
    let zwj = seq.contains(&ZWJ);
    let hex: Vec<String> = seq.iter().filter(|c| zwj || **c != VS16).map(|c| format!("{:x}", *c as u32)).collect();
    format!("https://cdn.jsdelivr.net/gh/jdecked/twemoji@15.1.0/assets/72x72/{}.png", hex.join("-"))
}

/// `t` cut into text and emoji, in order.
pub fn split(t: &str) -> Vec<Piece> {
    const ZWJ: char = '\u{200D}';
    const VS16: char = '\u{FE0F}';
    let cs: Vec<char> = t.chars().collect();
    let mut out = Vec::new();
    let mut text = String::new();
    let mut i = 0;
    while i < cs.len() {
        if !is_emoji(cs[i]) {
            text.push(cs[i]);
            i += 1;
            continue;
        }
        let mut seq = vec![cs[i]];
        let regional = (0x1F1E6..=0x1F1FF).contains(&(cs[i] as u32));
        i += 1;
        if regional && i < cs.len() && (0x1F1E6..=0x1F1FF).contains(&(cs[i] as u32)) {
            seq.push(cs[i]);
            i += 1;
        }
        while i < cs.len() {
            let u = cs[i] as u32;
            if cs[i] == VS16 || (0x1F3FB..=0x1F3FF).contains(&u) || u == 0x20E3 {
                seq.push(cs[i]);
                i += 1;
            } else if cs[i] == ZWJ && i + 1 < cs.len() && is_emoji(cs[i + 1]) {
                seq.push(cs[i]);
                seq.push(cs[i + 1]);
                i += 2;
            } else {
                break;
            }
        }
        if !text.is_empty() {
            out.push(Piece::Text(std::mem::take(&mut text)));
        }
        out.push(Piece::Emoji(twemoji_url(&seq)));
    }
    if !text.is_empty() {
        out.push(Piece::Text(text));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(t: &str) -> Vec<String> {
        split(t)
            .into_iter()
            .filter_map(|p| match p {
                Piece::Text(s) if !s.trim().is_empty() => Some(format!("T:{}", s.trim())),
                Piece::Text(_) => None,
                Piece::Emoji(u) => Some(u.rsplit('/').next().unwrap().to_string()),
            })
            .collect()
    }

    #[test]
    fn emoji_names_as_twemoji() {
        assert_eq!(names("hi 🔥🔥 ok"), ["T:hi", "1f525.png", "1f525.png", "T:ok"]);
        assert_eq!(names("❤️"), ["2764.png"]);
        assert_eq!(names("🏳️‍🌈"), ["1f3f3-fe0f-200d-1f308.png"]);
        assert_eq!(names("👍🏽"), ["1f44d-1f3fd.png"]);
        assert_eq!(names("🇪🇸"), ["1f1ea-1f1f8.png"]);
    }
}
