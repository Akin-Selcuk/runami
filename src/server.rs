use axum::{
    body::Body,
    extract::{Path, State},
    http,
    response::{Html, IntoResponse, Response},
};
use axum::{routing::get, Router};
use rust_embed::RustEmbed;
use std::fmt::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::fs;
use tokio::net::TcpListener;
use tokio::signal;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::ServeDir;
use tracing::{error, info, warn};
use urlencoding::{decode, encode};

use crate::anilist;

#[derive(RustEmbed)]
#[folder = "assets/"]
struct Assets;

struct AppState {
    base_path: PathBuf,
    local_ip: IpAddr,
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
    /// Full path on disk
    #[allow(dead_code)]
    full_path: PathBuf,
}

const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "webm"];

fn is_video_file(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|ext| VIDEO_EXTENSIONS.contains(&ext.to_lowercase().as_str()))
        .unwrap_or(false)
}

/// Collects all video files from an anime directory, handling both flat and season-based layouts.
/// Returns videos sorted by season (if any) then by filename.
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

    let mut has_season_dirs = false;

    // First pass: check for season subdirectories and collect them
    let mut season_dirs = Vec::new();
    let mut flat_videos = Vec::new();

    for entry in &dir_entries {
        let path = entry.path();
        if let Ok(ft) = entry.file_type().await {
            if ft.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                // Detect season-like directories (e.g. "Season 01", "Season 1", "S01", etc.)
                let lower = name.to_lowercase();
                if lower.starts_with("season")
                    || lower.starts_with("s0")
                    || lower.starts_with("s1")
                    || lower.starts_with("s2")
                    || lower.starts_with("s3")
                    || lower.starts_with("s4")
                    || lower.starts_with("s5")
                    || lower.starts_with("s6")
                    || lower.starts_with("s7")
                    || lower.starts_with("s8")
                    || lower.starts_with("s9")
                {
                    has_season_dirs = true;
                    season_dirs.push((name, path));
                }
            } else if is_video_file(&path) {
                let file_name = entry.file_name().to_string_lossy().to_string();
                flat_videos.push(VideoEntry {
                    season: None,
                    file_name: file_name.clone(),
                    relative_parts: vec![file_name],
                    full_path: path,
                });
            }
        }
    }

    if has_season_dirs {
        // Sort season directories naturally
        season_dirs.sort_by(|a, b| a.0.cmp(&b.0));

        for (season_name, season_path) in season_dirs {
            if let Ok(mut season_entries) = fs::read_dir(&season_path).await {
                let mut season_videos = Vec::new();
                while let Ok(Some(entry)) = season_entries.next_entry().await {
                    let path = entry.path();
                    if is_video_file(&path) {
                        let file_name = entry.file_name().to_string_lossy().to_string();
                        season_videos.push(VideoEntry {
                            season: Some(season_name.clone()),
                            file_name: file_name.clone(),
                            relative_parts: vec![season_name.clone(), file_name],
                            full_path: path,
                        });
                    }
                }
                season_videos.sort_by(|a, b| a.file_name.cmp(&b.file_name));
                videos.extend(season_videos);
            }
        }

        // Also include any flat videos at the root alongside seasons (extras, specials, etc.)
        flat_videos.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        videos.extend(flat_videos);
    } else {
        // Pure flat layout
        flat_videos.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        videos = flat_videos;
    }

    videos
}

/// Build a URL-encoded relative path for a video (relative to base_url)
fn build_video_url(base_url: &str, anime_name: &str, video: &VideoEntry) -> String {
    let mut url = format!("{}/{}", base_url, encode(anime_name));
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

    let base_url = format!("http://{}:8080", state.local_ip);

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
                        let video_url = build_video_url(&base_url, &name, video);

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

    Response::builder()
        .header("Content-Type", "audio/x-mpegurl; charset=utf-8")
        .header(
            "Content-Disposition",
            "attachment; filename=\"library.m3u\"",
        )
        .header("Cache-Control", "no-cache")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from(m3u_content))
        .unwrap()
}

