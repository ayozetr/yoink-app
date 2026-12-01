// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.os.Build
import java.util.Locale
import java.util.concurrent.atomic.AtomicInteger

// System notifications for a finished download and a newer release. The UI's
// "Notifications" toggle gates these (persisted in the "yoink" prefs, pushed from
// Rust via Engine.setNotifications); on Android 13+ POST_NOTIFICATIONS is also
// required, so posting is a no-op until the user grants it. Uses the platform
// Notification APIs (no androidx) and picks Es/En by the device locale, matching
// the rest of the Kotlin layer.
object Notifications {
    private const val CHANNEL_ID = "yoink"
    private val nextId = AtomicInteger(4100)

    private fun spanish(): Boolean = Locale.getDefault().language == "es"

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
                ch.description = if (spanish()) "Descargas y actualizaciones" else "Downloads and updates"
                mgr.createNotificationChannel(ch)
            }
        }
    }

    private fun post(ctx: Context, icon: Int, title: String, text: String) {
        if (!enabled(ctx)) return
        ensureChannel(ctx)
        val mgr = ctx.getSystemService(NotificationManager::class.java) ?: return
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(ctx, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(ctx)
        }
        builder.setSmallIcon(icon)
            .setContentTitle(title)
            .setContentText(text)
            .setAutoCancel(true)
        // Tapping it opens the app.
        ctx.packageManager.getLaunchIntentForPackage(ctx.packageName)?.let { launch ->
            var flags = PendingIntent.FLAG_UPDATE_CURRENT
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                flags = flags or PendingIntent.FLAG_IMMUTABLE
            }
            builder.setContentIntent(PendingIntent.getActivity(ctx, 0, launch, flags))
        }
        try {
            mgr.notify(nextId.getAndIncrement(), builder.build())
        } catch (_: Throwable) {
            // Missing POST_NOTIFICATIONS (Android 13+): nothing to show, no crash.
        }
    }

    fun downloadDone(ctx: Context, title: String) {
        post(
            ctx,
            android.R.drawable.stat_sys_download_done,
            if (spanish()) "Descarga completada" else "Download complete",
            title,
        )
    }

    fun updateAvailable(ctx: Context, version: String) {
        post(
            ctx,
            android.R.drawable.stat_notify_sync,
            if (spanish()) "Nueva versión $version" else "New version $version",
            if (spanish()) "Toca para actualizar Yoink" else "Tap to update Yoink",
        )
    }
}
