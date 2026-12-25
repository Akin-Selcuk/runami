use axum::{
    body::Body,
    extract::{Path, State},
    http,
    response::{Html, IntoResponse, Response},
};
use axum::{routing::get, Router};
use once_cell::sync::Lazy;
use regex::Regex;
use rust_embed::RustEmbed;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::{Component, Path as StdPath, PathBuf};
use std::sync::Arc;
use tokio::fs;
use tokio::net::TcpListener;
use tokio::signal;
use tokio::sync::Semaphore;
use tokio_util::io::ReaderStream;
use tower_http::cors::{AllowOrigin, Any, CorsLayer};
use tower_http::services::ServeDir;
use tracing::{error, info, warn};
use urlencoding::{decode, encode};

use crate::anilist;
use crate::transcode::{TranscodeError, Transcoder};

#[derive(RustEmbed)]
#[folder = "assets/"]
struct Assets;

struct AppState {
    base_path: PathBuf,
    canonical_base_path: PathBuf,
    local_ip: IpAddr,
    port: u16,
    /// Present only when started with `--transcode`.
    transcoder: Option<Transcoder>,
    poster_fetch_semaphore: Arc<Semaphore>,
}

/// Represents a video file found in an anime directory.
/// `relative_path` is relative to the anime folder, e.g. "Season 01/episode.mkv" or just "episode.mkv".
#[derive(Clone)]
struct VideoEntry {
    /// Season name if inside a season subfolder, None if flat
    season: Option<String>,
    /// The video file name
    file_name: String,
    /// Path segments relative to the anime folder (for URL building)
    /// e.g. vec!["Season 01", "episode.mkv"] or vec!["episode.mkv"]
    relative_parts: Vec<String>,
}

struct SeasonDir {
    name: String,
    path: PathBuf,
    index: Option<u32>,
    label: String,
}

const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "webm"];
const POSTER_FETCH_CONCURRENCY: usize = 4;
const POSTER_FETCH_BATCH_LIMIT: usize = 16;

/// Matches "Season 2", "Season_02", "S2" and "S02E01", but not the 86 in "86 Season 2".
static RE_SEASON: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z0-9])(?:season[\s._-]*|s)(\d{1,3})(?:[^0-9]|$)")
        .expect("valid RE_SEASON")
});
/// Matches "2nd Season".
static RE_ORDINAL_SEASON: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:^|[^0-9])(\d{1,3})(?:st|nd|rd|th)[\s._-]+season")
        .expect("valid RE_ORDINAL_SEASON")
});

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn is_safe_anime_name(name: &str) -> bool {
    if name.is_empty()
        || name.chars().any(|c| c.is_control())
        || name.contains('/')
        || name.contains('\\')
    {
        return false;
    }

    let mut components = StdPath::new(name).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

fn sanitize_download_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
        } else {
            out.push('_');
        }
    }

    if out.is_empty() {
        "playlist".to_string()
    } else {
        out
    }
}

fn host_for_origin(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{}]", v6),
    }
}

fn build_cors_layer(local_ip: IpAddr, port: u16, allow_any_origin: bool) -> CorsLayer {
    if allow_any_origin {
        return CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(Any)
            .allow_headers(Any);
    }

    let ip_host = host_for_origin(local_ip);
    let candidates = [
        format!("http://localhost:{}", port),
        format!("http://127.0.0.1:{}", port),
        format!("http://{}:{}", ip_host, port),
        format!("https://localhost:{}", port),
        format!("https://127.0.0.1:{}", port),
        format!("https://{}:{}", ip_host, port),
    ];

    let mut seen = HashSet::new();
    let mut origins = Vec::new();
    for origin in candidates {
        if !seen.insert(origin.clone()) {
            continue;
        }
        if let Ok(value) = http::HeaderValue::from_str(&origin) {
            origins.push(value);
        }
    }

    CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods([http::Method::GET, http::Method::HEAD, http::Method::OPTIONS])
        .allow_headers(Any)
}

