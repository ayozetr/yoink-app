// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! Spawns and supervises the `yoink-core` backend, so the native app is
//! self-contained (the Tauri shell used to do this). If a backend is already
//! serving the port — a developer's `cargo run` — it's reused untouched.

use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn responding() -> bool {
    TcpStream::connect(("127.0.0.1", crate::api::port())).is_ok()
}

/// The `yoink-core` binary: `YOINK_CORE`, else a sibling of this executable, else
/// on `PATH`.
fn locate() -> PathBuf {
    if let Ok(p) = std::env::var("YOINK_CORE") {
        if !p.is_empty() {
            return p.into();
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("yoink-core");
            if sibling.exists() {
                return sibling;
            }
            // Release builds run ONLY the sibling (or $YOINK_CORE) — never a binary
            // found by walking ancestor dirs or on PATH, which another user could
            // plant. The ancestor walk / PATH fallback is a dev-only convenience.
            #[cfg(not(debug_assertions))]
            return sibling;
            // Dev convenience: a `cargo build` of the desktop crate doesn't ship
            // yoink-core beside it — find the workspace's backend build by walking
            // up to `backend-rs/target/{release,debug}`.
            #[cfg(debug_assertions)]
            for anc in dir.ancestors() {
                for sub in [
                    "backend-rs/target/release/yoink-core",
                    "backend-rs/target/debug/yoink-core",
                ] {
                    let cand = anc.join(sub);
                    if cand.exists() {
                        return cand;
                    }
                }
            }
        }
    }
    "yoink-core".into()
}

/// Owns the spawned backend (if we started one) and stops it on drop. A
/// supervisor thread watches the port and respawns the backend if it dies, so a
/// mid-session crash recovers instead of leaving the app permanently unable to
/// reach its backend.
pub struct Backend {
    child: std::sync::Arc<std::sync::Mutex<Option<Child>>>,
    shutdown: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Wait up to ~8 s for the backend to start accepting connections.
fn await_ready() {
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline && !responding() {
        std::thread::sleep(Duration::from_millis(100));
    }
}

impl Backend {
    /// Start the backend unless one is already serving the port, then wait (up to
    /// ~8 s) for it to accept connections, and supervise it for the app's lifetime.
    pub fn ensure() -> Backend {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};

        // Reuse a dev backend untouched (and don't supervise someone else's).
        if responding() {
            return Backend {
                child: Arc::new(Mutex::new(None)),
                shutdown: Arc::new(AtomicBool::new(false)),
            };
        }

        let child = Arc::new(Mutex::new(spawn_backend()));
        await_ready();
        let shutdown = Arc::new(AtomicBool::new(false));

        // Supervisor: if the backend stops responding (crash/kill, or a first
        // spawn that failed), reap it and respawn so the app self-heals.
        let (c, sd) = (child.clone(), shutdown.clone());
        std::thread::spawn(move || {
            // Back off as consecutive respawns keep failing, so a missing or
            // crash-looping backend doesn't churn processes every 3s forever.
            // Healthy polling stays at 3s; the delay grows 3→6→…→60s while down
            // and resets the moment the backend answers again.
            let mut failures: u32 = 0;
            loop {
                let wait = (3u64 << failures.min(5)).min(60);
                std::thread::sleep(Duration::from_secs(wait));
                if sd.load(Ordering::Relaxed) {
                    break;
                }
                if responding() {
                    failures = 0;
                    continue;
                }
                {
                    let mut guard = match c.lock() {
                        Ok(g) => g,
                        Err(_) => break,
                    };
                    // Drop may have set shutdown (and killed the child) while we
                    // waited for the lock — re-check so we don't spawn an orphan
                    // after exit.
                    if sd.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Some(mut dead) = guard.take() {
                        let _ = dead.kill();
                        let _ = dead.wait(); // reap before replacing
                    }
                    *guard = spawn_backend();
                }
                await_ready();
                failures = failures.saturating_add(1);
            }
        });

        Backend { child, shutdown }
    }
}

/// Spawn a fresh `yoink-core` process (no port check — the caller decides).
/// Returns None if the binary couldn't be launched.
fn spawn_backend() -> Option<Child> {
    let bin = locate();
    let mut cmd = Command::new(&bin);
    // On Windows yoink-core is a console binary; without this it would pop a
    // console window behind the app. CREATE_NO_WINDOW keeps it hidden (and the
    // yt-dlp/ffmpeg children it spawns inherit no console either).
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    // Hold the backend's stdin open: its watchdog exits the moment this pipe
    // closes, so the backend dies with us even on a hard kill (when Drop can't
    // run) — the same trick the Tauri shell used.
    cmd.env("YOINK_STDIN_WATCHDOG", "1").stdin(Stdio::piped());
    // Point it at the bundled yt-dlp/ffmpeg if they sit beside the binary
    // (`.exe` on Windows), so it never depends on PATH or the search order.
    if let Some(dir) = bin.parent().filter(|d| !d.as_os_str().is_empty()) {
        let exe = std::env::consts::EXE_SUFFIX; // "" on unix, ".exe" on Windows
                                                // Windows ships yt-dlp as a onedir build under ytdlp/ (yt-dlp.exe +
                                                // _internal/, so it doesn't self-extract on every run); other targets
                                                // keep the single binary beside us. Prefer the onedir when present.
        let onedir = dir.join("ytdlp").join(format!("yt-dlp{exe}"));
        let ytdlp = if onedir.exists() {
            onedir
        } else {
            dir.join(format!("yt-dlp{exe}"))
        };
        if ytdlp.exists() {
            cmd.env("YOINK_YTDLP", ytdlp);
        }
        if dir.join(format!("ffmpeg{exe}")).exists() {
            cmd.env("YOINK_FFMPEG", dir);
        }
    }
    // Keep the child (incl. its stdin) alive for the app's lifetime.
    cmd.spawn().ok()
}

impl Backend {
    /// Stop the supervisor and kill the backend child (idempotent). Call this
    /// before `std::process::exit`, which skips `Drop` and would otherwise leak
    /// the child and keep the backend port held against a relaunch.
    pub fn shutdown(&self) {
        use std::sync::atomic::Ordering;
        self.shutdown.store(true, Ordering::Relaxed); // stop the supervisor respawning
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut c) = guard.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.shutdown();
    }
}
