//! Live transcoding: H.264 in MPEG-TS, with subtitles burned in, piped from ffmpeg.

use std::cmp::Reverse;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::task::{Context, Poll};

use once_cell::sync::Lazy;
use regex::Regex;
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};
use tokio::process::Command;
use tokio::sync::{oneshot, Semaphore};
use tracing::{error, info, warn};

const MAX_CONCURRENT_TRANSCODES: usize = 2;
const VIDEO_BITRATE: &str = "4000k";
const TEXT_SUBTITLE_CODECS: &[&str] = &["ass", "ssa", "subrip", "webvtt", "mov_text", "text"];
/// Audio codecs that MPEG-TS players handle well; anything else (FLAC, Opus...) becomes AAC.
const COPYABLE_AUDIO_CODECS: &[&str] = &["aac", "ac3", "eac3", "mp3"];

/// Titles of subtitles that leave out the dialogue.
static RE_PARTIAL_SUBTITLES: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(signs?|songs?|forced|karaoke)\b").expect("valid RE_PARTIAL_SUBTITLES")
});
static RE_COMMENTARY: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\bcommentary\b").expect("valid RE_COMMENTARY"));

#[derive(Debug, Clone, PartialEq)]
enum Encoder {
    Vaapi(PathBuf),
    X264,
}

impl Encoder {
    /// Options that must come before `-i`.
    fn global_args(&self) -> Vec<String> {
        match self {
            Encoder::Vaapi(device) => {
                vec!["-vaapi_device".into(), device.to_string_lossy().into_owned()]
            }
            Encoder::X264 => Vec::new(),
        }
    }

    /// Converts frames (including 10-bit sources) to what the encoder accepts.
    fn format_filter(&self) -> &'static str {
        match self {
            Encoder::Vaapi(_) => "format=nv12,hwupload",
            Encoder::X264 => "format=yuv420p",
        }
    }

    fn codec_args(&self) -> &'static [&'static str] {
        match self {
            Encoder::Vaapi(_) => &["-c:v", "h264_vaapi"],
            Encoder::X264 => &["-c:v", "libx264", "-preset", "veryfast"],
        }
    }

    /// Runs a tiny real encode. A GPU can have a working driver but no H.264 encoder.
    async fn works(&self) -> bool {
        Command::new("ffmpeg")
            .args(["-nostdin", "-v", "quiet"])
            .args(self.global_args())
            .args(["-f", "lavfi", "-i", "color=black:s=640x360:d=0.2"])
            .args(["-vf", self.format_filter()])
            .args(self.codec_args())
            .args(["-f", "null", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map(|status| status.success())
            .unwrap_or(false)
    }
}

#[derive(Deserialize)]
struct ProbeOutput {
    #[serde(default)]
    streams: Vec<ProbeStream>,
}

#[derive(Deserialize)]
struct ProbeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    #[serde(default)]
    tags: ProbeTags,
    #[serde(default)]
    disposition: ProbeDisposition,
}

#[derive(Deserialize, Default)]
struct ProbeTags {
    language: Option<String>,
    title: Option<String>,
}

#[derive(Deserialize, Default)]
struct ProbeDisposition {
    #[serde(default)]
    default: u8,
    #[serde(default)]
    forced: u8,
}

/// One audio or subtitle track, as described by the file's metadata.
#[derive(Debug, Clone, Default)]
struct Track {
    codec: String,
    /// Usually a three-letter code such as "jpn" or "eng"; empty when untagged.
    language: String,
    title: String,
    default: bool,
    /// Forced subtitles usually translate only signs, not dialogue.
    forced: bool,
}

impl Track {
    fn is_text_subtitle(&self) -> bool {
        TEXT_SUBTITLE_CODECS.contains(&self.codec.as_str())
    }

    /// Matches regional variants too, such as "en-US" for "en".
    fn is_language(&self, codes: &[&str]) -> bool {
        let language = self.language.split('-').next().unwrap_or_default();
        codes.contains(&language)
    }

    fn describe(&self) -> String {
        format!(
            "{} lang='{}' title='{}' default={} forced={}",
            self.codec, self.language, self.title, self.default, self.forced
        )
    }
}

