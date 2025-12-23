use axum::{Router, routing::get};
use axum::{
    body::Body,
    extract::{Path, State},
    http,
    response::{Html, IntoResponse, Response},
};
use rust_embed::RustEmbed;
use std::fmt::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::fs;
use tokio::net::TcpListener;
use tower_http::services::ServeDir;

use crate::anilist;

#[derive(RustEmbed)]
#[folder = "assets/"]
struct Assets;

struct AppState {
    base_path: PathBuf,
}

async fn playlist_handler(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let mut m3u_content = String::from("#EXTM3U\n");

    let ip = local_ip_address::local_ip().unwrap();
    println!("Generating global playlist for IP: {}", ip);

    let base_url = format!("http://{}:8080", ip);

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
                                if ["mp4", "mkv", "webm"].contains(&ext) {
                                    let v_name = video.file_name().to_string_lossy().to_string();

                                    let clean_anime_name = name.replace("_", " ");
                                    let title = format!("{} - {}", clean_anime_name, v_name);

                                    let safe_anime_name = name.replace(" ", "%20");
                                    let cover_url =
                                        format!("{}/covers/{}.jpg", base_url, safe_anime_name);

                                    let safe_vname = v_name.replace(" ", "%20");
                                    let video_url =
                                        format!("{}/{}/{}", base_url, safe_anime_name, safe_vname);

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
        .header("Content-Type", "audio/x-mpegurl")
        .header(
            "Content-Disposition",
            "attachment; filename=\"library.m3u\"",
        )
        .body(Body::from(m3u_content))
        .unwrap()
}

async fn anime_playlist_handler(
    State(state): State<Arc<AppState>>,
    Path(anime_name): Path<String>,
) -> impl IntoResponse {
    let mut m3u_content = String::from("#EXTM3U\n");

    let ip = local_ip_address::local_ip().unwrap();
    let base_url = format!("http://{}:8080", ip);
    let anime_path = state.base_path.join(&anime_name);

    if let Ok(mut entries) = fs::read_dir(&anime_path).await {
        let mut videos = Vec::new();
        
        while let Ok(Some(entry)) = entries.next_entry().await {
            videos.push(entry);
        }
        videos.sort_by_key(|v| v.path());

        for video in videos {
            let v_path = video.path();
            if let Some(ext) = v_path.extension().and_then(|s| s.to_str()) {
                if ["mp4", "mkv", "webm"].contains(&ext) {
                    let v_name = video.file_name().to_string_lossy().to_string();

                    let clean_anime_name = anime_name.replace("_", " ");
                    let title = format!("{} - {}", clean_anime_name, v_name);

                    let safe_anime_name = anime_name.replace(" ", "%20");
                    let safe_vname = v_name.replace(" ", "%20");
                    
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
        
        let filename = format!("attachment; filename=\"{}.m3u8\"", anime_name);
        
        Response::builder()
            .header("Content-Type", "application/vnd.apple.mpegurl") 
            .header("Content-Disposition", filename)
            .body(Body::from(m3u_content))
            .unwrap()
        
    } else {
         http::StatusCode::NOT_FOUND.into_response()
    }
}

async fn index_handler(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let mut anime_cards = String::new();

    let covers_dir = state.base_path.join("covers");
    let _ = tokio::fs::create_dir_all(&covers_dir).await;

    let mut entries = fs::read_dir(&state.base_path).await.unwrap();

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
                        image_filename,
                        name,
                        display_name,
                        name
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
            <div class="grid-container">
                {} 
            </div>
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
    let anime_path = state.base_path.join(&anime_name);
    let mut video_list = String::new();

    if let Ok(mut entries) = fs::read_dir(&anime_path).await {
        let mut sorted_entries = Vec::new();
        while let Ok(Some(entry)) = entries.next_entry().await {
            sorted_entries.push(entry);
        }
        sorted_entries.sort_by_key(|entry| entry.path());

        for entry in sorted_entries {
            let path = entry.path();
            if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
                if ["mp4", "mkv", "webm"].contains(&ext) {
                    let file_name = entry.file_name().to_string_lossy().to_string();
                    let url = format!("/{}/{}", anime_name, file_name);

                    video_list.push_str(&format!(
                        "<div class='episode-link' onclick=\"playVideo('{}')\">
                            <div class='play-icon'>▶</div>
                            <div class='file-name'>{}</div>
                        </div>",
                        url, file_name
                    ));
                }
            }
        }
    }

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
                        
                        <video id="main-video" playsinline> 
                            <source src="" type="video/mp4">
                        </video>
    
                        <div class="controls">
                            <button id="play-btn" class="icon-btn" onclick="togglePlay()">▶</button>
    
                            <div class="volume-container">
                                <input type="range" min="0" max="1" step="0.1" value="1" oninput="setVolume(this.value)">
                            </div>
    
                            <div id="time-display" class="time-display">0:00 / 0:00</div>
    
                            <div id="progress-bar" class="progress-bar">
                                <div id="progress-filled" class="progress-filled"></div>
                            </div>
                            
                            <button class="icon-btn" onclick="toggleFullScreen()">⛶</button>
                        </div>
                    </div>
                </div>
    
                <script src="/player.js"></script>
            </body>
            </html>"#,
        anime_name, anime_name, video_list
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

pub async fn start(path: PathBuf) {
    println!("Server has been started!");
    println!("Serving from: {:?}", path);

    let shared_state = Arc::new(AppState {
        base_path: path.clone(),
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
        .route("/:name", get(watch_handler))
        .route("/:name/", get(watch_handler))
        .fallback_service(service)
        .with_state(shared_state);

    let addr = SocketAddr::from(([0, 0, 0, 0], 8080));
    let tcp_listener = TcpListener::bind(addr).await.unwrap();

    axum::serve(tcp_listener, page).await.unwrap()
}
