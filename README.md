# Runami 🍿

![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)
![Rust](https://img.shields.io/badge/Built_with-Rust-orange?logo=rust)
![Axum](https://img.shields.io/badge/Web_Framework-Axum-red)

**Runami** is a lightweight, self-hosted anime streaming server written in Rust. It compiles into a **single binary** held together by duct tape (I'm not kidding) that serves your local video files with a modernish web interface — perfect for streaming to your browser, phone, tablet, or IPTV apps.

## Features

### Core
- **Single Binary Deployment** — HTML, CSS, and JS embedded via `rust-embed`
- **Auto Cover Art** — Fetches anime posters from **AniList** based on folder names
- **IPTV/M3U Support** — Stream your library in VLC, MPV, Infuse, or any IPTV app
- **Format Support** — `.mp4`, `.mkv`, `.webm` files
- **Async & Fast** — Built on `Tokio` + `Axum`
- **Devices** — Finds other Runami servers on your network (PC or Android) and lets you browse them
- **mpv Playback** — Episodes open in mpv when you use the web UI on the PC itself

### Web Player
- Double-tap to seek ±10s
- Hold to 2x speed
- Previous/Next episode buttons
- Resume playback (saves progress automatically)
- Search bar to filter anime
- Episode thumbnails (optional)

### Keyboard Shortcuts
| Key | Action |
|-----|--------|
|   `Space` / `K` | Play/Pause |
| `F` | Toggle Fullscreen |
| `←` / `J` | Rewind 10s |
| `→` / `L` | Forward 10s |
| `↑` / `↓` | Volume up/down |
| `M` | Mute/Unmute |
| `N` | Next episode |
| `P` | Previous episode |
| `Escape` | Close player |
| `0-9` | Jump to 0%-90% |

## Installation

**Requirements:** Rust toolchain

```bash
# Clone
git clone https://codeberg.org/Akin-Selcuk/runami.git
cd runami

# Build
cargo build --release

# Binary is at ./target/release/runami
```

## Usage

```bash
# Serves ~/Anime
./runami

./runami /path/to/your/anime/library

# Custom port
./runami /path/to/your/anime/library --port 9090

# Allow any browser origin (less secure; default is restricted origins)
./runami /path/to/your/anime/library --cors-any

# Transcode playlist streams with ffmpeg
./runami /path/to/your/anime/library --transcode

# Don't announce this server or look for others
./runami /path/to/your/anime/library --no-discovery
```

Output:
```
  🍿 RUNAMI - Local Anime Server
  ─────────────────────────────────────────
  On this PC:  http://localhost:8080
  Web Player:  http://192.168.1.50:8080
  IPTV:        http://192.168.1.50:8080/playlist.m3u
```

Notes:
- Default port is `8080`.
- CORS defaults to a safer restricted policy (localhost, 127.0.0.1, and detected LAN IP on your configured port).
- Use `--cors-any` only if you explicitly need cross-origin browser access.

### Devices and mpv

Open `http://localhost:8080` on the PC that runs Runami:

- Clicking an episode starts it in **mpv**, with the rest of the anime as a playlist. mpv continues where you quit. The `Browser` button uses the web player instead.
- **Devices** lists the Runami servers on your network (found with mDNS). Add one by address if it doesn't show up. Their episodes play in mpv too.

These only work through `localhost`. Other devices on the network get the normal web player and can't start mpv or change your devices.

The server id and saved devices are stored in `~/.config/runami`.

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
├── Bleach/
│   ├── S1
│     ├── Episode-01.webm
│     └── ...
└── covers/           # Auto-generated
    ├── Attack_on_Titan.jpg
    ├── Demon_Slayer.jpg
    └── Bleach.jpg
```

## IPTV / External Players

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

## JSON API

Used by the Android app and by Runami itself to browse other servers:

- `GET /api/v1/info`
- `GET /api/v1/library`
- `GET /api/v1/anime/{folder name}`

## Transcoding (Optional)

Start with `--transcode` to convert playlist streams to H.264 with subtitles burned in, for devices that can't play the original files. It needs `ffmpeg` and `ffprobe`.

- At startup it tries each GPU through **VAAPI** (the open source Mesa driver on AMD) and falls back to software `libx264`.
- At most 2 streams are transcoded at once; further requests get a `503`.
- It picks Japanese audio and full English subtitles when the file has them.
- Transcoded streams can't be seeked, and image-based subtitles (PGS/VobSub) are not burned in.
- Only the M3U playlists use it. The web player still plays the original files.

## Episode Thumbnails (Optional)

Generate thumbnails with ffmpeg:
```bash
mkdir -p /path/to/library/thumbs/Anime_Name

for f in /path/to/library/Anime_Name/*.mkv; do
  ffmpeg -ss 00:05:00 -i "$f" -vframes 1 -q:v 2 \
    "/path/to/library/thumbs/Anime_Name/$(basename "$f").jpg"
done
```