async fn resolve_anime_directory(
    state: &AppState,
    anime_name: &str,
) -> Result<(String, PathBuf), http::StatusCode> {
    let decoded_name = decode(anime_name)
        .map(|s| s.into_owned())
        .map_err(|_| http::StatusCode::BAD_REQUEST)?;

    if !is_safe_anime_name(&decoded_name) {
        warn!("Rejected unsafe anime name: {}", decoded_name);
        return Err(http::StatusCode::BAD_REQUEST);
    }

    let joined = state.base_path.join(&decoded_name);
    let canonical_anime = fs::canonicalize(&joined)
        .await
        .map_err(|_| http::StatusCode::NOT_FOUND)?;

    if !canonical_anime.starts_with(&state.canonical_base_path) {
        warn!("Rejected out-of-base anime path: {}", canonical_anime.display());
        return Err(http::StatusCode::NOT_FOUND);
    }

    let metadata = fs::metadata(&canonical_anime)
        .await
        .map_err(|_| http::StatusCode::NOT_FOUND)?;
    if !metadata.is_dir() {
        return Err(http::StatusCode::NOT_FOUND);
    }

    Ok((decoded_name, canonical_anime))
}

fn is_video_file(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|ext| VIDEO_EXTENSIONS.contains(&ext.to_lowercase().as_str()))
        .unwrap_or(false)
}

fn season_index_for_name(name: &str, anime_name: &str) -> Option<u32> {
    RE_SEASON
        .captures(name)
        .or_else(|| RE_ORDINAL_SEASON.captures(name))
        .and_then(|captures| captures[1].parse().ok())
        // A folder named after the anime itself is its first season.
        .or_else(|| name.eq_ignore_ascii_case(anime_name).then_some(1))
}

/// Collects all video files from an anime directory, handling both flat and season-based layouts.
/// Returns videos sorted by season (if any) then by filename. Other subfolders, such as
/// "OVA" or "Specials", follow the numbered seasons under their own name.
async fn collect_videos(anime_path: &std::path::Path) -> Vec<VideoEntry> {
    let mut videos = Vec::new();

    let mut entries = match fs::read_dir(anime_path).await {
        Ok(e) => e,
        Err(_) => return videos,
    };

    let mut dir_entries = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        dir_entries.push(entry);
    }
    dir_entries.sort_by_key(|e| e.file_name());

    let anime_folder_name = anime_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");

    // First pass: separate subdirectories from videos at the root
    let mut season_dirs: Vec<SeasonDir> = Vec::new();
    let mut flat_videos = Vec::new();

    for entry in &dir_entries {
        let path = entry.path();
        if let Ok(ft) = entry.file_type().await {
            if ft.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !name.starts_with('.') {
                    let index = season_index_for_name(&name, anime_folder_name);
                    let label = match index {
                        Some(i) => format!("Season {}", i),
                        None => name.clone(),
                    };

                    season_dirs.push(SeasonDir {
                        name,
                        path,
                        index,
                        label,
                    });
                }
            } else if is_video_file(&path) {
                let file_name = entry.file_name().to_string_lossy().to_string();
                flat_videos.push(VideoEntry {
                    season: None,
                    file_name: file_name.clone(),
                    relative_parts: vec![file_name],
                });
            }
        }
    }

    flat_videos.sort_by(|a, b| a.file_name.cmp(&b.file_name));

    if !season_dirs.is_empty() {
        let has_numbered_seasons = season_dirs.iter().any(|season| season.index.is_some());

        // Sort season directories naturally
        season_dirs.sort_by(|a, b| match (a.index, b.index) {
            (Some(ai), Some(bi)) => ai.cmp(&bi).then_with(|| a.name.cmp(&b.name)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => a.name.cmp(&b.name),
        });

        for season in season_dirs {
            if let Ok(mut season_entries) = fs::read_dir(&season.path).await {
                let mut season_videos = Vec::new();
                while let Ok(Some(entry)) = season_entries.next_entry().await {
                    let path = entry.path();
                    if is_video_file(&path) {
                        let file_name = entry.file_name().to_string_lossy().to_string();
                        season_videos.push(VideoEntry {
                            season: Some(season.label.clone()),
                            file_name: file_name.clone(),
                            relative_parts: vec![season.name.clone(), file_name],
                        });
                    }
                }
                season_videos.sort_by(|a, b| a.file_name.cmp(&b.file_name));
                videos.extend(season_videos);
            }
        }

        if videos.is_empty() || has_numbered_seasons {
            // Videos at the root alongside seasons are extras
            videos.extend(flat_videos);
        } else {
            // Only folders like "OVA" exist, so the root holds the main episodes
            for video in &mut flat_videos {
                video.season = Some("Episodes".to_string());
            }
            flat_videos.extend(videos);
            videos = flat_videos;
        }
    } else {
        videos = flat_videos;
    }

    videos
}

