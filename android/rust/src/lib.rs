// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
//
// Yoink Android skeleton. The egui UI (this crate) renders the app and, on
// "Descargar", calls up into the Kotlin `Engine.startDownload(url)` via JNI.
// `Engine` runs youtubedl-android off-thread and streams progress back down
// into `nativeProgress`, which this crate shows in the UI. This wires together
// the two things proved in isolation: egui-on-Android and the JNI progress loop.

use eframe::egui;
use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::{jint, JNI_VERSION_1_6};
use jni::{JNIEnv, JavaVM};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Cached JVM and a global ref to the Kotlin `Engine` class, captured in
/// `JNI_OnLoad` (the one place `FindClass` resolves app classes correctly).
static JVM: OnceLock<JavaVM> = OnceLock::new();
static ENGINE_CLASS: OnceLock<GlobalRef> = OnceLock::new();
/// Progress lines pushed by `nativeProgress`, drained by the egui frame.
static PROGRESS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn push_progress(line: String) {
    if let Ok(mut v) = PROGRESS.lock() {
        v.push(line);
        if v.len() > 500 {
            let overflow = v.len() - 500;
            v.drain(0..overflow);
        }
    }
}

/// Captured once by the JVM when the library loads. Running on the loader's
/// (Java) thread, `find_class` sees the app class loader.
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

#[derive(Default)]
struct YoinkApp {
    url: String,
}

impl eframe::App for YoinkApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(40.0);
            ui.heading("Yoink · Android (esqueleto)");
            ui.label("egui (Rust) → youtubedl-android (Java) por JNI");
            ui.separator();

            ui.horizontal(|ui| {
                ui.label("URL:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.url)
                        .hint_text("https://…")
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(8.0);
            if ui.button("⬇  Descargar").clicked() && !self.url.trim().is_empty() {
                let url = self.url.trim().to_string();
                push_progress(format!("[  0%] solicitado: {url}"));
                trigger_download(&url);
            }

            ui.add_space(12.0);
            ui.separator();
            ui.label("Progreso (desde el motor):");
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if let Ok(v) = PROGRESS.lock() {
                        for line in v.iter() {
                            ui.monospace(line);
                        }
                    }
                });
        });
        // Poll the shared progress buffer while a download runs.
        ctx.request_repaint_after(Duration::from_millis(200));
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid;

    log::info!("android_main: arrancando eframe");
    let options = eframe::NativeOptions {
        event_loop_builder: Some(Box::new(move |builder| {
            builder.with_android_app(app);
        })),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Yoink",
        options,
        Box::new(|_cc| Ok(Box::new(YoinkApp {
            url: String::new(),
        }))),
    );
}
