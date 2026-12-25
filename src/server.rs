use axum::{
    body::Body,
    extract::{ConnectInfo, Path, State},
    http::{self, HeaderMap},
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
use std::sync::{Arc, Mutex, PoisonError};
use tokio::fs;
use tokio::net::TcpListener;
use tokio::signal;
use tokio::sync::Semaphore;
use tokio_util::io::ReaderStream;
use tower_http::cors::{AllowOrigin, Any, CorsLayer};
use tower_http::services::ServeDir;
use tracing::{error, info, warn};
use urlencoding::encode;

use crate::discovery::Discovery;
use crate::peers::Peers;
use crate::titles::display_title;
use crate::transcode::{TranscodeError, Transcoder};
use crate::{anilist, api, client, config, guard, pages, Cli};

#[derive(RustEmbed)]
#[folder = "assets/"]
struct Assets;

pub struct AppState {
    pub base_path: PathBuf,
    canonical_base_path: PathBuf,
    local_ip: IpAddr,
    port: u16,
    pub server_id: String,
    pub server_name: String,
    /// Present only when started with `--transcode`.
    pub transcoder: Option<Transcoder>,
    pub peers: Arc<Peers>,
    poster_fetch_semaphore: Arc<Semaphore>,
    /// Anime whose poster is being fetched, so that reloading a page doesn't fetch it twice.
    poster_fetches: Arc<Mutex<HashSet<String>>>,
}

/// Represents a video file found in an anime directory.
/// `relative_path` is relative to the anime folder, e.g. "Season 01/episode.mkv" or just "episode.mkv".
#[derive(Clone)]
pub struct VideoEntry {
    /// Season name if inside a season subfolder, None if flat
    pub season: Option<String>,
    /// The video file name
    pub file_name: String,
    /// Path segments relative to the anime folder (for URL building)
    /// e.g. vec!["Season 01", "episode.mkv"] or vec!["episode.mkv"]
    pub relative_parts: Vec<String>,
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

pub fn is_safe_anime_name(name: &str) -> bool {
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

pub async fn resolve_anime_directory(
    state: &AppState,
    anime_name: &str,
) -> Result<PathBuf, http::StatusCode> {
    if !is_safe_anime_name(anime_name) {
        warn!("Rejected unsafe anime name: {}", anime_name);
        return Err(http::StatusCode::BAD_REQUEST);
    }

    let joined = state.base_path.join(anime_name);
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

    Ok(canonical_anime)
}

/// Whether a folder in the library is an anime, and not covers, thumbnails or hidden.
pub fn is_anime_name(name: &str) -> bool {
    name != "covers" && name != "thumbs" && !name.starts_with('.')
}

/// Lists the anime folders in the library, sorted by name.
pub async fn list_anime_names(base_path: &StdPath) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    let mut entries = fs::read_dir(base_path).await?;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let is_dir = entry.file_type().await.is_ok_and(|t| t.is_dir());
        if let (true, Ok(name)) = (is_dir, entry.file_name().into_string()) {
            if is_anime_name(&name) {
                names.push(name);
            }
        }
    }
    names.sort();
    Ok(names)
}

/// Downloads posters in the background for anime that don't have one yet.
pub fn queue_poster_fetches<'a>(state: &AppState, names: impl Iterator<Item = &'a str>) {
    for name in names.take(POSTER_FETCH_BATCH_LIMIT) {
        let fetches = state.poster_fetches.clone();
        let is_new = fetches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name.to_string());
        if !is_new {
            continue;
        }

        let name = name.to_string();
        let path = state.base_path.join("covers").join(format!("{}.jpg", name));
        let sem = state.poster_fetch_semaphore.clone();
        tokio::spawn(async move {
            if let Ok(_permit) = sem.acquire_owned().await {
                anilist::fetch_poster(name.clone(), path).await;
            }
            fetches
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&name);
        });
    }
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
pub async fn collect_videos(anime_path: &std::path::Path) -> Vec<VideoEntry> {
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

/// The heading a video is listed under, in an anime that has seasons.
pub fn season_heading(video: &VideoEntry) -> &str {
    video.season.as_deref().unwrap_or("Extras")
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
pub fn build_video_path(anime_name: &str, video: &VideoEntry) -> String {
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

    for name in list_anime_names(&state.base_path).await.unwrap_or_default() {
        let anime_path = state.base_path.join(&name);
        let videos = collect_videos(&anime_path).await;

        let clean_anime_name = display_title(&name);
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
    let anime_path = match resolve_anime_directory(&state, &anime_name).await {
        Ok(result) => result,
        Err(code) => return code.into_response(),
    };

    let mut m3u_content = String::from("#EXTM3U\n");
    let base_url = format!("http://{}:{}", state.local_ip, state.port);
    let use_stream_route = state.transcoder.is_some();
    let safe_anime_name = encode(&anime_name);
    let cover_url = format!("{}/covers/{}.jpg", base_url, safe_anime_name);
    let clean_anime_name = display_title(&anime_name);

    let videos = collect_videos(&anime_path).await;

    for video in &videos {
        let title = format!("{} - {}", clean_anime_name, video.file_name);
        let video_url = build_video_url(&base_url, &anime_name, video, use_stream_route);

        let _ = writeln!(
            m3u_content,
            "#EXTINF:-1 tvg-logo=\"{}\",{}",
            cover_url, title
        );
        let _ = writeln!(m3u_content, "{}", video_url);
    }

    let safe_filename = sanitize_download_name(&anime_name);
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

    let canonical_anime_path = match resolve_anime_directory(&state, &anime_name).await {
        Ok(result) => result,
        Err(code) => return code.into_response(),
    };

    let relative_file_path = file_path.trim_start_matches('/');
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

async fn index_handler(
    State(state): State<Arc<AppState>>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let covers_dir = state.base_path.join("covers");
    if let Err(e) = tokio::fs::create_dir_all(&covers_dir).await {
        error!("Failed to create covers directory: {}", e);
    }

    let library = match api::local_library(&state).await {
        Ok(library) => library,
        Err(e) => {
            error!(
                "Failed to read base directory '{}': {}",
                state.base_path.display(),
                e
            );
            return Html("<html><body><h1>Error</h1><p>Failed to read library.</p></body></html>").into_response();
        }
    };

    let cards: Vec<pages::Card> = library
        .anime
        .into_iter()
        .map(|anime| {
            let href = format!("/{}", encode(&anime.id));
            pages::Card {
                title: anime.title,
                cover: anime.cover,
                playlist: Some(format!("{}/playlist.m3u", href)),
                href,
            }
        })
        .collect();

    let viewer = if guard::is_this_pc(address, &headers) {
        pages::Viewer::ThisPc
    } else if address.ip() == state.local_ip {
        pages::Viewer::ThisPcByLanIp { port: state.port }
    } else {
        pages::Viewer::OtherDevice
    };
    Html(pages::library(&cards, &state.base_path, viewer)).into_response()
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
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(anime_name): Path<String>,
) -> impl IntoResponse {
    let anime = match api::local_anime(&state, &anime_name).await {
        Ok(result) => result,
        Err(http::StatusCode::NOT_FOUND) => {
            return Html("<html><body><h1>Not Found</h1><p>Anime not found</p><a href='/'>Back to Library</a></body></html>".to_string()).into_response();
        }
        Err(code) => return code.into_response(),
    };

    let mpv = guard::is_this_pc(address, &headers).then_some(pages::MpvTarget { peer: None });
    Html(pages::anime(&anime, "/", "Back to Library", mpv)).into_response()
}

pub async fn mpv_script_handler() -> impl IntoResponse {
    match Assets::get("mpv.js") {
        Some(content) => ([("Content-Type", "text/javascript")], content.data).into_response(),
        None => http::StatusCode::NOT_FOUND.into_response(),
    }
}

pub async fn devices_script_handler() -> impl IntoResponse {
    match Assets::get("devices.js") {
        Some(content) => ([("Content-Type", "text/javascript")], content.data).into_response(),
        None => http::StatusCode::NOT_FOUND.into_response(),
    }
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

/// Waits for Ctrl+C, or for the signal that service managers send.
async fn shutdown_requested() {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("Failed to install Ctrl+C handler");
    };
    #[cfg(unix)]
    {
        let mut terminate = signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("Failed to install SIGTERM handler");
        tokio::select! {
            _ = ctrl_c => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    ctrl_c.await;
}

/// All routes. `cors_layer` covers the ones that serve the library to other devices, but
/// never the client routes, which only this PC may use.
fn router(state: Arc<AppState>, cors_layer: CorsLayer) -> Router {
    let path = &state.base_path;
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
        .route("/mpv.js", get(mpv_script_handler))
        .route("/devices.js", get(devices_script_handler))
        .nest_service("/covers", ServeDir::new(path.join("covers")))
        .nest_service("/thumbs", ServeDir::new(path.join("thumbs")))
        .route("/:name", get(watch_handler))
        .route("/:name/", get(watch_handler))
        .merge(api::routes())
        .fallback_service(ServeDir::new(path))
        .layer(cors_layer);

    page.merge(client::routes()).with_state(state)
}

pub async fn start(args: Cli, path: PathBuf, local_ip: IpAddr) {
    let Cli { port, cors_any, transcode, no_discovery, .. } = args;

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

    let config_dir = config::config_dir();
    let server_id = config::load_server_id(config_dir.as_deref());
    let server_name = gethostname::gethostname().to_string_lossy().into_owned();
    let peers = match Peers::load(&server_id, config_dir) {
        Ok(peers) => Arc::new(peers),
        Err(e) => {
            error!("Failed to set up the HTTP client: {}", e);
            std::process::exit(1);
        }
    };

    let shared_state = Arc::new(AppState {
        base_path: path,
        canonical_base_path,
        local_ip,
        port,
        server_id: server_id.clone(),
        server_name: server_name.clone(),
        transcoder,
        peers: peers.clone(),
        poster_fetch_semaphore: Arc::new(Semaphore::new(POSTER_FETCH_CONCURRENCY)),
        poster_fetches: Arc::default(),
    });

    let cors_layer = build_cors_layer(local_ip, port, cors_any);
    if cors_any {
        warn!("CORS is fully open (--cors-any). Prefer default restricted mode on shared networks.");
    }

    let page = router(shared_state, cors_layer);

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

    let discovery = if no_discovery {
        None
    } else {
        Discovery::start(&server_id, &server_name, port, peers)
    };

    // Graceful shutdown handler
    let shutdown_signal = async {
        shutdown_requested().await;
        info!("\n🛑 Shutdown signal received, stopping server...");
        if let Some(discovery) = discovery {
            discovery.stop().await;
        }
    };

    axum::serve(
        tcp_listener,
        page.into_make_service_with_connect_info::<SocketAddr>(),
    )
        .with_graceful_shutdown(shutdown_signal)
        .await
        .unwrap_or_else(|e| error!("Server error: {}", e));

    info!("👋 Server stopped gracefully. Goodbye!");
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    /// A server with a temporary library.
    pub struct TestLibrary {
        root: PathBuf,
        router: Router,
    }

    impl TestLibrary {
        pub fn new(test_name: &str, files: &[&str]) -> Self {
            Self::with_cors(test_name, files, false)
        }

        fn with_cors(test_name: &str, files: &[&str], cors_any: bool) -> Self {
            let root = std::env::temp_dir().join(format!("runami-{}-{}", test_name, std::process::id()));
            std::fs::create_dir_all(&root).unwrap();
            for file in files {
                let path = root.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, b"x").unwrap();
            }

            let local_ip = IpAddr::from([192, 168, 1, 7]);
            let state = AppState {
                base_path: root.clone(),
                canonical_base_path: root.canonicalize().unwrap(),
                local_ip,
                port: 8080,
                server_id: "test-id".to_string(),
                server_name: "Test PC".to_string(),
                transcoder: None,
                peers: Arc::new(Peers::load("test-id", None).unwrap()),
                // No permits, so tests never contact AniList.
                poster_fetch_semaphore: Arc::new(Semaphore::new(0)),
                poster_fetches: Arc::default(),
            };
            let router = router(Arc::new(state), build_cors_layer(local_ip, 8080, cors_any));
            Self { root, router }
        }

        async fn send(&self, client: &str, mut request: Request<Body>) -> (StatusCode, HeaderMap, String) {
            let client: SocketAddr = client.parse().unwrap();
            request.extensions_mut().insert(ConnectInfo(client));
            let response = self.router.clone().oneshot(request).await.unwrap();
            let (parts, body) = response.into_parts();
            let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
            (parts.status, parts.headers, String::from_utf8_lossy(&body).into_owned())
        }
    }

    impl Drop for TestLibrary {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    pub async fn get_json(library: &TestLibrary, path: &str) -> (StatusCode, serde_json::Value) {
        let request = Request::get(path).body(Body::empty()).unwrap();
        let (status, headers, body) = library.send("192.168.1.20:5000", request).await;
        assert_eq!(headers["content-type"], "application/json");
        (status, serde_json::from_str(&body).unwrap())
    }

    const PC: &str = "127.0.0.1:5000";
    const PHONE: &str = "192.168.1.20:5000";

    fn get_page(path: &str, host: &str) -> Request<Body> {
        Request::get(path).header("host", host).body(Body::empty()).unwrap()
    }

    #[tokio::test]
    async fn client_controls_are_only_shown_on_this_pc() {
        let library = TestLibrary::new("controls", &["Show/1.mkv"]);
        for (client, host, expected) in [
            (PC, "localhost:8080", true),
            (PC, "evil.example:8080", false),
            (PHONE, "192.168.1.7:8080", false),
        ] {
            let (_, _, index) = library.send(client, get_page("/", host)).await;
            assert_eq!(index.contains("/devices"), expected, "{client} {host}");
            let (_, _, show) = library.send(client, get_page("/Show", host)).await;
            assert_eq!(show.contains("mpv"), expected, "{client} {host}");
            assert!(show.contains("data-url='/Show/1.mkv'"));
        }
    }

    #[tokio::test]
    async fn client_routes_are_guarded_even_with_open_cors() {
        let library = TestLibrary::with_cors("guarded", &["Show/1.mkv"], true);
        for path in ["/devices", "/devices/list", "/devices/x", "/devices/x/y"] {
            let (status, ..) = library.send(PHONE, get_page(path, "192.168.1.7:8080")).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
        for path in ["/mpv/play", "/devices/add", "/devices/remove"] {
            let post = |origin: &str, content_type: &str| {
                Request::post(path)
                    .header("host", "localhost:8080")
                    .header("origin", origin)
                    .header("content-type", content_type)
                    .body(Body::from("{}"))
                    .unwrap()
            };
            let json = "application/json";
            let (status, headers, _) = library.send(PC, post("http://evil.example", json)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
            assert!(!headers.contains_key("access-control-allow-origin"), "{path}");
            let (status, ..) = library.send(PHONE, post("http://localhost:8080", json)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
            let (status, ..) = library.send(PC, post("http://localhost:8080", "text/plain")).await;
            assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{path}");
        }
    }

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
