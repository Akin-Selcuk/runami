use rand::Rng;
use regex::Regex;
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Duration;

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

    let search_query = {
        let re_brackets = Regex::new(r"\[.*?\]|\(.*?\)|\[.*?\)").unwrap();
        let step1 = re_brackets.replace_all(&anime_name, " ");

        let re_separators = Regex::new(r"[_\.\-~]").unwrap();
        let step2 = re_separators.replace_all(&step1, " ");

        let re_tags = Regex::new(r"(?i)\b(1080p|720p|480p|2160p|4k|bluray|bdrip|web dl|web-dl|webrip|remux|dual audio|flac[0-9 ]*|aac|avc|hevc|h[ ]?264|h[ ]?265|x264|x265|multisub|lgh|dsnp|s\d{1,2}|e\d{1,3})\b").unwrap();
        let step3 = re_tags.replace_all(&step2, " ");

        let step4 = step3.replace("Movie", "").replace("TV", "");

        let step5 = step4.replace(" s ", "'s ");

        let re_trailing = Regex::new(r"(?:\b\d{1,3}\b\s*)+$").unwrap();
        let step6 = re_trailing.replace_all(&step5, "");

        let re_whitespace = Regex::new(r"\s+").unwrap();
        re_whitespace.replace_all(&step6, " ").trim().to_string()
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

    let client = reqwest::Client::new();
    let res = client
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
                    if let Ok(img_bytes) = reqwest::get(&img_url).await {
                        if let Ok(bytes) = img_bytes.bytes().await {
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
