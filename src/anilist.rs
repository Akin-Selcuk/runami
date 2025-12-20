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
        let cleaner = anime_name.replace("Movie", "").replace("TV", "");

        let re_separators = Regex::new(r"[_\.\-]").unwrap();
        let step1 = re_separators.replace_all(&cleaner, " ");

        let re_brackets = Regex::new(r"\[.*?\]|\(.*?\)").unwrap();
        let step2 = re_brackets.replace_all(&step1, "");

        let step3 = step2.replace(" s ", "'s ");

        let re_whitespace = Regex::new(r"\s+").unwrap();
        re_whitespace.replace_all(&step3, " ").trim().to_string()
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
