//! The client side of the web UI: browsing other devices and playing in mpv.
//! Every route here is limited to this PC, see `guard.rs`.

use std::ffi::OsString;
use std::sync::Arc;

use axum::{
    extract::{rejection::JsonRejection, Path, State},
    http::StatusCode,
    middleware,
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use urlencoding::encode;

use crate::mpv::{self, MpvError};
use crate::peers::{Address, PeerError};
use crate::server::{resolve_anime_directory, AppState};
use crate::{api, guard, pages};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/devices", get(devices_handler))
        .route("/devices/list", get(device_list_handler))
        .route("/devices/add", post(add_device_handler))
        .route("/devices/remove", post(remove_device_handler))
        .route("/devices/:device", get(remote_library_handler))
        .route("/devices/:device/:anime", get(remote_anime_handler))
        .route("/mpv/play", post(play_handler))
        .route_layer(middleware::from_fn(guard::this_pc_only))
}

#[derive(Deserialize)]
struct AddRequest {
    address: String,
    port: Option<u16>,
}

#[derive(Deserialize)]
struct PlayRequest {
    /// Key of the device that has the episode; this PC when left out.
    device: Option<String>,
    anime: String,
    episode: String,
}

async fn devices_handler() -> Html<String> {
    Html(pages::devices())
}

/// The list inside the Devices page, which keeps reloading it.
async fn device_list_handler(State(state): State<Arc<AppState>>) -> Html<String> {
    let statuses = state.peers.statuses().await;
    Html(pages::device_list(&statuses, |id| state.peers.is_own_id(id)))
}

fn saved_or_error(result: Result<(), String>) -> Response {
    match result {
        Ok(()) => Json(json!({})).into_response(),
        Err(message) => api::error(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

async fn add_device_handler(
    State(state): State<Arc<AppState>>,
    request: Result<Json<AddRequest>, JsonRejection>,
) -> Response {
    let request = match request {
        Ok(Json(request)) => request,
        Err(e) => return api::error(e.status(), "Enter an address and a port from 1 to 65535."),
    };
    match Address::parse(&request.address, request.port) {
        Some(address) => saved_or_error(state.peers.add(address)),
        None => api::error(
            StatusCode::BAD_REQUEST,
            "That doesn't look like an address. Try something like 192.168.1.9.",
        ),
    }
}

async fn remove_device_handler(
    State(state): State<Arc<AppState>>,
    request: Result<Json<Address>, JsonRejection>,
) -> Response {
    match request {
        Ok(Json(address)) => saved_or_error(state.peers.remove(&address)),
        Err(e) => api::error(e.status(), "Unknown device."),
    }
}

fn peer_error_status(error: &PeerError) -> StatusCode {
    match error {
        PeerError::UnknownDevice | PeerError::AnimeNotFound => StatusCode::NOT_FOUND,
        PeerError::TimedOut => StatusCode::GATEWAY_TIMEOUT,
        _ => StatusCode::BAD_GATEWAY,
    }
}

fn peer_error_page(error: PeerError) -> Response {
    let page = pages::message(
        "Can't open this device",
        &error.to_string(),
        "/devices",
        "Back to Devices",
    );
    (peer_error_status(&error), Html(page)).into_response()
}

async fn remote_library_handler(
    State(state): State<Arc<AppState>>,
    Path(device): Path<String>,
) -> Response {
    let load = async {
        let peer = state.peers.connect(&device).await?;
        let library = state.peers.library(&peer).await?;
        Ok((peer, library))
    };
    let (peer, library) = match load.await {
        Ok(result) => result,
        Err(e) => return peer_error_page(e),
    };

    let cards: Vec<pages::Card> = library
        .into_iter()
        .map(|anime| pages::Card {
            href: format!("/devices/{}/{}", encode(&device), encode(&anime.id)),
            title: anime.title,
            cover: anime.cover,
            playlist: None,
        })
        .collect();
    Html(pages::remote_library(&peer.name, &cards)).into_response()
}

async fn remote_anime_handler(
    State(state): State<Arc<AppState>>,
    Path((device, anime)): Path<(String, String)>,
) -> Response {
    let load = async {
        let peer = state.peers.connect(&device).await?;
        let anime = state.peers.anime(&peer, &anime).await?;
        Ok((peer, anime))
    };
    let (peer, anime) = match load.await {
        Ok(result) => result,
        Err(e) => return peer_error_page(e),
    };

    let back_href = format!("/devices/{}", encode(&device));
    let back_label = format!("Back to {}", peer.name);
    let mpv = pages::MpvTarget { peer: Some(device) };
    Html(pages::anime(&anime, &back_href, &back_label, Some(mpv))).into_response()
}

/// Starts mpv. The request only names an episode; the path or URL is looked up here.
async fn play_handler(
    State(state): State<Arc<AppState>>,
    request: Result<Json<PlayRequest>, JsonRejection>,
) -> Response {
    let request = match request {
        Ok(Json(request)) => request,
        Err(e) => return api::error(e.status(), "Unknown episode."),
    };

    let playlist = match &request.device {
        Some(device) => remote_playlist(&state, device, &request).await,
        None => local_playlist(&state, &request).await,
    };
    let playlist = match playlist {
        Ok(playlist) => playlist,
        Err((status, message)) => return api::error(status, &message),
    };

    match mpv::play(&playlist).await {
        Ok(()) => Json(json!({})).into_response(),
        Err(MpvError::NotInstalled) => api::error(
            StatusCode::NOT_IMPLEMENTED,
            "mpv is not installed on this PC. Install it, or play the episode in the browser.",
        ),
        Err(MpvError::Failed) => api::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "mpv could not play this episode. You can still try it in the browser.",
        ),
    }
}

/// Status and message for the page.
type PlayError = (StatusCode, String);

fn build_playlist(
    anime: api::AnimeDetail,
    episode: &str,
    remote: bool,
    media: impl Fn(api::Episode) -> OsString,
) -> Result<mpv::Playlist, PlayError> {
    let start = anime
        .episodes
        .iter()
        .position(|e| e.id == episode)
        .ok_or_else(|| (StatusCode::NOT_FOUND, "This episode no longer exists.".to_string()))?;
    Ok(mpv::Playlist {
        title: anime.title,
        media: anime.episodes.into_iter().map(media).collect(),
        start,
        remote,
    })
}

async fn local_playlist(
    state: &AppState,
    request: &PlayRequest,
) -> Result<mpv::Playlist, PlayError> {
    let not_found = |code| (code, "This anime no longer exists.".to_string());
    let folder = resolve_anime_directory(state, &request.anime).await.map_err(not_found)?;
    let anime = api::local_anime(state, &request.anime).await.map_err(not_found)?;
    build_playlist(anime, &request.episode, false, |e| folder.join(e.id).into())
}

async fn remote_playlist(
    state: &AppState,
    device: &str,
    request: &PlayRequest,
) -> Result<mpv::Playlist, PlayError> {
    let load = async {
        let peer = state.peers.connect(device).await?;
        state.peers.anime(&peer, &request.anime).await
    };
    let anime = load
        .await
        .map_err(|e: PeerError| (peer_error_status(&e), e.to_string()))?;
    build_playlist(anime, &request.episode, true, |e| e.url.into())
}
