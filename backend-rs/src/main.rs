// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! Yoink core (Rust) — first vertical slice of the Python-backend port.
//!
//! Serves the same local HTTP API the React UI already talks to (so the UI is
//! unchanged) but, instead of wrapping yt-dlp's Python library, it shells out to
//! the **yt-dlp binary** and maps its JSON to the existing contract. This slice
//! implements `GET /api/version` and `POST /api/info` (single video); playlists,
//! search, download (WS), history, settings, autotag and music import are the
//! next slices. yt-dlp stays the engine — we never reimplement it.

use std::net::SocketAddr;

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Json, Query,
    },
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Router,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt};
use tower_http::cors::CorsLayer;

mod audio_normalize;
mod autotag;
mod cli;
mod library;
mod matching;
mod music;
mod nfo;
mod po_token;
mod vr;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
// "Auto-tag name" filename templates (mirror core/config.py) — when one is the
// active template, auto-tagging renames the file to the tagged "Artist - Title".
const AUTOTAG_FILENAME_TEMPLATE: &str = "%(autotag)s";
const AUTOTAG_FILENAME_TEMPLATE_REVERSED: &str = "%(autotag_ta)s";

/// Lossless audio codecs — mirrors the Python `source_lossless` heuristic.
const LOSSLESS: &[&str] = &["flac", "alac", "wav", "pcm", "tta", "ape", "wavpack"];

// ---- contract (mirrors backend/app/models/media.py) --------------------------

#[derive(Deserialize)]
struct InfoRequest {
    url: String,
}

#[derive(Serialize)]
struct MediaFormat {
    format_id: String,
    ext: String,
    resolution: Option<String>,
    fps: Option<f64>,
    vcodec: Option<String>,
    acodec: Option<String>,
    filesize: Option<i64>,
    has_video: bool,
    has_audio: bool,
}

#[derive(Serialize)]
struct VideoInfo {
    id: String,
    title: String,
    duration: Option<f64>,
    duration_string: Option<String>,
    uploader: Option<String>,
    thumbnail_url: Option<String>,
    webpage_url: Option<String>,
    extractor: Option<String>,
    formats: Vec<MediaFormat>,
    source_lossless: bool,
    best_audio_abr: Option<f64>,
    has_audio: bool,
    subtitle_langs: Vec<String>,
    auto_caption_langs: Vec<String>,
    has_chapters: bool,
    is_hls: bool,
    audio_langs: Vec<String>,
    is_vr: bool,
    vr_layout: String,
    is_image: bool,
}

#[derive(Serialize)]
struct PlaylistEntry {
    id: String,
    title: String,
    url: String,
    duration_string: Option<String>,
    thumbnail_url: Option<String>,
    uploader: Option<String>,
    view_count: Option<i64>,
    already_downloaded: bool,
    playlist_index: Option<i64>,
    is_image: bool,
}

#[derive(Serialize)]
struct PlaylistInfo {
    id: String,
    title: String,
    uploader: Option<String>,
    thumbnail_url: Option<String>,
    entry_count: usize,
    entries: Vec<PlaylistEntry>,
    truncated: bool,
}

#[derive(Serialize)]
struct InfoResponse {
    #[serde(rename = "type")]
    kind: &'static str,
    video: Option<VideoInfo>,
    playlist: Option<PlaylistInfo>,
}

#[derive(Serialize)]
struct SearchResponse {
    results: Vec<PlaylistEntry>,
}

#[derive(Deserialize)]
struct SearchParams {
    q: String,
    #[serde(default)]
    source: Option<String>,
}

/// What the UI sends over the download WebSocket. Unknown fields (the advanced
/// options not handled by this slice — subs, chapters, trim, VR, HLS…) are
/// ignored for now; see DownloadRequest in backend/app/models/media.py.
#[derive(Clone, Deserialize)]
struct DownloadRequest {
    url: String,
    #[serde(default = "d_video")]
    kind: String,
    #[serde(default)]
    quality: Option<String>,
    #[serde(default = "d_mp4")]
    container: String,
    #[serde(default = "d_mp3")]
    audio_format: String,
    #[serde(default)]
    audio_bitrate: Option<String>,
    #[serde(default)]
    video_codec: Option<String>,
    #[serde(default)]
    embed_subs: bool,
    #[serde(default)]
    subtitle_lang: Option<String>,
    #[serde(default)]
    embed_chapters: bool,
    #[serde(default)]
    audio_multistreams: bool,
    #[serde(default)]
    trim_start: Option<f64>,
    #[serde(default)]
    trim_end: Option<f64>,
    #[serde(default)]
    is_vr: bool,
    #[serde(default)]
    vr_layout: Option<String>,
    #[serde(default)]
    auto_vr: bool,
    /// Client-side size estimate (bytes) for a free-disk pre-check. Optional and
    /// best-effort — absent or 0 means "unknown", and the check is skipped.
    #[serde(default)]
    estimated_size: Option<i64>,
}

fn d_video() -> String {
    "video".into()
}
fn d_mp4() -> String {
    "mp4".into()
}
fn d_mp3() -> String {
    "mp3".into()
}

#[derive(Serialize)]
struct VersionInfo {
    current: String,
    latest: Option<String>,
    update_available: bool,
    release_url: Option<String>,
    error: Option<String>,
}

// ---- helpers -----------------------------------------------------------------

fn ytdlp_bin() -> String {
    std::env::var("YOINK_YTDLP").unwrap_or_else(|_| "yt-dlp".to_string())
}

/// Apply CREATE_NO_WINDOW on Windows so a spawned console child (yt-dlp/ffmpeg)
/// doesn't flash a console window; a no-op on other platforms.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg_attr(
    not(windows),
    allow(clippy::needless_pass_by_ref_mut, unused_variables)
)]
pub fn hide_console_std(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

#[cfg_attr(
    not(windows),
    allow(clippy::needless_pass_by_ref_mut, unused_variables)
)]
pub fn hide_console_tokio(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
}

/// yt-dlp stderr markers that mark a likely-temporary failure (network blip,
/// 5xx/429, or an anti-bot 403) worth retrying — as opposed to a permanent
/// unsupported/private/deleted URL. Mirrors _TRANSIENT_MARKERS.
const TRANSIENT_MARKERS: &[&str] = &[
    "http error 500",
    "http error 502",
    "http error 503",
    "http error 504",
    "http error 429",
    "http error 403",
    "timed out",
    "timeout",
    "connection reset",
    "connection refused",
    "connection aborted",
    "remote end closed",
    "temporary failure",
    "sign in to confirm you're not a bot",
    "failed to extract any player response",
    "getaddrinfo failed",
];

fn is_transient(stderr: &str) -> bool {
    let low = stderr.to_lowercase();
    TRANSIENT_MARKERS.iter().any(|m| low.contains(m))
}

/// Cookie args for a yt-dlp call. `use_browser=false` drops the browser store
/// (the fallback), keeping a cookies file if one is configured.
fn cookie_args(settings: &AppSettings, use_browser: bool) -> Vec<String> {
    if use_browser {
        if let Some(b) = settings
            .cookies_from_browser
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            return vec!["--cookies-from-browser".into(), b.into()];
        }
    }
    if let Some(f) = settings.cookies_file.as_deref().filter(|s| !s.is_empty()) {
        return vec!["--cookies".into(), f.into()];
    }
    vec![]
}

async fn ytdlp_once(base: &[&str], cookies: &[String]) -> Result<Vec<u8>, (bool, String)> {
    // Metadata/search is normally quick; cap it so a hung extraction can't block
    // forever (e.g. a stuck `--cookies-from-browser` read — a locked Firefox
    // profile or Chrome's app-bound decryption on Windows — or a network stall).
    const METADATA_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
    let mut cmd = tokio::process::Command::new(ytdlp_bin());
    hide_console_tokio(&mut cmd);
    cmd.args(base);
    cmd.args(cookies);
    // Don't let yt-dlp inherit our stdin: the desktop keeps yoink-core's stdin
    // open as a watchdog pipe, and the PyInstaller yt-dlp.exe hangs on Windows
    // if it inherits that never-closing pipe. (tokio's output() leaves stdin
    // inherited, unlike std's.)
    cmd.stdin(std::process::Stdio::null());
    cmd.kill_on_drop(true); // on timeout the future drops — kill the child with it
    match tokio::time::timeout(METADATA_TIMEOUT, cmd.output()).await {
        Ok(Ok(o)) if o.status.success() => Ok(o.stdout),
        Ok(Ok(o)) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            Err((is_transient(&err), err))
        }
        Ok(Err(e)) => Err((true, format!("could not run yt-dlp: {e}"))),
        Err(_) => Err((true, "yt-dlp timed out".to_string())),
    }
}

/// Run a yt-dlp `-J` command with a transient-retry (up to 3 attempts, 0.6 s
/// backoff) and a browser-cookie fallback (retry once with the fragile browser
/// store dropped). Mirrors extract_info's retry + with_cookie_fallback. The Err
/// carries (transient, message) so a caller can map it to 503 vs 422.
async fn run_ytdlp_json(base: &[&str], settings: &AppSettings) -> Result<Vec<u8>, (bool, String)> {
    // Manual PO token(s) passthrough for metadata/search (never mints — the
    // per-download auto mint lives in download_extractor_args).
    let po: Vec<String> = match po_token::info_extractor_args(settings) {
        Some(v) => vec!["--extractor-args".into(), v],
        None => vec![],
    };
    let mut primary = cookie_args(settings, true);
    primary.extend(po.iter().cloned());
    let mut fallback = cookie_args(settings, false);
    fallback.extend(po);
    let has_browser = settings
        .cookies_from_browser
        .as_deref()
        .is_some_and(|s| !s.is_empty());
    let mut last = (false, "yt-dlp failed".to_string());
    for attempt in 0..3 {
        match ytdlp_once(base, &primary).await {
            Ok(out) => return Ok(out),
            Err(e) => {
                last = e;
                // The browser cookie store is the most fragile part of a request
                // (locked DB, app-bound decryption, …) — retry once without it.
                if has_browser {
                    if let Ok(out) = ytdlp_once(base, &fallback).await {
                        return Ok(out);
                    }
                }
                if !last.0 {
                    break; // a permanent failure — don't keep retrying
                }
                if attempt < 2 {
                    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                }
            }
        }
    }
    Err(last)
}

