// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.app.Application
import android.content.Context
import android.util.Log
import androidx.work.Constraints
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import java.util.Locale
import java.util.concurrent.TimeUnit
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
        // Restore the queue; downloads the last run left unfinished queue again
        // (they wait on the io worker until the engine below is ready).
        Queue.init(this)
        // Seed the UI language from the device locale (a saved choice overrides it).
        Engine.nativeLang(Locale.getDefault().language)
        // The system's dark mode, for the "System" theme (MainActivity keeps it current).
        Engine.nativeSystemDark(
            (resources.configuration.uiMode and android.content.res.Configuration.UI_MODE_NIGHT_MASK) ==
                android.content.res.Configuration.UI_MODE_NIGHT_YES,
        )
        // Restore saved preferences (theme, download defaults) into the UI.
        val yoinkPrefs = getSharedPreferences("yoink", Context.MODE_PRIVATE)
        val savedPrefs = yoinkPrefs.getString("prefs", null)
        if (!savedPrefs.isNullOrEmpty()) Engine.nativePrefs(savedPrefs)
        // Restore the aria2c setting (on by default; kicks off its lazy init).
        if (yoinkPrefs.getBoolean("aria2c_enabled", true)) Engine.setAria2c("1")
        // Restore the "detect copied links" opt-in, so onResume knows to peek.
        clipboardDetect = yoinkPrefs.getBoolean("clipboard_detect", false)
        // First launch: run the welcome + permissions onboarding (the UI reads
        // this on its first frame, before MainActivity's auto-prompts, which are
        // skipped until it's done).
        if (!yoinkPrefs.getBoolean("onboarding_done", false)) Engine.nativeOnboarding(true)
        // Show the saved download folder (or the default) in Settings.
        Engine.pushDownloadDir()
        // Restore the localized notification strings so a greeting that fires from
        // a cold process (the New Year alarm) reads in the user's language.
        Notifications.loadStrings(this)
        // Arm (or re-arm) the New Year greetings (Gregorian always; Lunar if the
        // app is in Chinese) for their next dates.
        NewYearReceiver.scheduleAll(this)
        // Let Settings / onboarding show whether we're exempt from battery
        // optimization (the background update check needs it on aggressive OEMs).
        Engine.pushBatteryState(this)
        // Schedule the periodic background check for a new release.
        scheduleUpdateCheck(this)
        Thread {
            try {
                // Sweep any per-download temp dirs a previous crash/kill orphaned.
                Engine.cleanupTempDirs()
                YoutubeDL.getInstance().init(this)
                FFmpeg.getInstance().init(this)
                // The yt-dlp bundled in the AAR is outdated vs YouTube, so pull a
                // fresh one (nightly tracks YouTube changes fastest). Links can't be
                // analyzed until this ends, so it runs at most once a day, and again
                // after the app itself updates (which may restore the bundled one).
                val prefs = getSharedPreferences("yoink", Context.MODE_PRIVATE)
                @Suppress("DEPRECATION")
                val appVersion = packageManager.getPackageInfo(packageName, 0).versionCode
                val lastUpdate = prefs.getLong("ytdlp_updated_at", 0L)
                val sameApp = prefs.getInt("ytdlp_updated_app", -1) == appVersion
                if (!sameApp || System.currentTimeMillis() - lastUpdate > YTDLP_UPDATE_EVERY_MS) {
                    Engine.report(0, "actualizando yt-dlp…")
                    val started = System.currentTimeMillis()
                    try {
                        val status = YoutubeDL.getInstance()
                            .updateYoutubeDL(this, YoutubeDL.UpdateChannel.NIGHTLY)
                        markYtdlpUpdated(this)
                        Engine.report(0, "yt-dlp: $status")
                    } catch (e: Exception) {
                        // Offline or GitHub down: the yt-dlp on disk still works.
                        Log.w("yoink", "yt-dlp update failed", e)
                        Engine.report(0, "yt-dlp: no se pudo actualizar")
                    }
                    Log.i("yoink", "yt-dlp update took ${System.currentTimeMillis() - started} ms")
                }
                Engine.ready = true
                Engine.pushAbout()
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

        // Schedule (idempotently) a periodic background check for a new release,
        // so the user can be notified without opening the app. ~8 h cadence, only
        // while connected; KEEP so a relaunch doesn't reset its timer. The worker
        // self-skips when notifications are off.
        fun scheduleUpdateCheck(ctx: Context) {
            val constraints = Constraints.Builder()
                .setRequiredNetworkType(NetworkType.CONNECTED)
                .build()
            val req = PeriodicWorkRequestBuilder<UpdateCheckWorker>(8, TimeUnit.HOURS)
                .setConstraints(constraints)
                .build()
            try {
                WorkManager.getInstance(ctx).enqueueUniquePeriodicWork(
                    "yoink-update-check",
                    ExistingPeriodicWorkPolicy.KEEP,
                    req,
                )
            } catch (t: Throwable) {
                Log.w("yoink", "scheduleUpdateCheck failed", t)
            }
        }

        // Whether the app's activity is currently in the foreground. Used to
        // suppress a finished/failed-download notification the user can already
        // see on screen (greetings and the update notice still show regardless).
        @Volatile
        var inForeground = false

        // Whether the native UI currently has a full-screen overlay open (terms/
        // licenses, folder browser, tag panel, onboarding past its first step).
        // Kept current by Engine.setOverlay; MainActivity's Back button reads it to
        // decide between closing the overlay and leaving the app.
        @Volatile
        var hasOverlay = false

        // Whether to auto-detect a copied link on resume (opt-in). Persisted in
        // SharedPreferences ("clipboard_detect"), restored above, kept in sync by
        // Engine.setClipboardDetect.
        @Volatile
        var clipboardDetect = false

        // The last clipboard URL we auto-suggested, so onResume doesn't re-offer
        // the same link every time the app comes back to the foreground.
        @Volatile
        var lastClipboardUrl: String? = null

        // Note a successful yt-dlp update, so the startup one waits a day.
        fun markYtdlpUpdated(ctx: Context) {
            @Suppress("DEPRECATION")
            val appVersion = ctx.packageManager.getPackageInfo(ctx.packageName, 0).versionCode
            ctx.getSharedPreferences("yoink", Context.MODE_PRIVATE).edit()
                .putLong("ytdlp_updated_at", System.currentTimeMillis())
                .putInt("ytdlp_updated_app", appVersion)
                .apply()
        }

        // How often the startup yt-dlp update runs at most.
        private const val YTDLP_UPDATE_EVERY_MS = 24L * 60 * 60 * 1000
    }
}
