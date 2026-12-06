// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
//
// Android entry point + platform glue. The UI itself now lives in the shared
// `yoink-ui` crate; this file only provides the Android-specific `eframe::App`
// wrapper and the JNI bridge to the Kotlin `Engine` (youtubedl-android):
//   UI "Descargar" -> JniEngine::start_download -> (JNI) Engine.startDownload
//   Engine.nativeProgress -> (JNI) push into PROGRESS -> JniEngine::progress_lines -> UI

use eframe::egui;
use jni::objects::{GlobalRef, JByteArray, JClass, JString, JValue};
use jni::sys::{jboolean, jint, jlong, JNI_VERSION_1_6};
use jni::{JNIEnv, JavaVM};
use std::sync::{Mutex, OnceLock};
use yoink_ui::text::plain_letters;
use yoink_ui::{
    theme, DownloadEngine, DownloadRequest, HistoryEntry, QueueItem, QueueState, TagResult,
    VideoInfo, YoinkApp,
};

/// Cached JVM and a global ref to the Kotlin `Engine` class, captured in
/// `JNI_OnLoad` (the one place `FindClass` resolves app classes correctly).
static JVM: OnceLock<JavaVM> = OnceLock::new();
static ENGINE_CLASS: OnceLock<GlobalRef> = OnceLock::new();
/// Progress lines pushed by `nativeProgress`, read by the UI each frame.
static PROGRESS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Progress of an in-flight self-update install, pushed by `nativeUpdateProgress`
/// and read by the update toast: `Some(0..=99)` while downloading, `Some(100)`
/// once handed to the system installer, `Some(<0)` on failure, `None` when idle.
static UPDATE_PROGRESS: Mutex<Option<i32>> = Mutex::new(None);
/// System-bar heights in pixels (status bar, navigation bar), pushed once from
/// Kotlin. A NativeActivity surface fills the whole window and, under Android's
/// forced edge-to-edge, `content_rect` reports no insets, so Kotlin reads the
/// bar heights from resources and hands them here; the UI insets its chrome out
/// from under them.
static INSETS_PX: Mutex<(f32, f32)> = Mutex::new((0.0, 0.0));
/// A URL shared into Yoink from another app (the "Compartir a Yoink" flow),
/// pushed from `MainActivity` on ACTION_SEND and consumed by the UI on the next
/// frame. `None` once there is nothing pending.
static SHARED_URL: Mutex<Option<String>> = Mutex::new(None);
/// A URL auto-detected on the clipboard (opt-in), a soft suggestion the UI uses
/// only when the Inicio bar is empty. Separate from SHARED_URL (a share jumps).
static CLIPBOARD_URL: Mutex<Option<String>> = Mutex::new(None);
/// Catalogue candidates for the manual tag panel, searched off-thread in Rust
/// (yoink-tag) and consumed once by the UI on its next frame.
static TAG_CANDIDATES: Mutex<Option<Vec<TagResult>>> = Mutex::new(None);
/// Whether the first-launch onboarding should run, pushed from Kotlin at startup
/// and read once by the UI.
static ONBOARDING: Mutex<Option<bool>> = Mutex::new(None);
/// The egui context, cached at startup so a share that arrives while the app is
/// idle in the foreground can wake the UI (`request_repaint`) to consume it.
static CTX: OnceLock<egui::Context> = OnceLock::new();
/// A finished metadata lookup (`Engine.requestInfo` -> youtubedl-android
/// `getInfo`), read once by the UI: `Ok` with the resolved info or `Err` with a
/// short message. `None` while a lookup runs or none was made.
static INFO_RESULT: Mutex<Option<Result<VideoInfo, String>>> = Mutex::new(None);
/// A decoded thumbnail pushed from Kotlin as `(width, height, rgba)`, read once
/// by the UI to upload a texture. `None` once consumed or when none is pending.
static THUMB: Mutex<Option<(u32, u32, Vec<u8>)>> = Mutex::new(None);
/// The finished-download history, newest first, pushed whole from Kotlin on
/// startup and after each completion; the UI clones it for the Historial tab.
static HISTORY: Mutex<Vec<HistoryEntry>> = Mutex::new(Vec::new());
/// The live download queue, pushed whole from Kotlin on each change; the UI
/// clones it for the Cola tab.
static QUEUE: Mutex<Vec<QueueItem>> = Mutex::new(Vec::new());
/// Saved preferences pushed from Kotlin at startup, consumed once by the UI.
static PENDING_PREFS: Mutex<Option<String>> = Mutex::new(None);
/// The device locale code pushed from Kotlin at startup, consumed once to seed
/// the initial language.
static PENDING_LANG: Mutex<Option<String>> = Mutex::new(None);
/// The current download folder (absolute path), pushed from Kotlin at startup
/// and whenever the user picks a new one; the UI shows it in Settings.
static DOWNLOAD_DIR: Mutex<Option<String>> = Mutex::new(None);
/// A newer release found by the update check, as `version␟url␟signature`; the UI
/// reads it once to show the update banner. `None` when up to date / not checked.
static UPDATE_INFO: Mutex<Option<String>> = Mutex::new(None);
/// The in-app update check's status for the Settings row: "checking" while a
/// check runs, "uptodate" when none was found, "available" when one was. `None`
/// before any check.
static UPDATE_STATUS: Mutex<Option<String>> = Mutex::new(None);
/// Set when the user taps the "new version" notification, so the UI jumps to the
/// in-app update (the Inicio banner). Read once by the UI.
static SHOW_UPDATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set by the hardware Back button (via `nativeBack`) when an overlay is open;
/// the UI reads it once to close its top-most overlay.
static BACK_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Live-search results pushed from Kotlin as a JSON array of {title,url,subtitle},
/// read once by the UI. `None` when no fresh results are pending.
static SEARCH_RESULTS: Mutex<Option<String>> = Mutex::new(None);
/// Search results' thumbnails pushed from Kotlin as (hit url, width, height,
/// rgba), drained by the UI each frame.
type SearchThumb = (String, u32, u32, Vec<u8>);
static SEARCH_THUMBS: Mutex<Vec<SearchThumb>> = Mutex::new(Vec::new());
/// Card thumbnails pushed from Kotlin as (key, width, height, rgba).
static HIST_THUMBS: Mutex<Vec<SearchThumb>> = Mutex::new(Vec::new());
/// What Ajustes shows about the app and its yt-dlp, pushed from Kotlin:
/// (app version, yt-dlp version, yt-dlp status).
static ABOUT: Mutex<(String, String, String)> =
    Mutex::new((String::new(), String::new(), String::new()));
