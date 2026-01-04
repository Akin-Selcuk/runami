use axum::{Router, routing::get};
use axum::{
    body::Body,
    extract::{Path, State},
    http,
    response::{Html, IntoResponse, Response},
};
use urlencoding::{encode, decode};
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
use tracing::{info, warn, error};

use crate::anilist;

#[derive(RustEmbed)]
#[folder = "assets/"]
struct Assets;

struct AppState {
    base_path: PathBuf,
    local_ip: IpAddr,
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
                    if name == "covers" {
                        continue;
                    }

                    let anime_path = state.base_path.join(&name);

                    if let Ok(mut video_entries) = fs::read_dir(&anime_path).await {
                        let mut videos = Vec::new();
                        while let Ok(Some(video)) = video_entries.next_entry().await {
                            videos.push(video);
                        }
                        videos.sort_by_key(|v| v.path());

                        for video in videos {
                            let v_path = video.path();
                            if let Some(ext) = v_path.extension().and_then(|s| s.to_str()) {
                                if ["mp4", "mkv", "webm"].contains(&ext.to_lowercase().as_str()) {
                                    let v_name = video.file_name().to_string_lossy().to_string();

                                    let clean_anime_name = name.replace("_", " ");
                                    let title = format!("{} - {}", clean_anime_name, v_name);

                                    let safe_anime_name = encode(&name);
                                    let safe_vname = encode(&v_name);
                                    
                                    let cover_url = format!("{}/covers/{}.jpg", base_url, safe_anime_name);
                                    let video_url = format!("{}/{}/{}", base_url, safe_anime_name, safe_vname);

                                    let _ = writeln!(
                                        m3u_content,
                                        "#EXTINF:-1 tvg-logo=\"{}\" group-title=\"{}\",{}",
                                        cover_url, clean_anime_name, title
                                    );
                                    let _ = writeln!(m3u_content, "{}", video_url);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    Response::builder()
        .header("Content-Type", "audio/x-mpegurl; charset=utf-8")
        .header("Content-Disposition", "attachment; filename=\"library.m3u\"")
        .header("Cache-Control", "no-cache")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from(m3u_content))
        .unwrap()
}

async fn anime_playlist_handler(
    State(state): State<Arc<AppState>>,
    Path(anime_name): Path<String>,
) -> impl IntoResponse {
    // Decode URL-encoded folder name (handles spaces as %20 or +)
    let decoded_name = decode(&anime_name)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| anime_name.clone());
    
    let mut m3u_content = String::from("#EXTM3U\n");

    let base_url = format!("http://{}:8080", state.local_ip);
    let anime_path = state.base_path.join(&decoded_name);

    if let Ok(mut entries) = fs::read_dir(&anime_path).await {
        let mut videos = Vec::new();
        
        while let Ok(Some(entry)) = entries.next_entry().await {
            videos.push(entry);
        }
        videos.sort_by_key(|v| v.path());

        for video in videos {
            let v_path = video.path();
            if let Some(ext) = v_path.extension().and_then(|s| s.to_str()) {
                if ["mp4", "mkv", "webm"].contains(&ext.to_lowercase().as_str()) {
                    let v_name = video.file_name().to_string_lossy().to_string();

                    let clean_anime_name = decoded_name.replace("_", " ");
                    let title = format!("{} - {}", clean_anime_name, v_name);

                    let safe_anime_name = encode(&decoded_name);
                    let safe_vname = encode(&v_name);
                    
                    let cover_url = format!("{}/covers/{}.jpg", base_url, safe_anime_name);
                    let video_url = format!("{}/{}/{}", base_url, safe_anime_name, safe_vname);

                    let _ = writeln!(
                        m3u_content,
                        "#EXTINF:-1 tvg-logo=\"{}\",{}",
                        cover_url, title
                    );
                    let _ = writeln!(m3u_content, "{}", video_url);
                }
            }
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
        
    } else {
        warn!("Anime folder not found: {}", decoded_name);
        http::StatusCode::NOT_FOUND.into_response()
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
                    if name == "covers" {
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

async fn watch_handler(
    State(state): State<Arc<AppState>>,
    Path(anime_name): Path<String>,
) -> impl IntoResponse {
    // Decode URL-encoded folder name (handles spaces as %20 or +)
    let decoded_name = decode(&anime_name)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| anime_name.clone());
    
    let anime_path = state.base_path.join(&decoded_name);
    let mut video_list = String::new();
    let thumbs_dir = state.base_path.join("thumbs").join(&decoded_name);

    if let Ok(mut entries) = fs::read_dir(&anime_path).await {
        let mut sorted_entries = Vec::new();
        while let Ok(Some(entry)) = entries.next_entry().await {
            sorted_entries.push(entry);
        }
        sorted_entries.sort_by_key(|entry| entry.path());

        for entry in sorted_entries {
            let path = entry.path();
            if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
                if ["mp4", "mkv", "webm"].contains(&ext.to_lowercase().as_str()) {
                    let file_name = entry.file_name().to_string_lossy().to_string();
                    let safe_anime = encode(&decoded_name);
                    let safe_file = encode(&file_name);
                    let url = format!("/{}/{}", safe_anime, safe_file);
                    
                    // Check for thumbnail
                    let thumb_name = format!("{}.jpg", file_name);
                    let thumb_path = thumbs_dir.join(&thumb_name);
                    let thumb_style = if thumb_path.exists() {
                        format!("background-image: url('/thumbs/{}/{}');", safe_anime, encode(&thumb_name))
                    } else {
                        String::new()
                    };

                    video_list.push_str(&format!(
                        "<div class='episode-link' data-url='{}' onclick=\"playVideo('{}')\">
                            <div class='episode-thumb' style='{}'></div>
                            <div class='play-icon'>▶</div>
                            <div class='file-name'>{}</div>
                        </div>",
                        url, url, thumb_style, file_name
                    ));
                }
            }
        }
    } else {
        warn!("Anime folder not found for watch: {}", decoded_name);
        return Html(format!(
            "<html><body><h1>Not Found</h1><p>Anime '{}' not found</p><a href='/'>Back to Library</a></body></html>",
            decoded_name
        ));
    }

    let display_name = decoded_name.replace("_", " ");

    let html = format!(
        r#"<!DOCTYPE html>
            <html>
            <head>
                <title>Watching {}</title>
                <meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no">
                
                <link rel="stylesheet" href="/style.css">
                <link rel="stylesheet" href="/player.css">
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
        display_name, display_name, video_list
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
        .route("/", get(index_handler))
        .route("/playlist.m3u", get(playlist_handler))
        // NEW ROUTE: Specific Anime Playlist (Binge Mode)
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
                .allow_headers(Any)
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
