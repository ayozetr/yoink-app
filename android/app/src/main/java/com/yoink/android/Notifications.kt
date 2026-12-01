// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import java.util.Calendar
import java.util.concurrent.atomic.AtomicInteger

// System notifications for a finished/failed download, a newer release, and the
// seasonal greetings. The UI's "Notifications" toggle gates only the download and
// update ones (persisted in the "yoink" prefs); the greetings post regardless
// (respectToggle = false). On Android 13+ POST_NOTIFICATIONS is also required, so
// posting is a no-op until the user grants it. The text is localized by the app
// itself: Rust pushes the strings in the UI's language via
// Engine.setNotificationStrings, so a notification reads in the user's language
// (Spanish defaults until the first push). Uses the platform Notification APIs.
object Notifications {
    private const val CHANNEL_ID = "yoink"
    private val nextId = AtomicInteger(4100)

    // Intent extra set on the "new version" notification, so a tap opens the app
    // and jumps to the in-app update instead of just the home screen.
    const val EXTRA_SHOW_UPDATE = "yoink_show_update"

    // Localized strings pushed from Rust (Spanish defaults as a fallback).
    @Volatile private var sDownloadDone = "Descarga completada"
    @Volatile private var sDownloadFailed = "Descarga fallida"
    @Volatile private var sUpdateTitle = "Nueva versión"
    @Volatile private var sUpdateBody = "Toca para actualizar Yoink"
    @Volatile private var sNewYearTitle = "¡Feliz año nuevo!"
    @Volatile private var sNewYearBody = "El equipo de Yoink te desea un gran {year} 🎉"
    @Volatile private var sLunarTitle = "新年快乐！"
    @Volatile private var sLunarBody = "Yoink 团队祝你新春快乐，万事如意！🎉"
    @Volatile private var sDiwaliTitle = "दिवाली की शुभकामनाएं!"
    @Volatile private var sDiwaliBody = "Yoink टीम की ओर से आपको दिवाली की हार्दिक शुभकामनाएं 🎉✨"
    @Volatile private var sDownloading = "Descargando"
    // Whether the Lunar New Year (Chinese/Korean) and Diwali (Hindi) greetings
    // also apply, by the app's language.
    @Volatile var lunarApplies = false
        private set
    @Volatile var diwaliApplies = false
        private set

    // Fed by Engine.setNotificationStrings: a U+001F-joined list from the UI, in
    // the order the Rust side builds it (done, failed, update title/body, new
    // year title/body, lunar title/body, diwali title/body, lunar flag, diwali
    // flag). Persisted so a notification that fires from a cold process (a New
    // Year alarm) still reads in the user's language; then the culture-specific
    // alarms are re-evaluated for the current language.
    fun setStrings(ctx: Context, blob: String) {
        parse(blob)
        ctx.getSharedPreferences("yoink", Context.MODE_PRIVATE)
            .edit().putString("notif_strings", blob).apply()
        NewYearReceiver.scheduleCultural(ctx)
    }

    // Restore the persisted strings into memory (App.onCreate, before any
    // notification can fire without the UI having run this process).
    fun loadStrings(ctx: Context) {
        ctx.getSharedPreferences("yoink", Context.MODE_PRIVATE)
            .getString("notif_strings", null)
            ?.let { parse(it) }
    }