fn s(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn codec(v: &Value, key: &str) -> Option<String> {
    match v.get(key).and_then(Value::as_str) {
        Some("none") | None => None,
        Some(c) => Some(c.to_string()),
    }
}

/// Map one yt-dlp format object to the MediaFormat contract.
fn map_format(f: &Value) -> Option<MediaFormat> {
    let format_id = s(f, "format_id")?;
    let vcodec = codec(f, "vcodec");
    let acodec = codec(f, "acodec");
    let resolution = f
        .get("height")
        .and_then(Value::as_i64)
        .map(|h| format!("{h}p"))
        .or_else(|| s(f, "resolution"));
    let filesize = f
        .get("filesize")
        .and_then(Value::as_i64)
        .or_else(|| f.get("filesize_approx").and_then(Value::as_i64));
    Some(MediaFormat {
        ext: s(f, "ext").unwrap_or_else(|| "unknown".into()),
        resolution,
        fps: f.get("fps").and_then(Value::as_f64),
        has_video: vcodec.is_some(),
        has_audio: acodec.is_some(),
        vcodec,
        acodec,
        filesize,
        format_id,
    })
}

fn fmt_duration(secs: f64) -> String {
    let total = secs as i64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Best thumbnail URL for an item (flat entries carry a `thumbnails` array).
fn thumb_of(v: &Value) -> Option<String> {
    if let Some(t) = s(v, "thumbnail") {
        return Some(t);
    }
    v.get("thumbnails")
        .and_then(Value::as_array)
        .and_then(|a| a.last())
        .and_then(|t| s(t, "url"))
}

/// Map one flat playlist/search entry to the PlaylistEntry contract.
fn map_entry(e: &Value) -> PlaylistEntry {
    let duration_string = s(e, "duration_string")
        .or_else(|| e.get("duration").and_then(Value::as_f64).map(fmt_duration));
    PlaylistEntry {
        id: s(e, "id").unwrap_or_default(),
        title: s(e, "title").unwrap_or_else(|| "(untitled)".into()),
        url: s(e, "url")
            .or_else(|| s(e, "webpage_url"))
            .unwrap_or_default(),
        duration_string,
        thumbnail_url: thumb_of(e),
        uploader: s(e, "uploader").or_else(|| s(e, "channel")),
        view_count: e.get("view_count").and_then(Value::as_i64),
        // TODO(slice-history): matched against completed downloads for playlist sync.
        already_downloaded: false,
        playlist_index: None,
        is_image: false,
    }
}

fn map_entries(j: &Value) -> Vec<PlaylistEntry> {
    j.get("entries")
        .and_then(Value::as_array)
        .map(|es| es.iter().filter(|e| !e.is_null()).map(map_entry).collect())
        .unwrap_or_default()
}

/// Entries shown for a playlist. Mirrors `_ENTRY_CAP` in ytdlp_service.py: a big
/// listing (a whole channel, a YouTube mix) is capped and flagged `truncated`.
const ENTRY_CAP: usize = 200;

/// Build the flat PlaylistInfo from yt-dlp's `--flat-playlist` JSON — deduped by
/// id and capped, like ytdlp_service.py's `_build_playlist`.
fn map_playlist(j: &Value) -> PlaylistInfo {
    let raw: Vec<&Value> = j
        .get("entries")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|e| e.is_object()).collect())
        .unwrap_or_default();
    let reported_total = j
        .get("playlist_count")
        .and_then(Value::as_u64)
        .map(|c| c as usize);

    // Dynamic mixes repeat the same id; dedupe (first wins, but swap in a later
    // copy if the kept one has no usable URL) so one pick is one download.
    let has_url = |e: &Value| e.get("url").is_some() || e.get("webpage_url").is_some();
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut unique: Vec<&Value> = Vec::new();
    for e in raw.iter().copied() {
        let id = s(e, "id").unwrap_or_default();
        if !id.is_empty() {
            if let Some(&idx) = seen.get(&id) {
                if !has_url(unique[idx]) && has_url(e) {
                    unique[idx] = e;
                }
                continue;
            }
            seen.insert(id, unique.len());
        }
        unique.push(e);
    }

    let unique_len = unique.len();
    let entries: Vec<PlaylistEntry> = unique.into_iter().take(ENTRY_CAP).map(map_entry).collect();
    let capped = unique_len > ENTRY_CAP;
    let fetched_all = reported_total.is_none_or(|t| raw.len() >= t);
    let truncated = capped || !fetched_all;
    let entry_count = if fetched_all && !capped {
        entries.len()
    } else {
        reported_total.unwrap_or(unique_len)
    };
    let thumbnail_url =
        thumb_of(j).or_else(|| entries.first().and_then(|e| e.thumbnail_url.clone()));
    PlaylistInfo {
        id: s(j, "id").unwrap_or_default(),
        title: s(j, "title").unwrap_or_else(|| "(untitled)".into()),
        uploader: s(j, "uploader").or_else(|| s(j, "channel")),
        thumbnail_url,
        entry_count,
        entries,
        truncated,
    }
}

/// Build the VideoInfo from yt-dlp's single-video JSON.
fn map_video(j: &Value) -> VideoInfo {
    let raw_formats = j.get("formats").and_then(Value::as_array);
    let formats: Vec<MediaFormat> = raw_formats
        .map(|fs| fs.iter().filter_map(map_format).collect())
        .unwrap_or_default();

    let has_audio = formats.iter().any(|f| f.has_audio);
    let best_audio_abr = raw_formats.and_then(|fs| {
        fs.iter()
            .filter(|f| codec(f, "acodec").is_some())
            .filter_map(|f| f.get("abr").and_then(Value::as_f64))
            .fold(None::<f64>, |acc, abr| {
                Some(acc.map_or(abr, |a| a.max(abr)))
            })
    });
    let source_lossless = raw_formats
        .map(|fs| {
            fs.iter().any(|f| {
                codec(f, "acodec")
                    .map(|c| LOSSLESS.iter().any(|l| c.to_lowercase().starts_with(l)))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false);
    let is_hls = raw_formats
        .map(|fs| {
            fs.iter().any(|f| {
                s(f, "protocol")
                    .map(|p| p.contains("m3u8"))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false);
    let mut audio_langs: Vec<String> = raw_formats
        .map(|fs| {
            fs.iter()
                .filter(|f| codec(f, "acodec").is_some())
                .filter_map(|f| s(f, "language"))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    audio_langs.sort();
    audio_langs.dedup();

    // A language counts only with at least one subtitle file, and a stream's live
    // chat isn't a subtitle; the same goes for automatic captions below.
    let sub_langs = |key: &str| -> Vec<String> {
        j.get(key)
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter(|(lang, files)| {
                        lang.as_str() != "live_chat"
                            && files.as_array().is_some_and(|a| !a.is_empty())
                    })
                    .map(|(lang, _)| lang.clone())
                    .collect()
            })
            .unwrap_or_default()
    };
    let subtitle_langs = sub_langs("subtitles");
    let auto_caption_langs: Vec<String> = sub_langs("automatic_captions")
        .into_iter()
        .filter(|l| !subtitle_langs.contains(l))
        .collect();
    let has_chapters = j
        .get("chapters")
        .and_then(Value::as_array)
        // One chapter spanning the whole video adds nothing to embed.
        .map(|c| c.len() >= 2)
        .unwrap_or(false);

    // VR heuristic (non-strict: the preview card lets the user confirm/override).
    let (is_vr, vr_layout) = vr::detect_vr(j, false);

    VideoInfo {
        id: s(j, "id").unwrap_or_default(),
        title: s(j, "title").unwrap_or_else(|| "(untitled)".into()),
        duration: j.get("duration").and_then(Value::as_f64),
        duration_string: s(j, "duration_string"),
        uploader: s(j, "uploader").or_else(|| s(j, "channel")),
        thumbnail_url: s(j, "thumbnail"),
        webpage_url: s(j, "webpage_url"),
        extractor: s(j, "extractor"),
        formats,
        source_lossless,
        best_audio_abr,
        has_audio,
        subtitle_langs,
        auto_caption_langs,
        has_chapters,
        is_hls,
        audio_langs,
        is_vr,
        vr_layout,
        is_image: false,
    }
}

// ---- handlers ----------------------------------------------------------------

async fn version() -> Json<VersionInfo> {
    Json(VersionInfo {
        current: APP_VERSION.to_string(),
        latest: None,
        update_available: false,
        release_url: None,
        error: None,
    })
}

/// Extract metadata for a URL (shared by the `/api/info` handler and the CLI).
/// `--flat-playlist` keeps a single video fully detailed while a playlist URL
/// returns a fast, flat listing. Err is `(transient, message)`.
/// True when a yt-dlp video JSON carries *only* storyboard formats (ids like
/// `sb0`) — i.e. no real streams. That's the signature of a bot-walled
/// extraction (e.g. a flagged browser-cookie session).
fn is_storyboards_only(j: &Value) -> bool {
    match j.get("formats").and_then(Value::as_array) {
        Some(fs) if !fs.is_empty() => fs.iter().all(|f| {
            f.get("format_id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.starts_with("sb"))
        }),
        _ => false,
    }
}

async fn fetch_info_response(
    url: &str,
    settings: &AppSettings,
) -> Result<InfoResponse, (bool, String)> {
    // No `--` here: run_ytdlp_json appends the cookie/PO-token options *after*
    // `base`, so a `--` would push them past end-of-options and break them. The
    // info() handler already rejects non-http URLs (is_http_url), which is what
    // stops a `-`-leading URL from being read as a flag.
    let base = ["-J", "--flat-playlist", "--no-warnings", url];
    let stdout = run_ytdlp_json(&base, settings).await?;
    let mut j: Value =
        serde_json::from_slice(&stdout).map_err(|e| (false, format!("bad yt-dlp JSON: {e}")))?;
    // A video that comes back with only storyboard formats usually means the
    // browser-cookie session got bot-walled — retry once without the browser
    // cookies (anonymous / a cookies file), which normally recovers the real
    // formats, so the Audio option isn't wrongly disabled.
    if settings
        .cookies_from_browser
        .as_deref()
        .is_some_and(|s| !s.is_empty())
        && j.get("_type").and_then(Value::as_str) != Some("playlist")
        && is_storyboards_only(&j)
    {
        let mut anon = settings.clone();
        anon.cookies_from_browser = None;
        if let Ok(out2) = run_ytdlp_json(&base, &anon).await {
            if let Ok(j2) = serde_json::from_slice::<Value>(&out2) {
                if !is_storyboards_only(&j2) {
                    j = j2;
                }
            }
        }
    }
    if j.get("_type").and_then(Value::as_str) == Some("playlist") {
        Ok(InfoResponse {
            kind: "playlist",
            video: None,
            playlist: Some(map_playlist(&j)),
        })
    } else {
        Ok(InfoResponse {
            kind: "video",
            video: Some(map_video(&j)),
            playlist: None,
        })
    }
}

async fn info(Json(req): Json<InfoRequest>) -> Result<Json<InfoResponse>, (StatusCode, String)> {
    // Only real URLs reach yt-dlp here — mirrors the download path, and stops a
    // `-`-leading value from being parsed as a flag even before the `--` guard.
    if !is_http_url(&req.url) {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            "not an http(s) URL".to_string(),
        ));
    }
    let settings = load_settings();
    fetch_info_response(&req.url, &settings)
        .await
        .map(Json)
        .map_err(|(transient, err)| {
            if transient {
                // 503 so the UI shows "temporary — try again", not "unsupported".
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!("temporarily unavailable (anti-bot/network): {err}"),
                )
            } else {
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    format!("yt-dlp could not extract this URL: {err}"),
                )
            }
        })
}

async fn search(
    axum::extract::Query(p): axum::extract::Query<SearchParams>,
) -> Result<Json<SearchResponse>, (StatusCode, String)> {
    let prefix = match p.source.as_deref() {
        Some("soundcloud") => "scsearch",
        _ => "ytsearch",
    };
    // 10 is plenty for the dropdown (it shows 8) and noticeably faster to fetch
    // than 20 — fewer entries for yt-dlp to resolve.
    let query = format!("{prefix}10:{}", p.q);
    let settings = load_settings();
    let stdout = run_ytdlp_json(
        &["-J", "--flat-playlist", "--no-warnings", &query],
        &settings,
    )
    .await
    .map_err(|(_t, err)| (StatusCode::BAD_GATEWAY, format!("search failed: {err}")))?;
    let j: Value = serde_json::from_slice(&stdout).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("bad yt-dlp JSON: {e}"),
        )
    })?;
    Ok(Json(SearchResponse {
        results: map_entries(&j),
    }))
}

// ---- download (WebSocket) ----------------------------------------------------

const PROGRESS_TEMPLATE: &str = "download:YPROG|%(progress._percent_str)s|%(progress._speed_str)s|%(progress._eta_str)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s";
// Post-processing phase (ExtractAudio / Merger / …): emit a marker so the UI
// shows "processing" during yt-dlp's own ffmpeg step, not a stalled 100% bar.
const POSTPROCESS_TEMPLATE: &str = "postprocess:YPROC|%(progress.status)s";