/// The system's dark mode pushed from Kotlin: 0 unknown, 1 light, 2 dark.
static SYSTEM_DARK: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Whether the app is exempt from the OS battery optimizer, pushed from Kotlin:
/// 0 unknown, 1 restricted, 2 exempt. Read by `battery_unrestricted`.
static BATTERY_OK: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn push_progress(line: String) {
    if let Ok(mut v) = PROGRESS.lock() {
        v.push(line);
        if v.len() > 500 {
            let overflow = v.len() - 500;
            v.drain(0..overflow);
        }
    }
}

/// The Android implementation of the shared UI's engine seam.
#[derive(Default)]
struct JniEngine;

impl DownloadEngine for JniEngine {
    fn start_download(&self, req: &DownloadRequest) {
        trigger_download(req);
    }
    fn progress_lines(&self) -> Vec<String> {
        PROGRESS.lock().map(|v| v.clone()).unwrap_or_default()
    }
    fn queue(&self) -> Vec<QueueItem> {
        QUEUE.lock().map(|v| v.clone()).unwrap_or_default()
    }
    fn request_info(&self, url: &str) {
        call_engine_string(url, "requestInfo");
    }
    fn take_info(&self) -> Option<Result<VideoInfo, String>> {
        INFO_RESULT.lock().ok().and_then(|mut g| g.take())
    }
    fn take_thumbnail(&self) -> Option<(u32, u32, Vec<u8>)> {
        THUMB.lock().ok().and_then(|mut g| g.take())
    }
    fn history(&self) -> Vec<HistoryEntry> {
        HISTORY.lock().map(|v| v.clone()).unwrap_or_default()
    }
    fn take_prefs(&self) -> Option<String> {
        PENDING_PREFS.lock().ok().and_then(|mut g| g.take())
    }
    fn save_prefs(&self, blob: &str) {
        call_engine_string(blob, "savePrefs");
    }
    fn take_lang(&self) -> Option<String> {
        PENDING_LANG.lock().ok().and_then(|mut g| g.take())
    }
    fn download_dir(&self) -> Option<String> {
        DOWNLOAD_DIR.lock().ok().and_then(|g| g.clone())
    }
    fn set_download_dir(&self, path: &str) {
        call_engine_string(path, "setDownloadDir");
    }
    fn check_update(&self) {
        if let Ok(mut s) = UPDATE_STATUS.lock() {
            *s = Some("checking".to_string());
        }
        call_engine_string("", "checkUpdate");
    }
    fn update_status(&self) -> String {
        UPDATE_STATUS
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_default()
    }
    fn take_update(&self) -> Option<String> {
        // UPDATE_INFO is "version␟url␟sig"; the banner only needs the version.
        UPDATE_INFO.lock().ok().and_then(|g| {
            g.as_ref()
                .and_then(|s| s.split('\u{1f}').next().map(str::to_string))
        })
    }
    fn install_update(&self) {
        // Show the toast's "downloading" state immediately, before the Kotlin IO
        // thread reports its first percentage (so a tap never looks like a no-op).
        if let Ok(mut g) = UPDATE_PROGRESS.lock() {
            *g = Some(0);
        }
        call_engine_string("", "installUpdate");
    }
    fn update_progress(&self) -> Option<i32> {
        UPDATE_PROGRESS.lock().ok().and_then(|g| *g)
    }
    fn set_notifications(&self, on: bool) {
        call_engine_string(if on { "1" } else { "0" }, "setNotifications");
    }
    fn set_aria2c(&self, on: bool) {
        call_engine_string(if on { "1" } else { "0" }, "setAria2c");
    }
    fn set_clipboard_detect(&self, on: bool) {
        call_engine_string(if on { "1" } else { "0" }, "setClipboardDetect");
    }
    fn take_clipboard(&self) -> Option<String> {
        CLIPBOARD_URL.lock().ok().and_then(|mut g| g.take())
    }
    fn tag_search(&self, _id: &str, query: &str) {
        // The catalogue search needs only artist/title (not the file), so run it
        // here in Rust off-thread; the UI pulls the result via take_tag_candidates.
        let query = query.trim().to_string();
        std::thread::spawn(move || {
            let (artist, title) = match query.split_once(" - ") {
                Some((a, t)) => (a.trim().to_string(), t.trim().to_string()),
                None => (String::new(), query),
            };
            let cands =
                block_on(yoink_tag::search_catalogue("auto", &artist, &title)).unwrap_or_default();
            let results: Vec<TagResult> = cands
                .into_iter()
                .map(|c| TagResult {
                    title: c.title,
                    artist: c.artist,
                    album: c.album.unwrap_or_default(),
                    year: c.year.unwrap_or_default(),
                    cover_url: c.cover_url.unwrap_or_default(),
                })
                .collect();
            if let Ok(mut g) = TAG_CANDIDATES.lock() {
                *g = Some(results);
            }
            if let Some(ctx) = CTX.get() {
                ctx.request_repaint();
            }
        });
    }
    fn take_tag_candidates(&self) -> Option<Vec<TagResult>> {
        TAG_CANDIDATES.lock().ok().and_then(|mut g| g.take())
    }
    fn tag_apply(&self, id: &str, fields: &str) {
        // Kotlin resolves the entry's file path, applies the tags (nativeTagWith)
        // and updates the history. Payload: "id\u1Ftitle\u1Fartist\u1Falbum\u1Fyear\u1Fcover".
        call_engine_string(&format!("{id}\u{1f}{fields}"), "tagApply");
    }
    fn take_onboarding(&self) -> bool {
        ONBOARDING
            .lock()
            .ok()
            .and_then(|mut g| g.take())
            .unwrap_or(false)
    }
    fn onboard_notifications(&self) {
        call_engine_string("", "onboardNotifications");
    }
    fn onboard_storage(&self) {
        call_engine_string("", "onboardStorage");
    }
    fn battery_unrestricted(&self) -> Option<bool> {
        match BATTERY_OK.load(std::sync::atomic::Ordering::Relaxed) {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }
    fn request_battery_exemption(&self) {
        call_engine_string("", "requestBatteryExemption");
    }
    fn onboard_done(&self) {
        call_engine_string("", "onboardDone");
    }
    fn set_overlay(&self, open: bool) {
        call_engine_string(if open { "1" } else { "0" }, "setOverlay");
    }
    fn take_back(&self) -> bool {
        BACK_PENDING.swap(false, std::sync::atomic::Ordering::Relaxed)
    }
    fn set_notification_strings(&self, blob: &str) {
        call_engine_string(blob, "setNotificationStrings");
    }
    fn take_show_update(&self) -> bool {
        SHOW_UPDATE.swap(false, std::sync::atomic::Ordering::Relaxed)
    }
    fn search(&self, query: &str, source: &str) {
        call_engine_string(&format!("{source}\u{1f}{query}"), "search");
    }
    fn take_search_thumbs(&self) -> Vec<SearchThumb> {
        SEARCH_THUMBS
            .lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    }
    fn system_dark(&self) -> Option<bool> {
        match SYSTEM_DARK.load(std::sync::atomic::Ordering::Relaxed) {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }
    fn theme_changed(&self, dark: bool) {
        call_engine_string(if dark { "1" } else { "0" }, "setDarkBars");
    }
    fn history_open(&self, id: &str) {
        call_engine_string(id, "historyOpen");
    }
    fn history_share(&self, id: &str) {
        call_engine_string(id, "historyShare");
    }
    fn history_remove(&self, id: &str) {
        call_engine_string(id, "historyRemove");
    }
    fn history_clear(&self) {
        call_engine_string("", "historyClear");
    }
    fn request_thumb(&self, key: &str) {
        call_engine_string(key, "historyThumb");
    }
    fn take_thumbs(&self) -> Vec<SearchThumb> {
        HIST_THUMBS
            .lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    }
    fn app_version(&self) -> String {
        ABOUT.lock().map(|a| a.0.clone()).unwrap_or_default()
    }
    fn ytdlp_version(&self) -> String {
        ABOUT.lock().map(|a| a.1.clone()).unwrap_or_default()
    }
    fn ytdlp_status(&self) -> String {
        ABOUT.lock().map(|a| a.2.clone()).unwrap_or_default()
    }
    fn ytdlp_update(&self) {
        call_engine_string("", "ytdlpUpdate");
    }
    fn ytdlp_clear_cache(&self) {
        call_engine_string("", "ytdlpClearCache");
    }
    fn open_url(&self, url: &str) {
        call_engine_string(url, "openUrl");
    }
    fn queue_cancel(&self, id: &str) {
        call_engine_string(id, "queueCancel");
    }
    fn queue_retry(&self, id: &str) {
        call_engine_string(id, "queueRetry");
    }
    fn queue_remove(&self, id: &str) {
        call_engine_string(id, "queueRemove");
    }
    fn queue_clear_finished(&self) {
        call_engine_string("", "queueClearFinished");
    }
    fn paste_clipboard(&self) {
        // Kotlin reads the clipboard on the main thread and hands the text back
        // through nativeSharedUrl, like a share.
        call_engine_string("", "pasteClipboard");
    }
    fn take_logo(&self) -> Option<(u32, u32, Vec<u8>)> {
        type LogoRgba = (u32, u32, Vec<u8>);
        /// The bundled Yoink logo (same PNG the desktop ships), decoded to RGBA
        /// once and cached.
        const LOGO_PNG: &[u8] = include_bytes!("../../../desktop/assets/icon.png");
        static LOGO: OnceLock<Option<LogoRgba>> = OnceLock::new();
        LOGO.get_or_init(|| {
            image::load_from_memory(LOGO_PNG).ok().map(|img| {
                let rgba = img.to_rgba8();
                (rgba.width(), rgba.height(), rgba.into_raw())
            })
        })
        .clone()
    }
    fn take_search(&self) -> Option<Vec<yoink_ui::SearchHit>> {
        let json = SEARCH_RESULTS.lock().ok().and_then(|mut g| g.take())?;
        let v: serde_json::Value = serde_json::from_str(&json).ok()?;
        let arr = v.as_array()?;
        let str_of = |x: &serde_json::Value, k: &str| {
            x.get(k).and_then(|s| s.as_str()).unwrap_or("").to_string()
        };
        Some(
            arr.iter()
                .map(|e| yoink_ui::SearchHit {
                    title: plain_letters(&str_of(e, "title")),
                    url: str_of(e, "url"),
                    subtitle: plain_letters(&str_of(e, "subtitle")),
                })
                .filter(|h| !h.url.is_empty())
                .collect(),
        )
    }
}

/// Captured once when the library loads, on the loader's (Java) thread, where
/// `find_class` sees the app class loader.
///
/// # Safety
/// Called by the JVM at `System.loadLibrary` time with a valid `JavaVM` pointer;
/// not to be invoked from Rust.
#[no_mangle]
pub unsafe extern "system" fn JNI_OnLoad(
    vm: *mut jni::sys::JavaVM,
    _reserved: *mut std::ffi::c_void,
) -> jint {
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    // Log panics (message + location) to logcat before the process aborts, so an
    // otherwise-silent crash — e.g. the reported intermittent font/glyph-atlas
    // panic on some GPUs — leaves a diagnosable trace in a bug report.
    std::panic::set_hook(Box::new(|info| {
        log::error!("RUST PANIC: {info}");
    }));
    if let Ok(vm) = JavaVM::from_raw(vm) {
        if let Ok(mut env) = vm.get_env() {
            if let Ok(cls) = env.find_class("com/yoink/android/Engine") {
                if let Ok(g) = env.new_global_ref(&cls) {
                    let _ = ENGINE_CLASS.set(g);
                }
            }
        }
        let _ = JVM.set(vm);
    }
    JNI_VERSION_1_6
}

/// Called from Kotlin's download thread: `Engine.nativeProgress(pct, line)`.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeProgress<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    pct: jint,
    line: JString<'l>,
) {
    let text: String = match env.get_string(&line) {
        Ok(s) => s.into(),
        Err(_) => String::new(),
    };
    let tag = if pct < 0 {
        "ERR".to_string()
    } else {
        format!("{pct:>3}%")
    };
    push_progress(format!("[{tag}] {text}"));
}

/// Called from Kotlin while a self-update downloads/installs:
/// `Engine.nativeUpdateProgress(pct)`. `0..=99` is the download percent, `100`
/// means it's been handed to the system installer, a negative value means it
/// failed, and `i32::MIN` clears it back to idle (e.g. the user cancelled the
/// system installer). Read by the update toast via `update_progress`.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeUpdateProgress(
    _env: JNIEnv,
    _class: JClass,
    pct: jint,
) {
    if let Ok(mut g) = UPDATE_PROGRESS.lock() {
        *g = if pct == i32::MIN { None } else { Some(pct) };
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called once from Kotlin with the status-bar and navigation-bar heights (px).
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeInsets(
    _env: JNIEnv,
    _class: JClass,
    status_px: jint,
    nav_px: jint,
) {
    if let Ok(mut i) = INSETS_PX.lock() {
        *i = (status_px.max(0) as f32, nav_px.max(0) as f32);
    }
}

/// Called from Kotlin (`MainActivity`) when a URL is shared into Yoink
/// (`Intent.ACTION_SEND`). Stashed for the UI to pick up on its next frame.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeSharedUrl<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    url: JString<'l>,
) {
    let text: String = match env.get_string(&url) {
        Ok(s) => s.into(),
        Err(_) => return,
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        return;
    }
    if let Ok(mut g) = SHARED_URL.lock() {
        *g = Some(text);
    }
    // The app may be idle in the foreground (no animation running), so nudge the
    // UI to render a frame and pick the URL up. (On a cold-start share the
    // context isn't set yet; the first frame consumes the URL regardless.)
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin (`MainActivity.onResume`, when clipboard detection is on)
/// with a URL found on the clipboard. Stashed as a soft suggestion the UI uses
/// to prefill the Inicio bar only if it's empty (unlike a share, which jumps).
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeClipboardSuggestion<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    url: JString<'l>,
) {
    let text: String = match env.get_string(&url) {
        Ok(s) => s.into(),
        Err(_) => return,
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        return;
    }
    if let Ok(mut g) = CLIPBOARD_URL.lock() {
        *g = Some(text);
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin at startup: whether the first-launch onboarding should run.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeOnboarding<'l>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
    show: jboolean,
) {
    if let Ok(mut g) = ONBOARDING.lock() {
        *g = Some(show != 0);
    }
}

/// Format a runtime in seconds as `m:ss` or `h:mm:ss`; empty if unknown.
fn format_duration(secs: jint) -> String {
    if secs <= 0 {
        return String::new();
    }
    let s = secs as u32;
    let (h, m, sec) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{sec:02}")
    } else {
        format!("{m}:{sec:02}")
    }
}

/// Called from Kotlin (`Engine.requestInfo`) with a finished metadata lookup:
/// `ok` carries the result, and on failure `title` holds the error message.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeInfo<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    ok: jboolean,
    title: JString<'l>,
    uploader: JString<'l>,
    duration: jint,
    _thumbnail: JString<'l>,
    has_subs: jboolean,
    has_chapters: jboolean,
    has_lossless: jboolean,
    heights: JString<'l>,
) {
    let title: String = env.get_string(&title).map(Into::into).unwrap_or_default();
    let uploader: String = env
        .get_string(&uploader)
        .map(Into::into)
        .unwrap_or_default();
    // Comma-separated distinct video heights ("1080,720,480"), for the quality picker.
    let heights: String = env.get_string(&heights).map(Into::into).unwrap_or_default();
    let video_heights: Vec<u32> = heights
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let result = if ok != 0 {
        Ok(VideoInfo {
            title: plain_letters(&title),
            uploader: plain_letters(&uploader),
            duration: format_duration(duration),
            has_subs: has_subs != 0,
            has_chapters: has_chapters != 0,
            source_lossless: has_lossless != 0,
            video_heights,
        })
    } else {
        Err(title)
    };
    if let Ok(mut r) = INFO_RESULT.lock() {
        *r = Some(result);
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin with a decoded thumbnail: `width`×`height` row-major RGBA8
/// pixels. Stashed for the UI to upload as a texture.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeThumbnail<'l>(
    env: JNIEnv<'l>,
    _class: JClass<'l>,
    width: jint,
    height: jint,
    pixels: JByteArray<'l>,
) {
    let (w, h) = (width.max(0) as u32, height.max(0) as u32);
    let bytes = match env.convert_byte_array(&pixels) {
        Ok(b) => b,
        Err(_) => return,
    };
    if w == 0
        || h == 0
        || (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            != Some(bytes.len())
    {
        return;
    }
    if let Ok(mut g) = THUMB.lock() {
        *g = Some((w, h, bytes));
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin with the whole download history, newest first, as a JSON
/// array of {id, title, uploader, url, audio, format, size, days, when, exists,
/// thumb}.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeHistory<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    data: JString<'l>,
) {
    let text: String = match env.get_string(&data) {
        Ok(s) => s.into(),
        Err(_) => return,
    };
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(&text)
    else {
        return;
    };
    let str_of = |v: &serde_json::Value, k: &str| {
        v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
    };
    let entries: Vec<HistoryEntry> = items
        .iter()
        .map(|v| HistoryEntry {
            id: str_of(v, "id"),
            title: plain_letters(&str_of(v, "title")),
            uploader: plain_letters(&str_of(v, "uploader")),
            url: str_of(v, "url"),
            audio: v.get("audio").and_then(|x| x.as_bool()).unwrap_or(false),
            format: str_of(v, "format"),
            size: v.get("size").and_then(|x| x.as_u64()).unwrap_or(0),
            days_ago: v.get("days").and_then(|x| x.as_i64()).unwrap_or(-1) as i32,
            when: str_of(v, "when"),
            file_exists: v.get("exists").and_then(|x| x.as_bool()).unwrap_or(false),
            has_thumb: v.get("thumb").and_then(|x| x.as_bool()).unwrap_or(false),
        })
        .filter(|e| !e.id.is_empty())
        .collect();
    if let Ok(mut h) = HISTORY.lock() {
        *h = entries;
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin with one card's thumbnail: its key ("h:" + a history
/// entry's id, "q:" + a queue item's) and `width`×`height` RGBA8 pixels.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeHistoryThumb<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    id: JString<'l>,
    width: jint,
    height: jint,
    pixels: JByteArray<'l>,
) {
    let id: String = match env.get_string(&id) {
        Ok(s) => s.into(),
        Err(_) => return,
    };
    let (w, h) = (width.max(0) as u32, height.max(0) as u32);
    let Ok(bytes) = env.convert_byte_array(&pixels) else {
        return;
    };
    if w == 0
        || h == 0
        || (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            != Some(bytes.len())
    {
        return;
    }
    if let Ok(mut g) = HIST_THUMBS.lock() {
        g.push((id, w, h, bytes));
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin with the app's version, its yt-dlp's and the state of the
/// last yt-dlp action (see `DownloadEngine::ytdlp_status`).
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeAbout<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    app: JString<'l>,
    ytdlp: JString<'l>,
    status: JString<'l>,
) {
    let mut g =
        |s: &JString<'l>| -> String { env.get_string(s).map(Into::into).unwrap_or_default() };
    let about = (g(&app), g(&ytdlp), g(&status));
    if let Ok(mut a) = ABOUT.lock() {
        *a = about;
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin with the system's dark mode, at startup and whenever it
/// changes (the "System" theme follows it).
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeSystemDark(
    _env: JNIEnv,
    _class: JClass,
    dark: jboolean,
) {
    SYSTEM_DARK.store(
        if dark != 0 { 2 } else { 1 },
        std::sync::atomic::Ordering::Relaxed,
    );
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin (startup + on resume) with whether the app is currently
/// exempt from the OS battery optimizer, so Settings / onboarding can reflect it.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeBatteryState(
    _env: JNIEnv,
    _class: JClass,
    exempt: jboolean,
) {
    BATTERY_OK.store(
        if exempt != 0 { 2 } else { 1 },
        std::sync::atomic::Ordering::Relaxed,
    );
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin whenever the queue changes, newest first, as a JSON array
/// of {id, title, audio, thumb, state, percent, size, speed, eta, detail, retry}.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeQueue<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    data: JString<'l>,
) {
    let text: String = match env.get_string(&data) {
        Ok(s) => s.into(),
        Err(_) => return,
    };
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str::<serde_json::Value>(&text)
    else {
        return;
    };
    let str_of = |v: &serde_json::Value, k: &str| {
        v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
    };
    let flag = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    let items: Vec<QueueItem> = list
        .iter()
        .map(|v| QueueItem {
            id: str_of(v, "id"),
            title: plain_letters(&str_of(v, "title")),
            audio: flag(v, "audio"),
            format: str_of(v, "format"),
            has_thumb: flag(v, "thumb"),
            state: match v.get("state").and_then(|x| x.as_str()).unwrap_or("") {
                "running" => QueueState::Running,
                "processing" => QueueState::Processing,
                "done" => QueueState::Done,
                "failed" => QueueState::Failed,
                "canceled" => QueueState::Canceled,
                _ => QueueState::Queued,
            },
            percent: v.get("percent").and_then(|x| x.as_i64()).unwrap_or(0) as i32,
            size: str_of(v, "size"),
            speed: str_of(v, "speed"),
            eta: str_of(v, "eta"),
            detail: str_of(v, "detail"),
            can_retry: flag(v, "retry"),
        })
        .filter(|i| !i.id.is_empty())
        .collect();
    if let Ok(mut q) = QUEUE.lock() {
        *q = items;
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin at startup with the saved preferences blob; the UI
/// consumes it once to restore its state.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativePrefs<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    data: JString<'l>,
) {
    let text: String = match env.get_string(&data) {
        Ok(s) => s.into(),
        Err(_) => return,
    };
    if let Ok(mut p) = PENDING_PREFS.lock() {
        *p = Some(text);
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin at startup with the device locale code (e.g. "es"), to
/// seed the initial language.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeLang<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    code: JString<'l>,
) {
    let text: String = match env.get_string(&code) {
        Ok(s) => s.into(),
        Err(_) => return,
    };
    if let Ok(mut l) = PENDING_LANG.lock() {
        *l = Some(text);
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin at startup and whenever the user picks a new download
/// folder: the absolute path the UI shows in Settings.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeDownloadDir<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    path: JString<'l>,
) {
    let text: String = match env.get_string(&path) {
        Ok(s) => s.into(),
        Err(_) => return,
    };
    if let Ok(mut d) = DOWNLOAD_DIR.lock() {
        *d = if text.is_empty() { None } else { Some(text) };
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Call a `static void Engine.<method>(String)` with `url`. Runs on the egui
/// thread; used for both `startDownload` and `requestInfo`.
fn call_engine_string(url: &str, method: &str) {
    let (Some(vm), Some(engine)) = (JVM.get(), ENGINE_CLASS.get()) else {
        push_progress("[ERR] JNI no inicializado (JNI_OnLoad)".into());
        return;
    };
    let mut env = match vm.attach_current_thread() {
        Ok(e) => e,
        Err(_) => {
            push_progress("[ERR] no pude adjuntar el hilo a la JVM".into());
            return;
        }
    };
    let jurl = match env.new_string(url) {
        Ok(s) => s,
        Err(_) => return,
    };
    // SAFETY: the global ref holds a valid jclass for the app's Engine class.
    let class = unsafe { JClass::from_raw(engine.as_raw()) };
    let res = env.call_static_method(
        &class,
        method,
        "(Ljava/lang/String;)V",
        &[JValue::Object(&jurl)],
    );
    if res.is_err() {
        push_progress(format!("[ERR] fallo al invocar Engine.{method}"));
    }
}

/// Ask the Kotlin engine to start a download honouring the chosen options
/// (`Engine.startDownload(url, audioOnly, quality, container, audioFormat,
/// audioBitrate, embedSubs, embedChapters)`). Runs on the egui thread.
fn trigger_download(req: &DownloadRequest) {
    let (Some(vm), Some(engine)) = (JVM.get(), ENGINE_CLASS.get()) else {
        push_progress("[ERR] JNI no inicializado (JNI_OnLoad)".into());
        return;
    };
    let mut env = match vm.attach_current_thread() {
        Ok(e) => e,
        Err(_) => {
            push_progress("[ERR] no pude adjuntar el hilo a la JVM".into());
            return;
        }
    };
    let (Ok(url), Ok(quality), Ok(container), Ok(afmt), Ok(abr), Ok(vcodec)) = (
        env.new_string(req.url),
        env.new_string(req.video_quality),
        env.new_string(req.container),
        env.new_string(req.audio_format),
        env.new_string(req.audio_bitrate),
        env.new_string(req.video_codec),
    ) else {
        return;
    };
    // SAFETY: the global ref holds a valid jclass for the app's Engine class.
    let class = unsafe { JClass::from_raw(engine.as_raw()) };
    let res = env.call_static_method(
        &class,
        "startDownload",
        "(Ljava/lang/String;ZLjava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;ZZZZZIZLjava/lang/String;II)V",
        &[
            JValue::Object(&url),
            JValue::Bool(req.audio_only as jboolean),
            JValue::Object(&quality),
            JValue::Object(&container),
            JValue::Object(&afmt),
            JValue::Object(&abr),
            JValue::Bool(req.embed_subs as jboolean),
            JValue::Bool(req.embed_chapters as jboolean),
            JValue::Bool(req.lyrics as jboolean),
            JValue::Bool(req.po_token as jboolean),
            JValue::Bool(req.music_folders as jboolean),
            // 0: leave the loudness as it is.
            JValue::Int(req.normalize_lufs.unwrap_or(0)),
            JValue::Bool(req.sponsorblock as jboolean),
            JValue::Object(&vcodec),
            // Trim window in seconds; -1 on either end means "no bound".
            JValue::Int(req.trim_start.unwrap_or(-1)),
            JValue::Int(req.trim_end.unwrap_or(-1)),
        ],
    );
    if res.is_err() {
        push_progress("[ERR] fallo al invocar Engine.startDownload".into());
    }
}

/// Auto-tag a just-downloaded audio file, reusing the shared `yoink-tag` logic
/// (the same catalogue lookup + cover/tag writing + LRCLIB lyrics the desktop
/// backend runs). Called from Kotlin's download thread after the file lands, so
/// it blocks: a small current-thread tokio runtime drives the async lookups to
/// completion here. Returns a short `artist - title` on a catalogue match (for
/// the log/queue), or an empty string when nothing was tagged.
/// Run a future to completion on a throwaway current-thread tokio runtime. The
/// JNI post-download hooks are called on Kotlin's download worker thread, where
/// blocking is fine; reqwest needs an executor. `None` if the runtime can't be
/// built (never seen in practice).
fn block_on<F: std::future::Future>(fut: F) -> Option<F::Output> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()
        .map(|rt| rt.block_on(fut))
}

fn run_autotag(
    path: &str,
    source: &str,
    want_lyrics: bool,
    music_folders: bool,
    download_dir: &str,
) -> String {
    use yoink_tag::{
        embed_lyrics, fetch_cover, fetch_lyrics, guess_from_filename, probe_duration,
        search_catalogue, write_lrc, write_tags, ApplyFields,
    };
    block_on(async move {
        let name = std::path::Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        let (artist, title) = guess_from_filename(name);
        if title.is_empty() {
            return String::new();
        }
        // The filename is "%(title)s", usually "Artist - Title"; if that yields
        // no hit, some uploads are "Title - Artist", so try the swap too.
        let mut cands = search_catalogue(source, &artist, &title).await;
        if cands.is_empty() {
            cands = search_catalogue(source, &title, &artist).await;
        }
        let Some(best) = cands.into_iter().next() else {
            return String::new();
        };
        // Keep the catalogue's clean artist/title/album for the lyrics query and
        // the status line before the fields move into ApplyFields.
        let (ct, ca, calbum) = (best.title.clone(), best.artist.clone(), best.album.clone());
        let cover = match &best.cover_url {
            Some(u) => fetch_cover(u).await,
            None => None,
        };
        let fields = ApplyFields {
            path: path.to_string(),
            title: Some(best.title),
            artist: Some(best.artist),
            album: best.album,
            year: best.year,
            genre: best.genre,
            track_number: best.track_number.map(|n| n.max(0) as u32),
            isrc: None,
            cover,
        };
        if write_tags(&fields).is_err() {
            return String::new();
        }
        if want_lyrics {
            let dur = probe_duration(path);
            let r = fetch_lyrics(&ct, &ca, calbum.as_deref(), dur).await;
            if let Some(plain) = &r.plain {
                let _ = embed_lyrics(path, plain);
            }
            if let Some(synced) = &r.synced {
                let _ = write_lrc(path, synced);
            }
        }
        // Relocate the tagged file (+ its .lrc) into <dir>/<Artist>/<Album>/.
        let mut final_path = path.to_string();
        if music_folders && !ca.is_empty() && !download_dir.is_empty() {
            final_path = yoink_tag::library::organize_into_library(
                std::path::Path::new(path),
                &ca,
                calbum.as_deref().unwrap_or(""),
                &ct,
                std::path::Path::new(download_dir),
            )
            .to_string_lossy()
            .into_owned();
        }
        let label = if ca.is_empty() {
            ct
        } else {
            format!("{ca} - {ct}")
        };
        // Where the file is now, for the history (it may have moved).
        format!("{label}\u{1f}{final_path}")
    })
    .unwrap_or_default()
}

/// Called from Kotlin's download thread after an audio file lands, to tag it
/// (blocking; see `run_autotag`). Returns `artist - title` U+001F the file's
/// path now (it may have moved into a music folder) on a match, or "".
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeAutotag<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    path: JString<'l>,
    source: JString<'l>,
    want_lyrics: jboolean,
    music_folders: jboolean,
    download_dir: JString<'l>,
) -> jni::sys::jstring {
    let path: String = env.get_string(&path).map(Into::into).unwrap_or_default();
    let source: String = env.get_string(&source).map(Into::into).unwrap_or_default();
    let download_dir: String = env
        .get_string(&download_dir)
        .map(Into::into)
        .unwrap_or_default();
    if path.is_empty() {
        // Return an empty string, not null — the Kotlin decl is non-null.
        return env
            .new_string("")
            .map(JString::into_raw)
            .unwrap_or(std::ptr::null_mut());
    }
    let source = if source.is_empty() {
        "auto".to_string()
    } else {
        source
    };
    let status = run_autotag(
        &path,
        &source,
        want_lyrics != 0,
        music_folders != 0,
        &download_dir,
    );
    match env.new_string(status) {
        Ok(s) => s.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

// --- music import (resolve a Spotify/Deezer/… link, match a YouTube source,
//     tag with the source metadata) — all via the shared `yoink-music` crate ---

/// Called from Kotlin: the music service for a URL ("spotify"/"deezer"/…) or ""
/// when it is not a resolvable music link. Pure (no network), so it's cheap to
/// call on every paste to decide the resolve-vs-getInfo path.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeDetectMusic<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    url: JString<'l>,
) -> jni::sys::jstring {
    let url: String = env.get_string(&url).map(Into::into).unwrap_or_default();
    let src = yoink_music::music::detect_source(&url).unwrap_or("");
    env.new_string(src)
        .map(JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

/// Called from Kotlin: resolve a music link to its full tracklist, returned as
/// the `MusicImportInfo` JSON (source/type/name/subtitle/cover_url/tracks[]/
/// truncated), or `{"error": "<message>"}`. Kotlin parses it with org.json.
/// Blocks on a tokio runtime.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeResolveMusic<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    url: JString<'l>,
) -> jni::sys::jstring {
    let url: String = env.get_string(&url).map(Into::into).unwrap_or_default();
    let out = block_on(yoink_music::music::resolve_json(&url))
        .unwrap_or_else(|| r#"{"error":"runtime"}"#.to_string());
    env.new_string(out)
        .map(JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

/// Pick the best YouTube candidate for a track from a yt-dlp search dump.
/// `entries_json` is the `-J --flat-playlist` output (a `{ "entries": [...] }`
/// object); ranking is the shared spotDL-ported scorer. Returns the winner's
/// watch URL, or "" if nothing clears the thresholds. Pure (no network).
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeBestMatch<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    entries_json: JString<'l>,
    title: JString<'l>,
    artists: JString<'l>,
    duration_ms: jlong,
) -> jni::sys::jstring {
    let json: String = env
        .get_string(&entries_json)
        .map(Into::into)
        .unwrap_or_default();
    let title: String = env.get_string(&title).map(Into::into).unwrap_or_default();
    let artists: String = env.get_string(&artists).map(Into::into).unwrap_or_default();
    let dur = (duration_ms > 0).then_some(duration_ms);
    let url =
        yoink_music::matching::best_match_url(&json, &title, &artists, dur).unwrap_or_default();
    env.new_string(url)
        .map(JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

/// Tag a downloaded file with explicit source metadata (music import: the tags
/// come from the resolved track, not a catalogue guess), fetching the cover and,
/// when asked, LRCLIB lyrics. Blocks on a tokio runtime. Reuses yoink-tag.
/// Returns the file's path once tagged (it moves with music folders on), or ""
/// when the tags couldn't be written.
#[allow(clippy::too_many_arguments)]
fn tag_with(
    path: &str,
    title: &str,
    artist: &str,
    album: &str,
    year: &str,
    isrc: &str,
    cover_url: &str,
    want_lyrics: bool,
    music_folders: bool,
    download_dir: &str,
) -> String {
    use yoink_tag::{
        embed_lyrics, fetch_cover, fetch_lyrics, probe_duration, write_lrc, write_tags, ApplyFields,
    };
    let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());
    block_on(async move {
        let cover = if cover_url.is_empty() {
            None
        } else {
            fetch_cover(cover_url).await
        };
        let fields = ApplyFields {
            path: path.to_string(),
            title: opt(title),
            artist: opt(artist),
            album: opt(album),
            year: opt(year),
            genre: None,
            track_number: None,
            isrc: opt(isrc),
            cover,
        };
        if write_tags(&fields).is_err() {
            return String::new();
        }
        if want_lyrics {
            let dur = probe_duration(path);
            let album_opt = (!album.is_empty()).then_some(album);
            let r = fetch_lyrics(title, artist, album_opt, dur).await;
            if let Some(plain) = &r.plain {
                let _ = embed_lyrics(path, plain);
            }
            if let Some(synced) = &r.synced {
                let _ = write_lrc(path, synced);
            }
        }
        // Relocate the tagged file (+ its .lrc) into <dir>/<Artist>/<Album>/.
        if music_folders && !artist.is_empty() && !download_dir.is_empty() {
            return yoink_tag::library::organize_into_library(
                std::path::Path::new(path),
                artist,
                album,
                title,
                std::path::Path::new(download_dir),
            )
            .to_string_lossy()
            .into_owned();
        }
        path.to_string()
    })
    .unwrap_or_default()
}

/// Called from Kotlin after downloading a matched source: write the resolved
/// track's own metadata + cover (and lyrics) into the file. Returns the file's
/// path once tagged (it may have moved into a music folder), or "".
#[allow(clippy::too_many_arguments)]
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeTagWith<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    path: JString<'l>,
    title: JString<'l>,
    artist: JString<'l>,
    album: JString<'l>,
    year: JString<'l>,
    isrc: JString<'l>,
    cover_url: JString<'l>,
    want_lyrics: jboolean,
    music_folders: jboolean,
    download_dir: JString<'l>,
) -> jni::sys::jstring {
    let g = |s: &JString<'l>, env: &mut JNIEnv<'l>| -> String {
        env.get_string(s).map(Into::into).unwrap_or_default()
    };
    let path = g(&path, &mut env);
    let title = g(&title, &mut env);
    let artist = g(&artist, &mut env);
    let album = g(&album, &mut env);
    let year = g(&year, &mut env);
    let isrc = g(&isrc, &mut env);
    let cover_url = g(&cover_url, &mut env);
    let download_dir = g(&download_dir, &mut env);
    let tagged = if path.is_empty() {
        String::new()
    } else {
        tag_with(
            &path,
            &title,
            &artist,
            &album,
            &year,
            &isrc,
            &cover_url,
            want_lyrics != 0,
            music_folders != 0,
            &download_dir,
        )
    };
    env.new_string(tagged)
        .map(JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

// --- APK self-update (fetch latest.json, verify the APK's minisign signature) --

/// The minisign public key releases are signed with — the SAME key the desktop
/// app and the legacy Tauri app use (see desktop/src/api.rs). One signature in
/// `latest.json` serves every platform.
const UPDATE_PUBKEY: &str = "RWR6dwLE3M1KiXJX7UfdVQtaQVSLUTrqF/K+Nvq9oLw+oJdvjbioh0p9";
/// The updater manifest, published on the latest GitHub release.
const UPDATE_MANIFEST_URL: &str =
    "https://github.com/ayozetr/yoink-app/releases/latest/download/latest.json";

/// Dotted-version "greater than" (a newer than b), mirroring the desktop.
fn is_newer(a: &str, b: &str) -> bool {
    let parse = |s: &str| -> Vec<u32> {
        s.trim_start_matches('v')
            .split('.')
            .map(|x| x.trim().parse().unwrap_or(0))
            .collect()
    };
    let (a, b) = (parse(a), parse(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

/// Verify `file` against `signature` (base64 of a minisign `.sig`, from
/// `latest.json`) using the embedded public key. Fail-closed. Mirrors the
/// desktop's verify_update_signature.
fn verify_apk_signature(file: &str, signature: &str) -> bool {
    use base64::Engine;
    use minisign_verify::{PublicKey, Signature};
    let Ok(sig_bytes) = base64::engine::general_purpose::STANDARD.decode(signature.trim()) else {
        return false;
    };
    let Ok(sig_text) = String::from_utf8(sig_bytes) else {
        return false;
    };
    let (Ok(pk), Ok(sig)) = (
        PublicKey::from_base64(UPDATE_PUBKEY),
        Signature::decode(&sig_text),
    ) else {
        return false;
    };
    let Ok(data) = std::fs::read(file) else {
        return false;
    };
    pk.verify(&data, &sig, false).is_ok()
}

/// Fetch `latest.json` and, if it names a newer version than `current` with an
/// `android-<abi>` asset, return `version␟url␟signature`. Empty otherwise.
async fn check_update(current: &str, abi: &str) -> String {
    let client = match reqwest::Client::builder()
        .user_agent("yoink-android")
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(20))
        .build()
    {
        Ok(c) => c,
        Err(_) => return String::new(),
    };
    let Ok(resp) = client.get(UPDATE_MANIFEST_URL).send().await else {
        return String::new();
    };
    let Ok(v) = resp.json::<serde_json::Value>().await else {
        return String::new();
    };
    let Some(version) = v.get("version").and_then(|x| x.as_str()) else {
        return String::new();
    };
    if !is_newer(version, current) {
        return String::new();
    }
    let target = format!("android-{abi}");
    let plat = v.get("platforms").and_then(|p| p.get(&target));
    let (Some(url), Some(sig)) = (
        plat.and_then(|p| p.get("url")).and_then(|x| x.as_str()),
        plat.and_then(|p| p.get("signature"))
            .and_then(|x| x.as_str()),
    ) else {
        return String::new();
    };
    format!("{}\u{1f}{url}\u{1f}{sig}", version.trim_start_matches('v'))
}

/// Called from Kotlin at startup (when update-checking is on): fetch the manifest
/// and, if a newer APK is published for this ABI, stash it for the UI banner and
/// return `version␟url␟signature` (so Kotlin can keep the url+signature for the
/// install). Empty when up to date or offline. Blocks on a tokio runtime.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeCheckUpdate<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    current: JString<'l>,
    abi: JString<'l>,
) -> jni::sys::jstring {
    let current: String = env.get_string(&current).map(Into::into).unwrap_or_default();
    let abi: String = env.get_string(&abi).map(Into::into).unwrap_or_default();
    let info = block_on(check_update(&current, &abi)).unwrap_or_default();
    if !info.is_empty() {
        if let Ok(mut u) = UPDATE_INFO.lock() {
            *u = Some(info.clone());
        }
    }
    // Record the outcome for the Settings update row, then wake the UI either way
    // so "Comprobando…" settles into "al día" or the new-version note.
    if let Ok(mut s) = UPDATE_STATUS.lock() {
        *s = Some(
            if info.is_empty() {
                "uptodate"
            } else {
                "available"
            }
            .to_string(),
        );
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
    env.new_string(info)
        .map(JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

/// Called from Kotlin when the "new version" notification is tapped: ask the UI
/// to surface the in-app update (jump to the Inicio banner).
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeShowUpdate<'l>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
) {
    SHOW_UPDATE.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin when the hardware Back button is pressed while an overlay
/// is open: ask the UI to close its top-most overlay on the next frame.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeBack<'l>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
) {
    BACK_PENDING.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin before installing a downloaded update APK: verify its
/// minisign signature against the embedded key. Returns true only on a valid
/// signature (fail-closed).
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeVerifyApk<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    path: JString<'l>,
    signature: JString<'l>,
) -> jboolean {
    let path: String = env.get_string(&path).map(Into::into).unwrap_or_default();
    let signature: String = env
        .get_string(&signature)
        .map(Into::into)
        .unwrap_or_default();
    (!path.is_empty() && !signature.is_empty() && verify_apk_signature(&path, &signature))
        as jboolean
}

/// Called from Kotlin when a live search finishes: stash the results (a JSON
/// array of {title,url,subtitle}) for the UI and wake it. Empty JSON clears.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeSearchResults<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    json: JString<'l>,
) {
    let json: String = env.get_string(&json).map(Into::into).unwrap_or_default();
    if let Ok(mut g) = SEARCH_RESULTS.lock() {
        *g = Some(json);
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin with one search result's thumbnail: the hit's url and
/// `width`×`height` RGBA8 pixels. Queued for the UI to upload as a texture.
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeSearchThumb<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    url: JString<'l>,
    width: jint,
    height: jint,
    pixels: JByteArray<'l>,
) {
    let url: String = match env.get_string(&url) {
        Ok(s) => s.into(),
        Err(_) => return,
    };
    let (w, h) = (width.max(0) as u32, height.max(0) as u32);
    let bytes = match env.convert_byte_array(&pixels) {
        Ok(b) => b,
        Err(_) => return,
    };
    if w == 0
        || h == 0
        || (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            != Some(bytes.len())
    {
        return;
    }
    if let Ok(mut g) = SEARCH_THUMBS.lock() {
        // A stale search's thumbnails are dropped by the UI; keep the queue short.
        if g.len() >= 32 {
            g.remove(0);
        }
        g.push((url, w, h, bytes));
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Android `eframe::App` wrapper around the shared UI + the JNI engine.
#[derive(Default)]
struct AndroidApp {
    screen: YoinkApp,
    engine: JniEngine,
}

impl eframe::App for AndroidApp {
    /// Paint the window behind the UI with the theme's own background, so the
    /// central area (outside the panels) follows light/dark instead of staying
    /// on eframe's fixed dark clear colour.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Inset the chrome out from under the system bars, using the heights
        // Kotlin pushed (pixels) and egui's current points-per-pixel.
        let ppp = ui.ctx().pixels_per_point().max(0.1);
        if let Ok(g) = INSETS_PX.lock() {
            self.screen.safe_top = g.0 / ppp;
            self.screen.safe_bottom = g.1 / ppp;
        }
        // A URL shared in from another app jumps us to Inicio with it prefilled.
        if let Ok(mut g) = SHARED_URL.lock() {
            if let Some(url) = g.take() {
                self.screen.open_shared_url(url);
            }
        }
        self.screen.ui(ui, &self.engine);
    }
}

mod fonts;

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    log::info!("android_main: arrancando eframe");
    // eframe 0.37 takes the AndroidApp via its own `android_app` field (it calls
    // winit's `with_android_app` internally); passing it through
    // `event_loop_builder` leaves `android_app` None and run_native errors out.
    let options = eframe::NativeOptions {
        android_app: Some(app),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Yoink",
        options,
        Box::new(|cc| {
            // Register Inter + Gloock so the UI matches the design (egui's
            // built-in fonts have no display face), then theme with Gloock titles.
            fonts::install(&cc.egui_ctx);
            // The SVG loader for the shared screen's icons (yoink_ui::icons).
            egui_extras::install_image_loaders(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, true, fonts::display());
            let _ = CTX.set(cc.egui_ctx.clone());
            Ok(Box::new(AndroidApp {
                screen: YoinkApp::new(fonts::display()),
                engine: Default::default(),
            }))
        }),
    );
}