/// Build a URL-encoded relative path for a video (relative to base_url)
fn build_video_url(
    base_url: &str,
    anime_name: &str,
    video: &VideoEntry,
    use_stream_route: bool,
) -> String {
    let mut url = if use_stream_route {
        format!("{}/stream/{}", base_url, encode(anime_name))
    } else {
        format!("{}/{}", base_url, encode(anime_name))
    };

    for part in &video.relative_parts {
        url.push('/');
        url.push_str(&encode(part));
    }

    url
}

/// Build just the path portion (no base_url) for a video
fn build_video_path(anime_name: &str, video: &VideoEntry) -> String {
    let mut path = format!("/{}", encode(anime_name));
    for part in &video.relative_parts {
        path.push('/');
        path.push_str(&encode(part));
    }
    path
}

async fn playlist_handler(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let mut m3u_content = String::from("#EXTM3U\n");

    info!("Generating global playlist for IP: {}", state.local_ip);

    let base_url = format!("http://{}:{}", state.local_ip, state.port);
    let use_stream_route = state.transcoder.is_some();

    if let Ok(mut entries) = fs::read_dir(&state.base_path).await {
        let mut sorted_entries = Vec::new();
        while let Ok(Some(entry)) = entries.next_entry().await {
            sorted_entries.push(entry);
        }
        sorted_entries.sort_by_key(|entry| entry.file_name());

        for entry in sorted_entries {
            if let Ok(file_type) = entry.file_type().await {
                if file_type.is_dir() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name == "covers" || name == "thumbs" {
                        continue;
                    }

                    let anime_path = state.base_path.join(&name);
                    let videos = collect_videos(&anime_path).await;

                    let clean_anime_name = name.replace("_", " ");
                    let safe_anime_name = encode(&name);
                    let cover_url = format!("{}/covers/{}.jpg", base_url, safe_anime_name);

                    for video in &videos {
                        let title = format!("{} - {}", clean_anime_name, video.file_name);
                        let video_url = build_video_url(&base_url, &name, video, use_stream_route);

                        let group = if let Some(ref season) = video.season {
                            format!("{} - {}", clean_anime_name, season)
                        } else {
                            clean_anime_name.clone()
                        };

                        let _ = writeln!(
                            m3u_content,
                            "#EXTINF:-1 tvg-logo=\"{}\" group-title=\"{}\",{}",
                            cover_url, group, title
                        );
                        let _ = writeln!(m3u_content, "{}", video_url);
                    }
                }
            }
        }
    }

    match Response::builder()
        .header("Content-Type", "audio/x-mpegurl; charset=utf-8")
        .header(
            "Content-Disposition",
            "attachment; filename=\"library.m3u\"",
        )
        .header("Cache-Control", "no-cache")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from(m3u_content))
    {
        Ok(response) => response,
        Err(e) => {
            error!("Failed to build playlist response: {}", e);
            http::StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn anime_playlist_handler(
    State(state): State<Arc<AppState>>,
    Path(anime_name): Path<String>,
) -> impl IntoResponse {
    let (decoded_name, anime_path) = match resolve_anime_directory(&state, &anime_name).await {
        Ok(result) => result,
        Err(code) => return code.into_response(),
    };

    let mut m3u_content = String::from("#EXTM3U\n");
    let base_url = format!("http://{}:{}", state.local_ip, state.port);
    let use_stream_route = state.transcoder.is_some();
    let safe_anime_name = encode(&decoded_name);
    let cover_url = format!("{}/covers/{}.jpg", base_url, safe_anime_name);
    let clean_anime_name = decoded_name.replace("_", " ");

    let videos = collect_videos(&anime_path).await;

    for video in &videos {
        let title = format!("{} - {}", clean_anime_name, video.file_name);
        let video_url = build_video_url(&base_url, &decoded_name, video, use_stream_route);

        let _ = writeln!(
            m3u_content,
            "#EXTINF:-1 tvg-logo=\"{}\",{}",
            cover_url, title
        );
        let _ = writeln!(m3u_content, "{}", video_url);
    }

    let safe_filename = sanitize_download_name(&decoded_name);
    let filename = format!("attachment; filename=\"{}.m3u\"", safe_filename);

    match Response::builder()
        .header("Content-Type", "audio/x-mpegurl; charset=utf-8")
        .header("Content-Disposition", filename)
        .header("Cache-Control", "no-cache")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from(m3u_content))
    {
        Ok(response) => response.into_response(),
        Err(e) => {
            error!("Failed to build anime playlist response: {}", e);
            http::StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn stream_handler(
    State(state): State<Arc<AppState>>,
    Path((anime_name, file_path)): Path<(String, String)>,
) -> impl IntoResponse {
    let Some(transcoder) = &state.transcoder else {
        return http::StatusCode::NOT_FOUND.into_response();
    };

    let (_, canonical_anime_path) = match resolve_anime_directory(&state, &anime_name).await {
        Ok(result) => result,
        Err(code) => return code.into_response(),
    };

    let decoded_file_path = match decode(&file_path) {
        Ok(value) => value.into_owned(),
        Err(_) => return http::StatusCode::BAD_REQUEST.into_response(),
    };

    let relative_file_path = decoded_file_path.trim_start_matches('/');
    if relative_file_path.is_empty() {
        return http::StatusCode::BAD_REQUEST.into_response();
    }

    // Traversal is caught by the canonical path check below. Rejecting ".." here would
    // also reject titles like "Wait... What.mkv".
    let requested_path = canonical_anime_path.join(relative_file_path);
    let canonical_input_path = match fs::canonicalize(&requested_path).await {
        Ok(path) => path,
        Err(_) => return http::StatusCode::NOT_FOUND.into_response(),
    };

    if !canonical_input_path.starts_with(&canonical_anime_path) {
        warn!(
            "Rejected out-of-anime stream path: {}",
            canonical_input_path.display()
        );
        return http::StatusCode::BAD_REQUEST.into_response();
    }

    let file_metadata = match fs::metadata(&canonical_input_path).await {
        Ok(metadata) => metadata,
        Err(_) => return http::StatusCode::NOT_FOUND.into_response(),
    };

    if !file_metadata.is_file() || !is_video_file(&canonical_input_path) {
        return http::StatusCode::NOT_FOUND.into_response();
    }

    let output = match transcoder.start(&canonical_input_path).await {
        Ok(output) => output,
        Err(TranscodeError::Busy) => {
            warn!("Rejected stream: all transcode slots are in use");
            return (
                http::StatusCode::SERVICE_UNAVAILABLE,
                [("Retry-After", "10")],
                "Too many active transcodes",
            )
                .into_response();
        }
        Err(TranscodeError::Failed) => {
            return http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let body = Body::from_stream(ReaderStream::new(output));

    match Response::builder()
        .header("Content-Type", "video/mp2t")
        .header("Cache-Control", "no-cache")
        .body(body)
    {
        Ok(response) => response,
        Err(e) => {
            error!("Failed to build stream response: {}", e);
            http::StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn index_handler(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let mut anime_cards = String::new();

    let covers_dir = state.base_path.join("covers");
    if let Err(e) = tokio::fs::create_dir_all(&covers_dir).await {
        error!("Failed to create covers directory: {}", e);
    }

    let mut entries = match fs::read_dir(&state.base_path).await {
        Ok(entries) => entries,
        Err(e) => {
            error!(
                "Failed to read base directory '{}': {}",
                state.base_path.display(),
                e
            );
            return Html("<html><body><h1>Error</h1><p>Failed to read library.</p></body></html>".to_string());
        }
    };

    let mut sorted_entries = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        sorted_entries.push(entry);
    }
    sorted_entries.sort_by_key(|entry| entry.file_name());

    let mut poster_fetch_queued = 0usize;

    for entry in sorted_entries {
        if let Ok(file_type) = entry.file_type().await {
            if file_type.is_dir() {
                if let Ok(name) = entry.file_name().into_string() {
                    if name == "covers" || name == "thumbs" {
                        continue;
                    }

                    let image_filename = format!("{}.jpg", name);
                    let local_image_path = covers_dir.join(&image_filename);

                    if !local_image_path.exists() && poster_fetch_queued < POSTER_FETCH_BATCH_LIMIT {
                        poster_fetch_queued += 1;
                        let name_clone = name.clone();
                        let path_clone = local_image_path.clone();
                        let sem = state.poster_fetch_semaphore.clone();

                        tokio::spawn(async move {
                            let _permit = match sem.acquire_owned().await {
                                Ok(permit) => permit,
                                Err(_) => return,
                            };
                            anilist::fetch_poster(name_clone, path_clone).await;
                        });
                    }

                    let display_name = escape_html(&name.replace("_", " "));
                    let safe_name = encode(&name);
                    let safe_image = encode(&image_filename);

                    anime_cards.push_str(&format!(
                        r#"
                        <div class='anime-card' style='background-image: url("/covers/{}");'>
                            <a href='/{}' class='card-link'></a>
                            <div class='card-content'>
                                <span class='anime-title'>{}</span>
                                <div class='card-actions'>
                                    <a href='/{}/playlist.m3u' class='playlist-btn'>▶ Binge in App</a>
                                </div>
                            </div>
                        </div>
                        "#,
                        safe_image,
                        safe_name,
                        display_name,
                        safe_name
                    ));
                }
            }
        }
    }

    let html = format!(
        r#"<!DOCTYPE html>
        <html>
        <head>
            <title>Runami</title>
            <link rel="stylesheet" href="/style.css">
        </head>
        <body>
            <h1>Library</h1>
            <div class="search-container">
                <input type="text" id="search-input" class="search-input" placeholder="🔍 Search anime..." oninput="filterAnime(this.value)">
            </div>
            <div class="grid-container" id="anime-grid">
                {}
            </div>
            <script>
                function filterAnime(query) {{
                    const cards = document.querySelectorAll('.anime-card');
                    const lowerQuery = query.toLowerCase();
                    cards.forEach(card => {{
                        const title = card.querySelector('.anime-title').textContent.toLowerCase();
                        card.style.display = title.includes(lowerQuery) ? '' : 'none';
                    }});
                }}
                // Focus search on '/' key
                document.addEventListener('keydown', (e) => {{
                    if (e.key === '/' && document.activeElement.tagName !== 'INPUT') {{
                        e.preventDefault();
                        document.getElementById('search-input').focus();
                    }}
                }});
            </script>
        </body>
        </html>"#,
        anime_cards
    );

    Html(html)
}

async fn style_handler() -> impl IntoResponse {
    match Assets::get("style.css") {
        Some(content) => match Response::builder()
            .header("Content-Type", "text/css")
            .body(Body::from(content.data))
        {
            Ok(response) => response.into_response(),
            Err(e) => {
                error!("Failed to build style.css response: {}", e);
                http::StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        },

        None => http::StatusCode::NOT_FOUND.into_response(),
    }
}

async fn favicon_handler() -> impl IntoResponse {
    match Assets::get("favicon.ico") {
        Some(content) => match Response::builder()
            .header("Content-Type", "image/x-icon")
            .body(Body::from(content.data))
        {
            Ok(response) => response.into_response(),
            Err(e) => {
                error!("Failed to build favicon response: {}", e);
                http::StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        },

        None => http::StatusCode::NOT_FOUND.into_response(),
    }
}

async fn watch_handler(
    State(state): State<Arc<AppState>>,
    Path(anime_name): Path<String>,
) -> impl IntoResponse {
    let (decoded_name, anime_path) = match resolve_anime_directory(&state, &anime_name).await {
        Ok(result) => result,
        Err(http::StatusCode::NOT_FOUND) => {
            return Html("<html><body><h1>Not Found</h1><p>Anime not found</p><a href='/'>Back to Library</a></body></html>".to_string()).into_response();
        }
        Err(code) => return code.into_response(),
    };

    let thumbs_dir = state.base_path.join("thumbs").join(&decoded_name);

    let videos = collect_videos(&anime_path).await;

    let mut video_list = String::new();
    let mut current_season: Option<String> = None;
    let has_seasons = videos.iter().any(|v| v.season.is_some());

    for video in &videos {
        // Insert season header when the season changes
        if has_seasons {
            let video_season = video.season.as_deref().unwrap_or("Extras");
            let should_insert_header = match &current_season {
                Some(prev) => prev != video_season,
                None => true,
            };
            if should_insert_header {
                current_season = Some(video_season.to_string());
                video_list.push_str(&format!(
                    "<div class='season-header'><h2>{}</h2></div>",
                    escape_html(video_season)
                ));
            }
        }

        let url = build_video_path(&decoded_name, video);

        // Check for thumbnail
        let thumb_name = format!("{}.jpg", video.file_name);
        let thumb_path = thumbs_dir.join(&thumb_name);
        let safe_anime = encode(&decoded_name);
        let thumb_style = if thumb_path.exists() {
            format!(
                "background-image: url('/thumbs/{}/{}');",
                safe_anime,
                encode(&thumb_name)
            )
        } else {
            String::new()
        };
        let escaped_url = escape_html(&url);
        let escaped_thumb_style = escape_html(&thumb_style);

        video_list.push_str(&format!(
            "<div class='episode-link' data-url='{}'>
                <div class='episode-thumb' style='{}'></div>
                <div class='play-icon'>▶</div>
                <div class='file-name'>{}</div>
            </div>",
            escaped_url,
            escaped_thumb_style,
            escape_html(&video.file_name)
        ));
    }

    let display_name = escape_html(&decoded_name.replace("_", " "));

    let season_header_style = if has_seasons {
        r#"
        .season-header {
            width: 100%;
            padding: 0.5em 0 0.2em 0;
            border-bottom: 2px solid rgba(255,255,255,0.15);
            margin-top: 1em;
        }
        .season-header:first-child {
            margin-top: 0;
        }
        .season-header h2 {
            margin: 0;
            font-size: 1.3em;
            color: #e0e0e0;
            font-weight: 600;
        }
        "#
    } else {
        ""
    };

    let html = format!(
        r#"<!DOCTYPE html>
            <html>
            <head>
                <title>Watching {}</title>
                <meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no">

                <link rel="stylesheet" href="/style.css">
                <link rel="stylesheet" href="/player.css">
                <style>{}</style>
            </head>
            <body>
                <div class="nav-bar">
                    <a href="/" class="back-btn">← Back to Library</a>
                    <h1>{}</h1>
                </div>

                <div class="episode-container">
                    {}
                </div>

                <div id="video-overlay">
                    <div class="player-container">
                        <div class="close-btn" onclick="closePlayer()">✕</div>
                        <div id="speed-indicator" class="speed-overlay">2x Speed</div>

                        <!-- Resume Prompt -->
                        <div id="resume-prompt">
                            <div class="resume-box">
                                <h3>Continue Watching?</h3>
                                <p>Resume from <span id="resume-time">0:00</span></p>
                                <div class="resume-buttons">
                                    <button class="resume-btn primary" onclick="resumeVideo()">Resume</button>
                                    <button class="resume-btn secondary" onclick="startFromBeginning()">Start Over</button>
                                </div>
                            </div>
                        </div>

                        <video id="main-video" playsinline>
                            <source src="" type="video/mp4">
                        </video>

                        <div class="controls">
                            <button id="prev-btn" class="nav-btn" onclick="playPrevious()" title="Previous (P)">⏮</button>
                            <button id="play-btn" class="icon-btn" onclick="togglePlay()">▶</button>
                            <button id="next-btn" class="nav-btn" onclick="playNext()" title="Next (N)">⏭</button>

                            <div class="volume-container">
                                <input type="range" min="0" max="1" step="0.1" value="1" oninput="setVolume(this.value)">
                            </div>

                            <div id="time-display" class="time-display">0:00 / 0:00</div>

                            <div id="progress-bar" class="progress-bar">
                                <div id="progress-filled" class="progress-filled"></div>
                            </div>

                            <button class="icon-btn" onclick="toggleFullScreen()">⛶</button>
                        </div>

                        <div class="shortcuts-hint">Space: Play/Pause | F: Fullscreen | ←→: Seek | N/P: Next/Prev</div>
                    </div>
                </div>

                <script src="/progress_key.js"></script>
                <script src="/player.js"></script>
                <script>
                    // Mark episodes with saved progress
                    document.addEventListener('DOMContentLoaded', () => {{
                        try {{
                            const saved = localStorage.getItem('runami_progress');
                            if (saved) {{
                                const data = JSON.parse(saved);
                                document.querySelectorAll('.episode-link').forEach(el => {{
                                    const url = el.getAttribute('data-url');
                                    const key = window.normalizeProgressKey ? window.normalizeProgressKey(url) : url;
                                    if (data[key] || data[url]) {{
                                        el.classList.add('has-progress');
                                    }}
                                }});
                            }}
                        }} catch(e) {{}}
                    }});
                </script>
            </body>
            </html>"#,
        display_name, season_header_style, display_name, video_list
    );

    Html(html).into_response()
}

pub async fn script_handler() -> impl IntoResponse {
    match Assets::get("player.js") {
        Some(content) => match Response::builder()
            .header("Content-Type", "text/javascript")
            .body(Body::from(content.data))
        {
            Ok(response) => response.into_response(),
            Err(e) => {
                error!("Failed to build player.js response: {}", e);
                http::StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        },
        None => http::StatusCode::NOT_FOUND.into_response(),
    }
}

pub async fn progress_key_script_handler() -> impl IntoResponse {
    match Assets::get("progress_key.js") {
        Some(content) => match Response::builder()
            .header("Content-Type", "text/javascript")
            .body(Body::from(content.data))
        {
            Ok(response) => response.into_response(),
            Err(e) => {
                error!("Failed to build progress_key.js response: {}", e);
                http::StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        },
        None => http::StatusCode::NOT_FOUND.into_response(),
    }
}

pub async fn player_css_handler() -> impl IntoResponse {
    match Assets::get("player.css") {
        Some(content) => match Response::builder()
            .header("Content-Type", "text/css")
            .body(Body::from(content.data))
        {
            Ok(response) => response.into_response(),
            Err(e) => {
                error!("Failed to build player.css response: {}", e);
                http::StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        },
        None => http::StatusCode::NOT_FOUND.into_response(),
    }
}

pub async fn start(
    path: PathBuf,
    local_ip: IpAddr,
    port: u16,
    cors_any: bool,
    transcode: bool,
) {
    // Initialize tracing subscriber
    tracing_subscriber::fmt()
        .with_target(false)
        .compact()
        .init();

    info!("Server starting...");
    info!("Serving from: {:?}", path);

    // Validate path exists
    if !path.exists() {
        error!("Path does not exist: {:?}", path);
        std::process::exit(1);
    }

    if !path.is_dir() {
        error!("Path is not a directory: {:?}", path);
        std::process::exit(1);
    }

    let canonical_base_path = match fs::canonicalize(&path).await {
        Ok(canonical) => canonical,
        Err(e) => {
            error!("Failed to canonicalize path {:?}: {}", path, e);
            std::process::exit(1);
        }
    };

    let transcoder = if transcode {
        let detected = Transcoder::detect().await;
        if detected.is_none() {
            error!("--transcode needs ffmpeg with a working h264_vaapi or libx264 encoder");
            std::process::exit(1);
        }
        detected
    } else {
        None
    };

    let shared_state = Arc::new(AppState {
        base_path: path.clone(),
        canonical_base_path,
        local_ip,
        port,
        transcoder,
        poster_fetch_semaphore: Arc::new(Semaphore::new(POSTER_FETCH_CONCURRENCY)),
    });

    let cors_layer = build_cors_layer(local_ip, port, cors_any);
    if cors_any {
        warn!("CORS is fully open (--cors-any). Prefer default restricted mode on shared networks.");
    }

    let service = ServeDir::new(&path);

    let page = Router::new()
        .route("/favicon.ico", get(favicon_handler))
        .route("/", get(index_handler))
        .route("/playlist.m3u", get(playlist_handler))
        // Specific Anime Playlist (Binge Mode)
        .route("/:name/playlist.m3u", get(anime_playlist_handler))
        .route("/stream/:anime/*file", get(stream_handler))
        .route("/style.css", get(style_handler))
        .route("/progress_key.js", get(progress_key_script_handler))
        .route("/player.js", get(script_handler))
        .route("/player.css", get(player_css_handler))
        .nest_service("/covers", ServeDir::new(path.join("covers")))
        .nest_service("/thumbs", ServeDir::new(path.join("thumbs")))
        .route("/:name", get(watch_handler))
        .route("/:name/", get(watch_handler))
        .fallback_service(service)
        .with_state(shared_state)
        .layer(cors_layer);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let tcp_listener = match TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(e) => {
            error!("Failed to bind to port {}: {}", port, e);
            error!("Is another instance already running?");
            std::process::exit(1);
        }
    };

    info!("✅ Server running at http://{}:{}", local_ip, port);
    info!("Press Ctrl+C to stop");

    // Graceful shutdown handler
    let shutdown_signal = async {
        signal::ctrl_c()
            .await
            .expect("Failed to install Ctrl+C handler");
        info!("\n🛑 Shutdown signal received, stopping server...");
    };

    axum::serve(tcp_listener, page)
        .with_graceful_shutdown(shutdown_signal)
        .await
        .unwrap_or_else(|e| error!("Server error: {}", e));

    info!("👋 Server stopped gracefully. Goodbye!");
}

#[cfg(test)]
mod tests {
    use super::{
        collect_videos, is_safe_anime_name, sanitize_download_name, season_index_for_name,
    };

    /// Creates empty files in a fresh library folder and lists what the server finds.
    async fn collect(test_name: &str, files: &[&str]) -> Vec<(Option<String>, String)> {
        let root = std::env::temp_dir().join(format!("runami-{}-{}", test_name, std::process::id()));
        for file in files {
            let path = root.join("Show").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"").unwrap();
        }
        let videos = collect_videos(&root.join("Show")).await;
        std::fs::remove_dir_all(&root).unwrap();
        videos.into_iter().map(|v| (v.season, v.file_name)).collect()
    }

    fn entry(season: Option<&str>, file: &str) -> (Option<String>, String) {
        (season.map(String::from), file.to_string())
    }

    #[test]
    fn season_numbers_ignore_other_numbers() {
        for (name, expected) in [
            ("Season 01", Some(1)),
            ("S2", Some(2)),
            ("86 Season 2", Some(2)),
            ("Show_Season_3", Some(3)),
            ("Show S04 1080p", Some(4)),
            ("Mob Psycho 100 2nd Season", Some(2)),
            ("86", Some(1)),
            ("OVA", None),
            ("Specials 2", None),
        ] {
            assert_eq!(season_index_for_name(name, "86"), expected, "{name}");
        }
    }

    #[tokio::test]
    async fn seasons_sort_numerically_with_other_folders_last() {
        let found = collect(
            "seasons",
            &["S10/a.mkv", "S2/b.mkv", "OVA/c.mkv", "Fonts/x.ttf", "d.mkv"],
        )
        .await;
        assert_eq!(
            found,
            [
                entry(Some("Season 2"), "b.mkv"),
                entry(Some("Season 10"), "a.mkv"),
                entry(Some("OVA"), "c.mkv"),
                entry(None, "d.mkv"),
            ]
        );
    }

    #[tokio::test]
    async fn root_episodes_come_before_unnumbered_folders() {
        let found = collect("root", &["OVA/c.mkv", "d.mkv"]).await;
        assert_eq!(found, [entry(Some("Episodes"), "d.mkv"), entry(Some("OVA"), "c.mkv")]);
        let flat = collect("flat", &["Fonts/x.ttf", "d.mkv"]).await;
        assert_eq!(flat, [entry(None, "d.mkv")]);
    }

    #[test]
    fn path_validation_accepts_single_component_names() {
        assert!(is_safe_anime_name("Naruto"));
        assert!(is_safe_anime_name("Attack_on_Titan"));
        assert!(is_safe_anime_name("Season 1"));
        assert!(is_safe_anime_name("86-Eighty-Six"));
    }

    #[test]
    fn path_validation_rejects_traversal_or_nested_paths() {
        assert!(!is_safe_anime_name(""));
        assert!(!is_safe_anime_name("../etc/passwd"));
        assert!(!is_safe_anime_name(".."));
        assert!(!is_safe_anime_name("anime/season1"));
        assert!(!is_safe_anime_name("anime\\season1"));
        assert!(!is_safe_anime_name("/absolute/path"));
        assert!(!is_safe_anime_name("line\nfeed"));
    }

    #[test]
    fn download_filename_sanitization_replaces_unsafe_chars() {
        assert_eq!(sanitize_download_name("Frieren: Beyond Journey's End"), "Frieren__Beyond_Journey_s_End");
        assert_eq!(sanitize_download_name("../weird/name"), "___weird_name");
        assert_eq!(sanitize_download_name(""), "playlist");
    }
}
