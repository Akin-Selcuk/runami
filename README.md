# Runami 🍿

![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)
![Rust](https://img.shields.io/badge/Built_with-Rust-orange?logo=rust)
![Axum](https://img.shields.io/badge/Web_Framework-Axum-red)

**Runami** is a lightweight, self-hosted anime streaming server written in Rust. It compiles into a **single binary** held together by duct tape (I'm not kidding) that serves your local video files with a modernish web interface — perfect for streaming to your browser, phone, tablet, or IPTV apps.

## ✨ Features

### Core
- **Single Binary Deployment** — HTML, CSS, and JS embedded via `rust-embed`
- **Auto Cover Art** — Fetches anime posters from **AniList** based on folder names
- **IPTV/M3U Support** — Stream your library in VLC, MPV, Infuse, or any IPTV app
- **Format Support** — `.mp4`, `.mkv`, `.webm` files
- **Async & Fast** — Built on `Tokio` + `Axum`
- **Graceful Shutdown** — Clean Ctrl+C handling

### Web Player
- 👆 Double-tap to seek ±10s
- 🎯 Hold to 2x speed
- ⏮⏭ Previous/Next episode buttons
- 📍 Resume playback (saves progress automatically)
- 🔍 Search bar to filter anime
- 🖼️ Episode thumbnails (optional)

### Keyboard Shortcuts
| Key | Action |
|-----|--------|
| `Space` / `K` | Play/Pause |
| `F` | Toggle Fullscreen |
| `←` / `J` | Rewind 10s |
| `→` / `L` | Forward 10s |
| `↑` / `↓` | Volume up/down |
| `M` | Mute/Unmute |
| `N` | Next episode |
| `P` | Previous episode |
| `Escape` | Close player |
| `0-9` | Jump to 0%-90% |

## 🛠️ Installation

**Requirements:** Rust toolchain

```bash
# Clone
git clone https://codeberg.org/Akin-Selcuk/runami.git
cd runami

# Build
cargo build --release

# Binary is at ./target/release/runami
```

## 🚀 Usage

```bash
./runami /path/to/your/anime/library
```

Output:
```
  🍿 RUNAMI - Local Anime Server
  ─────────────────────────────────────────
  Web Player:  http://192.168.1.50:8080
  IPTV:        http://192.168.1.50:8080/playlist.m3u
```

### Expected Folder Structure

```
/your/library/
├── Attack_on_Titan/
│   ├── Episode_01.mkv
│   ├── Episode_02.mkv
│   └── ...
├── Demon_Slayer/
│   ├── S01E01.mp4
│   └── ...
└── covers/           # Auto-generated
    ├── Attack_on_Titan.jpg
    └── Demon_Slayer.jpg
```

## 📺 IPTV / External Players

### MPV
```bash
mpv "http://YOUR_IP:8080/playlist.m3u"
# Or single anime
mpv "http://YOUR_IP:8080/Anime_Name/playlist.m3u"
```

### VLC (Desktop/iOS/Android)
1. Media → Open Network Stream
2. Enter: `http://YOUR_IP:8080/playlist.m3u`

### Infuse (iOS/tvOS) — Recommended for Apple devices
1. Add Files → Network Share → Other
2. Enter your server IP and browse

### IPTV Apps (TiviMate, IPTV Smarters, etc.)
1. Add Playlist → M3U URL
2. Enter: `http://YOUR_IP:8080/playlist.m3u`

## 🖼️ Episode Thumbnails (Optional)

Generate thumbnails with ffmpeg:
```bash
mkdir -p /path/to/library/thumbs/Anime_Name

for f in /path/to/library/Anime_Name/*.mkv; do
  ffmpeg -ss 00:05:00 -i "$f" -vframes 1 -q:v 2 \
    "/path/to/library/thumbs/Anime_Name/$(basename "$f").jpg"
done
```

## 📝 License

MIT
