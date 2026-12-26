//! Compile-time translation catalog: English strings are the lookup keys (modeled after Stremio Origin
//! `src/core/i18n.c` and its `es.player.json` catalogs, where the key is the English text itself).
//! English is the implicit fallback: missing keys return the English input unchanged.
//! Lookups use binary search over a sorted static slice with zero heap allocation for [`tr`].

mod es_es;
mod fr;
mod ru;

use std::sync::atomic::{AtomicU8, Ordering};

/// Supported UI languages.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En = 0,
    EsEs = 1,
    Ru = 2,
    Fr = 3,
}

impl Lang {
    /// Display name of the language in its own script (never passed through `tr`).
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::EsEs => "Español (España)",
            Lang::Ru => "Русский (beta)",
            Lang::Fr => "Français (beta)",
        }
    }
}

/// Grammatical plural category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plural {
    One,
    Few,
    Many,
}

/// Russian CLDR plural rule: 1, 21, 31... -> One; 2..4, 22..24... -> Few; 0, 5..20, 11..14, 111... -> Many.
pub fn plural_ru(n: u64) -> Plural {
    let m10 = n % 10;
    let m100 = n % 100;
    if m10 == 1 && m100 != 11 {
        Plural::One
    } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
        Plural::Few
    } else {
        Plural::Many
    }
}

/// French CLDR plural rule: 0 and 1 -> One; 2+ -> Many.
pub fn plural_fr(n: u64) -> Plural {
    if n <= 1 {
        Plural::One
    } else {
        Plural::Many
    }
}

static LANG: AtomicU8 = AtomicU8::new(Lang::En as u8);

/// Sets the active UI language globally.
pub fn set(l: Lang) {
    LANG.store(l as u8, Ordering::Relaxed);
}

/// Returns the active UI language.
pub fn get() -> Lang {
    match LANG.load(Ordering::Relaxed) {
        1 => Lang::EsEs,
        2 => Lang::Ru,
        3 => Lang::Fr,
        _ => Lang::En,
    }
}

fn table(l: Lang) -> &'static [(&'static str, &'static str)] {
    match l {
        Lang::En => &[],
        Lang::EsEs => es_es::ES_ES,
        Lang::Ru => ru::RU,
        Lang::Fr => fr::FR,
    }
}

fn lookup(tbl: &'static [(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    tbl.binary_search_by(|(k, _)| (*k).cmp(key)).ok().map(|i| tbl[i].1)
}