/// Positions within the audio and subtitle track lists. `None` leaves that kind out.
#[derive(Debug, Default, PartialEq)]
struct TrackChoice {
    audio: Option<usize>,
    subtitle: Option<usize>,
}

/// Picks Japanese audio and full English subtitles where the file has them.
fn choose_tracks(audio: &[Track], subtitles: &[Track]) -> TrackChoice {
    TrackChoice {
        audio: best_track(audio, |t| {
            Some([!RE_COMMENTARY.is_match(&t.title), t.is_language(&["jpn", "ja"]), t.default])
        }),
        subtitle: best_track(subtitles, |t| {
            // Dialogue in another language is more useful than only the signs in English.
            let full = !t.forced && !RE_PARTIAL_SUBTITLES.is_match(&t.title);
            t.is_text_subtitle().then(|| {
                let dialogue = full && !RE_COMMENTARY.is_match(&t.title);
                [dialogue, t.is_language(&["eng", "en"]), t.default]
            })
        }),
    }
}

/// The track that meets the earliest criteria; on a tie, the one that comes first in the
/// file. Tracks scored `None` can't be used.
fn best_track(tracks: &[Track], score: impl Fn(&Track) -> Option<[bool; 3]>) -> Option<usize> {
    tracks
        .iter()
        .enumerate()
        .filter_map(|(index, track)| Some((score(track)?, Reverse(index))))
        .max()
        .map(|(_, Reverse(index))| index)
}

fn parse_tracks(json: &[u8]) -> serde_json::Result<(Vec<Track>, Vec<Track>)> {
    let probe: ProbeOutput = serde_json::from_slice(json)?;
    let mut audio = Vec::new();
    let mut subtitles = Vec::new();

    for stream in probe.streams {
        let list = match stream.codec_type.as_deref() {
            Some("audio") => &mut audio,
            Some("subtitle") => &mut subtitles,
            _ => continue,
        };
        list.push(Track {
            codec: stream.codec_name.unwrap_or_default(),
            language: stream.tags.language.unwrap_or_default().to_lowercase(),
            title: stream.tags.title.unwrap_or_default(),
            default: stream.disposition.default != 0,
            forced: stream.disposition.forced != 0,
        });
    }

    Ok((audio, subtitles))
}

async fn probe_tracks(input: &Path) -> Result<(Vec<Track>, Vec<Track>), String> {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-show_streams", "-of", "json", "-i"])
        .arg(input)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("could not run ffprobe: {e}"))?;

    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    parse_tracks(&output.stdout).map_err(|e| format!("unreadable ffprobe output: {e}"))
}

/// Escapes a value for use inside `-vf`. ffmpeg unescapes it twice: once when it splits
/// the filter graph, then again when it splits the filter's options.
fn escape_filter_value(value: &str) -> String {
    fn escape(value: &str, special: &[char]) -> String {
        let mut out = String::with_capacity(value.len());
        for c in value.chars() {
            if special.contains(&c) {
                out.push('\\');
            }
            out.push(c);
        }
        out
    }

    let option = escape(value, &['\\', '\'', ':']);
    escape(&option, &['\\', '\'', '[', ']', ',', ';'])
}

fn build_ffmpeg_args(
    encoder: &Encoder,
    input: &str,
    audio: &[Track],
    choice: &TrackChoice,
) -> Vec<String> {
    let mut args: Vec<String> = ["-nostdin", "-hide_banner", "-loglevel", "error"]
        .map(String::from)
        .to_vec();
    args.extend(encoder.global_args());
    // Capital V skips embedded cover art.
    args.extend(["-i", input, "-map", "0:V:0"].map(String::from));

    if let Some(index) = choice.audio {
        args.extend(["-map".into(), format!("0:a:{index}")]);
        let copyable = audio
            .get(index)
            .is_some_and(|t| COPYABLE_AUDIO_CODECS.contains(&t.codec.as_str()));
        if copyable {
            args.extend(["-c:a", "copy"].map(String::from));
        } else {
            args.extend(["-c:a", "aac", "-b:a", "192k"].map(String::from));
        }
    }

    let filter = match choice.subtitle {
        Some(index) => format!(
            "subtitles=filename={}:si={},{}",
            escape_filter_value(input),
            index,
            encoder.format_filter()
        ),
        None => encoder.format_filter().to_string(),
    };
    args.extend(["-vf".into(), filter]);
    args.extend(encoder.codec_args().iter().map(|s| s.to_string()));
    args.extend(["-b:v", VIDEO_BITRATE, "-f", "mpegts", "pipe:1"].map(String::from));
    args
}

