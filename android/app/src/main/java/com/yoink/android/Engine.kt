// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.os.Environment
import android.util.Log
import com.yausername.youtubedl_android.YoutubeDL
import com.yausername.youtubedl_android.YoutubeDLRequest
import java.io.File
import java.util.concurrent.Executors

// The download engine, called from Rust (Engine.startDownload) and reporting
// progress back to Rust (nativeProgress). youtubedl-android does the real work.
object Engine {
    @Volatile
    var ready = false

    private val io = Executors.newSingleThreadExecutor()
    // Metadata lookups run off their own thread so analyzing a link never queues
    // behind an in-flight download.
    private val meta = Executors.newSingleThreadExecutor()

    // Implemented in Rust (libyoink_android.so).
    @JvmStatic
    external fun nativeProgress(pct: Int, line: String)

    // Hands the Rust UI the system-bar heights (px) so it can inset its chrome
    // out from under the status/navigation bars (see App.onCreate).
    @JvmStatic
    external fun nativeInsets(statusPx: Int, navPx: Int)

    // Hands the Rust UI a URL shared into Yoink from another app (ACTION_SEND);
    // the UI jumps to Inicio with it prefilled (see MainActivity).
    @JvmStatic
    external fun nativeSharedUrl(url: String)

    // Hands the Rust UI a finished metadata lookup. On failure ok=false and
    // title carries the error message (see requestInfo).
    @JvmStatic
    external fun nativeInfo(ok: Boolean, title: String, uploader: String, durationSec: Int, thumbnail: String)

    // Convenience so Kotlin-side events also surface in the UI.
    fun report(pct: Int, line: String) {
        try {
            nativeProgress(pct, line)
        } catch (t: Throwable) {
            Log.e("yoink", "nativeProgress failed", t)
        }
    }

    // Blocks until the engine finishes its one-time init (unpacking Python +
    // updating yt-dlp), or the timeout. Analysis fired at share/launch time
    // would otherwise race that init and fail.
    private fun waitUntilReady(timeoutMs: Long = 45_000): Boolean {
        val deadline = System.currentTimeMillis() + timeoutMs
        while (!ready && System.currentTimeMillis() < deadline) {
            try {
                Thread.sleep(200)
            } catch (e: InterruptedException) {
                return ready
            }
        }
        return ready
    }

    // Called from Rust when a link needs analyzing (metadata card on Inicio).
    @JvmStatic
    fun requestInfo(url: String) {
        meta.execute {
            if (!waitUntilReady()) {
                nativeInfoSafe(false, "el motor aún no está listo", "", 0, "")
                return@execute
            }
            try {
                val info = YoutubeDL.getInstance().getInfo(url)
                nativeInfoSafe(
                    true,
                    info.title ?: "",
                    info.uploader ?: "",
                    info.duration,
                    info.thumbnail ?: "",
                )
            } catch (e: Exception) {
                Log.e("yoink", "getInfo failed", e)
                nativeInfoSafe(false, "no se pudo analizar el enlace", "", 0, "")
            }
        }
    }

    private fun nativeInfoSafe(ok: Boolean, title: String, uploader: String, dur: Int, thumb: String) {
        try {
            nativeInfo(ok, title, uploader, dur, thumb)
        } catch (t: Throwable) {
            Log.e("yoink", "nativeInfo failed", t)
        }
    }

    // Called from Rust when the user taps "Descargar".
    @JvmStatic
    fun startDownload(url: String) {
        io.execute {
            if (!ready) {
                report(-1, "el motor aún no está listo, prueba en unos segundos")
                return@execute
            }
            try {
                val dir = File(
                    Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS),
                    "Yoink",
                )
                dir.mkdirs()
                val req = YoutubeDLRequest(url)
                req.addOption("-o", dir.absolutePath + "/%(title)s.%(ext)s")
                req.addOption("-f", "best")
                report(0, "iniciando: $url")
                YoutubeDL.getInstance().execute(req) { progress, _, line ->
                    val pct = progress.toInt()
                    report(pct, if (line.isNullOrBlank()) "descargando…" else line)
                }
                report(100, "completado → ${dir.absolutePath}")
            } catch (e: Exception) {
                Log.e("yoink", "download failed", e)
                report(-1, "error: ${e.message}")
            }
        }
    }
}
