use crate::cache::{unix_now, CacheManager};
use crate::config::AppConfig;
use crate::model::{CachedClip, ClipResult, ExportCodec};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::process::Stdio;
use tokio::process::Command;

#[derive(Debug, Clone)]
pub struct ResolvedStream {
    pub video_url: String,
    pub audio_url: Option<String>,
}

/// Zero-download stream resolver:
/// - Direct MP4/WebM providers return immediately (0 ms, 0 bytes downloaded).
/// - YouTube/Dailymotion/Clip.cafe resolve direct CDN HTTP Range URLs via `yt-dlp -g` (~0.7s, 0 video bytes downloaded).
pub async fn resolve_stream_urls(
    clip: &ClipResult,
    max_height: Option<u32>,
) -> Result<ResolvedStream, String> {
    if let Some(direct) = &clip.direct_video_url {
        return Ok(ResolvedStream {
            video_url: direct.clone(),
            audio_url: None,
        });
    }

    if !clip.ytdlp_streamable {
        return Err("External pack page (open in browser to download Drive/Mega folder)".into());
    }

    let fmt = match max_height {
        Some(h) => format!(
            "best[height<={h}][ext=mp4]/bestvideo[height<={h}][ext=mp4]+bestaudio[ext=m4a]/best[height<={h}]/best"
        ),
        None => "bestvideo[ext=mp4]+bestaudio[ext=m4a]/bestvideo+bestaudio/best".to_string(),
    };

    let output = Command::new("yt-dlp")
        .args([
            "--no-playlist",
            "--no-warnings",
            "-g",
            "-f",
            &fmt,
            &clip.page_url,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("Failed to launch yt-dlp: {e}"))?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Stream resolve failed: {}",
            err.lines().next().unwrap_or("unknown error")
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let urls: Vec<String> = stdout
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| l.starts_with("http"))
        .collect();

    if urls.is_empty() {
        return Err("No streamable URL returned by yt-dlp".into());
    }

    Ok(ResolvedStream {
        video_url: urls[0].clone(),
        audio_url: urls.get(1).cloned(),
    })
}

/// Zero-waste byte-range trimmer:
/// Places `-ss <start>` BEFORE `-i <direct_url>` so FFmpeg issues HTTP Range requests
/// and ONLY downloads the selected [start..end] slice at full quality (up to 4K 60fps).
/// If `custom_dest` is provided, writes directly to that path (e.g. `~/Downloads` or Save As target).
pub async fn trim_and_grab(
    clip: &ClipResult,
    category_slug: &str,
    start_secs: f64,
    end_secs: f64,
    codec: ExportCodec,
    cache: &CacheManager,
) -> Result<CachedClip, String> {
    trim_to_destination(clip, category_slug, start_secs, end_secs, codec, cache, None).await
}