fn download_dir() -> std::path::PathBuf {
    if let Ok(d) = std::env::var("YOINK_DOWNLOAD_DIR") {
        return std::path::PathBuf::from(d);
    }
    // HOME is unset on Windows (it uses USERPROFILE); without this fallback the
    // default downloads dir would be a CWD-relative "./Downloads/Yoink" — inside
    // the install dir, which the installer wipes on every update.
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    std::path::Path::new(&home).join("Downloads").join("Yoink")
}

fn err_event(msg: &str) -> Message {
    Message::Text(
        serde_json::json!({ "type": "error", "message": msg })
            .to_string()
            .into(),
    )
}

/// yt-dlp format-sort token for a preferred video codec ("any" = no preference).
fn vcodec_sort(codec: &str) -> Option<&'static str> {
    match codec {
        "h264" => Some("h264"),
        "h265" => Some("hevc"),
        "vp9" => Some("vp9"),
        "av1" => Some("av01"),
        _ => None,
    }
}

/// Build the yt-dlp argument list for a download, honouring the request and the
/// user's settings (cookies, proxy, rate limit, SponsorBlock, subs, chapters,
/// codec, trimming). HLS trimming, VR tagging and loudness normalization need a
/// post-ffmpeg pass and are later slices — see download_service.py.
fn download_args(req: &DownloadRequest, settings: &AppSettings, out_template: &str) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "--newline".into(),
        "--progress".into(),
        "--no-warnings".into(),
        "--no-playlist".into(),
        // Resume a partially downloaded `.part` instead of restarting from zero, so
        // an interrupted download continues on the next attempt. This is yt-dlp's
        // default; set it explicitly so a user's yt-dlp.conf can't flip it to
        // --no-continue. (On a server without range support yt-dlp restarts by
        // itself, so this is always safe.)
        "--continue".into(),
        // Give up on a dead connection instead of hanging on the OS default, so a
        // stalled socket surfaces as a (retryable) error rather than a frozen job.
        "--socket-timeout".into(),
        "30".into(),
        "-o".into(),
        out_template.into(),
        "--progress-template".into(),
        PROGRESS_TEMPLATE.into(),
        "--progress-template".into(),
        POSTPROCESS_TEMPLATE.into(),
        "--print".into(),
        "after_move:YDONE|%(filepath)s".into(),
    ];
    // Write yt-dlp's info JSON alongside the file (removed after post-processing)
    // when it's needed: the download-time .nfo, or auto-VR detection.
    if settings.nfo_sidecars || req.auto_vr {
        a.push("--write-info-json".into());
    }
    // Bundled ffmpeg location (set by the desktop app via backend_proc.rs), so merges/extraction work
    // without a system ffmpeg.
    if let Ok(dir) = std::env::var("YOINK_FFMPEG") {
        if !dir.is_empty() {
            a.push("--ffmpeg-location".into());
            a.push(dir);
        }
    }
    let nonempty = |o: &Option<String>| o.as_deref().filter(|s| !s.is_empty()).map(str::to_string);

    // Network options (from settings).
    if let Some(b) = nonempty(&settings.cookies_from_browser) {
        a.push("--cookies-from-browser".into());
        a.push(b);
    } else if let Some(f) = nonempty(&settings.cookies_file) {
        a.push("--cookies".into());
        a.push(f);
    }
    if let Some(p) = nonempty(&settings.proxy) {
        a.push("--proxy".into());
        a.push(p);
    }
    if let Some(r) = nonempty(&settings.rate_limit) {
        a.push("--limit-rate".into());
        a.push(r);
    }

    // SponsorBlock (reachability check is a later slice — see download_service.py).
    if settings.sponsorblock_enabled {
        let flag = if settings.sponsorblock_action == "mark" {
            "--sponsorblock-mark"
        } else {
            "--sponsorblock-remove"
        };
        a.push(flag.into());
        a.push("all".into());
    }

    // Trimming is NOT done here with `--download-sections`: yt-dlp delegates that
    // range fetch to ffmpeg over HTTPS, and the bundled minimal ffmpeg's TLS fails
    // at runtime. Instead the full stream is fetched (by yt-dlp's own downloader)
    // and clipped locally in the post-processing step below.

    if req.kind == "audio" {
        a.push("-x".into());
        a.push("--audio-format".into());
        a.push(req.audio_format.clone());
        let bitrate = req
            .audio_bitrate
            .as_deref()
            .unwrap_or(&settings.audio_bitrate);
        let quality = if bitrate != "best" {
            format!("{bitrate}K")
        } else {
            "0".into()
        };
        a.push("--audio-quality".into());
        a.push(quality);
        // Embed the source thumbnail as a fallback cover (converted to JPEG, as
        // most players can't show YouTube's WebP). Only for container formats
        // that can actually hold cover art — auto-tagging overwrites it later
        // with real album art. Mirrors the legacy backend.
        //
        // No `--write-thumbnail`: that keeps the .jpg sidecar on disk. With only
        // `--embed-thumbnail`, yt-dlp fetches the thumbnail to a temp file, embeds
        // it, and deletes it — so no stray cover image is left in the output dir.
        if matches!(req.audio_format.as_str(), "mp3" | "m4a" | "flac" | "opus") {
            a.push("--convert-thumbnails".into());
            a.push("jpg".into());
            a.push("--embed-thumbnail".into());
        }
    } else {
        let format = match req.quality.as_deref() {
            Some(q) if q != "best" => {
                let h = q.trim_end_matches('p');
                format!("bv*[height<={h}]+ba/b")
            }
            _ => "bv*+ba/b".into(),
        };
        a.push("-f".into());
        a.push(format);
        a.push("--merge-output-format".into());
        a.push(req.container.clone());

        let codec = req.video_codec.as_deref().unwrap_or(&settings.video_codec);
        if let Some(sort) = vcodec_sort(codec) {
            a.push("-S".into());
            a.push(format!("vcodec:{sort}"));
        }
        if req.embed_subs {
            a.push("--embed-subs".into());
            a.push("--sub-langs".into());
            a.push(req.subtitle_lang.clone().unwrap_or_else(|| "all".into()));
        }
        if req.embed_chapters {
            a.push("--embed-chapters".into());
            a.push("--embed-metadata".into());
        }
        if req.audio_multistreams {
            a.push("--audio-multistreams".into());
        }
    }

    // `--` ends option parsing so a URL that begins with `-` is treated as the
    // positional input, never as a yt-dlp flag (argument-injection guard).
    a.push("--".into());
    a.push(req.url.clone());
    a
}

/// Parse one `YPROG|…` line into a serialized ProgressEvent, or None to skip.
/// One parsed `YPROG|…` progress tick.
#[derive(Clone)]
pub struct ProgressInfo {
    pub percent: f64,
    pub speed: Option<String>,
    pub eta: Option<String>,
    pub downloaded: Option<i64>,
    pub total: Option<i64>,
}

fn parse_progress(rest: &str) -> Option<ProgressInfo> {
    let mut it = rest.split('|');
    let percent = it
        .next()?
        .trim()
        .trim_end_matches('%')
        .parse::<f64>()
        .ok()?;
    let opt = |s: Option<&str>| {
        let s = s.unwrap_or("").trim();
        (!s.is_empty() && s != "NA").then(|| s.to_string())
    };
    let num = |s: Option<&str>| s.unwrap_or("").trim().parse::<i64>().ok();
    let speed = opt(it.next());
    let eta = opt(it.next());
    let downloaded = num(it.next());
    let total = num(it.next());
    Some(ProgressInfo {
        percent,
        speed,
        eta,
        downloaded,
        total,
    })
}

impl ProgressInfo {
    fn to_ws_message(&self) -> Message {
        Message::Text(
            serde_json::json!({
                "type": "progress",
                "status": "downloading",
                "percent": self.percent,
                "downloaded_bytes": self.downloaded,
                "total_bytes": self.total,
                "speed": self.speed,
                "eta": self.eta,
                "filename": Value::Null,
            })
            .to_string()
            .into(),
        )
    }
}

/// Lifecycle events emitted by `execute_download` to its event channel.
pub enum DlEvent {
    Progress(ProgressInfo),
    /// The download reached 100% and post-processing (trim / loudnorm / VR / nfo)
    /// has begun — lets the UI show a "processing" phase, not a stalled bar.
    Processing,
    Completed {
        filename: String,
        filepath: String,
        total_bytes: Option<i64>,
    },
    Error(String),
}

/// Origins a browser is allowed to use against the local API — the dev Vite
/// server and the Tauri webview. Shared by the REST CORS layer and the WebSocket
/// Origin check below (browsers don't apply CORS to WebSockets).
/// The dev Vite origins (`:5173`) are only needed for the old web UI during
/// development; in a shipped build they'd let any page a user happens to serve on
/// that very common port drive the local API, so they're compiled out of release.
fn allowed_origins() -> &'static [&'static str] {
    #[cfg(debug_assertions)]
    {
        &[
            "http://localhost:5173",
            "http://127.0.0.1:5173",
            "tauri://localhost",
            "http://tauri.localhost",
        ]
    }
    #[cfg(not(debug_assertions))]
    {
        &["tauri://localhost", "http://tauri.localhost"]
    }
}

/// yt-dlp input URLs always arrive from paste, search or the deep link and must
/// be http(s); anything else (a `file://`, or a leading `-` meant as a flag) is
/// refused before it reaches yt-dlp.
fn is_http_url(s: &str) -> bool {
    let s = s.trim();
    s.starts_with("http://") || s.starts_with("https://")
}

