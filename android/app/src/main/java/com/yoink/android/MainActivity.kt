// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.app.NativeActivity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.Settings

// A thin NativeActivity subclass whose only job is the "Compartir a Yoink" flow:
// read the URL from an ACTION_SEND intent and hand it to the Rust UI. egui still
// runs inside the NativeActivity via the android.app.lib_name meta-data; this
// adds no window chrome and no logic of its own.
class MainActivity : NativeActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        ensureStoragePermission()
        // A share that cold-starts the app: the native UI isn't up yet, so the
        // URL is stashed on the Rust side and the first frame picks it up.
        handleShare(intent)
    }

    // Downloads land in the shared Download/Yoink folder, which on Android 11+
    // needs "All files access". If it isn't granted, send the user to the system
    // screen to grant it (older versions rely on legacy external storage).
    private fun ensureStoragePermission() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && !Environment.isExternalStorageManager()) {
            try {
                startActivity(
                    Intent(
                        Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                        Uri.parse("package:$packageName"),
                    ),
                )
            } catch (_: Exception) {
                // Some devices lack the per-app screen; the user can grant it in
                // Settings › Apps › Yoink › All files access.
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        // A share while Yoink is already running; resuming the activity drives a
        // repaint, so the UI consumes the stashed URL on the next frame.
        handleShare(intent)
    }

    private fun handleShare(intent: Intent?) {
        intent ?: return
        if (intent.action != Intent.ACTION_SEND) return
        if (intent.type != "text/plain") return
        val shared = intent.getStringExtra(Intent.EXTRA_TEXT) ?: return
        // Share text often wraps the link in a title ("Watch this: https://…"),
        // so pull the first URL out; fall back to the whole trimmed string.
        val url = Regex("""https?://\S+""").find(shared)?.value ?: shared.trim()
        if (url.isNotEmpty()) {
            Engine.nativeSharedUrl(url)
        }
    }
}
