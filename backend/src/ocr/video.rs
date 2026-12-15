//! A frame of a video as a JPEG, for the thumbnails of Files: ffmpeg, where
//! it is installed (the all-in-one image has it for the chat bridges; the
//! plain Rave image does not, and then videos keep their icon).
//!
//! ffmpeg is a separate program run under the OCR worker's limits
//! (`super::run_limited`: memory, CPU and wall time, no files written, no
//! environment, no network namespace where the kernel allows it), in a
//! worker slot (`super::render::slot`), never in the server process. It
//! reads the video from a file (MP4 and QuickTime keep their index at the
//! end, which a pipe cannot seek to), only through the `file` protocol and
//! only with the MP4/QuickTime and Matroska/WebM demuxers, so a playlist or
//! a concat list named `.mp4` cannot make it open other files or the
//! network. It writes one JPEG, at most the size asked, to its stdout.
//!
//! The frame is taken about [`AT_FRACTION`] into the video (its length from
//! ffprobe, when there is one), else [`AT_SECS`] in, else the first.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use super::OcrError;
use super::render::{self, Slot};

/// Where the frame is taken, as a part of the video's length.
pub const AT_FRACTION: f64 = 0.1;
/// Where the frame is taken when the length is not known, seconds.
pub const AT_SECS: f64 = 1.0;
/// The only demuxers ffmpeg may use: MP4/QuickTime (`mov,mp4,m4a,3gp,3g2,mj2`)
/// and Matroska/WebM (`matroska,webm`).
const DEMUXERS: &str = "mov,matroska";
/// Largest JPEG accepted from ffmpeg.
const MAX_OUTPUT: usize = 4 * 1024 * 1024;

/// The file name extensions of videos given thumbnails.
const EXTENSIONS: &[&str] = &["mp4", "m4v", "mov", "qt", "webm", "mkv"];
/// Their content types.
const TYPES: &[&str] = &["video/mp4", "video/x-m4v", "video/quicktime", "video/webm", "video/x-matroska"];

/// ffmpeg and ffprobe, found on `PATH` once.
struct Tools {
    ffmpeg: PathBuf,
    ffprobe: Option<PathBuf>,
}

static TOOLS: LazyLock<Option<Tools>> = LazyLock::new(|| {
    let ffmpeg = on_path("ffmpeg")?;
    // ffprobe next to it first (the same build), then on PATH.
    let ffprobe = ffmpeg.parent().map(|d| d.join("ffprobe")).filter(|p| executable(p)).or_else(|| on_path("ffprobe"));
    Some(Tools { ffmpeg, ffprobe })
});

fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// `name` in a directory of `PATH` (an absolute path: the worker gets no
/// environment).
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).filter(|d| d.is_absolute()).map(|d| d.join(name)).find(|p| executable(p))
}

/// Whether ffmpeg is installed: videos get thumbnails.
pub fn available() -> bool {
    TOOLS.is_some()
}

/// Where ffmpeg is, for the log at start.
pub fn ffmpeg_path() -> Option<&'static Path> {
    TOOLS.as_ref().map(|t| t.ffmpeg.as_path())
}