async fn ws_download(ws: WebSocketUpgrade, headers: HeaderMap) -> Response {
    // Cross-Site WebSocket Hijacking guard: a browser never applies CORS to a
    // WebSocket, so without this check any page the user visits while Yoink runs
    // could open this socket and silently drive downloads. The native client
    // sends no Origin header; a browser always does — so reject any Origin that
    // isn't one of the allowed dev origins.
    // The native client sends no Origin (allowed); any present Origin must be on
    // the allowlist — a present-but-unparseable one is rejected, not waved through.
    if let Some(v) = headers.get(header::ORIGIN) {
        let allowed = v
            .to_str()
            .ok()
            .is_some_and(|o| allowed_origins().contains(&o));
        if !allowed {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    ws.on_upgrade(run_download)
}

async fn run_download(mut socket: WebSocket) {
    // The UI sends the DownloadRequest as the first message.
    let req: DownloadRequest = match socket.recv().await {
        Some(Ok(Message::Text(t))) => match serde_json::from_str(&t) {
            Ok(r) => r,
            Err(e) => {
                let _ = socket.send(err_event(&format!("bad request: {e}"))).await;
                return;
            }
        },
        _ => return,
    };
    if !is_http_url(&req.url) {
        let _ = socket
            .send(err_event("invalid URL (must be http or https)"))
            .await;
        return;
    }
    let settings = load_settings();
    // Run the shared download core off-task and forward its events to the socket;
    // a send failure (client gone) flips `cancel`, which stops yt-dlp.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DlEvent>();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (c2, tx2) = (cancel.clone(), tx);
    let handle = tokio::spawn(async move { execute_download(&req, &settings, &tx2, &c2).await });
    while let Some(ev) = rx.recv().await {
        let msg = match ev {
            DlEvent::Progress(p) => p.to_ws_message(),
            DlEvent::Processing => Message::Text(
                serde_json::json!({
                    "type": "progress",
                    "status": "processing",
                    "percent": 100.0,
                    "downloaded_bytes": Value::Null,
                    "total_bytes": Value::Null,
                    "speed": Value::Null,
                    "eta": Value::Null,
                    "filename": Value::Null,
                })
                .to_string()
                .into(),
            ),
            DlEvent::Completed {
                filename,
                filepath,
                total_bytes,
            } => Message::Text(
                serde_json::json!({
                    "type": "completed", "filename": filename,
                    "filepath": filepath, "total_bytes": total_bytes,
                })
                .to_string()
                .into(),
            ),
            DlEvent::Error(m) => err_event(&m),
        };
        if socket.send(msg).await.is_err() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            break;
        }
    }
    let _ = handle.await;
    let _ = socket.send(Message::Close(None)).await;
}

/// yt-dlp prints `[download] <path> has already been downloaded` when it skips an
/// existing file; `after_move:` then never fires (no move happened), so YDONE is
/// never emitted even though the file is on disk. Capture the path here so a
/// re-download of an existing file reports completed, not a spurious error.
fn already_downloaded_path(line: &str) -> Option<String> {
    let rest = line.strip_prefix("[download] ")?;
    let path = rest.strip_suffix(" has already been downloaded")?;
    (!path.is_empty()).then(|| path.to_string())
}

/// Outcome of one yt-dlp download run.
struct DlAttempt {
    ok: bool,
    /// The finished file (from YDONE, or the "already downloaded" skip line).
    final_path: Option<String>,
    /// yt-dlp's stderr, trimmed — the failure reason when `!ok`.
    reason: String,
    /// True once a progress tick arrived, i.e. bytes started flowing. A retry
    /// after this point would silently re-download, so callers must not retry.
    started: bool,
    /// The caller went away (socket closed / cancel flag) and we killed yt-dlp.
    cancelled: bool,
}

/// Run yt-dlp once, streaming progress over `tx`. Drains stdout and stderr
/// concurrently and honours `cancel` even while yt-dlp is stalled, so a dead
/// connection or a gone client can never deadlock or orphan the child.
async fn run_one_download(
    args: &[String],
    tx: &tokio::sync::mpsc::UnboundedSender<DlEvent>,
    cancel: &std::sync::atomic::AtomicBool,
) -> DlAttempt {
    let mut dl_cmd = tokio::process::Command::new(ytdlp_bin());
    hide_console_tokio(&mut dl_cmd);
    dl_cmd
        .args(args)
        .stdin(std::process::Stdio::null()) // see ytdlp_once: don't inherit the watchdog pipe
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true); // if this task is dropped/aborted, don't orphan yt-dlp
    let mut child = match dl_cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return DlAttempt {
                ok: false,
                final_path: None,
                reason: format!("could not run yt-dlp: {e}"),
                started: false,
                cancelled: false,
            }
        }
    };

    // Drain stderr concurrently in its own task. yt-dlp can write more than the OS
    // pipe buffer (~64 KB) to stderr before exiting (a flaky HLS source retrying
    // fragments), and reading it only after `wait()` would fill the pipe, block
    // yt-dlp, and deadlock the stdout loop below. Capture it for the failure reason.
    let stderr = child.stderr.take();
    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(mut se) = stderr {
            let _ = se.read_to_string(&mut buf).await;
        }
        buf
    });

    let stdout = child.stdout.take().expect("piped");
    let mut lines = tokio::io::BufReader::new(stdout).lines();
    let mut final_path: Option<String> = None;
    let mut already_path: Option<String> = None;
    let mut started = false;
    let cancelled = loop {
        // Race each line against a short tick so a cancel (gone client) is noticed
        // even while yt-dlp is stalled and emitting nothing — otherwise the loop
        // would park on `next_line()` forever and leak the process.
        match tokio::time::timeout(std::time::Duration::from_millis(500), lines.next_line()).await {
            Ok(Ok(Some(line))) => {
                if let Some(rest) = line.strip_prefix("YPROG|") {
                    if let Some(info) = parse_progress(rest) {
                        started = true;
                        if tx.send(DlEvent::Progress(info)).is_err()
                            || cancel.load(std::sync::atomic::Ordering::Relaxed)
                        {
                            let _ = child.kill().await;
                            break true;
                        }
                    }
                } else if line.strip_prefix("YPROC|").is_some() {
                    let _ = tx.send(DlEvent::Processing);
                } else if let Some(p) = line.strip_prefix("YDONE|") {
                    final_path = Some(p.to_string());
                } else if let Some(p) = already_downloaded_path(&line) {
                    already_path = Some(p);
                }
            }
            Ok(Ok(None)) | Ok(Err(_)) => break false, // EOF or read error — process is done
            Err(_) => {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = child.kill().await;
                    break true;
                }
            }
        }
    };

    let status = child.wait().await;
    let reason = stderr_task.await.unwrap_or_default();
    DlAttempt {
        ok: matches!(status, Ok(s) if s.success()),
        final_path: final_path.or(already_path),
        reason: reason.trim().to_string(),
        started,
        cancelled,
    }
}

/// Run a download end to end: spawn yt-dlp, stream progress + the terminal
/// completed/error over `tx`, post-process (HLS trim, .nfo, loudnorm, VR) and
/// record history. `cancel` stops the download when the caller goes away. Shared
/// by the WebSocket handler and the CLI.
async fn execute_download(
    req: &DownloadRequest,
    settings: &AppSettings,
    tx: &tokio::sync::mpsc::UnboundedSender<DlEvent>,
    cancel: &std::sync::atomic::AtomicBool,
) {
    let dir = std::env::var("YOINK_DOWNLOAD_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from(&settings.download_dir));
    let _ = std::fs::create_dir_all(&dir);

    // Free-disk pre-check — fail OPEN so it can never wrongly block a download:
    // only refuse when we both know the size (client estimate) AND the disk
    // plainly can't hold even the finished file. Unknown size, or unreadable free
    // space, proceeds (a genuine mid-download out-of-space still errors normally,
    // and the `.part` lets the user resume after freeing space).
    if let Some(est) = req.estimated_size.filter(|&s| s > 0) {
        if let Ok(free) = fs4::available_space(&dir) {
            // The estimate is codec-blind (it takes the largest format at the target
            // height) and filesize_approx can read high, so the real file is often
            // smaller than `est`. To never wrongly block a download that would fit,
            // refuse only when the disk can't hold even half the estimate.
            if free < (est as u64) / 2 {
                let _ = tx.send(DlEvent::Error(format!(
                    "Not enough free disk space — only {} left.",
                    humanize_bytes(free as i64)
                )));
                return;
            }
        }
    }

    // The autotag filename markers (%(autotag)s / %(autotag_ta)s) are not real
    // yt-dlp fields — yt-dlp writes "NA" for them, which then poisons the autotag
    // lookup (it keys on the filename). They mean "name it after the autotag
    // result", which happens in a rename step *after* the download, so the download
    // itself must use a real template (the title).
    let dl_template = match settings.filename_template.as_str() {
        AUTOTAG_FILENAME_TEMPLATE | AUTOTAG_FILENAME_TEMPLATE_REVERSED => "%(title)s",
        other => other,
    };
    let template = format!("{}/{}.%(ext)s", dir.display(), dl_template);
    // PO token: in auto mode, mint a session GVS token in the app's WebView (bound
    // to visitor_data, handed to the web clients); otherwise the manual token(s).
    let po_arg = po_token::download_extractor_args(&req.url, settings).await;
    let with_po = |mut a: Vec<String>| {
        if let Some(v) = &po_arg {
            a.push("--extractor-args".into());
            a.push(v.clone());
        }
        a
    };
    let primary = with_po(download_args(req, settings, &template));
    // A locked/unreadable browser cookie store (Firefox profile lock, Chrome's
    // app-bound decryption) fails before any bytes; keep a cookie-less variant to
    // retry with, mirroring the metadata path's `with_cookie_fallback`.
    let has_browser = settings
        .cookies_from_browser
        .as_deref()
        .is_some_and(|s| !s.is_empty());
    let fallback = has_browser.then(|| {
        let mut s = settings.clone();
        s.cookies_from_browser = None;
        with_po(download_args(req, &s, &template))
    });

    // Transient-retry + browser-cookie fallback, like run_ytdlp_json and the legacy
    // downloader. Transient failures (anti-bot 403, network blip) are retried with
    // the same cookies — `--continue` resumes from the `.part` even mid-stream. A
    // permanent-looking pre-byte failure additionally drops the fragile browser
    // cookie store once (a locked/undecryptable DB), then gives up.
    let mut use_fallback = false;
    let mut attempt = DlAttempt {
        ok: false,
        final_path: None,
        reason: "download failed".into(),
        started: false,
        cancelled: false,
    };
    for i in 0..3u32 {
        let args = if use_fallback {
            fallback.as_deref().unwrap()
        } else {
            &primary
        };
        attempt = run_one_download(args, tx, cancel).await;
        if attempt.cancelled {
            return; // caller went away — stay silent
        }
        if attempt.ok {
            break;
        }
        if !is_transient(&attempt.reason) {
            // A permanent-looking failure before any bytes may be the fragile
            // browser cookie store itself (locked DB, decryption error) — try once
            // without it before giving up. Only here, not on a transient blip: a
            // cookie-required video still needs its cookies on the retry, and a
            // resume must keep the cookies that got it this far (never swap after
            // bytes have flowed).
            if has_browser && !use_fallback && !attempt.started {
                use_fallback = true;
                continue;
            }
            break; // genuinely permanent (private/deleted/unsupported)
        }
        // Transient: retry with the same cookies. If bytes already landed,
        // --continue resumes from the `.part` instead of restarting.
        if i < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        }
    }

    let ok = attempt.ok;
    let mut final_path = attempt.final_path.clone();

    // Download done → signal the post-processing phase (trim / loudnorm / VR /
    // nfo) so the UI shows "processing" instead of a stalled 100% bar.
    if ok && final_path.is_some() {
        let _ = tx.send(DlEvent::Processing);
    }

    // Post-processing on the finished file, in order: read the sidecar info.json
    // once (for the .nfo + auto-VR detection) then remove it; loudness-normalize
    // audio; VR-tag video (which renames the file, so this updates final_path).
    if ok {
        if let Some(path) = final_path.clone() {
            // Trim: the full stream was fetched (the bundled ffmpeg can't fetch an
            // HTTPS byte range itself), so clip the finished local file now — for
            // every source, not just HLS.
            if req.trim_start.is_some() || req.trim_end.is_some() {
                let start = req.trim_start.unwrap_or(0.0);
                let end = req.trim_end;
                let pp = path.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    audio_normalize::ffmpeg_trim(&pp, start, end)
                })
                .await;
            }
            let info_json = std::path::Path::new(&path).with_extension("info.json");
            let info: Option<Value> = std::fs::read_to_string(&info_json)
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok());
            // Download-time .nfo (audio gets rewritten later from the tagged data).
            if settings.nfo_sidecars {
                if let Some(ref i) = info {
                    let k = if req.kind == "audio" {
                        "audio"
                    } else {
                        "video"
                    };
                    nfo::write(std::path::Path::new(&path), &nfo::from_info(i, k));
                }
            }
            let _ = std::fs::remove_file(&info_json); // written only for these steps

            if req.kind == "audio" && settings.normalize_audio {
                let fmt = req.audio_format.clone();
                // Mirror the download's bitrate resolution (per-item override, else
                // the configured default) so the re-encode doesn't jump to "best".
                let bitrate = req
                    .audio_bitrate
                    .clone()
                    .unwrap_or_else(|| settings.audio_bitrate.clone());
                let target = settings.normalize_lufs as f64;
                let pp = path.clone();
                let done = tokio::task::spawn_blocking(move || {
                    audio_normalize::normalize(&pp, &fmt, &bitrate, target)
                })
                .await
                .unwrap_or(false);
                if done {
                    log_line(&format!(
                        "normalized to {} LUFS: {path}",
                        settings.normalize_lufs
                    ));
                }
            } else if req.kind != "audio" {
                let layout_opt = if req.is_vr {
                    Some(
                        req.vr_layout
                            .clone()
                            .unwrap_or_else(|| vr::DEFAULT_LAYOUT.into()),
                    )
                } else if req.auto_vr {
                    info.as_ref().and_then(|i| {
                        let (is_vr, layout) = vr::detect_vr(i, true);
                        is_vr.then_some(layout)
                    })
                } else {
                    None
                };
                if let Some(layout) = layout_opt {
                    let pp = path.clone();
                    if let Ok(np) = tokio::task::spawn_blocking(move || {
                        vr::apply_vr(std::path::Path::new(&pp), &layout)
                    })
                    .await
                    {
                        final_path = Some(np.to_string_lossy().into_owned());
                        log_line(&format!(
                            "VR-tagged: {}",
                            final_path.as_deref().unwrap_or("")
                        ));
                    }
                }
            }
        }
    }

    // History `quality` column: resolution for video, format/bitrate for audio.
    let quality_label = if req.kind == "audio" {
        match req.audio_bitrate.as_deref() {
            Some(b) if b != "best" => format!("{} {b}kbps", req.audio_format),
            _ => req.audio_format.clone(),
        }
    } else {
        req.quality.clone().unwrap_or_else(|| "best".into())
    };

    if ok {
        match &final_path {
            Some(path) => {
                let total_bytes = std::fs::metadata(path).ok().map(|m| m.len() as i64);
                let p = std::path::Path::new(path);
                let filename = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
                let title = p
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&filename)
                    .to_string();
                record_download(
                    &title,
                    &req.url,
                    &req.kind,
                    "completed",
                    Some(&filename),
                    Some(path),
                    total_bytes,
                    Some(&quality_label),
                    None,
                );
                log_line(&format!("completed: {filename}"));
                let _ = tx.send(DlEvent::Completed {
                    filename,
                    filepath: path.clone(),
                    total_bytes,
                });
            }
            None => {
                let _ = tx.send(DlEvent::Error(
                    "download finished but no output file was reported".into(),
                ));
            }
        }
    } else {
        // The failure reason is yt-dlp's stderr, captured by run_one_download.
        let reason = if attempt.reason.is_empty() {
            "download failed".to_string()
        } else {
            attempt.reason.clone()
        };
        record_download(
            &req.url,
            &req.url,
            &req.kind,
            "error",
            None,
            None,
            None,
            Some(&quality_label),
            Some(&reason),
        );
        log_line(&format!("error: {} ({reason})", req.url));
        let _ = tx.send(DlEvent::Error(reason));
    }
}