/// Translates a static English UI string into `lang`, falling back to `en`.
pub fn tr_for(lang: Lang, en: &'static str) -> &'static str {
    let tbl = table(lang);
    if tbl.is_empty() {
        return en;
    }
    lookup(tbl, en).unwrap_or(en)
}

/// Translates a static English UI string into the active language, falling back to `en`.
pub fn tr(en: &'static str) -> &'static str {
    tr_for(get(), en)
}

fn format_tpl(tpl: &str, args: &[&str]) -> String {
    let extra: usize = args.iter().map(|a| a.len()).sum();
    let mut out = String::with_capacity(tpl.len() + extra);
    let bytes = tpl.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 && j < bytes.len() && bytes[j] == b'}' {
                if let Ok(idx) = tpl[i + 1..j].parse::<usize>() {
                    if let Some(arg) = args.get(idx) {
                        out.push_str(arg);
                        i = j + 1;
                        continue;
                    }
                }
            }
        }
        let ch = tpl[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Translates a template string for `lang` and substitutes `{0}`, `{1}`, ... in a single pass.
pub fn trf_for(lang: Lang, en: &'static str, args: &[&str]) -> String {
    format_tpl(tr_for(lang, en), args)
}

/// Translates a template string and substitutes `{0}`, `{1}`, ... in a single pass.
pub fn trf(en: &'static str, args: &[&str]) -> String {
    trf_for(get(), en, args)
}

/// Translates a pluralized template string for `lang` using `n` to pick the grammatical form
/// (`one`, `few` for Russian via `RU_FEW`, or `other`) and substitutes `{0}`, `{1}`, ...
pub fn trn_for(lang: Lang, one: &'static str, other: &'static str, n: u64, args: &[&str]) -> String {
    let tpl = match lang {
        Lang::En | Lang::EsEs => tr_for(lang, if n == 1 { one } else { other }),
        Lang::Fr => tr_for(lang, if plural_fr(n) == Plural::One { one } else { other }),
        Lang::Ru => match plural_ru(n) {
            Plural::One => tr_for(lang, one),
            Plural::Few => lookup(ru::RU_FEW, other).unwrap_or_else(|| tr_for(lang, other)),
            Plural::Many => tr_for(lang, other),
        },
    };
    format_tpl(tpl, args)
}

/// Translates a pluralized template string for the active language.
pub fn trn(one: &'static str, other: &'static str, n: u64, args: &[&str]) -> String {
    trn_for(get(), one, other, n, args)
}

/// Maps a BCP-47 locale tag (e.g. `"es-ES"`, `"ru-RU"`, `"fr-CA"`, `"en-US"`) to a supported [`Lang`].
pub fn from_locale(tag: &str) -> Lang {
    let t = tag.trim();
    let matches_prefix = |code: &[u8; 2]| {
        (t.len() == 2 && t.as_bytes().eq_ignore_ascii_case(code))
            || (t.len() >= 3 && t.as_bytes()[..2].eq_ignore_ascii_case(code) && matches!(t.as_bytes()[2], b'-' | b'_'))
    };
    if matches_prefix(b"es") {
        Lang::EsEs
    } else if matches_prefix(b"ru") {
        Lang::Ru
    } else if matches_prefix(b"fr") {
        Lang::Fr
    } else {
        Lang::En
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::Path;

    fn extract_placeholders(s: &str) -> BTreeSet<usize> {
        let mut set = BTreeSet::new();
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'{' {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j > i + 1 && j < bytes.len() && bytes[j] == b'}' {
                    if let Ok(idx) = s[i + 1..j].parse::<usize>() {
                        set.insert(idx);
                        i = j + 1;
                        continue;
                    }
                }
            }
            i += 1;
        }
        set
    }

    fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                collect_rs_files(&p, out);
            } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(p);
            }
        }
    }

    /// Reads a Rust string literal starting right after its opening `"`, returning `(value, next_index)`.
    fn read_str_literal(src: &str, start: usize) -> Option<(String, usize)> {
        let bytes = src.as_bytes();
        let mut j = start;
        let mut out = String::new();
        while j < bytes.len() {
            if bytes[j] == b'\\' && j + 1 < bytes.len() {
                match bytes[j + 1] {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'n' => out.push('\n'),
                    b't' => out.push('\t'),
                    b'r' => out.push('\r'),
                    other => {
                        out.push('\\');
                        out.push(other as char);
                    }
                }
                j += 2;
            } else if bytes[j] == b'"' {
                return Some((out, j + 1));
            } else {
                let ch = src[j..].chars().next().unwrap();
                out.push(ch);
                j += ch.len_utf8();
            }
        }
        None
    }

    /// Extracts string literals passed to `tr("...")`, `trf("...")`, and both literals of `trn("one", "other", ...)`.
    fn extract_tr_keys(src: &str) -> (Vec<String>, Vec<(String, String)>) {
        let mut keys = Vec::new();
        let mut trn_pairs = Vec::new();
        let bytes = src.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            // Skip line comments.
            if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            let kind = if bytes[i..].starts_with(b"tr(") {
                Some((3usize, false))
            } else if bytes[i..].starts_with(b"trf(") {
                Some((4usize, false))
            } else if bytes[i..].starts_with(b"trn(") {
                Some((4usize, true))
            } else if bytes[i..].starts_with(b"trn_for(") {
                // Skip `lang,` argument before first literal if present.
                let prev_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                if !prev_ident {
                    let mut k = i + 8;
                    while k < bytes.len() && bytes[k] != b',' && bytes[k] != b')' {
                        k += 1;
                    }
                    if k < bytes.len() && bytes[k] == b',' {
                        k += 1;
                        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                            k += 1;
                        }
                        if k < bytes.len() && bytes[k] == b'"' {
                            if let Some((one, next)) = read_str_literal(src, k + 1) {
                                let mut m = next;
                                while m < bytes.len() && (bytes[m] == b',' || bytes[m].is_ascii_whitespace()) {
                                    m += 1;
                                }
                                if m < bytes.len() && bytes[m] == b'"' {
                                    if let Some((other, end)) = read_str_literal(src, m + 1) {
                                        if !one.is_empty() && !other.is_empty() {
                                            keys.push(one.clone());
                                            keys.push(other.clone());
                                            trn_pairs.push((one, other));
                                        }
                                        i = end;
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                }
                None
            } else {
                None
            };
            if let Some((skip, is_trn)) = kind {
                // Ensure `tr(` / `trf(` / `trn(` is not part of a longer identifier like `str(` or `attr(`.
                let prev_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                if !prev_ident {
                    let mut p = i + skip;
                    while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                        p += 1;
                    }
                    if p < bytes.len() && bytes[p] == b'"' {
                        if let Some((first, next)) = read_str_literal(src, p + 1) {
                            if !first.is_empty() {
                                keys.push(first.clone());
                            }
                            if is_trn {
                                let mut m = next;
                                while m < bytes.len() && (bytes[m] == b',' || bytes[m].is_ascii_whitespace()) {
                                    m += 1;
                                }
                                if m < bytes.len() && bytes[m] == b'"' {
                                    if let Some((second, end)) = read_str_literal(src, m + 1) {
                                        if !second.is_empty() {
                                            keys.push(second.clone());
                                            trn_pairs.push((first, second));
                                        }
                                        i = end;
                                        continue;
                                    }
                                }
                            }
                            i = next;
                            continue;
                        }
                    }
                }
            }
            i += 1;
        }
        (keys, trn_pairs)
    }

    fn all_source_files() -> Vec<std::path::PathBuf> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
        let mut files = Vec::new();
        collect_rs_files(&root.join("crates/ot-ui/src"), &mut files);
        collect_rs_files(&root.join("crates/ot-webos/src"), &mut files);
        collect_rs_files(&root.join("crates/ot-android/src"), &mut files);
        collect_rs_files(&root.join("crates/ot-core/src"), &mut files);
        files
            .into_iter()
            .filter(|f| {
                !f.ends_with("i18n.rs")
                    && !f.ends_with("es_es.rs")
                    && !f.ends_with("ru.rs")
                    && !f.ends_with("fr.rs")
            })
            .collect()
    }

    #[test]
    fn table_sorted_unique() {
        for (name, tbl) in [
            ("ES_ES", es_es::ES_ES),
            ("RU", ru::RU),
            ("FR", fr::FR),
            ("RU_FEW", ru::RU_FEW),
        ] {
            for w in tbl.windows(2) {
                assert!(
                    w[0].0 < w[1].0,
                    "{name} must be strictly sorted and unique: {:?} >= {:?}",
                    w[0].0,
                    w[1].0
                );
            }
        }
    }

    #[test]
    fn placeholders_match() {
        for (name, tbl) in [
            ("ES_ES", es_es::ES_ES),
            ("RU", ru::RU),
            ("FR", fr::FR),
            ("RU_FEW", ru::RU_FEW),
        ] {
            for (k, v) in tbl {
                assert_eq!(
                    extract_placeholders(k),
                    extract_placeholders(v),
                    "{name} placeholder mismatch for key {:?} -> {:?}",
                    k,
                    v
                );
            }
        }
    }

    #[test]
    fn ru_few_keys_exist_in_ru_and_trn() {
        let mut trn_others = BTreeSet::new();
        for f in all_source_files() {
            let src = fs::read_to_string(&f).unwrap();
            let (_, pairs) = extract_tr_keys(&src);
            for (_, other) in pairs {
                trn_others.insert(other);
            }
        }
        for (k, _) in ru::RU_FEW {
            assert!(
                lookup(ru::RU, k).is_some(),
                "RU_FEW key {:?} is missing from RU",
                k
            );
            assert!(
                trn_others.contains(*k),
                "RU_FEW key {:?} is not the `other` key of any trn(...) call",
                k
            );
        }
    }

    #[test]
    fn every_tr_key_translated() {
        let files = all_source_files();
        for lang in [Lang::EsEs, Lang::Ru, Lang::Fr] {
            let tbl = table(lang);
            let mut missing = BTreeSet::new();
            for f in &files {
                let src = fs::read_to_string(f).unwrap();
                let (keys, _) = extract_tr_keys(&src);
                for k in keys {
                    if lookup(tbl, &k).is_none() {
                        missing.insert(k);
                    }
                }
            }
            assert!(
                missing.is_empty(),
                "missing {} {:?} translations:\n{}",
                missing.len(),
                lang,
                missing.into_iter().map(|k| format!("  {k:?}")).collect::<Vec<_>>().join("\n")
            );
        }
    }

    #[test]
    fn fallback_returns_key() {
        let unknown = "__untranslated_test_key__";
        assert_eq!(tr_for(Lang::EsEs, unknown), unknown);
        assert_eq!(tr_for(Lang::Ru, unknown), unknown);
        assert_eq!(tr_for(Lang::Fr, unknown), unknown);
        assert_eq!(trf_for(Lang::EsEs, "Hello {0} ({1})", &["world", "2"]), "Hello world (2)");
        assert_eq!(tr_for(Lang::En, "Options"), "Options");
    }

    #[test]
    fn from_locale_maps_supported_languages() {
        assert_eq!(from_locale("es-ES"), Lang::EsEs);
        assert_eq!(from_locale("es-MX"), Lang::EsEs);
        assert_eq!(from_locale("es"), Lang::EsEs);
        assert_eq!(from_locale("ru-RU"), Lang::Ru);
        assert_eq!(from_locale("ru"), Lang::Ru);
        assert_eq!(from_locale("fr-FR"), Lang::Fr);
        assert_eq!(from_locale("fr-CA"), Lang::Fr);
        assert_eq!(from_locale("fr"), Lang::Fr);
        assert_eq!(from_locale("en-US"), Lang::En);
        assert_eq!(from_locale("de-DE"), Lang::En);
        assert_eq!(from_locale(""), Lang::En);
    }

    #[test]
    fn plural_rules_ru_and_fr() {
        assert_eq!(plural_ru(0), Plural::Many);
        assert_eq!(plural_ru(1), Plural::One);
        assert_eq!(plural_ru(2), Plural::Few);
        assert_eq!(plural_ru(5), Plural::Many);
        assert_eq!(plural_ru(11), Plural::Many);
        assert_eq!(plural_ru(12), Plural::Many);
        assert_eq!(plural_ru(14), Plural::Many);
        assert_eq!(plural_ru(21), Plural::One);
        assert_eq!(plural_ru(22), Plural::Few);
        assert_eq!(plural_ru(25), Plural::Many);
        assert_eq!(plural_ru(101), Plural::One);
        assert_eq!(plural_ru(111), Plural::Many);
        assert_eq!(plural_ru(1001), Plural::One);

        assert_eq!(plural_fr(0), Plural::One);
        assert_eq!(plural_fr(1), Plural::One);
        assert_eq!(plural_fr(2), Plural::Many);

        assert_eq!(trn_for(Lang::Ru, "{0} viewer", "{0} viewers", 1, &["1"]), "1 зритель");
        assert_eq!(trn_for(Lang::Ru, "{0} viewer", "{0} viewers", 2, &["2"]), "2 зрителя");
        assert_eq!(trn_for(Lang::Ru, "{0} viewer", "{0} viewers", 5, &["5"]), "5 зрителей");
        assert_eq!(trn_for(Lang::Ru, "{0} viewer", "{0} viewers", 21, &["21"]), "21 зритель");
        assert_eq!(trn_for(Lang::Fr, "{0} viewer", "{0} viewers", 0, &["0"]), "0 spectateur");
        assert_eq!(trn_for(Lang::Fr, "{0} viewer", "{0} viewers", 2, &["2"]), "2 spectateurs");
    }
}
