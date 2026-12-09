// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! System tray icon. On Linux the tray needs a GTK main loop; on Windows it needs
//! a Win32 message pump. Neither can share eframe's winit loop, so the tray runs
//! on its own thread and talks to the UI over a channel. A build failure (no tray
//! in the session) is swallowed — the app runs fine without a tray, and the UI
//! only hides-to-tray once it has seen a `Ready`, so the window is never trapped.

/// What the tray asks the UI to do.
// The tray exists only on Linux and Windows; elsewhere `spawn` is a no-op and
// these variants are never constructed.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "windows")),
    allow(dead_code)
)]
pub enum TrayMsg {
    /// The tray icon was created successfully — hiding-to-tray is now safe.
    Ready,
    Show,
    Quit,
}

/// Decode the bundled PNG into a tray icon (a 1×1 transparent fallback on error).
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn icon() -> tray_icon::Icon {
    let img = image::load_from_memory(include_bytes!("../assets/icon.png"))
        .map(|i| i.to_rgba8())
        .unwrap_or_default();
    let (w, h) = (img.width(), img.height());
    tray_icon::Icon::from_rgba(img.into_raw(), w, h)
        .unwrap_or_else(|_| tray_icon::Icon::from_rgba(vec![0, 0, 0, 0], 1, 1).unwrap())
}

/// Name of the GTK/tray thread, used to scope the panic hook below to it alone.
#[cfg(target_os = "linux")]
const TRAY_THREAD: &str = "yoink-tray";

#[cfg(target_os = "linux")]
pub fn spawn(tx: std::sync::mpsc::Sender<TrayMsg>, show_label: String, quit_label: String) {
    // Building the tray touches libayatana-appindicator through a C-binding crate
    // whose lazy `dlopen` *panics* (instead of returning an error) when the host
    // can't load appindicator/libdbusmenu — e.g. a glib mismatch between the libs
    // bundled in the AppImage and a bleeding-edge host's `libdbusmenu-glib`. That
    // escapes the `Result` guards below, so install a panic hook (once) that
    // swallows panics coming *only* from the named tray thread: the app runs fine
    // without a tray, and other threads' panics still surface normally.
    static TRAY_HOOK: std::sync::Once = std::sync::Once::new();
    TRAY_HOOK.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if std::thread::current().name() == Some(TRAY_THREAD) {
                return;
            }
            prev(info);
        }));
    });

    let _ = std::thread::Builder::new()
        .name(TRAY_THREAD.into())
        .spawn(move || {
            if gtk::init().is_err() {
                return;
            }
            use tray_icon::menu::{Menu, MenuEvent, MenuItem};
            use tray_icon::TrayIconBuilder;

            let menu = Menu::new();
            let show = MenuItem::new(&show_label, true, None);
            let quit = MenuItem::new(&quit_label, true, None);
            let _ = menu.append(&show);
            let _ = menu.append(&quit);

            let Ok(_tray) = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("Yoink")
                .with_icon(icon())
                .build()
            else {
                return;
            };
            let _ = tx.send(TrayMsg::Ready);

            let (show_id, quit_id) = (show.id().clone(), quit.id().clone());
            glib::timeout_add_local(std::time::Duration::from_millis(200), move || {
                while let Ok(ev) = MenuEvent::receiver().try_recv() {
                    if ev.id == show_id {
                        let _ = tx.send(TrayMsg::Show);
                    } else if ev.id == quit_id {
                        let _ = tx.send(TrayMsg::Quit);
                    }
                }
                glib::ControlFlow::Continue
            });

            gtk::main();
        });
}

/// Windows tray: tray-icon needs no GTK here, just a thread that owns the icon's
/// hidden message window and pumps its Win32 messages. Menu/icon events arrive on
/// tray-icon's global channels, which we drain after each dispatched message.
#[cfg(target_os = "windows")]
pub fn spawn(tx: std::sync::mpsc::Sender<TrayMsg>, show_label: String, quit_label: String) {
    let _ = std::thread::Builder::new()
        .name("yoink-tray".into())
        .spawn(move || {
            use tray_icon::menu::{Menu, MenuEvent, MenuItem};
            use tray_icon::{TrayIconBuilder, TrayIconEvent};
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                DispatchMessageW, GetMessageW, TranslateMessage, MSG,
            };

            let menu = Menu::new();
            let show = MenuItem::new(&show_label, true, None);
            let quit = MenuItem::new(&quit_label, true, None);
            let _ = menu.append(&show);
            let _ = menu.append(&quit);

            // The TrayIcon must stay alive for the lifetime of the pump; a drop
            // removes the icon. Its hidden window is created on this thread, so its
            // messages are delivered to this thread's queue.
            let Ok(_tray) = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("Yoink")
                .with_icon(icon())
                .build()
            else {
                return;
            };
            let _ = tx.send(TrayMsg::Ready);

            let (show_id, quit_id) = (show.id().clone(), quit.id().clone());
            let drain = |tx: &std::sync::mpsc::Sender<TrayMsg>| {
                while let Ok(ev) = MenuEvent::receiver().try_recv() {
                    if ev.id == show_id {
                        let _ = tx.send(TrayMsg::Show);
                    } else if ev.id == quit_id {
                        let _ = tx.send(TrayMsg::Quit);
                    }
                }
                // A left-click / double-click on the icon also reopens the window.
                while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                    if let TrayIconEvent::DoubleClick { .. } = ev {
                        let _ = tx.send(TrayMsg::Show);
                    }
                }
            };

            let mut msg: MSG = unsafe { std::mem::zeroed() };
            loop {
                let r = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
                if r <= 0 {
                    break; // 0 = WM_QUIT, -1 = error
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                drain(&tx);
            }
        });
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn spawn(_tx: std::sync::mpsc::Sender<TrayMsg>, _show_label: String, _quit_label: String) {}