    private fun parse(blob: String) {
        val f = blob.split('\u001f')
        f.getOrNull(0)?.takeIf { it.isNotEmpty() }?.let { sDownloadDone = it }
        f.getOrNull(1)?.takeIf { it.isNotEmpty() }?.let { sDownloadFailed = it }
        f.getOrNull(2)?.takeIf { it.isNotEmpty() }?.let { sUpdateTitle = it }
        f.getOrNull(3)?.takeIf { it.isNotEmpty() }?.let { sUpdateBody = it }
        f.getOrNull(4)?.takeIf { it.isNotEmpty() }?.let { sNewYearTitle = it }
        f.getOrNull(5)?.takeIf { it.isNotEmpty() }?.let { sNewYearBody = it }
        f.getOrNull(6)?.takeIf { it.isNotEmpty() }?.let { sLunarTitle = it }
        f.getOrNull(7)?.takeIf { it.isNotEmpty() }?.let { sLunarBody = it }
        f.getOrNull(8)?.takeIf { it.isNotEmpty() }?.let { sDiwaliTitle = it }
        f.getOrNull(9)?.takeIf { it.isNotEmpty() }?.let { sDiwaliBody = it }
        lunarApplies = f.getOrNull(10) == "1"
        diwaliApplies = f.getOrNull(11) == "1"
        f.getOrNull(12)?.takeIf { it.isNotEmpty() }?.let { sDownloading = it }
    }

    fun enabled(ctx: Context): Boolean =
        ctx.getSharedPreferences("yoink", Context.MODE_PRIVATE).getBoolean("notifications", true)

    fun setEnabled(ctx: Context, on: Boolean) {
        ctx.getSharedPreferences("yoink", Context.MODE_PRIVATE)
            .edit().putBoolean("notifications", on).apply()
    }