// ---- settings + history ------------------------------------------------------

fn data_dir() -> std::path::PathBuf {
    if let Ok(d) = std::env::var("YOINK_DATA_DIR") {
        return std::path::PathBuf::from(d);
    }
    // HOME is the norm on Unix; Windows uses USERPROFILE (HOME is usually unset),
    // so fall back to it — otherwise settings/history/logs would land in a
    // working-directory-relative ".yoink" that moves with how the app is launched.
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    std::path::Path::new(&home).join(".yoink")
}

fn humanize_bytes(n: i64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// User settings (mirrors AppSettings in backend/app/models/media.py). Stored as
/// `<data_dir>/settings.json`; missing keys fall back to the defaults below.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct AppSettings {
    download_dir: String,
    default_kind: String,
    default_quality: String,
    default_container: String,
    default_audio_format: String,
    default_embed_subs: bool,
    default_embed_chapters: bool,
    nfo_sidecars: bool,
    music_folders: bool,
    prefer_soundcloud_lossless: bool,
    fetch_lyrics: bool,
    lyrics_lrc: bool,
    cookies_from_browser: Option<String>,
    cookies_file: Option<String>,
    proxy: Option<String>,
    po_token: Option<String>,
    po_token_mode: String,
    autotag_source: String,
    sponsorblock_enabled: bool,
    sponsorblock_action: String,
    filename_template: String,
    rate_limit: Option<String>,
    video_codec: String,
    audio_bitrate: String,
    normalize_audio: bool,
    normalize_lufs: i32,
    check_updates: bool,
    notify_on_complete: bool,
    minimize_to_tray: bool,
    launch_at_startup: bool,
    #[serde(default = "default_true")]
    rounded_corners: bool,
    #[serde(default = "default_true")]
    discord_rpc: bool,
}

fn default_true() -> bool {
    true
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            download_dir: download_dir().display().to_string(),
            default_kind: "video".into(),
            default_quality: "best".into(),
            default_container: "mp4".into(),
            default_audio_format: "mp3".into(),
            default_embed_subs: false,
            default_embed_chapters: false,
            nfo_sidecars: false,
            music_folders: false,
            prefer_soundcloud_lossless: false,
            fetch_lyrics: false,
            lyrics_lrc: false,
            cookies_from_browser: None,
            cookies_file: None,
            proxy: None,
            po_token: None,
            po_token_mode: "manual".into(),
            autotag_source: "auto".into(),
            sponsorblock_enabled: false,
            sponsorblock_action: "remove".into(),
            filename_template: "%(title)s".into(),
            rate_limit: None,
            video_codec: "any".into(),
            audio_bitrate: "best".into(),
            normalize_audio: false,
            normalize_lufs: -14,
            check_updates: true,
            notify_on_complete: true,
            minimize_to_tray: false,
            launch_at_startup: false,
            rounded_corners: true,
            discord_rpc: true,
        }
    }
}

fn settings_path() -> std::path::PathBuf {
    data_dir().join("settings.json")
}

fn load_settings() -> AppSettings {
    std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_settings(s: &AppSettings) -> Result<(), String> {
    let _ = std::fs::create_dir_all(data_dir());
    let json = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    // Write to a temp file then rename over the target, so a crash/power-loss
    // mid-write can't leave a truncated settings.json that resets every setting
    // (including download_dir) to defaults on next launch.
    let path = settings_path();
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

async fn get_settings() -> Json<AppSettings> {
    Json(load_settings())
}

async fn put_settings(
    Json(s): Json<AppSettings>,
) -> Result<Json<AppSettings>, (StatusCode, String)> {
    // The template becomes the yt-dlp `-o` name; yt-dlp doesn't strip `..`/absolute
    // paths, so a crafted template could write outside the download dir. Keep it a
    // relative name with no parent-dir escape (yt-dlp already sanitizes the field
    // *values* it expands, so this only has to constrain the template's structure).
    let tmpl = s.filename_template.trim();
    if std::path::Path::new(tmpl).is_absolute() || tmpl.split(['/', '\\']).any(|seg| seg == "..") {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            "filename template must be a relative name without `..`".to_string(),
        ));
    }
    save_settings(&s).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    // The PO-token source may have changed — drop any cached session token.
    po_token::clear_cache();
    Ok(Json(s))
}

#[derive(Serialize)]
struct HistoryEntry {
    id: i64,
    title: String,
    url: String,
    kind: String,
    status: String,
    filename: Option<String>,
    filepath: Option<String>,
    filesize: Option<i64>,
    quality: Option<String>,
    error_message: Option<String>,
    created_at: String,
    mtime: Option<f64>,
}

#[derive(Serialize)]
struct HistoryStats {
    total_downloads: i64,
    total_bytes: i64,
    transferred: String,
}

fn history_db() -> std::path::PathBuf {
    data_dir().join("history.db")
}

const HISTORY_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS downloads (\
    id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, url TEXT NOT NULL, \
    kind TEXT NOT NULL, status TEXT NOT NULL, filename TEXT, filepath TEXT, \
    filesize INTEGER, quality TEXT, error_message TEXT, created_at TEXT NOT NULL);";

fn file_mtime(path: &Option<String>) -> Option<f64> {
    let p = path.as_ref()?;
    std::fs::metadata(p)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs_f64())
}

async fn get_history() -> Json<Vec<HistoryEntry>> {
    let conn = match rusqlite::Connection::open(history_db()) {
        Ok(c) => c,
        Err(_) => return Json(vec![]),
    };
    let mut stmt = match conn.prepare(
        "SELECT id,title,url,kind,status,filename,filepath,filesize,quality,error_message,created_at \
         FROM downloads ORDER BY id DESC LIMIT 50",
    ) {
        Ok(s) => s,
        Err(_) => return Json(vec![]),
    };
    let rows = stmt.query_map([], |r| {
        let filepath: Option<String> = r.get(6)?;
        Ok(HistoryEntry {
            id: r.get(0)?,
            title: r.get(1)?,
            url: r.get(2)?,
            kind: r.get(3)?,
            status: r.get(4)?,
            filename: r.get(5)?,
            mtime: file_mtime(&filepath),
            filepath,
            filesize: r.get(7)?,
            quality: r.get(8)?,
            error_message: r.get(9)?,
            created_at: r.get(10)?,
        })
    });
    Json(
        rows.map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default(),
    )
}

/// Clear the download history (the records only — files on disk are untouched).
async fn clear_history() -> StatusCode {
    if let Ok(conn) = rusqlite::Connection::open(history_db()) {
        let _ = conn.execute("DELETE FROM downloads", []);
    }
    StatusCode::NO_CONTENT
}

async fn get_history_stats() -> Json<HistoryStats> {
    let (count, total) = rusqlite::Connection::open(history_db())
        .ok()
        .and_then(|c| {
            c.query_row(
                "SELECT COUNT(*), COALESCE(SUM(filesize),0) FROM downloads WHERE status='completed'",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .ok()
        })
        .unwrap_or((0, 0));
    Json(HistoryStats {
        total_downloads: count,
        total_bytes: total,
        transferred: humanize_bytes(total),
    })
}

/// Persist one finished download (completed or error) to the history DB.
#[allow(clippy::too_many_arguments)]
fn record_download(
    title: &str,
    url: &str,
    kind: &str,
    status: &str,
    filename: Option<&str>,
    filepath: Option<&str>,
    filesize: Option<i64>,
    quality: Option<&str>,
    error: Option<&str>,
) {
    let _ = std::fs::create_dir_all(data_dir());
    if let Ok(conn) = rusqlite::Connection::open(history_db()) {
        let _ = conn.execute_batch(HISTORY_SCHEMA);
        let created = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let _ = conn.execute(
            "INSERT INTO downloads \
             (title,url,kind,status,filename,filepath,filesize,quality,error_message,created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            rusqlite::params![
                title, url, kind, status, filename, filepath, filesize, quality, error, created
            ],
        );
    }
}

/// After auto-tagging: relabel the latest history row for this file to the tagged
/// "Artist - Title" (mirrors history_store.update_title).
fn update_history_title(filepath: &str, title: &str) {
    if let Ok(conn) = rusqlite::Connection::open(history_db()) {
        let _ = conn.execute(
            "UPDATE downloads SET title = ?1 \
             WHERE id = (SELECT MAX(id) FROM downloads WHERE filepath = ?2)",
            rusqlite::params![title, filepath],
        );
    }
}

/// After auto-tagging renamed/relocated the file: update title + location of the
/// latest history row for the old path (mirrors history_store.update_after_tag).
fn update_history_after_tag(old_filepath: &str, new_filepath: &str, filename: &str, title: &str) {
    if let Ok(conn) = rusqlite::Connection::open(history_db()) {
        let _ = conn.execute(
            "UPDATE downloads SET title = ?1, filepath = ?2, filename = ?3 \
             WHERE id = (SELECT MAX(id) FROM downloads WHERE filepath = ?4)",
            rusqlite::params![title, new_filepath, filename, old_filepath],
        );
    }
}

// ---- logs (Registro tab) -----------------------------------------------------

fn log_file() -> std::path::PathBuf {
    data_dir().join("logs").join("yoink.log")
}

