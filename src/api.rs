//! JSON API v1, spoken by every Runami server. The same types are used to read other
//! servers' responses, see `peers.rs`.

use std::sync::Arc;

use axum::{
    extract::{rejection::PathRejection, Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::fs;
use tracing::error;
use urlencoding::encode;

use crate::server::{
    build_video_path, collect_videos, is_safe_anime_name, list_anime_names, queue_poster_fetches,
    resolve_anime_directory, season_heading, AppState,
};

pub const APP_NAME: &str = "runami";
pub const API_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
pub struct Info {
    pub app: String,
    pub api: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Library {
    pub anime: Vec<Anime>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Anime {
    pub id: String,
    pub title: String,
    pub cover: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AnimeDetail {
    pub id: String,
    pub title: String,
    pub cover: Option<String>,
    pub playlist: Option<String>,
    pub episodes: Vec<Episode>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Episode {
    pub id: String,
    pub file_name: String,
    pub season: Option<String>,
    pub url: String,
    pub thumbnail: Option<String>,
    #[serde(default)]
    pub size: u64,
}

pub fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1/info", get(info_handler))
        .route("/api/v1/library", get(library_handler))
        .route("/api/v1/anime/:id", get(anime_handler))
        .route("/api/v1/*rest", get(not_found_handler))
        .method_not_allowed_fallback(|| async {
            error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed")
        })
}

fn display_title(name: &str) -> String {
    crate::titles::display_title(name)
}

async fn cover_url(state: &AppState, name: &str) -> Option<String> {
    let file_name = format!("{}.jpg", name);
    let path = state.base_path.join("covers").join(&file_name);
    let exists = fs::try_exists(path).await.unwrap_or(false);
    exists.then(|| format!("/covers/{}", encode(&file_name)))
}

/// Lists the library and starts downloading missing covers.
pub async fn local_library(state: &AppState) -> std::io::Result<Library> {
    let mut anime = Vec::new();
    for name in list_anime_names(&state.base_path).await? {
        // Such a folder could be listed but never opened.
        if !is_safe_anime_name(&name) {
            continue;
        }
        anime.push(Anime {
            title: display_title(&name),
            cover: cover_url(state, &name).await,
            id: name,
        });
    }

    let missing = anime.iter().filter(|a| a.cover.is_none()).map(|a| a.id.as_str());
    queue_poster_fetches(state, missing);
    Ok(Library { anime })
}

pub async fn local_anime(state: &AppState, name: &str) -> Result<AnimeDetail, StatusCode> {
    let anime_path = resolve_anime_directory(state, name).await?;
    let videos = collect_videos(&anime_path).await;
    let thumbs_dir = state.base_path.join("thumbs").join(name);
    let has_seasons = videos.iter().any(|v| v.season.is_some());

    let mut episodes = Vec::with_capacity(videos.len());
    for video in &videos {
        let id = video.relative_parts.join("/");
        // Skips broken links and anything else that couldn't be played.
        let Ok(metadata) = fs::metadata(anime_path.join(&id)).await else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }

        let thumb_name = format!("{}.jpg", video.file_name);
        let has_thumb = fs::try_exists(thumbs_dir.join(&thumb_name)).await.unwrap_or(false);
        episodes.push(Episode {
            id,
            file_name: video.file_name.clone(),
            season: has_seasons.then(|| season_heading(video).to_string()),
            url: build_video_path(name, video),
            thumbnail: has_thumb.then(|| format!("/thumbs/{}/{}", encode(name), encode(&thumb_name))),
            size: metadata.len(),
        });
    }

    Ok(AnimeDetail {
        id: name.to_string(),
        title: display_title(name),
        cover: cover_url(state, name).await,
        playlist: Some(format!("/{}/playlist.m3u", encode(name))),
        episodes,
    })
}

fn local_info(state: &AppState) -> Info {
    let mut capabilities = Vec::new();
    if state.transcoder.is_some() {
        capabilities.push("transcode".to_string());
    }
    Info {
        app: APP_NAME.to_string(),
        api: API_VERSION,
        id: state.server_id.clone(),
        name: state.server_name.clone(),
        platform: "desktop".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        capabilities,
    }
}

async fn info_handler(State(state): State<Arc<AppState>>) -> Json<Info> {
    Json(local_info(&state))
}

async fn library_handler(State(state): State<Arc<AppState>>) -> Response {
    match local_library(&state).await {
        Ok(library) => Json(library).into_response(),
        Err(e) => {
            error!("Failed to read library '{}': {}", state.base_path.display(), e);
            error(StatusCode::INTERNAL_SERVER_ERROR, "Failed to read library")
        }
    }
}

async fn anime_handler(
    State(state): State<Arc<AppState>>,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let unknown = || error(StatusCode::NOT_FOUND, "Anime not found");
    match id {
        Ok(Path(id)) if crate::server::is_anime_name(&id) => match local_anime(&state, &id).await {
            Ok(anime) => Json(anime).into_response(),
            Err(_) => unknown(),
        },
        _ => unknown(),
    }
}

async fn not_found_handler() -> Response {
    error(StatusCode::NOT_FOUND, "Not found")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::tests::{get_json, TestLibrary};

    #[tokio::test]
    async fn info_has_the_agreed_fields() {
        let library = TestLibrary::new("api-info", &[]);
        let (status, info) = get_json(&library, "/api/v1/info").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            info,
            json!({
                "app": "runami", "api": 1, "id": "test-id", "name": "Test PC",
                "platform": "desktop", "version": env!("CARGO_PKG_VERSION"), "capabilities": [],
            })
        );
    }

    #[tokio::test]
    async fn library_skips_folders_that_are_not_anime() {
        let library = TestLibrary::new(
            "api-library",
            &[
                "covers/Attack_on_Titan.jpg",
                "covers/50% Off.jpg",
                "thumbs/x.jpg",
                ".hidden/a.mkv",
                "loose.mkv",
                "Attack_on_Titan/a.mkv",
                "50% Off/a.mkv",
            ],
        );
        let (_, body) = get_json(&library, "/api/v1/library").await;
        assert_eq!(
            body,
            json!({"anime": [
                {"id": "50% Off", "title": "50% Off", "cover": "/covers/50%25%20Off.jpg"},
                {"id": "Attack_on_Titan", "title": "Attack on Titan",
                 "cover": "/covers/Attack_on_Titan.jpg"},
            ]})
        );
    }

    #[tokio::test]
    async fn anime_lists_episodes_in_playback_order() {
        let library = TestLibrary::new(
            "api-anime",
            &[
                "What's 100%25?/extra #1.mkv",
                "What's 100%25?/S1/第1話.mkv",
                "thumbs/What's 100%25?/第1話.mkv.jpg",
            ],
        );
        let path = "/api/v1/anime/What%27s%20100%2525%3F";
        let (status, body) = get_json(&library, path).await;
        assert_eq!(status, StatusCode::OK);
        let folder = "What%27s%20100%2525%3F";
        let file = "%E7%AC%AC1%E8%A9%B1.mkv";
        assert_eq!(
            body,
            json!({
                "id": "What's 100%25?",
                "title": "What's 100%25?",
                "cover": null,
                "playlist": format!("/{folder}/playlist.m3u"),
                "episodes": [
                    {"id": "S1/第1話.mkv", "fileName": "第1話.mkv", "season": "Season 1",
                     "url": format!("/{folder}/S1/{file}"),
                     "thumbnail": format!("/thumbs/{folder}/{file}.jpg"), "size": 1},
                    {"id": "extra #1.mkv", "fileName": "extra #1.mkv", "season": "Extras",
                     "url": format!("/{folder}/extra%20%231.mkv"),
                     "thumbnail": null, "size": 1},
                ],
            })
        );
    }

    #[tokio::test]
    async fn unknown_anime_and_routes_are_json_errors() {
        let library = TestLibrary::new("api-404", &["covers/a.jpg", ".hidden/a.mkv"]);
        for path in [
            "/api/v1/anime/Nope",
            "/api/v1/anime/covers",
            "/api/v1/anime/.hidden",
            "/api/v1/anime/..%2F..",
            "/api/v1/anime/%FF",
            "/api/v1/nope",
        ] {
            let (status, body) = get_json(&library, path).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
            assert!(body["error"].is_string(), "{path}");
        }
    }
}
