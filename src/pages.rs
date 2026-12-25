//! HTML pages. The library and anime pages are shared by this server's own files and other
//! devices, so every value is escaped here.

use std::path::Path;

use crate::api::AnimeDetail;
use crate::peers::DeviceStatus;

/// One anime in a library grid. URLs are already percent-encoded.
pub struct Card {
    pub title: String,
    pub href: String,
    pub cover: Option<String>,
    pub playlist: Option<String>,
}

/// Who is looking at the library page.
pub enum Viewer {
    /// Gets mpv and the Devices page.
    ThisPc,
    /// Also this PC, but through its network address, where those are not available.
    ThisPcByLanIp { port: u16 },
    OtherDevice,
}

/// Makes the episodes on a page open in mpv.
pub struct MpvTarget {
    /// Key of the device that has the episodes; `None` for this PC.
    pub peer: Option<String>,
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// An escaped `style` value that shows an image, or nothing. In percent-encoded URLs only
/// the quote could end the CSS string, and it can't appear there unencoded.
fn background_image(url: Option<&str>) -> String {
    match url {
        Some(url) => {
            let url = url.replace('"', "%22").replace('\\', "%5C");
            escape_html(&format!("background-image: url(\"{}\");", url))
        }
        None => String::new(),
    }
}

fn card_html(card: &Card) -> String {
    let playlist = match &card.playlist {
        Some(url) => format!(
            "<div class='card-actions'>
                <a href='{}' class='playlist-btn'>▶ Binge in App</a>
            </div>",
            escape_html(url)
        ),
        None => String::new(),
    };
    format!(
        r#"
        <div class='anime-card' style='{}'>
            <a href='{}' class='card-link'></a>
            <div class='card-content'>
                <span class='anime-title'>{}</span>
                {}
            </div>
        </div>
        "#,
        background_image(card.cover.as_deref()),
        escape_html(&card.href),
        escape_html(&card.title),
        playlist
    )
}

/// The page around a poster grid. `header` and `notice` are HTML.
fn library_html(title: &str, header: &str, notice: &str, cards: &[Card]) -> String {
    let anime_cards: String = cards.iter().map(card_html).collect();
    format!(
        r#"<!DOCTYPE html>
        <html>
        <head>
            <title>{}</title>
            <link rel="stylesheet" href="/style.css">
        </head>
        <body>
            {}
            <div class="search-container">
                <input type="text" id="search-input" class="search-input" placeholder="🔍 Search anime..." oninput="filterAnime(this.value)">
            </div>
            {}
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
        escape_html(title),
        header,
        notice,
        anime_cards
    )
}

/// This server's own library.
pub fn library(cards: &[Card], folder: &Path, viewer: Viewer) -> String {
    let mut header = "<h1>Library</h1>".to_string();
    let mut notice = String::new();

    match viewer {
        Viewer::ThisPc => {
            header = r#"<div class="page-header"><h1>Library</h1><a href="/devices" class="back-btn">Devices</a></div>"#.to_string();
            if cards.is_empty() {
                notice = format!(
                    r#"<div class="notice"><h2>No anime here yet</h2>
                    <p>Add a folder for each anime to <code>{}</code>, or watch from your phone or another PC in <a href="/devices">Devices</a>.</p></div>"#,
                    escape_html(&folder.display().to_string())
                );
            }
        }
        Viewer::ThisPcByLanIp { port } => {
            notice = format!(
                r#"<div class="notice"><p>To play in mpv and browse your other devices, open <a href="http://localhost:{port}/">localhost:{port}</a> on this PC.</p></div>"#
            );
        }
        Viewer::OtherDevice if cards.is_empty() => {
            notice = r#"<div class="notice"><h2>No anime here yet</h2>
                <p>Add some on the PC that runs Runami, then reload this page.</p></div>"#
                .to_string();
        }
        Viewer::OtherDevice => {}
    }

    library_html("Runami", &header, &notice, cards)
}

/// The library of another device.
pub fn remote_library(device: &str, cards: &[Card]) -> String {
    let header = format!(
        r#"<div class="nav-bar">
            <a href="/devices" class="back-btn">← Back to Devices</a>
            <h1>{}</h1>
        </div>"#,
        escape_html(device)
    );
    let notice = if cards.is_empty() {
        r#"<div class="notice"><p>This device has no anime.</p></div>"#
    } else {
        ""
    };
    library_html(&format!("{device} - Runami"), &header, notice, cards)
}

/// The episodes of one anime, with the browser player.
pub fn anime(
    anime: &AnimeDetail,
    back_href: &str,
    back_label: &str,
    mpv: Option<MpvTarget>,
) -> String {
    let mut video_list = String::new();
    let mut current_season: Option<&str> = None;
    let has_seasons = anime.episodes.iter().any(|e| e.season.is_some());

    for episode in &anime.episodes {
        // Insert season header when the season changes
        if has_seasons {
            let season = episode.season.as_deref().unwrap_or("Extras");
            if current_season != Some(season) {
                current_season = Some(season);
                video_list.push_str(&format!(
                    "<div class='season-header'><h2>{}</h2></div>",
                    escape_html(season)
                ));
            }
        }

        let browser_btn = if mpv.is_some() {
            "<button class='browser-btn' title='Play here instead of in mpv'>Browser</button>"
        } else {
            ""
        };
        video_list.push_str(&format!(
            "<div class='episode-link' data-url='{}' data-episode='{}'>
                <div class='episode-thumb' style='{}'></div>
                <div class='play-icon'>▶</div>
                <div class='file-name'>{}</div>
                {}
            </div>",
            escape_html(&episode.url),
            escape_html(&episode.id),
            background_image(episode.thumbnail.as_deref()),
            escape_html(&episode.file_name),
            browser_btn
        ));
    }
    if anime.episodes.is_empty() {
        video_list.push_str("<div class='notice'><p>No videos in this folder.</p></div>");
    }

    let (episode_container, mpv_script) = match &mpv {
        Some(target) => (
            format!(
                r#"<div class="episode-container plays-in-mpv" data-anime="{}"{}>{}</div>
                <div id="mpv-status" class="mpv-status" role="status"></div>"#,
                escape_html(&anime.id),
                match &target.peer {
                    Some(peer) => format!(r#" data-device="{}""#, escape_html(peer)),
                    None => String::new(),
                },
                video_list
            ),
            r#"<script src="/mpv.js"></script>"#,
        ),
        None => (
            format!(r#"<div class="episode-container">{}</div>"#, video_list),
            "",
        ),
    };

    let display_name = escape_html(&anime.title);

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

    format!(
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
                    <a href="{}" class="back-btn">← {}</a>
                    <h1>{}</h1>
                </div>

                {}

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

                {}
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
        display_name,
        season_header_style,
        escape_html(back_href),
        escape_html(back_label),
        display_name,
        episode_container,
        mpv_script
    )
}

/// The Devices page. Its list is loaded separately, since asking every device takes a moment.
pub fn devices() -> String {
    r#"<!DOCTYPE html>
        <html>
        <head>
            <title>Devices - Runami</title>
            <meta name="viewport" content="width=device-width, initial-scale=1">
            <link rel="stylesheet" href="/style.css">
        </head>
        <body>
            <div class="nav-bar">
                <a href="/" class="back-btn">← Back to Library</a>
                <h1>Devices</h1>
            </div>
            <div class="episode-container">
                <div id="device-list" class="device-list"><p class="device-hint">Looking for devices...</p></div>
                <form id="add-device" class="add-device">
                    <h2>Add by address</h2>
                    <p class="device-hint">For a device that doesn't show up by itself. Runami shows its address when it starts.</p>
                    <div class="add-device-fields">
                        <input id="device-address" class="search-input" aria-label="Address" placeholder="192.168.1.9" required autocomplete="off" spellcheck="false">
                        <input id="device-port" class="search-input port-input" aria-label="Port" placeholder="8080" type="number" min="1" max="65535">
                        <button class="playlist-btn device-btn">Add</button>
                    </div>
                    <p id="device-error" class="device-error" role="alert"></p>
                </form>
            </div>
            <script src="/devices.js"></script>
        </body>
        </html>"#
        .to_string()
}

/// The part of the Devices page that lists them.
pub fn device_list(devices: &[DeviceStatus], is_own_id: impl Fn(&str) -> bool) -> String {
    if devices.is_empty() {
        return "<p class='device-hint'>No devices found yet. Open Runami on your phone or another PC in the same network.</p>".to_string();
    }

    let mut list = String::new();
    for device in devices {
        let (name, status) = match &device.result {
            Ok(peer) if is_own_id(&peer.id) => (
                escape_html(&peer.name),
                "<span class='device-error'>This is the PC you are using.</span>".to_string(),
            ),
            Ok(peer) => (
                format!(
                    "<a href='/devices/{}'>{}</a>",
                    urlencoding::encode(&device.key),
                    escape_html(&peer.name)
                ),
                escape_html(&device.address),
            ),
            Err(e) => (
                escape_html(&device.address),
                format!("<span class='device-error'>{}</span>", escape_html(&e.to_string())),
            ),
        };
        let remove_btn = match &device.saved {
            Some(address) => format!(
                "<button class='browser-btn' data-remove-host='{}' data-remove-port='{}'>Remove</button>",
                escape_html(&address.host),
                address.port
            ),
            None => String::new(),
        };
        list.push_str(&format!(
            "<div class='device'>
                <div class='device-text'><div class='file-name'>{}</div><div class='device-hint'>{}</div></div>
                {}
            </div>",
            name, status, remove_btn
        ));
    }
    list
}

/// A page with only a message and a way back.
pub fn message(title: &str, text: &str, back_href: &str, back_label: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
        <html>
        <head>
            <title>{title} - Runami</title>
            <meta name="viewport" content="width=device-width, initial-scale=1">
            <link rel="stylesheet" href="/style.css">
        </head>
        <body>
            <div class="nav-bar">
                <a href="{href}" class="back-btn">← {label}</a>
                <h1>{title}</h1>
            </div>
            <div class="notice"><p>{text}</p></div>
        </body>
        </html>"#,
        title = escape_html(title),
        text = escape_html(text),
        href = escape_html(back_href),
        label = escape_html(back_label),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Episode;

    #[test]
    fn peer_data_cannot_add_markup() {
        let evil = r#"'"><script>x</script>"#;
        let card = || Card {
            title: evil.into(),
            href: evil.into(),
            cover: Some(evil.into()),
            playlist: Some(evil.into()),
        };
        let detail = AnimeDetail {
            id: evil.into(),
            title: evil.into(),
            cover: None,
            playlist: None,
            episodes: vec![Episode {
                id: evil.into(),
                file_name: evil.into(),
                season: Some(evil.into()),
                url: evil.into(),
                thumbnail: Some(evil.into()),
                size: 0,
            }],
        };
        let mpv = Some(MpvTarget { peer: Some(evil.into()) });
        for html in [
            remote_library(evil, &[card()]),
            anime(&detail, evil, evil, mpv),
            message(evil, evil, evil, evil),
        ] {
            assert!(!html.contains("<script>x"));
            assert!(!html.contains(r#"'">"#));
        }
        assert_eq!(
            background_image(Some(r#"/a");x:url("b"#)),
            "background-image: url(&quot;/a%22);x:url(%22b&quot;);"
        );
    }
}