/// Append one timestamped line to the app log (best-effort).
fn log_line(msg: &str) {
    const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
    let path = log_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Rotate once past the cap (keeping one previous generation) so the log can't
    // grow without bound — and so get_logs' read-into-memory stays small.
    if std::fs::metadata(&path)
        .map(|m| m.len() > MAX_LOG_BYTES)
        .unwrap_or(false)
    {
        let _ = std::fs::rename(&path, path.with_extension("log.1"));
    }
    let line = format!("{} {msg}\n", chrono::Utc::now().format("%Y-%m-%d %H:%M:%S"));
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Clear the log file (truncate to empty).
async fn clear_logs() -> StatusCode {
    let _ = std::fs::write(log_file(), "");
    StatusCode::NO_CONTENT
}

async fn get_logs() -> Json<Value> {
    let path = log_file();
    let content = std::fs::read_to_string(&path).unwrap_or_default();
    let all: Vec<&str> = content.lines().collect();
    const CAP: usize = 1000;
    let truncated = all.len() > CAP;
    let tail = if truncated {
        &all[all.len() - CAP..]
    } else {
        &all[..]
    };
    Json(serde_json::json!({
        "path": path.display().to_string(),
        "content": tail.join("\n"),
        "lines": tail.len(),
        "truncated": truncated,
    }))
}

// ---- misc endpoints ----------------------------------------------------------

async fn ytdlp_version() -> Json<VersionInfo> {
    let mut ver_cmd = tokio::process::Command::new(ytdlp_bin());
    hide_console_tokio(&mut ver_cmd);
    ver_cmd.stdin(std::process::Stdio::null());
    let current = ver_cmd
        .arg("--version")
        .output()
        .await
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into());
    Json(VersionInfo {
        current,
        latest: None,
        update_available: false,
        release_url: None,
        error: None,
    })
}

#[derive(Deserialize)]
struct OpenRequest {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    open_file: bool,
}

/// Reveal a file/folder in the OS file manager — constrained to the download
/// directory so it can't browse arbitrary paths (as in routers/history.py).
async fn open_path(Json(req): Json<OpenRequest>) -> Result<Json<Value>, (StatusCode, String)> {
    let settings = load_settings();
    let dl = std::path::PathBuf::from(&settings.download_dir);
    let _ = std::fs::create_dir_all(&dl);
    let dl = dl.canonicalize().unwrap_or(dl);

    let target = match &req.path {
        Some(p) => {
            let t = std::path::PathBuf::from(p);
            // Reject `..` before canonicalize (which only resolves it for paths
            // that exist) so a non-existent `dl/../../etc` can't slip the
            // starts_with check — mirrors path_in_download_dir.
            if t.components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err((
                    StatusCode::FORBIDDEN,
                    "path is outside the download directory".into(),
                ));
            }
            let t = t.canonicalize().unwrap_or(t);
            if t != dl && !t.starts_with(&dl) {
                return Err((
                    StatusCode::FORBIDDEN,
                    "path is outside the download directory".into(),
                ));
            }
            t
        }
        None => dl.clone(),
    };
    let to_open = if req.open_file {
        target
    } else if target.is_file() {
        target
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or(target)
    } else {
        target
    };
    // Per-OS file-manager opener (the app ships on Linux and Windows; xdg-open
    // doesn't exist on Windows/macOS, where "open folder"/"reveal" silently no-op'd).
    let opener = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener).arg(&to_open).spawn();
    Ok(Json(serde_json::json!({ "status": "ok" })))
}

// ---- music match -------------------------------------------------------------

#[derive(Deserialize)]
struct MusicTrack {
    #[serde(default)]
    title: String,
    #[serde(default)]
    artists: String,
    #[serde(default)]
    duration_ms: Option<i64>,
    #[serde(default)]
    isrc: Option<String>,
}

/// Run a yt-dlp flat search/extract (with transient-retry + cookie fallback) and
/// return its `entries` array.
async fn ytdlp_entries(query: &str, settings: &AppSettings) -> Vec<Value> {
    run_ytdlp_json(&["-J", "--flat-playlist", "--no-warnings", query], settings)
        .await
        .ok()
        .and_then(|out| serde_json::from_slice::<Value>(&out).ok())
        .and_then(|j| j.get("entries").and_then(Value::as_array).cloned())
        .unwrap_or_default()
}

fn cand_url(cand: &Value) -> Option<String> {
    cand.get("url")
        .or_else(|| cand.get("webpage_url"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Exact YouTube Music recording by ISRC (take result #1, duration-gated). ISRCs
/// are plain [A-Z0-9], so no URL-encoding is needed. Mirrors _ytmusic_isrc_match.
async fn ytmusic_isrc_match(
    isrc: &str,
    duration_ms: Option<i64>,
    settings: &AppSettings,
) -> Option<String> {
    let search = format!("https://music.youtube.com/search?q={isrc}#songs");
    let out = run_ytdlp_json(
        &[
            "-J",
            "--flat-playlist",
            "--playlist-items",
            "1",
            "--no-warnings",
            &search,
        ],
        settings,
    )
    .await
    .ok()?;
    let j: Value = serde_json::from_slice(&out).ok()?;
    let vid = j
        .get("entries")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|e| e.get("id"))
        .and_then(Value::as_str)?
        .to_string();
    if let Some(target) = duration_ms {
        let watch = format!("https://music.youtube.com/watch?v={vid}");
        if let Ok(out2) = run_ytdlp_json(
            &["-J", "--no-warnings", "--skip-download", &watch],
            settings,
        )
        .await
        {
            if let Ok(full) = serde_json::from_slice::<Value>(&out2) {
                if let Some(d) = full.get("duration").and_then(Value::as_f64) {
                    if ((d as i64) * 1000 - target).abs() > 3000 {
                        return None;
                    }
                }
            }
        }
    }
    Some(format!("https://music.youtube.com/watch?v={vid}"))
}

/// True if any audio format is lossless (FLAC/ALAC/WAV/AIFF).
fn formats_lossless(formats: Option<&Value>) -> bool {
    let Some(arr) = formats.and_then(Value::as_array) else {
        return false;
    };
    arr.iter().any(|f| {
        let acodec = f
            .get("acodec")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let ext = f
            .get("ext")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        matches!(acodec.as_str(), "flac" | "alac")
            || matches!(ext.as_str(), "wav" | "flac" | "aiff")
    })
}

/// A lossless SoundCloud source for the track, if one exists and matches.
async fn soundcloud_lossless_match(
    title: &str,
    artists: &str,
    duration_ms: Option<i64>,
    settings: &AppSettings,
) -> Option<String> {
    let query = format!("{artists} {title}");
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    let candidates = ytdlp_entries(&format!("scsearch5:{query}"), settings).await;
    let (best, _) = matching::best_match(title, artists, duration_ms, &candidates)?;
    let url = cand_url(best)?;
    let out = run_ytdlp_json(&["-J", "--no-warnings", "--skip-download", &url], settings)
        .await
        .ok()?;
    let full: Value = serde_json::from_slice(&out).ok()?;
    formats_lossless(full.get("formats")).then_some(url)
}

/// Best source URL for an imported track: a lossless SoundCloud source (opt-in),
/// then the exact YouTube Music recording by ISRC, then a ranked YouTube text
/// search (tight top-5, widening to top-10). Mirrors find_youtube_match.
/// Best source URL for an imported track: a lossless SoundCloud source (opt-in),
/// then the exact YouTube Music recording by ISRC, then a ranked YouTube text
/// search (tight top-5, widening to top-10). Shared by the handler and the CLI.
async fn find_youtube_match(
    title: &str,
    artists: &str,
    duration_ms: Option<i64>,
    isrc: Option<&str>,
    settings: &AppSettings,
) -> Option<String> {
    if settings.prefer_soundcloud_lossless {
        if let Some(url) = soundcloud_lossless_match(title, artists, duration_ms, settings).await {
            return Some(url);
        }
    }
    if let Some(i) = isrc {
        if let Some(url) = ytmusic_isrc_match(i, duration_ms, settings).await {
            return Some(url);
        }
    }
    for count in [5, 10] {
        let candidates =
            ytdlp_entries(&format!("ytsearch{count}:{title} {artists}"), settings).await;
        if let Some((cand, _)) = matching::best_match(title, artists, duration_ms, &candidates) {
            if let Some(url) = cand_url(cand) {
                return Some(url);
            }
        }
    }
    None
}

async fn music_match(Json(track): Json<MusicTrack>) -> Result<Json<Value>, (StatusCode, String)> {
    let settings = load_settings();
    // Resolve the ISRC once (the track's own, else via Deezer) — for the match and
    // for tagging downstream.
    let isrc = match track.isrc.as_deref() {
        Some(i) if !i.is_empty() => Some(i.to_string()),
        _ => music::deezer_isrc(&track.title, &track.artists, track.duration_ms).await,
    };
    let url = find_youtube_match(
        &track.title,
        &track.artists,
        track.duration_ms,
        isrc.as_deref(),
        &settings,
    )
    .await;
    Ok(Json(
        serde_json::json!({ "youtube_url": url, "isrc": isrc }),
    ))
}

async fn music_cover(Json(track): Json<MusicTrack>) -> Json<Value> {
    let (cover_url, duration_ms) = music::track_meta(&track.title, &track.artists).await;
    Json(serde_json::json!({ "cover_url": cover_url, "duration_ms": duration_ms }))
}

#[derive(Deserialize)]
struct ResolveRequest {
    url: String,
}

/// Resolve a music-service URL into a tracklist (keyless). Deezer is ported;
/// Spotify/Apple/Tidal/Amazon are later slices.
/// Resolve a music-service URL into a tracklist (shared by the handler + CLI).
async fn resolve_music(url: &str) -> Result<music::MusicImportInfo, String> {
    match music::detect_source(url) {
        Some("deezer") => music::resolve_deezer(url).await,
        Some("spotify") => music::resolve_spotify(url).await,
        Some("apple") => music::resolve_apple(url).await,
        Some("tidal") => music::resolve_tidal(url).await,
        Some("amazon") => music::resolve_amazon(url).await,
        Some(other) => Err(format!("{other} import is not supported")),
        None => Err("Not a recognised music-service URL.".into()),
    }
}

async fn music_resolve(
    Json(req): Json<ResolveRequest>,
) -> Result<Json<music::MusicImportInfo>, (StatusCode, String)> {
    resolve_music(&req.url)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, e))
}

// ---- release notes ("what's new" popup) --------------------------------------

const REPO: &str = "ayozetr/yoink-app";

fn parse_ver(v: &str) -> Option<(u32, u32, u32)> {
    let mut it = v.trim_start_matches('v').split('.');
    Some((
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    ))
}

/// The notes before the hidden `<!-- /whatsnew -->` marker (or the Downloads
/// table), matching routers/settings.py + updates._trim_notes.
fn trim_notes(body: &str) -> String {
    if let Some(idx) = body.find("<!-- /whatsnew -->") {
        return body[..idx].trim().to_string();
    }
    if let Some(idx) = body.find("\n## Downloads") {
        return body[..idx].trim().to_string();
    }
    body.trim().to_string()
}

#[derive(Deserialize)]
struct RnParams {
    #[serde(default)]
    since: Option<String>,
}

async fn release_notes(axum::extract::Query(p): axum::extract::Query<RnParams>) -> Json<Value> {
    let current = parse_ver(APP_VERSION);
    let since = p.since.as_deref().and_then(parse_ver);
    let client = reqwest::Client::builder()
        .user_agent("Yoink")
        .build()
        .unwrap_or_default();
    let releases: Vec<Value> = async {
        let resp = client
            .get(format!(
                "https://api.github.com/repos/{REPO}/releases?per_page=30"
            ))
            .send()
            .await
            .ok()?;
        resp.json::<Value>().await.ok()?.as_array().cloned()
    }
    .await
    .unwrap_or_default();

    let mut entries = Vec::new();
    for rel in &releases {
        let is_pre = rel
            .get("prerelease")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || rel.get("draft").and_then(Value::as_bool).unwrap_or(false);
        if is_pre {
            continue;
        }
        let tag = rel.get("tag_name").and_then(Value::as_str).unwrap_or("");
        let Some(ver) = parse_ver(tag) else { continue };
        let include = match (since, current) {
            (Some(sv), Some(cv)) => ver > sv && ver <= cv,
            (None, Some(cv)) => ver == cv,
            _ => false,
        };
        if !include {
            continue;
        }
        let body = rel.get("body").and_then(Value::as_str).unwrap_or("");
        entries.push(serde_json::json!({ "version": tag, "notes": trim_notes(body) }));
    }
    Json(serde_json::json!({ "entries": entries }))
}

// ---- autotag -----------------------------------------------------------------

#[derive(Deserialize)]
struct ApplyRequest {
    path: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    album: Option<String>,
    #[serde(default)]
    year: Option<String>,
    #[serde(default)]
    genre: Option<String>,
    #[serde(default)]
    track_number: Option<u32>,
    #[serde(default)]
    isrc: Option<String>,
    #[serde(default)]
    cover_url: Option<String>,
}

/// Write the chosen tags + cover into a downloaded audio file (constrained to the
/// download directory), then rewrite the .nfo sidecar and rename/relocate per the
/// music-folders setting. Lyrics are embedded by the separate `/lyrics` route.
async fn autotag_apply(Json(req): Json<ApplyRequest>) -> Result<Json<Value>, (StatusCode, String)> {
    let settings = load_settings();
    let dl = std::path::PathBuf::from(&settings.download_dir);
    let dl = dl.canonicalize().unwrap_or(dl);
    let p = std::path::PathBuf::from(&req.path);
    let pc = p.canonicalize().unwrap_or(p);
    if pc != dl && !pc.starts_with(&dl) {
        return Err((
            StatusCode::FORBIDDEN,
            "path is outside the download directory".into(),
        ));
    }
    let cover = match req.cover_url.as_deref() {
        // SSRF guard: a caller (the API is unauthenticated on 127.0.0.1) could pass
        // an internal cover_url whose bytes then get embedded and read back via
        // /api/media/cover. Only fetch http(s) covers from a public host — same
        // guard the thumbnail proxy uses. (A public host that *redirects* inward is
        // a lower-risk residual, like the proxy's; tracked in the audit notes.)
        Some(u) if !u.is_empty() => match reqwest::Url::parse(u) {
            Ok(url)
                if matches!(url.scheme(), "http" | "https")
                    && !crate::po_token::host_is_blocked(url.host_str()).await =>
            {
                autotag::fetch_cover(u).await
            }
            _ => None,
        },
        _ => None,
    };
    // Capture the tagged fields before they move into ApplyFields (needed for the
    // .nfo + rename/relocate below).
    let path_s = req.path.clone();
    let title_s = req.title.clone().unwrap_or_default().trim().to_string();
    let artist_s = req.artist.clone().unwrap_or_default().trim().to_string();
    let album_s = req.album.clone().unwrap_or_default().trim().to_string();
    let year_s = req.year.clone().unwrap_or_default().trim().to_string();
    let genre_s = req.genre.clone().unwrap_or_default().trim().to_string();
    let cover_url_s = req.cover_url.clone().unwrap_or_default();

    let fields = autotag::ApplyFields {
        path: req.path,
        title: req.title,
        artist: req.artist,
        album: req.album,
        year: req.year,
        genre: req.genre,
        track_number: req.track_number,
        isrc: req.isrc,
        cover,
    };
    let embedded = tokio::task::spawn_blocking(move || autotag::write_tags(&fields))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, e))?;

    // Rewrite the per-file .nfo (if enabled) with the *tagged* metadata.
    if settings.nfo_sidecars {
        let body = nfo::build(&nfo::NfoFields {
            kind: "audio",
            title: &title_s,
            artist: &artist_s,
            album: &album_s,
            genre: &genre_s,
            year: &year_s,
            thumb: &cover_url_s,
            ..Default::default()
        });
        nfo::write(std::path::Path::new(&path_s), &body);
    }

    // Reflect "Artist - Title" in history, and rename/relocate the file per the
    // active filename template + the music-folders setting (mirrors the router).
    let have_both = !artist_s.is_empty() && !title_s.is_empty();
    let new_title = if have_both {
        format!("{artist_s} - {title_s}")
    } else {
        title_s.clone()
    };
    let renamed: Option<String> = if have_both {
        if settings.filename_template == AUTOTAG_FILENAME_TEMPLATE {
            Some(format!("{artist_s} - {title_s}"))
        } else if settings.filename_template == AUTOTAG_FILENAME_TEMPLATE_REVERSED {
            Some(format!("{title_s} - {artist_s}"))
        } else {
            None
        }
    } else {
        None
    };
    if !new_title.is_empty() {
        let download_root = std::env::var("YOINK_DOWNLOAD_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from(&settings.download_dir));
        if settings.music_folders && have_both {
            let stem = renamed.clone().unwrap_or_else(|| new_title.clone());
            let (old, a, al, y, cu, ns) = (
                path_s.clone(),
                artist_s.clone(),
                album_s.clone(),
                year_s.clone(),
                cover_url_s.clone(),
                stem.clone(),
            );
            let nfo_on = settings.nfo_sidecars;
            let new_path = tokio::task::spawn_blocking(move || {
                library::organize_music_library(
                    std::path::Path::new(&old),
                    &a,
                    &al,
                    &y,
                    &ns,
                    (!cu.is_empty()).then_some(cu.as_str()),
                    &download_root,
                    nfo_on,
                )
            })
            .await
            .unwrap_or_else(|_| std::path::PathBuf::from(&path_s));
            let filename = new_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            update_history_after_tag(&path_s, &new_path.to_string_lossy(), &filename, &stem);
        } else if let Some(r) = renamed.clone() {
            let (old, rr) = (path_s.clone(), r.clone());
            let new_path = tokio::task::spawn_blocking(move || {
                library::rename_to_tagged(std::path::Path::new(&old), &rr)
            })
            .await
            .unwrap_or_else(|_| std::path::PathBuf::from(&path_s));
            let filename = new_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            update_history_after_tag(&path_s, &new_path.to_string_lossy(), &filename, &r);
        } else {
            update_history_title(&path_s, &new_title);
        }
    }
    Ok(Json(
        serde_json::json!({ "ok": true, "embedded_cover": embedded }),
    ))
}