/// Whether a file of this type and name is a video given a thumbnail (by
/// its name's extension, or its type when the name has none of those).
pub fn is_video(content_type: &str, filename: Option<&str>) -> bool {
    let ext = filename.and_then(|n| n.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
    if ext.as_deref().is_some_and(|e| EXTENSIONS.contains(&e)) {
        return true;
    }
    let ct = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    TYPES.contains(&ct.as_str())
}

/// A frame of the video at `input` as a JPEG, at most `max_side` pixels on
/// the long side, in a worker slot already taken. Unreadable: no ffmpeg,
/// not a video it reads, or no picture in it.
pub async fn frame_jpeg_in(slot: &Slot, input: &Path, max_side: u32) -> Result<Vec<u8>, OcrError> {
    debug_assert!(render::is_worker_slot(slot));
    let Some(tools) = TOOLS.as_ref() else {
        return Err(OcrError::Unreadable("ffmpeg is not installed".into()));
    };
    frame_jpeg_with(&tools.ffmpeg, tools.ffprobe.as_deref(), input, max_side).await
}

/// [`frame_jpeg_in`] with these programs.
pub(crate) async fn frame_jpeg_with(ffmpeg: &Path, ffprobe: Option<&Path>, input: &Path, max_side: u32) -> Result<Vec<u8>, OcrError> {
    let length = match ffprobe {
        Some(p) => duration(p, input).await,
        None => None,
    };
    let at = length.map_or(AT_SECS, |d| d * AT_FRACTION);
    match frame_at(ffmpeg, input, at, max_side).await {
        // Past the end (a wrong length, or a video under a second): the first frame.
        Err(OcrError::Unreadable(_)) if at > 0.0 => frame_at(ffmpeg, input, 0.0, max_side).await,
        r => r,
    }
}

/// `file:<input>`: the path never read as another protocol or a pattern.
fn file_url(input: &Path) -> OsString {
    let mut url = OsString::from("file:");
    url.push(input.as_os_str());
    url
}

/// The input options: only files, only the video demuxers.
fn input_args() -> Vec<OsString> {
    ["-protocol_whitelist", "file", "-format_whitelist", DEMUXERS].map(Into::into).to_vec()
}

/// The video's length in seconds, if ffprobe gives one.
async fn duration(ffprobe: &Path, input: &Path) -> Option<f64> {
    let mut args: Vec<OsString> = ["-v", "error"].map(Into::into).to_vec();
    args.extend(input_args());
    args.extend(["-show_entries", "format=duration", "-of", "default=noprint_wrappers=1:nokey=1"].map(Into::into));
    args.push(file_url(input));
    let run = super::run_limited(ffprobe, &args, &[], &render::worker_limits(), 256).await.ok()?;
    if run.code() != Some(0) {
        return None;
    }
    let secs: f64 = String::from_utf8_lossy(&run.out).trim().parse().ok()?;
    (secs.is_finite() && secs > 0.0).then_some(secs)
}

/// The frame `at` seconds in.
async fn frame_at(ffmpeg: &Path, input: &Path, at: f64, max_side: u32) -> Result<Vec<u8>, OcrError> {
    let side = max_side.clamp(1, super::pdf_thumb::MAX_SIDE);
    let mut args: Vec<OsString> = ["-nostdin", "-hide_banner", "-loglevel", "error", "-threads", "1"].map(Into::into).to_vec();
    args.extend(input_args());
    args.extend(["-ss".into(), format!("{at:.3}").into(), "-i".into(), file_url(input)]);
    args.extend(
        [
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-an",
            "-sn",
            "-dn",
            "-vf",
            // Never larger than it is; full-range YUV, which the JPEG encoder wants.
            &format!("scale='min({side},iw)':'min({side},ih)':force_original_aspect_ratio=decrease,format=yuvj420p"),
            "-c:v",
            "mjpeg",
            "-q:v",
            "4",
            "-f",
            "image2pipe",
            "pipe:1",
        ]
        .map(OsString::from),
    );
    let run = super::run_limited(ffmpeg, &args, &[], &render::worker_limits(), MAX_OUTPUT).await?;
    if run.out.len() > MAX_OUTPUT {
        return Err(OcrError::Failed("the JPEG is over the size limit".into()));
    }
    match run.code() {
        None => Err(OcrError::Failed("ffmpeg killed by a signal (memory or CPU limit, or a crash)".into())),
        Some(_) if out_of_memory(run.diag()) => Err(OcrError::Failed(format!("ffmpeg: {}", first_line(run.diag())))),
        Some(0) if run.out.starts_with(&[0xff, 0xd8, 0xff]) => Ok(run.out),
        // ffmpeg's exit codes say little (they changed between versions):
        // any other failure is the file's (not a video it reads, no picture).
        Some(_) => Err(OcrError::Unreadable(format!("ffmpeg: {}", first_line(run.diag())))),
    }
}

fn out_of_memory(diag: &str) -> bool {
    let d = diag.to_ascii_lowercase();
    d.contains("cannot allocate memory") || d.contains("out of memory")
}

fn first_line(diag: &str) -> &str {
    let line = diag.lines().find(|l| !l.trim().is_empty()).unwrap_or("no picture").trim();
    &line[..line.floor_char_boundary(200)]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn videos_by_name_then_type() {
        assert!(is_video("application/octet-stream", Some("Holiday.MP4")));
        assert!(is_video("", Some("clip.webm")) && is_video("", Some("a.mov")) && is_video("", Some("a.mkv")));
        assert!(is_video("video/quicktime", Some("IMG_0001")));
        assert!(is_video("video/mp4; codecs=avc1", None));
        assert!(!is_video("video/x-msvideo", Some("old.avi")));
        assert!(!is_video("application/pdf", Some("a.pdf")));
    }

    /// A short test clip made by the ffmpeg on this machine (`None`
    /// without one): `seconds` long, 320x240, in a temporary directory.
    pub(crate) fn clip(ext: &str, seconds: u32) -> Option<(tempfile::TempDir, PathBuf)> {
        let ffmpeg = on_path("ffmpeg")?;
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join(format!("clip.{ext}"));
        let codec: &[&str] = if ext == "webm" { &["-c:v", "libvpx"] } else { &["-c:v", "mpeg4"] };
        let ok = std::process::Command::new(ffmpeg)
            .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", &format!("testsrc=d={seconds}:s=320x240:r=10")])
            .args(codec)
            .arg(&path)
            .status()
            .is_ok_and(|s| s.success());
        ok.then_some((dir, path))
    }

    #[tokio::test]
    async fn a_frame_of_a_video_at_most_the_size_asked() {
        let Some(ffmpeg) = on_path("ffmpeg") else {
            eprintln!("skipped: no ffmpeg on PATH");
            return;
        };
        let ffprobe = on_path("ffprobe");
        let (_dir, mp4) = clip("mp4", 3).expect("a test clip");
        let t0 = std::time::Instant::now();
        let jpeg = frame_jpeg_with(&ffmpeg, ffprobe.as_deref(), &mp4, 256).await.unwrap();
        eprintln!("video frame in {} ms", t0.elapsed().as_millis());
        let img = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((img.width(), img.height()), (256, 192));
        // Smaller than asked: kept at its own size.
        let jpeg = frame_jpeg_with(&ffmpeg, None, &mp4, 1000).await.unwrap();
        let img = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((img.width(), img.height()), (320, 240));
    }

    #[tokio::test]
    async fn what_is_no_video_is_unreadable_and_other_files_are_not_followed() {
        let Some(ffmpeg) = on_path("ffmpeg") else {
            eprintln!("skipped: no ffmpeg on PATH");
            return;
        };
        let Some((dir, mp4)) = clip("mp4", 1) else { return };
        let junk = dir.path().join("junk.mp4");
        std::fs::write(&junk, b"not a video at all").unwrap();
        assert!(matches!(frame_jpeg_with(&ffmpeg, None, &junk, 256).await, Err(OcrError::Unreadable(_))));
        // A playlist named .mp4 pointing at a real video: not opened.
        let list = dir.path().join("list.mp4");
        std::fs::write(&list, format!("#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\n{}\n#EXT-X-ENDLIST\n", mp4.display())).unwrap();
        assert!(matches!(frame_jpeg_with(&ffmpeg, None, &list, 256).await, Err(OcrError::Unreadable(_))));
        let concat = dir.path().join("concat.mkv");
        std::fs::write(&concat, format!("ffconcat version 1.0\nfile '{}'\n", mp4.display())).unwrap();
        assert!(matches!(frame_jpeg_with(&ffmpeg, None, &concat, 256).await, Err(OcrError::Unreadable(_))));
    }

    #[tokio::test]
    async fn a_short_video_still_gives_its_first_frame() {
        let Some(ffmpeg) = on_path("ffmpeg") else {
            eprintln!("skipped: no ffmpeg on PATH");
            return;
        };
        // Half a second: 1 s in is past the end.
        let dir = tempfile::TempDir::new().unwrap();
        let short = dir.path().join("short.webm");
        let made = std::process::Command::new(&ffmpeg)
            .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=d=0.5:s=64x48:r=10", "-c:v", "libvpx"])
            .arg(&short)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            eprintln!("skipped: this ffmpeg has no VP8 encoder");
            return;
        }
        let jpeg = frame_jpeg_with(&ffmpeg, None, &short, 256).await.unwrap();
        assert!(image::load_from_memory(&jpeg).is_ok());
    }
}
