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
use jni::sys::{jboolean, jint, JNI_VERSION_1_6};
use jni::{JNIEnv, JavaVM};
use std::sync::{Mutex, OnceLock};
use yoink_ui::{
    theme, DownloadEngine, DownloadRequest, HistoryEntry, QueueItem, VideoInfo, YoinkApp,
};

/// Cached JVM and a global ref to the Kotlin `Engine` class, captured in
/// `JNI_OnLoad` (the one place `FindClass` resolves app classes correctly).
static JVM: OnceLock<JavaVM> = OnceLock::new();
static ENGINE_CLASS: OnceLock<GlobalRef> = OnceLock::new();
/// Progress lines pushed by `nativeProgress`, read by the UI each frame.
static PROGRESS: Mutex<Vec<String>> = Mutex::new(Vec::new());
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
) {
    let title: String = env.get_string(&title).map(Into::into).unwrap_or_default();
    let uploader: String = env.get_string(&uploader).map(Into::into).unwrap_or_default();
    let result = if ok != 0 {
        Ok(VideoInfo {
            title,
            uploader,
            duration: format_duration(duration),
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
    if w == 0 || h == 0 || bytes.len() != (w as usize) * (h as usize) * 4 {
        return;
    }
    if let Ok(mut g) = THUMB.lock() {
        *g = Some((w, h, bytes));
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin with the whole download history, newest first: records
/// separated by U+001E, each one `title U+001F subtitle`.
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
    let entries: Vec<HistoryEntry> = text
        .split('\u{1e}')
        .filter(|r| !r.is_empty())
        .map(|rec| {
            let mut f = rec.split('\u{1f}');
            HistoryEntry {
                title: f.next().unwrap_or("").to_string(),
                subtitle: f.next().unwrap_or("").to_string(),
            }
        })
        .collect();
    if let Ok(mut h) = HISTORY.lock() {
        *h = entries;
    }
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Called from Kotlin whenever the queue changes, newest first: records
/// separated by U+001E, each one `title U+001F detail U+001F percent`.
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
    let items: Vec<QueueItem> = text
        .split('\u{1e}')
        .filter(|r| !r.is_empty())
        .map(|rec| {
            let mut f = rec.split('\u{1f}');
            let title = f.next().unwrap_or("").to_string();
            let detail = f.next().unwrap_or("").to_string();
            let percent = f.next().unwrap_or("0").parse().unwrap_or(0);
            QueueItem {
                title,
                detail,
                percent,
            }
        })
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
    let (Ok(url), Ok(quality), Ok(container), Ok(afmt), Ok(abr)) = (
        env.new_string(req.url),
        env.new_string(req.video_quality),
        env.new_string(req.container),
        env.new_string(req.audio_format),
        env.new_string(req.audio_bitrate),
    ) else {
        return;
    };
    // SAFETY: the global ref holds a valid jclass for the app's Engine class.
    let class = unsafe { JClass::from_raw(engine.as_raw()) };
    let res = env.call_static_method(
        &class,
        "startDownload",
        "(Ljava/lang/String;ZLjava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;ZZZ)V",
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
fn run_autotag(path: &str, source: &str, want_lyrics: bool) -> String {
    use yoink_tag::{
        embed_lyrics, fetch_cover, fetch_lyrics, guess_from_filename, probe_duration,
        search_catalogue, write_lrc, write_tags, ApplyFields,
    };
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(_) => return String::new(),
    };
    rt.block_on(async move {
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
        if ca.is_empty() {
            ct
        } else {
            format!("{ca} - {ct}")
        }
    })
}

/// Called from Kotlin's download thread after an audio file lands, to tag it
/// (blocking; see `run_autotag`). Returns the matched `artist - title` or "".
#[no_mangle]
pub extern "system" fn Java_com_yoink_android_Engine_nativeAutotag<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    path: JString<'l>,
    source: JString<'l>,
    want_lyrics: jboolean,
) -> jni::sys::jstring {
    let path: String = env.get_string(&path).map(Into::into).unwrap_or_default();
    let source: String = env.get_string(&source).map(Into::into).unwrap_or_default();
    if path.is_empty() {
        return std::ptr::null_mut();
    }
    let source = if source.is_empty() {
        "auto".to_string()
    } else {
        source
    };
    let status = run_autotag(&path, &source, want_lyrics != 0);
    match env.new_string(status) {
        Ok(s) => s.into_raw(),
        Err(_) => std::ptr::null_mut(),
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
            theme::apply(&cc.egui_ctx, true, egui::FontFamily::Proportional);
            let _ = CTX.set(cc.egui_ctx.clone());
            Ok(Box::new(AndroidApp::default()))
        }),
    );
}
