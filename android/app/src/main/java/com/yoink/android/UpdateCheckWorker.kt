// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.content.Context
import android.os.Build
import android.util.Log
import androidx.work.Worker
import androidx.work.WorkerParameters
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL

// A lightweight, periodic check for a newer release that runs even when the app
// is closed, so a new version can be notified in the background (WorkManager
// schedules it; see App.scheduleUpdateCheck). It only reads latest.json and
// compares versions — no native lib, no download. The actual download + minisign
// verification still happens at install time, from the in-app "Actualizar".
class UpdateCheckWorker(ctx: Context, params: WorkerParameters) : Worker(ctx, params) {
    override fun doWork(): Result {
        val ctx = applicationContext
        // Honor the user's notifications preference — this only exists to notify.
        if (!Notifications.enabled(ctx)) return Result.success()

        var conn: HttpURLConnection? = null
        return try {
            @Suppress("DEPRECATION")
            val current = ctx.packageManager.getPackageInfo(ctx.packageName, 0).versionName
                ?: return Result.success()
            val abi = Build.SUPPORTED_ABIS.firstOrNull() ?: return Result.success()

            conn = (URL(MANIFEST_URL).openConnection() as HttpURLConnection).apply {
                connectTimeout = 10_000
                readTimeout = 20_000
                setRequestProperty("User-Agent", "yoink-android")
                instanceFollowRedirects = true
            }
            if (conn.responseCode !in 200..299) return Result.retry()
            val body = conn.inputStream.bufferedReader().use { it.readText() }
            val json = JSONObject(body)
            val version = json.optString("version").trimStart('v')
            if (version.isEmpty() || !isNewer(version, current)) return Result.success()
            // Only notify if an APK for this device's ABI is actually published.
            val hasAsset = json.optJSONObject("platforms")
                ?.optJSONObject("android-$abi")
                ?.optString("url").orEmpty().startsWith("https://")
            if (!hasAsset) return Result.success()

            Notifications.updateAvailable(ctx, version)
            Result.success()
        } catch (t: Throwable) {
            Log.w("yoink", "background update check failed", t)
            Result.retry()
        } finally {
            conn?.disconnect()
        }
    }

    companion object {
        private const val MANIFEST_URL =
            "https://github.com/ayozetr/yoink-app/releases/latest/download/latest.json"

        // Dotted-version "a is newer than b" (mirrors the Rust is_newer).
        private fun isNewer(a: String, b: String): Boolean {
            val pa = a.trimStart('v').split('.').map { it.trim().toIntOrNull() ?: 0 }
            val pb = b.trimStart('v').split('.').map { it.trim().toIntOrNull() ?: 0 }
            for (i in 0 until maxOf(pa.size, pb.size)) {
                val x = pa.getOrElse(i) { 0 }
                val y = pb.getOrElse(i) { 0 }
                if (x != y) return x > y
            }
            return false
        }
    }
}
