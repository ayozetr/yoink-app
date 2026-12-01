// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.os.Build
import java.util.concurrent.atomic.AtomicInteger

// System notifications for a finished/failed download and a newer release. The
// UI's "Notifications" toggle gates these (persisted in the "yoink" prefs); on
// Android 13+ POST_NOTIFICATIONS is also required, so posting is a no-op until
// the user grants it. The text is localized by the app itself: Rust pushes the
// strings in the UI's language via Engine.setNotificationStrings, so the
// notification reads in the user's language (Spanish defaults until the first
// push). Uses the platform Notification APIs (no androidx).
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

    // Fed by Engine.setNotificationStrings: a U+001F-joined list from the UI, in
    // the order the Rust side builds it (done, failed, update title, update body).
    fun setStrings(blob: String) {
        val f = blob.split('\u001f')
        f.getOrNull(0)?.takeIf { it.isNotEmpty() }?.let { sDownloadDone = it }
        f.getOrNull(1)?.takeIf { it.isNotEmpty() }?.let { sDownloadFailed = it }
        f.getOrNull(2)?.takeIf { it.isNotEmpty() }?.let { sUpdateTitle = it }
        f.getOrNull(3)?.takeIf { it.isNotEmpty() }?.let { sUpdateBody = it }
    }

    fun enabled(ctx: Context): Boolean =
        ctx.getSharedPreferences("yoink", Context.MODE_PRIVATE).getBoolean("notifications", true)

    fun setEnabled(ctx: Context, on: Boolean) {
        ctx.getSharedPreferences("yoink", Context.MODE_PRIVATE)
            .edit().putBoolean("notifications", on).apply()
    }

    // The Yoink logo as the notification's large icon (the colorful badge on the
    // right), decoded once.
    @Volatile private var logo: Bitmap? = null
    private fun largeIcon(ctx: Context): Bitmap? {
        logo?.let { return it }
        return try {
            BitmapFactory.decodeResource(ctx.resources, R.drawable.yoink_logo)?.also { logo = it }
        } catch (_: Throwable) {
            null
        }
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

    private fun post(ctx: Context, title: String, text: String, showUpdate: Boolean) {
        if (!enabled(ctx)) return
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
        largeIcon(ctx)?.let { builder.setLargeIcon(it) }
        contentIntent(ctx, showUpdate)?.let { builder.setContentIntent(it) }
        try {
            mgr.notify(nextId.getAndIncrement(), builder.build())
        } catch (_: Throwable) {
            // Missing POST_NOTIFICATIONS (Android 13+): nothing to show, no crash.
        }
    }

    fun downloadDone(ctx: Context, title: String) {
        post(ctx, sDownloadDone, title, false)
    }

    fun downloadFailed(ctx: Context, title: String) {
        post(ctx, sDownloadFailed, title, false)
    }

    fun updateAvailable(ctx: Context, version: String) {
        post(ctx, "$sUpdateTitle $version", sUpdateBody, true)
    }
}