async fn anime_playlist_handler(
    State(state): State<Arc<AppState>>,
    Path(anime_name): Path<String>,
) -> impl IntoResponse {
    let decoded_name = decode(&anime_name)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| anime_name.clone());

    let anime_path = state.base_path.join(&decoded_name);

    if !anime_path.is_dir() {
        warn!("Anime folder not found: {}", decoded_name);
        return http::StatusCode::NOT_FOUND.into_response();
    }

    let mut m3u_content = String::from("#EXTM3U\n");
    let base_url = format!("http://{}:8080", state.local_ip);
    let safe_anime_name = encode(&decoded_name);
    let cover_url = format!("{}/covers/{}.jpg", base_url, safe_anime_name);
    let clean_anime_name = decoded_name.replace("_", " ");

    let videos = collect_videos(&anime_path).await;

    for video in &videos {
        let title = format!("{} - {}", clean_anime_name, video.file_name);
        let video_url = build_video_url(&base_url, &decoded_name, video);

        let _ = writeln!(
            m3u_content,
            "#EXTINF:-1 tvg-logo=\"{}\",{}",
            cover_url, title
        );
        let _ = writeln!(m3u_content, "{}", video_url);
    }

    let safe_filename = decoded_name.replace(" ", "_");
    let filename = format!("attachment; filename=\"{}.m3u\"", safe_filename);

    Response::builder()
        .header("Content-Type", "audio/x-mpegurl; charset=utf-8")
        .header("Content-Disposition", filename)
        .header("Cache-Control", "no-cache")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from(m3u_content))
        .unwrap()
        .into_response()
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
            error!("Failed to read base directory: {}", e);
            return Html(format!(
                "<html><body><h1>Error</h1><p>Failed to read library: {}</p></body></html>",
                e
            ));
        }
    };

    while let Ok(Some(entry)) = entries.next_entry().await {
        if let Ok(file_type) = entry.file_type().await {
            if file_type.is_dir() {
                if let Ok(name) = entry.file_name().into_string() {
                    if name == "covers" || name == "thumbs" {
                        continue;
                    }

                    let image_filename = format!("{}.jpg", name);
                    let local_image_path = covers_dir.join(&image_filename);

                    if !local_image_path.exists() {
                        let name_clone = name.clone();
                        let path_clone = local_image_path.clone();

                        tokio::spawn(async move {
                            anilist::fetch_poster(name_clone, path_clone).await;
                        });
                    }

                    let display_name = name.replace("_", " ");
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
        Some(content) => Response::builder()
            .header("Content-Type", "text/css")
            .body(Body::from(content.data))
            .unwrap()
            .into_response(),

        None => http::StatusCode::NOT_FOUND.into_response(),
    }
}

async fn favicon_handler() -> impl IntoResponse {
    match Assets::get("favicon.ico") {
        Some(content) => Response::builder()
            .header("Content-Type", "image/x-icon")
            .body(Body::from(content.data))
            .unwrap()
            .into_response(),

        None => http::StatusCode::NOT_FOUND.into_response(),
    }
}

async fn watch_handler(
    State(state): State<Arc<AppState>>,
    Path(anime_name): Path<String>,
) -> impl IntoResponse {
    let decoded_name = decode(&anime_name)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| anime_name.clone());

    let anime_path = state.base_path.join(&decoded_name);
    let thumbs_dir = state.base_path.join("thumbs").join(&decoded_name);

    if !anime_path.is_dir() {
        warn!("Anime folder not found for watch: {}", decoded_name);
        return Html(format!(
            "<html><body><h1>Not Found</h1><p>Anime '{}' not found</p><a href='/'>Back to Library</a></body></html>",
            decoded_name
        ));
    }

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
                    video_season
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

        video_list.push_str(&format!(
            "<div class='episode-link' data-url='{}' onclick=\"playVideo('{}')\">
                <div class='episode-thumb' style='{}'></div>
                <div class='play-icon'>▶</div>
                <div class='file-name'>{}</div>
            </div>",
            url, url, thumb_style, video.file_name
        ));
    }

    let display_name = decoded_name.replace("_", " ");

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
                                    if (data[url]) {{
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

    Html(html)
}

pub async fn script_handler() -> impl IntoResponse {
    match Assets::get("player.js") {
        Some(content) => Response::builder()
            .header("Content-Type", "text/javascript")
            .body(Body::from(content.data))
            .unwrap()
            .into_response(),
        None => http::StatusCode::NOT_FOUND.into_response(),
    }
}

pub async fn player_css_handler() -> impl IntoResponse {
    match Assets::get("player.css") {
        Some(content) => Response::builder()
            .header("Content-Type", "text/css")
            .body(Body::from(content.data))
            .unwrap()
            .into_response(),
        None => http::StatusCode::NOT_FOUND.into_response(),
    }
}

pub async fn start(path: PathBuf, local_ip: IpAddr) {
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

    let shared_state = Arc::new(AppState {
        base_path: path.clone(),
        local_ip,
    });

    let service = ServeDir::new(&path);

    let page = Router::new()
        .route("/favicon.ico", get(favicon_handler))
        .route("/", get(index_handler))
        .route("/playlist.m3u", get(playlist_handler))
        // Specific Anime Playlist (Binge Mode)
        .route("/:name/playlist.m3u", get(anime_playlist_handler))
        .route("/style.css", get(style_handler))
        .route("/player.js", get(script_handler))
        .route("/player.css", get(player_css_handler))
        .nest_service("/covers", ServeDir::new(path.join("covers")))
        .nest_service("/thumbs", ServeDir::new(path.join("thumbs")))
        .route("/:name", get(watch_handler))
        .route("/:name/", get(watch_handler))
        .fallback_service(service)
        .with_state(shared_state)
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        );

    let addr = SocketAddr::from(([0, 0, 0, 0], 8080));
    let tcp_listener = match TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(e) => {
            error!("Failed to bind to port 8080: {}", e);
            error!("Is another instance already running?");
            std::process::exit(1);
        }
    };

    info!("✅ Server running at http://{}:8080", local_ip);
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
