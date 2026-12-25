use once_cell::sync::Lazy;
use rand::Rng;
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Duration;

use crate::titles;

const MAX_POSTER_BYTES: usize = 10 * 1024 * 1024;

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

    let search_query = titles::search_query(&anime_name);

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