pub async fn trim_to_destination(
    clip: &ClipResult,
    category_slug: &str,
    start_secs: f64,
    end_secs: f64,
    codec: ExportCodec,
    cache: &CacheManager,
    custom_dest: Option<PathBuf>,
) -> Result<CachedClip, String> {
    let start = start_secs.max(0.0);
    let duration = (end_secs - start).max(0.5);

    // Resolve full-quality direct stream URL (0 video bytes downloaded!)
    let stream = resolve_stream_urls(clip, None).await?;

    let slug = sanitize_filename(&clip.title);
    let hash = short_hash(&format!("{}_{:.2}_{:.2}_{:?}", clip.id, start, end_secs, codec));
    let default_filename = format!(
        "{}_{:04.1}s-{:04.1}s_{}.{}",
        slug,
        start,
        start + duration,
        hash,
        codec.extension()
    );

    let (out_path, is_user_saved) = match custom_dest {
        Some(p) => {
            if let Some(parent) = p.parent() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
            (p, true)
        }
        None => {
            let out_dir = AppConfig::clips_cache_dir();
            tokio::fs::create_dir_all(&out_dir)
                .await
                .map_err(|e| e.to_string())?;
            (out_dir.join(default_filename), false)
        }
    };

    let start_arg = format!("{start:.3}");
    let dur_arg = format!("{duration:.3}");

    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-hide_banner", "-loglevel", "error"]);

    // Network robustness flags for HTTP Range CDNs (also honors custom SSL_CERT_FILE if set)
    let custom_ca = std::env::var("SSL_CERT_FILE")
        .ok()
        .filter(|p| std::path::Path::new(p).exists());
    let add_http_input = |c: &mut Command, url: &str| {
        if let Some(ca) = &custom_ca {
            c.args(["-ca_file", ca]);
        }
        c.args([
            "-user_agent",
            crate::providers::USER_AGENT,
            "-reconnect",
            "1",
            "-reconnect_streamed",
            "1",
            "-reconnect_delay_max",
            "3",
            "-ss",
            &start_arg,
            "-t",
            &dur_arg,
            "-i",
            url,
        ]);
    };

    add_http_input(&mut cmd, &stream.video_url);
    if let Some(aud) = &stream.audio_url {
        add_http_input(&mut cmd, aud);
        cmd.args(["-map", "0:v:0", "-map", "1:a:0?"]);
    }

    match codec {
        ExportCodec::Mp4H264 => {
            cmd.args([
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "17",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-movflags",
                "+faststart",
            ]);
        }
        ExportCodec::LosslessCopy => {
            cmd.args([
                "-c",
                "copy",
                "-avoid_negative_ts",
                "make_zero",
                "-movflags",
                "+faststart",
            ]);
        }
        ExportCodec::DaVinciDnxhr => {
            cmd.args([
                "-c:v",
                "dnxhd",
                "-profile:v",
                "dnxhr_hq",
                "-pix_fmt",
                "yuv422p",
                "-c:a",
                "pcm_s16le",
            ]);
        }
    }

    cmd.arg(&out_path);

    let output = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("Failed to spawn ffmpeg: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let _ = tokio::fs::remove_file(&out_path).await;
        return Err(format!(
            "ffmpeg trim failed: {}",
            stderr.lines().take(3).collect::<Vec<_>>().join(" | ")
        ));
    }

    let meta = tokio::fs::metadata(&out_path)
        .await
        .map_err(|e| format!("Output clip missing: {e}"))?;

    let cached = CachedClip {
        id: format!("clip_{hash}"),
        title: clip.title.clone(),
        source_name: clip.source_name.clone(),
        category: category_slug.to_string(),
        file_path: out_path,
        size_bytes: meta.len(),
        start_secs: start,
        end_secs: start + duration,
        pinned: is_user_saved,
        created_at: unix_now(),
    };

    cache.register_clip(cached.clone())?;
    Ok(cached)
}

pub fn clipforge_downloads_dir() -> PathBuf {
    dirs::download_dir()
        .or_else(dirs::video_dir)
        .unwrap_or_else(AppConfig::clips_cache_dir)
        .join("ClipForge")
}

pub fn suggested_download_path(title: &str, start: f64, end: f64, codec: ExportCodec) -> PathBuf {
    let dl_dir = clipforge_downloads_dir();
    let slug = sanitize_filename(title);
    let fname = format!("{slug}_{:.1}s-{:.1}s.{}", start.max(0.0), end.max(0.5), codec.extension());
    dl_dir.join(fname)
}

fn sanitize_filename(title: &str) -> String {
    let mut s: String = title
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    let trimmed = s.trim_matches('_');
    if trimmed.is_empty() {
        "clip".to_string()
    } else {
        trimmed.chars().take(42).collect()
    }
}

fn short_hash(s: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(s.as_bytes());
    let out = hasher.finalize();
    format!("{:02x}{:02x}{:02x}{:02x}", out[0], out[1], out[2], out[3])
}