pub enum TranscodeError {
    /// All transcode slots are in use.
    Busy,
    /// Already logged.
    Failed,
}

pub struct Transcoder {
    encoder: Encoder,
    slots: Arc<Semaphore>,
}

impl Transcoder {
    /// Picks the first encoder that works: each GPU through VAAPI, then software x264.
    pub async fn detect() -> Option<Self> {
        let mut devices: Vec<PathBuf> = std::fs::read_dir("/dev/dri")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("renderD"))
            .map(|e| e.path())
            .collect();
        devices.sort();

        let candidates = devices
            .into_iter()
            .map(Encoder::Vaapi)
            .chain([Encoder::X264]);
        for encoder in candidates {
            if encoder.works().await {
                info!("Transcoding with {:?}", encoder);
                return Some(Self {
                    encoder,
                    slots: Arc::new(Semaphore::new(MAX_CONCURRENT_TRANSCODES)),
                });
            }
        }
        None
    }

    /// Starts ffmpeg and returns its output once the first bytes arrive, so that a
    /// failed start is reported as an error and not as an empty video.
    pub async fn start(&self, input: &Path) -> Result<impl AsyncRead + Send, TranscodeError> {
        let permit = Arc::clone(&self.slots)
            .try_acquire_owned()
            .map_err(|_| TranscodeError::Busy)?;

        let input_str = input.to_str().ok_or_else(|| {
            error!("Cannot transcode non-UTF-8 path: {}", input.display());
            TranscodeError::Failed
        })?;

        let (audio, subtitles) = probe_tracks(input).await.map_err(|e| {
            error!("Failed to probe '{}': {}", input.display(), e);
            TranscodeError::Failed
        })?;
        let choice = choose_tracks(&audio, &subtitles);
        info!(
            "Transcoding '{}' | audio: {} | subtitles: {}",
            input.display(),
            describe_choice(&audio, choice.audio),
            describe_choice(&subtitles, choice.subtitle),
        );
        if choice.subtitle.is_none() && !subtitles.is_empty() {
            warn!("No subtitle track selected (image-based subtitles can't be burned in yet)");
        }

        let mut child = Command::new("ffmpeg")
            .args(build_ffmpeg_args(&self.encoder, input_str, &audio, &choice))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| {
                error!("Failed to spawn ffmpeg: {}", e);
                TranscodeError::Failed
            })?;
        let mut stdout = child.stdout.take().ok_or(TranscodeError::Failed)?;

        // `cancel` lives in the response body. When the client leaves it is dropped, which
        // wakes this task to stop ffmpeg and release the slot.
        let (cancel, cancelled) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _permit = permit;
            tokio::select! {
                biased;
                status = child.wait() => match status {
                    Ok(status) if status.success() => info!("Transcode finished"),
                    Ok(status) => error!("ffmpeg stopped with {}", status),
                    Err(e) => error!("Failed to wait for ffmpeg: {}", e),
                },
                _ = cancelled => {
                    let _ = child.kill().await;
                    info!("Transcode stopped");
                }
            }
        });

        let mut first = vec![0; 16 * 1024];
        let read = stdout.read(&mut first).await.unwrap_or(0);
        if read == 0 {
            error!("ffmpeg produced no output for '{}'", input.display());
            return Err(TranscodeError::Failed);
        }
        first.truncate(read);

        Ok(TranscodeOutput {
            reader: Cursor::new(first).chain(stdout),
            _cancel: cancel,
        })
    }
}

fn describe_choice(tracks: &[Track], choice: Option<usize>) -> String {
    choice
        .and_then(|i| tracks.get(i))
        .map_or_else(|| "none".to_string(), Track::describe)
}

struct TranscodeOutput<R> {
    reader: R,
    _cancel: oneshot::Sender<()>,
}

