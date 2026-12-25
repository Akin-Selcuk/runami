# Runami

![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)
![Rust](https://img.shields.io/badge/Built_with-Rust-orange?logo=rust)
![Axum](https://img.shields.io/badge/Web_Framework-Axum-red)

Runami is an anime server for your local network. It is one binary file, written in Rust. Runami reads a folder of video files and shows them on a web page. You can play the videos in mpv, in a browser, or in an IPTV app.

An Android app, RunamiDroid, uses the same API. The app and the PC can play videos from each other.

## Features

- Runami supports `.mp4`, `.mkv`, and `.webm` files.
- Runami downloads cover images from AniList.
- Runami removes release tags from the titles that it shows. It does not change the names of your folders.
- Runami finds other Runami servers on the network.
- Runami starts mpv when you select an episode on the PC.
- Runami makes M3U playlists for IPTV apps.
- Runami can transcode the playlist streams with ffmpeg.

## Requirements

- To build Runami, you must have the Rust toolchain.
- To play videos in mpv, you must have `mpv`.
- To transcode videos, you must have `ffmpeg` and `ffprobe`.

## Installation

1. Get the source code:

   ```bash
   git clone https://codeberg.org/Akin-Selcuk/runami.git
   cd runami
   ```

2. Build and install the program:

   ```bash
   cargo install --path .
   ```

To build the program but not install it, use `cargo build --release`. The binary file is then `target/release/runami`.

## Operation

1. Start the server:

   ```bash
   runami
   ```

2. Open `http://localhost:8080` in a browser on the same PC.
3. Select an anime.
4. Select an episode. The episode starts in mpv.

To stop the server, push Ctrl+C.

The default library is the `~/Anime` folder. To use a different folder, give its path:

```bash
runami /path/to/library
```

When it starts, Runami shows three addresses:

```
On this PC:  http://localhost:8080
Web Player:  http://192.168.1.50:8080
IPTV:        http://192.168.1.50:8080/playlist.m3u
```

- Use the first address on the PC that runs Runami.
- Use the second address on other devices.
- Use the third address in IPTV apps.

### Options

| Option | Function |
|--------|----------|
| `-p`, `--port <PORT>` | Sets the port. The default port is `8080`. |
| `--transcode` | Transcodes the playlist streams. Refer to [Transcoding](#transcoding). |
| `--no-discovery` | Stops the search for other servers. Other servers also cannot find this server. |
| `--cors-any` | Lets web pages from all origins read data from the server. |

CAUTION: Do not use `--cors-any` if it is not necessary. This option lets other websites read your library.

CAUTION: Runami has no password. All devices on your network can see and play your videos. Use Runami only on a network that you trust.

## Library folder

Make one folder for each anime. You can put season folders in an anime folder.

```
Anime/
├── Attack_on_Titan/
│   ├── Episode_01.mkv
│   └── Episode_02.mkv
├── Bleach/
│   ├── S1/
│   │   └── Episode_01.webm
│   ├── S2/
│   └── OVA/
├── covers/
│   └── Bleach.jpg
└── thumbs/
    └── Attack_on_Titan/
        └── Episode_01.mkv.jpg
```

Runami shows the numbered seasons first. Other folders, for example `OVA`, come after the seasons.

### Titles

The title comes from the folder name. Runami removes the text after the first release tag.

| Folder name | Title |
|-------------|-------|
| `Attack_on_Titan` | Attack on Titan |
| `Gurren.Lagann.S01.1080p.BluRay-Group` | Gurren Lagann |
| `Gurren.Lagann.S02.1080p.BluRay-Group` | Gurren Lagann Season 2 |

### Covers

Runami looks for a cover on AniList and saves it in the `covers` folder. If Runami cannot find the correct cover, add your own image. Give the image the same name as the anime folder, and add `.jpg`.

### Thumbnails

Thumbnails are optional. To make them with ffmpeg, use these commands:

```bash
mkdir -p /path/to/library/thumbs/Anime_Name

for f in /path/to/library/Anime_Name/*.mkv; do
  ffmpeg -ss 00:05:00 -i "$f" -vframes 1 -q:v 2 \
    "/path/to/library/thumbs/Anime_Name/$(basename "$f").jpg"
done
```

## mpv

When you select an episode, mpv opens the full anime as a playlist. Thus, you can go to the next or the previous episode in mpv. If you close mpv before the end of an episode, mpv saves the position. It continues from that position the next time.

To play an episode in the browser, click `Browser` adjacent to the episode.

## Devices

The Devices page shows the other Runami servers on your network. Runami uses mDNS to find them.

1. Open `http://localhost:8080` on the PC that runs Runami.
2. Click `Devices`.
3. Select a device.
4. Select an anime, and then select an episode.

If Runami does not find a device, enter its address on the Devices page.

The Devices page and mpv operate only through `localhost`. Other devices on the network cannot start mpv or change your list of devices.

Runami saves the server ID and the list of devices in `~/.config/runami`.

## Web player

The web player saves your position in each episode. When an episode ends, the next episode starts after 5 seconds.

| Touch or mouse | Function |
|----------------|----------|
| Double-tap the left side | Go back 10 seconds |
| Double-tap the right side | Go forward 10 seconds |
| Double-tap the center | Full screen on or off |
| Hold | Play at 2x speed |

| Key | Function |
|-----|----------|
| `Space` or `K` | Play or pause |
| `F` | Full screen on or off |
| `Left` or `J` | Go back 10 seconds |
| `Right` or `L` | Go forward 10 seconds |
| `Up` | Increase the volume |
| `Down` | Decrease the volume |
| `M` | Sound on or off |
| `N` | Next episode |
| `P` | Previous episode |
| `Escape` | Close the player |
| `0` to `9` | Go to 0% to 90% of the video |

Some browsers cannot play all video formats. If a video does not play, use mpv.

## IPTV apps and other players

Use one of these addresses. Replace `YOUR_IP` with the address of the PC.

| Content | Address |
|---------|---------|
| All anime | `http://YOUR_IP:8080/playlist.m3u` |
| One anime | `http://YOUR_IP:8080/Folder_Name/playlist.m3u` |

- In mpv, use the command `mpv "http://YOUR_IP:8080/playlist.m3u"`.
- In VLC, select `Media`, and then select `Open Network Stream`. Enter the address.
- In an IPTV app, add an M3U playlist. Enter the address.

## Transcoding

Some devices cannot play the original files. For these devices, start Runami with `--transcode`. Runami then changes the playlist streams to H.264 video and puts the subtitles into the picture.

- Runami uses the GPU through VAAPI. If VAAPI is not available, Runami uses `libx264` on the CPU.
- Runami uses the Japanese audio and the full English subtitles, if the file has them.
- Runami transcodes a maximum of two streams at the same time. It rejects more streams with the status `503`.
- You cannot seek in a transcoded stream.
- Runami cannot use image subtitles, for example PGS and VobSub.
- Only the M3U playlists use transcoding. mpv, the web player, and the Android app use the original files.

## JSON API

| Request | Result |
|---------|--------|
| `GET /api/v1/info` | The name, ID, and version of the server |
| `GET /api/v1/library` | The list of anime |
| `GET /api/v1/anime/{folder name}` | The episodes of one anime |

The file `docs/API.md` in the RunamiDroid project gives the full specification.

## Tests

```bash
cargo test
node tests/progress_key.test.js
```

## License

Runami has the MIT license. Refer to [LICENSE](LICENSE).