    private fun ensureChannel(ctx: Context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val mgr = ctx.getSystemService(NotificationManager::class.java) ?: return
            if (mgr.getNotificationChannel(CHANNEL_ID) == null) {
                val ch = NotificationChannel(CHANNEL_ID, "Yoink", NotificationManager.IMPORTANCE_DEFAULT)
                mgr.createNotificationChannel(ch)
            }
        }
    }

    // A quiet, low-importance channel for the ongoing download-progress
    // notification (the foreground service), so it doesn't buzz on every update.
    private const val PROGRESS_CHANNEL_ID = "yoink_progress"

    private fun ensureProgressChannel(ctx: Context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val mgr = ctx.getSystemService(NotificationManager::class.java) ?: return
            if (mgr.getNotificationChannel(PROGRESS_CHANNEL_ID) == null) {
                val ch = NotificationChannel(PROGRESS_CHANNEL_ID, "Yoink", NotificationManager.IMPORTANCE_LOW)
                ch.setShowBadge(false)
                mgr.createNotificationChannel(ch)
            }
        }
    }

    // The ongoing "downloading" notification shown by DownloadService while the
    // queue runs. `count` > 1 appends how many are in flight; `indeterminate`
    // shows a spinning bar (resolving / post-processing) vs a percent bar.
    fun progressNotification(
        ctx: Context,
        title: String,
        percent: Int,
        indeterminate: Boolean,
        count: Int,
    ): Notification {
        ensureProgressChannel(ctx)
        val heading = if (count > 1) "$sDownloading ($count)" else sDownloading
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(ctx, PROGRESS_CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(ctx)
        }
        builder.setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(heading)
            .setContentText(title)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setProgress(100, percent.coerceIn(0, 100), indeterminate)
        contentIntent(ctx, false)?.let { builder.setContentIntent(it) }
        return builder.build()
    }

    fun ongoingFor(ctx: Context, a: Queue.Active): Notification =
        progressNotification(ctx, a.title, a.percent, a.indeterminate, a.count)

    fun ongoingFromQueue(ctx: Context): Notification {
        val a = Queue.activeSummary()
        return if (a != null) ongoingFor(ctx, a) else progressNotification(ctx, "", 0, true, 0)
    }

    // Build the tap intent: open the app, optionally flagged to show the update.
    private fun contentIntent(ctx: Context, showUpdate: Boolean): PendingIntent? {
        val launch = ctx.packageManager.getLaunchIntentForPackage(ctx.packageName) ?: return null
        if (showUpdate) {
            launch.putExtra(EXTRA_SHOW_UPDATE, true)
            launch.flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP
        }
        var flags = PendingIntent.FLAG_UPDATE_CURRENT
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            flags = flags or PendingIntent.FLAG_IMMUTABLE
        }
        // A distinct request code per kind, so the update extra isn't overwritten.
        val req = if (showUpdate) 1 else 0
        return PendingIntent.getActivity(ctx, req, launch, flags)
    }

    // `respectToggle` is true for the download/update notifications the user can
    // switch off; the seasonal greetings pass false so the little detail reaches
    // everyone regardless of the toggle (the OS permission still applies).
    private fun post(
        ctx: Context,
        title: String,
        text: String,
        showUpdate: Boolean,
        respectToggle: Boolean = true,
    ) {
        if (respectToggle && !enabled(ctx)) return
        ensureChannel(ctx)
        val mgr = ctx.getSystemService(NotificationManager::class.java) ?: return
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(ctx, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(ctx)
        }
        builder.setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(text)
            .setAutoCancel(true)
        contentIntent(ctx, showUpdate)?.let { builder.setContentIntent(it) }
        try {
            mgr.notify(nextId.getAndIncrement(), builder.build())
        } catch (_: Throwable) {
            // Missing POST_NOTIFICATIONS (Android 13+): nothing to show, no crash.
        }
    }

    fun downloadDone(ctx: Context, title: String) {
        // No point pinging about a download the user is watching finish on screen.
        if (App.inForeground) return
        post(ctx, sDownloadDone, title, false)
    }

    fun downloadFailed(ctx: Context, title: String) {
        if (App.inForeground) return
        post(ctx, sDownloadFailed, title, false)
    }

    fun updateAvailable(ctx: Context, version: String) {
        post(ctx, "$sUpdateTitle $version", sUpdateBody, true)
    }

    // The Gregorian New Year greeting (fired by NewYearReceiver around 23:55 on
    // Dec 31). The year comes from the phone's own clock, shown at most once per
    // new year. In December the coming year is current+1; if the alarm slips a
    // few minutes past midnight we're already in January, so current year is it.
    fun newYear(ctx: Context) {
        loadStrings(ctx)
        val cal = Calendar.getInstance()
        val year = if (cal.get(Calendar.MONTH) == Calendar.DECEMBER) {
            cal.get(Calendar.YEAR) + 1
        } else {
            cal.get(Calendar.YEAR)
        }
        val prefs = ctx.getSharedPreferences("yoink", Context.MODE_PRIVATE)
        if (prefs.getInt("newyear_shown", 0) == year) return
        post(ctx, sNewYearTitle, sNewYearBody.replace("{year}", year.toString()), false, respectToggle = false)
        prefs.edit().putInt("newyear_shown", year).apply()
    }

    // The Lunar New Year (春节) greeting, only for a Chinese-language app. Fired by
    // NewYearReceiver on the eve of the lunar new year; shown at most once a year
    // (keyed by the Gregorian year it lands in).
    fun lunarNewYear(ctx: Context) {
        loadStrings(ctx)
        if (!lunarApplies) return
        // The lunar new year (and its eve) always falls in late Jan / Feb, so the
        // Gregorian year is a stable once-a-year key either side of midnight.
        val year = Calendar.getInstance().get(Calendar.YEAR)
        val prefs = ctx.getSharedPreferences("yoink", Context.MODE_PRIVATE)
        if (prefs.getInt("lunar_shown", 0) == year) return
        post(ctx, sLunarTitle, sLunarBody, false, respectToggle = false)
        prefs.edit().putInt("lunar_shown", year).apply()
    }

    // Diwali greeting (fired on the Diwali evening), only for a Hindi-language app.
    fun diwali(ctx: Context) {
        loadStrings(ctx)
        if (!diwaliApplies) return
        val year = Calendar.getInstance().get(Calendar.YEAR)
        val prefs = ctx.getSharedPreferences("yoink", Context.MODE_PRIVATE)
        if (prefs.getInt("diwali_shown", 0) == year) return
        post(ctx, sDiwaliTitle, sDiwaliBody, false, respectToggle = false)
        prefs.edit().putInt("diwali_shown", year).apply()
    }
}
