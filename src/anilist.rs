use once_cell::sync::Lazy;
use rand::Rng;
use regex::Regex;
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Duration;

const MAX_POSTER_BYTES: usize = 10 * 1024 * 1024;

static RE_BRACKETS: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\[.*?\]|\(.*?\)|\[.*?\)").expect("valid RE_BRACKETS"));
static RE_SEPARATORS: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"[_\.\-~]").expect("valid RE_SEPARATORS"));
static RE_TAGS: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(1080p|720p|480p|2160p|4k|bluray|bdrip|web dl|web-dl|webrip|remux|dual audio|flac[0-9 ]*|aac|avc|hevc|h[ ]?264|h[ ]?265|x264|x265|multisub|lgh|dsnp|s\d{1,2}|e\d{1,3})\b")
        .expect("valid RE_TAGS")
});
static RE_TRAILING: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?:\b\d{1,3}\b\s*)+$").expect("valid RE_TRAILING"));
static RE_WHITESPACE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\s+").expect("valid RE_WHITESPACE"));
static HTTP_CLIENT: Lazy<reqwest::Client> = Lazy::new(reqwest::Client::new);

#[derive(Deserialize)]
struct AniListResponse {
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    #[serde(rename = "Media")]
    media: Option<Media>,
}

#[derive(Deserialize)]
struct Media {
    #[serde(rename = "coverImage")]
    cover_image: CoverImage,
}

#[derive(Deserialize)]
struct CoverImage {
    #[serde(rename = "extraLarge")]
    url: String,
}

pub async fn fetch_poster(anime_name: String, save_path: PathBuf) {
    let delay = rand::thread_rng().gen_range(500..3000);
    tokio::time::sleep(Duration::from_millis(delay)).await;

    if anime_name.len() > 512 {
        return;
    }

    let search_query = {
        let step1 = RE_BRACKETS.replace_all(&anime_name, " ");

        let step2 = RE_SEPARATORS.replace_all(&step1, " ");

        let step3 = RE_TAGS.replace_all(&step2, " ");

        let step4 = step3.replace("Movie", "").replace("TV", "");

        let step5 = step4.replace(" s ", "'s ");

        let step6 = RE_TRAILING.replace_all(&step5, "");

        RE_WHITESPACE.replace_all(&step6, " ").trim().to_string()
    };

    println!("Fetching: '{}' ...", search_query);

    let query = r#"
    query ($search: String) {
        Media (search: $search, type: ANIME) {
            coverImage { extraLarge }
        }
    }
    "#;

    let json_body = serde_json::json!({
        "query": query,
        "variables": { "search": search_query }
    });

    let res = HTTP_CLIENT
        .post("https://graphql.anilist.co")
        .header("User-Agent", "Runami/1.0")
        .json(&json_body)
        .send()
        .await;

    match res {
        Ok(response) => {
            if !response.status().is_success() {
                println!("❌ Failed '{}': HTTP {}", search_query, response.status());
                return;
            }

            if let Ok(data) = response.json::<AniListResponse>().await {
                if let Some(media) = data.data.media {
                    let img_url = media.cover_image.url;
                    let img_response = HTTP_CLIENT
                        .get(&img_url)
                        .send()
                        .await
                        .and_then(|response| response.error_for_status());
                    if let Ok(img_bytes) = img_response {
                        if let Ok(bytes) = img_bytes.bytes().await {
                            if bytes.len() > MAX_POSTER_BYTES {
                                println!("⚠️ Skipped oversized poster ({} bytes): {}", bytes.len(), search_query);
                                return;
                            }
                            if let Some(parent) = save_path.parent() {
                                let _ = tokio::fs::create_dir_all(parent).await;
                            }
                            let _ = tokio::fs::write(save_path, bytes).await;
                            println!("✅ Saved: {}", search_query);
                        }
                    }
                } else {
                    println!("⚠️ Not Found on AniList: {}", search_query);
                }
            }
        }
        Err(e) => println!("❌ Network Error for '{}': {}", search_query, e),
    }
}
