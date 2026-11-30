// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.app.Application
import android.content.Context
import android.util.Log
import java.util.Locale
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
        // Hand the native UI the system-bar heights so it insets its chrome out
        // from under them (a NativeActivity surface fills the whole window, and
        // Android's forced edge-to-edge reports no content-rect insets). Reading
        // the framework dimens is the portable way to get these without a window.
        Engine.nativeInsets(barHeightPx("status_bar_height"), barHeightPx("navigation_bar_height"))
        // Load the persisted download history and hand it to the UI.
        History.init(this)
        // Seed the UI language from the device locale (a saved choice overrides it).
        Engine.nativeLang(Locale.getDefault().language)
        // Restore saved preferences (theme, download defaults) into the UI.
        val savedPrefs = getSharedPreferences("yoink", Context.MODE_PRIVATE).getString("prefs", null)
        if (!savedPrefs.isNullOrEmpty()) Engine.nativePrefs(savedPrefs)
        // Show the saved download folder (or the default) in Settings.
        Engine.pushDownloadDir()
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

    // The height (px) of a framework system bar, from its platform dimen
    // resource, or 0 if the device doesn't define it.
    private fun barHeightPx(resName: String): Int {
        val id = resources.getIdentifier(resName, "dimen", "android")
        return if (id > 0) resources.getDimensionPixelSize(id) else 0
    }

    companion object {
        lateinit var appContext: Application
    }
}
