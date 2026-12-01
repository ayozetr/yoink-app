// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.app.NotificationManager
import android.os.Build
import android.os.IBinder
import android.util.Log

// A foreground service that keeps the process alive while the queue downloads, so
// Android doesn't kill it in the background, and shows live progress in an ongoing
// notification. It holds no download logic: the work still runs on Engine's io
// worker; Queue.push() calls sync() to start it, update its notification, and stop
// it when the queue goes idle.
class DownloadService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        running = true
        startInForeground(this, Notifications.ongoingFromQueue(this))
        // If the queue already drained between the start request and here, leave.
        if (Queue.activeSummary() == null) stopSelf()
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        running = false
        super.onDestroy()
    }

    companion object {
        private const val PROGRESS_ID = 4200

        @Volatile
        private var running = false

        // Reconcile the service with the queue. Safe to call on every queue change.
        fun sync(ctx: Context) {
            val active = Queue.activeSummary()
            if (active != null) {
                if (!running) {
                    running = true // optimistic, so a burst of pushes starts it once
                    try {
                        val intent = Intent(ctx, DownloadService::class.java)
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                            ctx.startForegroundService(intent)
                        } else {
                            ctx.startService(intent)
                        }
                    } catch (t: Throwable) {
                        running = false
                        Log.w("yoink", "could not start download service", t)
                    }
                } else {
                    // Already up: just refresh the ongoing notification.
                    try {
                        ctx.getSystemService(NotificationManager::class.java)
                            ?.notify(PROGRESS_ID, Notifications.ongoingFor(ctx, active))
                    } catch (_: Throwable) {
                    }
                }
            } else if (running) {
                try {
                    ctx.stopService(Intent(ctx, DownloadService::class.java))
                } catch (_: Throwable) {
                }
                running = false
            }
        }

        // Put the service in the foreground with the download progress notification,
        // declaring the dataSync type on Android 10+ (required on 14+).
        private fun startInForeground(service: Service, build: android.app.Notification) {
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    service.startForeground(
                        PROGRESS_ID,
                        build,
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
                    )
                } else {
                    service.startForeground(PROGRESS_ID, build)
                }
            } catch (t: Throwable) {
                Log.w("yoink", "startForeground failed", t)
                service.stopSelf()
            }
        }
    }
}
