// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.app.Application
import android.util.Log
import com.yausername.ffmpeg.FFmpeg
import com.yausername.youtubedl_android.YoutubeDL

// Initializes youtubedl-android once, on a background thread (it unpacks the
// bundled Python + yt-dlp on first launch). Holds the app context for Engine.
class App : Application() {
    override fun onCreate() {
        super.onCreate()
        appContext = this
        // NativeActivity dlopen()s the lib for its native entry point, which does
        // NOT run JNI_OnLoad. Load it here via System.loadLibrary so JNI_OnLoad
        // runs and the Rust side caches the JVM + the Engine class for callbacks.
        System.loadLibrary("yoink_android")
        Thread {
            try {
                YoutubeDL.getInstance().init(this)
                FFmpeg.getInstance().init(this)
                // The yt-dlp bundled in the AAR is outdated vs YouTube, so pull a
                // fresh one on startup (nightly tracks YouTube changes fastest).
                Engine.report(0, "actualizando yt-dlp…")
                val status = YoutubeDL.getInstance()
                    .updateYoutubeDL(this, YoutubeDL.UpdateChannel.NIGHTLY)
                Engine.report(0, "yt-dlp: $status")
                Engine.ready = true
                Engine.report(0, "motor listo (yt-dlp + ffmpeg)")
            } catch (e: Exception) {
                Log.e("yoink", "init youtubedl-android failed", e)
                Engine.report(-1, "init motor falló: ${e.message}")
            }
        }.start()
    }

    companion object {
        lateinit var appContext: Application
    }
}