impl<R: AsyncRead + Unpin> AsyncRead for TranscodeOutput<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.reader).poll_read(cx, buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(codec: &str) -> Track {
        Track {
            codec: codec.into(),
            ..Track::default()
        }
    }

    fn args_for(audio: &[Track], choice: TrackChoice, encoder: Encoder) -> String {
        build_ffmpeg_args(&encoder, "/a/b.mkv", audio, &choice).join(" ")
    }

    #[test]
    fn missing_tracks_are_left_out() {
        assert_eq!(choose_tracks(&[], &[]), TrackChoice::default());
        let args = args_for(&[], TrackChoice::default(), Encoder::X264);
        assert!(!args.contains("0:a:"));
        assert!(!args.contains("subtitles="));
    }

    #[test]
    fn image_subtitles_are_never_chosen() {
        let subs = [track("hdmv_pgs_subtitle"), track("ass")];
        assert_eq!(choose_tracks(&[], &subs).subtitle, Some(1));
        assert_eq!(choose_tracks(&[], &subs[..1]).subtitle, None);
    }

    #[test]
    fn japanese_audio_and_full_english_subtitles_win() {
        let tagged = |language: &str, title: &str, default| Track {
            language: language.into(),
            title: title.into(),
            default,
            ..track("ass")
        };
        let audio = [
            tagged("eng", "", true),
            tagged("jpn", "Commentary", false),
            tagged("jpn", "", false),
        ];
        let forced = Track { forced: true, ..tagged("eng", "", false) };
        let subs = [
            tagged("eng", "Signs & Songs", true),
            forced,
            tagged("ger", "", true),
            tagged("en-us", "Full", false),
        ];
        let choice = choose_tracks(&audio, &subs);
        assert_eq!((choice.audio, choice.subtitle), (Some(2), Some(3)));
        // Full subtitles in any language beat signs, and signs beat nothing.
        assert_eq!(choose_tracks(&[], &subs[..3]).subtitle, Some(2));
        assert_eq!(choose_tracks(&[], &subs[..1]).subtitle, Some(0));
        // Untagged tracks keep the file's order.
        let untagged = [track("aac"), track("aac")];
        assert_eq!(choose_tracks(&untagged, &[]).audio, Some(0));
    }

    #[test]
    fn chosen_tracks_reach_ffmpeg() {
        let audio = [track("aac"), track("flac")];
        let choice = |audio| TrackChoice {
            audio: Some(audio),
            subtitle: Some(2),
        };
        let args = args_for(&audio, choice(0), Encoder::X264);
        assert!(args.contains("-map 0:a:0 -c:a copy"));
        assert!(args.contains("subtitles=filename=/a/b.mkv:si=2,format=yuv420p"));
        assert!(args_for(&audio, choice(1), Encoder::X264).contains("-map 0:a:1 -c:a aac"));
    }

    #[test]
    fn vaapi_uploads_frames_to_the_detected_device() {
        let encoder = Encoder::Vaapi("/dev/dri/renderD129".into());
        let args = args_for(&[], TrackChoice::default(), encoder);
        assert!(args.contains("-vaapi_device /dev/dri/renderD129 -i"));
        assert!(args.contains("-vf format=nv12,hwupload -c:v h264_vaapi"));
    }

    #[test]
    fn filter_values_are_escaped_twice() {
        assert_eq!(escape_filter_value("[A] b, c"), r"\[A\] b\, c");
        assert_eq!(escape_filter_value("a:b"), r"a\\:b");
        assert_eq!(escape_filter_value("it's"), r"it\\\'s");
    }

    #[test]
    fn probe_output_is_split_by_track_type() {
        let json = br#"{"streams":[
            {"codec_type":"video","codec_name":"hevc"},
            {"codec_type":"audio","codec_name":"aac","tags":{"language":"JPN"},"disposition":{"default":1}},
            {"codec_type":"subtitle","codec_name":"ass","tags":{"title":"Signs"},"disposition":{"forced":1}}
        ]}"#;
        let (audio, subs) = parse_tracks(json).unwrap();
        assert_eq!((audio.len(), subs.len()), (1, 1));
        assert_eq!(audio[0].language, "jpn");
        assert!(audio[0].default);
        assert!(subs[0].forced);
        assert_eq!(subs[0].title, "Signs");
    }
}
