//! Turns folder names, which are often release names, into titles.

use once_cell::sync::Lazy;
use regex::{Captures, Regex};

static RE_BRACKETS: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\[.*?\]|\(.*?\)|\[.*?\)").expect("valid RE_BRACKETS"));
static RE_SEPARATORS: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"[_\.\-~]").expect("valid RE_SEPARATORS"));
static RE_TAGS: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(1080p|720p|480p|2160p|4k|bluray|bdrip|web dl|web-dl|webrip|remux|dual audio|flac[0-9 ]*|aac|avc|hevc|h[ ]?264|h[ ]?265|x264|x265|multisub|lgh|dsnp|opus ?\d|10 ?bit|8 ?bit|s\d{1,2}|s\d{1,2}e\d{1,3}|e\d{1,3})\b")
        .expect("valid RE_TAGS")
});
static RE_TRAILING: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?:\b\d{1,3}\b\s*)+$").expect("valid RE_TRAILING"));
static RE_WHITESPACE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\s+").expect("valid RE_WHITESPACE"));
static RE_YEAR: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\(\d{4}\)$").expect("valid RE_YEAR"));
static RE_SEASON_TAG: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\bs(\d{1,2})(?:e\d{1,3})?\b").expect("valid RE_SEASON_TAG"));

/// The title to show for a folder: "Gurren Lagann" for "Gurren.Lagann.S01.1080p.BluRay-Group".
pub fn display_title(folder_name: &str) -> String {
    // A year can tell a remake from the original.
    let name = RE_BRACKETS.replace_all(folder_name, |found: &Captures| {
        if RE_YEAR.is_match(&found[0]) { found[0].to_string() } else { " ".to_string() }
    });
    let mut name = name.replace('_', " ");
    // Dots stand for spaces only in names without any, unlike in "Dr. Stone".
    if !name.trim().contains(' ') {
        name = name.replace('.', " ");
    }

    // Tags are matched without separators, which are all one byte, so positions still fit.
    let plain = RE_SEPARATORS.replace_all(&name, " ");
    let end = RE_TAGS.find(&plain).map_or(name.len(), |tag| tag.start());
    let title = RE_WHITESPACE.replace_all(&name[..end], " ").replace(" s ", "'s ");
    let title = title.trim_matches([' ', '-']);
    if title.is_empty() {
        return folder_name.replace('_', " ");
    }

    // Seasons in separate folders would otherwise look the same.
    let season = RE_SEASON_TAG.captures(&plain).and_then(|c| c[1].parse::<u32>().ok());
    match season {
        Some(season) if season > 1 && !title.to_lowercase().contains("season") => {
            format!("{title} Season {season}")
        }
        _ => title.to_string(),
    }
}

/// Turns a release folder name into something AniList can find.
pub fn search_query(folder_name: &str) -> String {
    let name = RE_BRACKETS.replace_all(folder_name, " ");
    let name = RE_SEPARATORS.replace_all(&name, " ");

    // The title comes first, so everything after the first tag is codecs, group names and so on.
    let title = RE_TAGS.find(&name).map_or(&*name, |tag| &name[..tag.start()]);
    let title = if title.trim().is_empty() {
        // Some names start with a tag instead.
        RE_TAGS.replace_all(&name, " ").into_owned()
    } else {
        title.to_string()
    };

    let title = title.replace("Movie", "").replace("TV", "").replace(" s ", "'s ");
    let title = RE_TRAILING.replace_all(&title, "");
    RE_WHITESPACE.replace_all(&title, " ").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::{display_title, search_query};

    #[test]
    fn release_names_become_searchable_titles() {
        for (folder, expected) in [
            ("Attack_on_Titan", "Attack on Titan"),
            ("[SubsPlease] Frieren (1080p) S01", "Frieren"),
            ("Hell_s_Paradise", "Hell's Paradise"),
            ("Gurren.Lagann.S01.1080p.BluRay.Dual-Audio.Opus2.0.x265-Mehul", "Gurren Lagann"),
            ("Mob.Psycho.100.II.S02E01.WEB-DL-Group", "Mob Psycho 100 II"),
            ("[1080p] BluRay Cowboy Bebop", "Cowboy Bebop"),
        ] {
            assert_eq!(search_query(folder), expected, "{folder}");
        }
    }
    /// The Android app has the same cases, so that both show the same titles.
    #[test]
    fn folder_names_become_readable_titles() {
        for (folder, expected) in [
            ("Attack_on_Titan", "Attack on Titan"),
            ("Gurren.Lagann.S01.1080p.BluRay.Dual-Audio.Opus2.0.x265-Mehul", "Gurren Lagann"),
            ("Gurren.Lagann.S02.1080p.BluRay-Mehul", "Gurren Lagann Season 2"),
            ("[SubsPlease] Frieren - S02E01 (1080p)", "Frieren Season 2"),
            ("Show Season 2 S02 1080p", "Show Season 2"),
            ("Fruits Basket (2019) [BD 1080p]", "Fruits Basket (2019)"),
            ("Dr. Stone", "Dr. Stone"),
            ("86-Eighty-Six", "86-Eighty-Six"),
            ("Mob Psycho 100", "Mob Psycho 100"),
            ("86", "86"),
            ("Hell_s_Paradise", "Hell's Paradise"),
            ("[Group]", "[Group]"),
            ("1080p", "1080p"),
            ("第1話_テスト", "第1話 テスト"),
        ] {
            assert_eq!(display_title(folder), expected, "{folder}");
        }
    }
}
