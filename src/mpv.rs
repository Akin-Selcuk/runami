//! Plays episodes in mpv on this PC.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tracing::{error, info, warn};

/// How long mpv gets to fail, for example because a file can't be opened.
const STARTUP_CHECK: Duration = Duration::from_millis(800);
const MAX_TITLE_CHARS: usize = 200;
/// Only in mpv versions that download with libcurl instead of ffmpeg.
const CURL_REDIRECT_OPTION: &str = "--curl-max-redirects";

pub enum MpvError {
    NotInstalled,
    Failed,
}

/// Media the server found itself: every episode of one anime, in playback order.
pub struct Playlist {
    pub title: String,
    /// Absolute file paths, or `http://` URLs on a known device.
    pub media: Vec<OsString>,
    /// Position of the episode to start with. The earlier ones are there for "previous".
    pub start: usize,
    pub remote: bool,
}

/// mpv expands `${...}` in window titles, so `$` has to be escaped.
fn escape_title(title: &str) -> String {
    title
        .chars()
        .take(MAX_TITLE_CHARS)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .replace('$', "$$")
}

fn build_args(playlist: &Playlist, uses_curl: bool) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "--no-terminal".into(),
        // Shows a window while a slow device is still answering.
        "--force-window=immediate".into(),
        "--save-position-on-quit".into(),
        format!("--title={} - ${{filename/no-ext}}", escape_title(&playlist.title)).into(),
        // Always given: by default mpv starts with whichever episode has a saved position.
        format!("--playlist-start={}", playlist.start).into(),
    ];
    if playlist.remote {
        // These are plain files, so neither yt-dlp nor a redirect to another host is needed.
        args.push("--ytdl=no".into());
        args.push("--stream-lavf-o-append=max_redirects=0".into());
        if uses_curl {
            args.push(format!("{CURL_REDIRECT_OPTION}=0").into());
        }
    }
    args.push("--".into());
    args.extend(playlist.media.iter().cloned());
    args
}

/// mpv refuses to start with an option it doesn't know, so this has to be checked first.
async fn has_curl_backend() -> bool {
    Command::new("mpv")
        .args(["--no-config", "--list-options"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(CURL_REDIRECT_OPTION))
}

pub async fn play(playlist: &Playlist) -> Result<(), MpvError> {
    let uses_curl = playlist.remote && has_curl_backend().await;
    let mut command = Command::new("mpv");
    command
        .args(build_args(playlist, uses_curl))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Its own process group, so Ctrl+C in runami's terminal doesn't close the video.
    #[cfg(unix)]
    command.process_group(0);

    let mut child = command.spawn().map_err(|e| {
        error!("Failed to start mpv: {}", e);
        match e.kind() {
            ErrorKind::NotFound => MpvError::NotInstalled,
            _ => MpvError::Failed,
        }
    })?;
    info!("Playing '{}' in mpv", playlist.title);

    match tokio::time::timeout(STARTUP_CHECK, child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => {
            error!("mpv stopped right away with {}", status);
            Err(MpvError::Failed)
        }
        Ok(Err(e)) => {
            error!("Failed to wait for mpv: {}", e);
            Err(MpvError::Failed)
        }
        Err(_still_running) => {
            tokio::spawn(async move {
                if let Ok(status) = child.wait().await {
                    if !status.success() {
                        warn!("mpv stopped with {}", status);
                    }
                }
            });
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(title: &str, media: &[&str], start: usize, remote: bool) -> Vec<String> {
        let playlist = Playlist {
            title: title.into(),
            media: media.iter().map(OsString::from).collect(),
            start,
            remote,
        };
        build_args(&playlist, true)
        .into_iter()
        .map(|arg| arg.into_string().unwrap())
        .collect()
    }

    #[test]
    fn media_follows_the_option_terminator_unchanged() {
        let media = ["/a/it's #1 100%.mkv", "/a/--script=evil.lua", "/a/第2話.mkv"];
        let args = args("Show", &media, 1, false);
        let end = args.iter().position(|arg| arg == "--").unwrap();
        assert_eq!(args[end + 1..], media);
        assert!(args[..end].contains(&"--playlist-start=1".to_string()));
        assert!(args[..end].contains(&"--save-position-on-quit".to_string()));
        assert!(args[..end].iter().all(|arg| arg.starts_with("--")));
    }

    #[test]
    fn titles_cannot_expand_properties() {
        let args = args("${path}\n--x", &["/a.mkv"], 0, false);
        assert!(args.contains(&"--title=$${path} --x - ${filename/no-ext}".to_string()));
    }

    #[test]
    fn remote_media_is_not_redirected() {
        let url = "http://192.168.1.9:8080/Show/1.mkv";
        let remote = args("Show", &[url], 0, true);
        assert!(remote.contains(&"--stream-lavf-o-append=max_redirects=0".to_string()));
        assert!(remote.contains(&"--curl-max-redirects=0".to_string()));
        assert!(remote.contains(&"--ytdl=no".to_string()));
        assert!(!args("Show", &["/a.mkv"], 0, false).contains(&"--ytdl=no".to_string()));
    }
}
