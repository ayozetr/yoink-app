// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
//
// Android entry point + platform glue. The UI itself now lives in the shared
// `yoink-ui` crate; this file only provides the Android-specific `eframe::App`
// wrapper and the JNI bridge to the Kotlin `Engine` (youtubedl-android):
//   UI "Descargar" -> JniEngine::start_download -> (JNI) Engine.startDownload
//   Engine.nativeProgress -> (JNI) push into PROGRESS -> JniEngine::progress_lines -> UI

use eframe::egui;
use jni::objects::{GlobalRef, JClass, JString, JValue};
use jni::sys::{jint, JNI_VERSION_1_6};
use jni::{JNIEnv, JavaVM};
use std::sync::{Mutex, OnceLock};
use yoink_ui::{theme, DownloadEngine, YoinkApp};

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
    fn start_download(&self, url: &str) {
        trigger_download(url);
    }
    fn progress_lines(&self) -> Vec<String> {
        PROGRESS.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

/// Captured once when the library loads, on the loader's (Java) thread, where
/// `find_class` sees the app class loader.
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

/// Ask the Kotlin engine to start a download. Runs on the egui thread.
fn trigger_download(url: &str) {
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
        "startDownload",
        "(Ljava/lang/String;)V",
        &[JValue::Object(&jurl)],
    );
    if res.is_err() {
        push_progress("[ERR] fallo al invocar Engine.startDownload".into());
    }
}

/// Android `eframe::App` wrapper around the shared UI + the JNI engine.
#[derive(Default)]
struct AndroidApp {
    screen: YoinkApp,
    engine: JniEngine,
}

impl eframe::App for AndroidApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Inset the chrome out from under the system bars, using the heights
        // Kotlin pushed (pixels) and egui's current points-per-pixel.
        let ppp = ui.ctx().pixels_per_point().max(0.1);
        if let Ok(g) = INSETS_PX.lock() {
            self.screen.safe_top = g.0 / ppp;
            self.screen.safe_bottom = g.1 / ppp;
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
            Ok(Box::new(AndroidApp::default()))
        }),
    );
}