#[derive(Deserialize)]
struct IdentifyRequest {
    path: String,
}

/// Catalogue matches for a downloaded file, keyed on its filename (mirrors
/// autotag_service.identify). Only the basename is read, not the file.
async fn autotag_identify(Json(req): Json<IdentifyRequest>) -> Json<Value> {
    let name = std::path::Path::new(&req.path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let (artist, title) = autotag::guess_from_filename(name);
    let source = load_settings().autotag_source;
    let mut results = if title.is_empty() {
        vec![]
    } else {
        autotag::search_catalogue(&source, &artist, &title).await
    };
    // Some channels title "Song - Artist"; retry swapped if nothing matched.
    if results.is_empty() && !artist.is_empty() && !title.is_empty() {
        results = autotag::search_catalogue(&source, &title, &artist).await;
    }
    // Include the file's current tags so the UI can pre-fill the panel (e.g. when
    // re-tagging from history, or when the catalogue has no match).
    let current = autotag::read_current_tags(&req.path);
    Json(serde_json::json!({ "results": results, "current": current }))
}

#[derive(Deserialize)]
struct AutotagSearchRequest {
    #[serde(default)]
    artist: String,
    title: String,
}

async fn autotag_search(Json(req): Json<AutotagSearchRequest>) -> Json<Value> {
    let source = load_settings().autotag_source;
    let results = autotag::search_catalogue(&source, &req.artist, &req.title).await;
    Json(serde_json::json!({ "results": results }))
}

#[derive(Deserialize)]
struct LyricsRequest {
    title: String,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    album: Option<String>,
    #[serde(default)]
    path: Option<String>,
}

async fn autotag_lyrics(Json(req): Json<LyricsRequest>) -> Json<Value> {
    let duration = req.path.as_deref().and_then(autotag::probe_duration);
    let r = autotag::fetch_lyrics(&req.title, &req.artist, req.album.as_deref(), duration).await;
    // Embed the plain lyrics into the file when we have both a found (non-
    // instrumental) result and a path inside the download directory.
    let mut embedded = false;
    let mut lrc_written = false;
    if r.found && !r.instrumental {
        if let Some(path) = req.path.as_deref().filter(|p| path_in_download_dir(p)) {
            if let Some(plain) = r.plain.as_deref().filter(|s| !s.is_empty()) {
                let (p, text) = (path.to_string(), plain.to_string());
                embedded = tokio::task::spawn_blocking(move || autotag::embed_lyrics(&p, &text))
                    .await
                    .map(|res| res.is_ok())
                    .unwrap_or(false);
            }
            // Also drop a synced ".lrc" sidecar when the setting is on (mirrors
            // the legacy `lyrics_lrc`).
            if load_settings().lyrics_lrc {
                if let Some(synced) = r.synced.as_deref().filter(|s| !s.is_empty()) {
                    lrc_written = autotag::write_lrc(path, synced).is_ok();
                }
            }
        }
    }
    Json(serde_json::json!({
        "found": r.found,
        "instrumental": r.instrumental,
        "has_synced": r.has_synced,
        "plain": r.plain,
        "embedded": embedded,
        "lrc_written": lrc_written,
    }))
}

/// Clear yt-dlp's on-disk cache (`yt-dlp --rm-cache-dir`). Recovers from a flagged
/// YouTube `visitor_data` (videos with no audio, or a "confirm you're not a bot"
/// wall) when a PO token and cookies don't help. Mirrors the legacy endpoint.
async fn clear_ytdlp_cache() -> Json<Value> {
    let ok = tokio::task::spawn_blocking(|| {
        let mut cmd = std::process::Command::new(ytdlp_bin());
        hide_console_std(&mut cmd);
        cmd.arg("--rm-cache-dir")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        cmd.status().map(|s| s.success()).unwrap_or(false)
    })
    .await
    .unwrap_or(false);
    Json(serde_json::json!({ "ok": ok }))
}

#[derive(Deserialize)]
struct CoverQuery {
    path: String,
}

/// The cover art embedded in a downloaded audio file (bytes + its MIME type),
/// constrained to the download directory. 404 when the file has no cover. Lets
/// the UI show a file's current cover, e.g. when re-tagging from history.
async fn media_cover(Query(q): Query<CoverQuery>) -> Response {
    if !path_in_download_dir(&q.path) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match autotag::read_cover(&q.path) {
        Some((data, mime)) => ([(header::CONTENT_TYPE, mime)], data).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Whether `path` canonicalizes to a file inside the configured download
/// directory — the same guard the apply route uses before writing to a file.
fn path_in_download_dir(path: &str) -> bool {
    let dl = std::path::PathBuf::from(&load_settings().download_dir);
    let dl = dl.canonicalize().unwrap_or(dl);
    let p = std::path::PathBuf::from(path);
    // Reject any `..` outright: for a non-existent path canonicalize fails and the
    // raw-path fallback would let `/<dl>/../../etc/passwd` pass the prefix check.
    if p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let p = p.canonicalize().unwrap_or(p);
    p == dl || p.starts_with(&dl)
}

#[derive(Deserialize)]
struct ThumbQuery {
    url: String,
}

/// Proxy a remote thumbnail/cover image through the backend. egui's native image
/// loader fails to fetch some https images on certain systems (TLS stack), so the
/// app routes them here: the backend fetches over its working TLS and streams the
/// bytes back over local http. Restricted to http(s) image responses so it can't
/// be abused as a generic proxy.
async fn thumb_proxy(Query(q): Query<ThumbQuery>) -> Response {
    const MAX_BYTES: usize = 25 * 1024 * 1024; // a cover/thumbnail is never this big
    const MAX_HOPS: usize = 5;

    // Redirects are followed manually (Policy::none()) so the SSRF guard runs on
    // every hop: reqwest's default policy would follow a redirect from a public
    // host to an internal target (169.254.169.254, 127.0.0.1, a LAN IP) without
    // re-checking. Also bound the request so a slow/hung upstream can't pin the task.
    let client = match reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
    };

    let mut current = q.url.clone();
    let mut resp = None;
    for _ in 0..MAX_HOPS {
        let Ok(url) = reqwest::Url::parse(&current) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        if !matches!(url.scheme(), "http" | "https") {
            return StatusCode::BAD_REQUEST.into_response();
        }
        if crate::po_token::host_is_blocked(url.host_str()).await {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let r = match client
            .get(url.clone())
            .header(header::USER_AGENT, "Mozilla/5.0")
            .send()
            .await
        {
            Ok(r) => r,
            Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
        };
        if r.status().is_redirection() {
            let Some(loc) = r
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
            else {
                return StatusCode::BAD_GATEWAY.into_response();
            };
            // Resolve a relative redirect against the current URL, then re-validate.
            current = match url.join(loc) {
                Ok(u) => u.to_string(),
                Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
            };
            continue;
        }
        resp = Some(r);
        break;
    }
    let Some(mut r) = resp else {
        return StatusCode::BAD_GATEWAY.into_response(); // too many redirects
    };
    if !r.status().is_success() {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let ct = r
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let ct = if ct.starts_with("image/") {
        ct
    } else if ct.is_empty() {
        "image/jpeg".to_string()
    } else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    // Stream with a hard size cap so an endless/huge upstream body can't exhaust
    // memory (a chunked response can lie about Content-Length).
    let mut body = Vec::new();
    loop {
        match r.chunk().await {
            Ok(Some(chunk)) => {
                if body.len() + chunk.len() > MAX_BYTES {
                    return StatusCode::PAYLOAD_TOO_LARGE.into_response();
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
        }
    }
    ([(header::CONTENT_TYPE, ct)], body).into_response()
}

// ---- server ------------------------------------------------------------------

#[tokio::main]
async fn main() {
    // Launched with arguments → run the CLI; with none → serve the API (how the
    // desktop app spawns it).
    let argv: Vec<String> = std::env::args().collect();
    if argv.len() > 1 {
        std::process::exit(cli::run(argv).await);
    }

    let port: u16 = std::env::var("YOINK_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8756);

    // The Tauri webview origins (and the Vite dev server in debug) — shared with
    // the WebSocket Origin check via allowed_origins().
    let origins: Vec<HeaderValue> = allowed_origins()
        .iter()
        .filter_map(|o| o.parse().ok())
        .collect();
    let cors = CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([Method::GET, Method::POST, Method::PUT])
        .allow_headers([axum::http::header::CONTENT_TYPE]);

    let app = Router::new()
        .route("/api/version", get(version))
        .route("/api/info", post(info))
        .route("/api/search", get(search))
        .route("/api/ws/download", get(ws_download))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/history", get(get_history).delete(clear_history))
        .route("/api/history/stats", get(get_history_stats))
        .route("/api/ytdlp-version", get(ytdlp_version))
        .route("/api/release-notes", get(release_notes))
        .route("/api/logs", get(get_logs).delete(clear_logs))
        .route("/api/open", post(open_path))
        .route("/api/ytdlp-cache", delete(clear_ytdlp_cache))
        .route("/api/media/cover", get(media_cover))
        .route("/api/thumb", get(thumb_proxy))
        .route("/api/music/match", post(music_match))
        .route("/api/music/resolve", post(music_resolve))
        .route("/api/music/cover", post(music_cover))
        .route("/api/autotag/apply", post(autotag_apply))
        .route("/api/autotag/identify", post(autotag_identify))
        .route("/api/autotag/search", post(autotag_search))
        .route("/api/autotag/lyrics", post(autotag_lyrics))
        .route("/api/po-token/host", get(po_token::host_page))
        .route("/api/po-token/pending", get(po_token::pending))
        .route("/api/po-token/result", post(po_token::result))
        .route("/api/po-token/proxy", post(po_token::proxy))
        .layer(cors);

    // Shut down when the parent (the desktop app) closes our stdin — mirrors the
    // Python backend's watchdog. Only when the shell asks (it hands us an open
    // pipe); a dev/standalone run inherits an already-EOF stdin and must NOT
    // exit, so the watchdog is gated on the env var the shell sets.
    if std::env::var_os("YOINK_STDIN_WATCHDOG").is_some() {
        tokio::spawn(async {
            let mut stdin = tokio::io::stdin();
            let mut buf = [0u8; 256];
            loop {
                match stdin.read(&mut buf).await {
                    Ok(0) | Err(_) => std::process::exit(0),
                    Ok(_) => {}
                }
            }
        });
    }

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    println!("yoink-core {APP_VERSION} listening on http://{addr}");
    log_line(&format!("yoink-core {APP_VERSION} started on port {port}"));
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            // The port is taken (likely another yoink-core already serving it, or
            // a lingering socket) — exit cleanly instead of panicking with a
            // backtrace; the desktop app reuses whatever is on the port.
            log_line(&format!("could not bind {addr}: {e} — exiting"));
            eprintln!("yoink-core: could not bind {addr}: {e}");
            return;
        }
    };
    if let Err(e) = axum::serve(listener, app).await {
        log_line(&format!("server error: {e}"));
    }
}

#[cfg(test)]
mod map_video_tests {
    use super::map_video;
    use serde_json::json;

    #[test]
    fn live_chat_and_empty_languages_are_not_subtitles() {
        let v = map_video(&json!({
            "subtitles": {"live_chat": [{"ext": "json"}], "de": []},
            "automatic_captions": {"live_chat": [{"ext": "json"}]},
        }));
        assert!(v.subtitle_langs.is_empty());
        assert!(v.auto_caption_langs.is_empty());
    }

    #[test]
    fn languages_with_files_are_subtitles() {
        let v = map_video(&json!({
            "subtitles": {"en": [{"ext": "vtt"}], "live_chat": [{"ext": "json"}]},
            "automatic_captions": {"en": [{"ext": "vtt"}], "fr": [{"ext": "vtt"}]},
        }));
        assert_eq!(v.subtitle_langs, vec!["en".to_string()]);
        assert_eq!(v.auto_caption_langs, vec!["fr".to_string()]);
    }

    #[test]
    fn chapters_need_at_least_two() {
        let one = map_video(&json!({"chapters": [{"start_time": 0, "title": "All"}]}));
        assert!(!one.has_chapters);
        let two = map_video(&json!({"chapters": [
            {"start_time": 0, "title": "Intro"},
            {"start_time": 5, "title": "Rest"},
        ]}));
        assert!(two.has_chapters);
    }
}

#[cfg(test)]
mod download_args_tests {
    use super::{download_args, AppSettings, DownloadRequest};
    use serde_json::json;

    fn req(v: serde_json::Value) -> DownloadRequest {
        serde_json::from_value(v).expect("valid DownloadRequest")
    }
    fn has_pair(a: &[String], k: &str, v: &str) -> bool {
        a.windows(2).any(|w| w[0] == k && w[1] == v)
    }

    #[test]
    fn audio_sets_extract_format_and_bitrate() {
        let s = AppSettings::default();
        let r = req(
            json!({"url":"https://x/v","kind":"audio","audio_format":"mp3","audio_bitrate":"192"}),
        );
        let a = download_args(&r, &s, "out.%(ext)s");
        assert!(a.iter().any(|x| x == "-x"));
        assert!(has_pair(&a, "--audio-format", "mp3"));
        assert!(has_pair(&a, "--audio-quality", "192K"));
    }

    #[test]
    fn audio_best_bitrate_maps_to_zero() {
        let s = AppSettings::default();
        let r = req(
            json!({"url":"https://x/v","kind":"audio","audio_format":"flac","audio_bitrate":"best"}),
        );
        let a = download_args(&r, &s, "o");
        assert!(has_pair(&a, "--audio-quality", "0"));
    }

    #[test]
    fn video_quality_builds_height_filter_and_container() {
        let s = AppSettings::default();
        let r = req(json!({"url":"https://x/v","kind":"video","quality":"720","container":"mp4"}));
        let a = download_args(&r, &s, "o");
        assert!(has_pair(&a, "-f", "bv*[height<=720]+ba/b"));
        assert!(has_pair(&a, "--merge-output-format", "mp4"));
    }

    #[test]
    fn video_best_quality_has_no_height_filter() {
        let s = AppSettings::default();
        let r = req(json!({"url":"https://x/v","kind":"video","quality":"best","container":"mkv"}));
        let a = download_args(&r, &s, "o");
        assert!(has_pair(&a, "-f", "bv*+ba/b"));
    }

    /// Regression guard for the trim bug: trimming must NOT be delegated to yt-dlp's
    /// `--download-sections` (the bundled minimal ffmpeg can't fetch an HTTPS range,
    /// which failed at runtime). It is clipped from the finished local file instead.
    #[test]
    fn trim_never_uses_download_sections() {
        let s = AppSettings::default();
        for kind in ["audio", "video"] {
            let r = req(json!({"url":"https://x/v","kind":kind,"audio_format":"mp3",
                               "quality":"720","container":"mp4","trim_start":5.0,"trim_end":8.0}));
            let a = download_args(&r, &s, "o");
            assert!(
                !a.iter().any(|x| x == "--download-sections"),
                "{kind}: trim must be post-download, not --download-sections"
            );
        }
    }

    #[test]
    fn sponsorblock_toggles_the_right_flag() {
        let r = req(json!({"url":"https://x/v","kind":"video","quality":"best","container":"mp4"}));
        let remove = AppSettings {
            sponsorblock_enabled: true,
            sponsorblock_action: "remove".into(),
            ..Default::default()
        };
        assert!(download_args(&r, &remove, "o")
            .iter()
            .any(|x| x == "--sponsorblock-remove"));
        let mark = AppSettings {
            sponsorblock_enabled: true,
            sponsorblock_action: "mark".into(),
            ..Default::default()
        };
        assert!(download_args(&r, &mark, "o")
            .iter()
            .any(|x| x == "--sponsorblock-mark"));
    }
}

#[cfg(test)]
mod helper_tests {
    use super::{humanize_bytes, parse_progress};

    #[test]
    fn humanize_bytes_scales_units() {
        assert_eq!(humanize_bytes(0), "0 B");
        assert_eq!(humanize_bytes(512), "512 B");
        assert_eq!(humanize_bytes(1536), "1.5 KB");
        assert_eq!(humanize_bytes(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn parse_progress_reads_fields_and_skips_na() {
        let p = parse_progress("42.0%|1.20MiB/s|00:10|123|456").expect("some");
        assert!((p.percent - 42.0).abs() < 1e-9);
        assert_eq!(p.speed.as_deref(), Some("1.20MiB/s"));
        assert_eq!(p.eta.as_deref(), Some("00:10"));
        assert_eq!(p.downloaded, Some(123));
        assert_eq!(p.total, Some(456));
        // "NA" fields come back as None; a non-numeric percent is rejected.
        let p = parse_progress("5%|NA|NA||").expect("some");
        assert!(p.speed.is_none() && p.eta.is_none());
        assert!(parse_progress("notapercent|x|y|z|w").is_none());
    }
}
