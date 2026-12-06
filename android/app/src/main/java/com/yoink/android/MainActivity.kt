// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.Manifest
import android.app.NativeActivity
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.Log

// A thin NativeActivity subclass whose only job is the "Compartir a Yoink" flow:
// read the URL from an ACTION_SEND intent and hand it to the Rust UI. egui still
// runs inside the NativeActivity via the android.app.lib_name meta-data; this
// adds no window chrome and no logic of its own.
class MainActivity : NativeActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        current = java.lang.ref.WeakReference(this)
        applyBars()
        // Hardware/gesture Back (Android 13+): a NativeActivity's native input
        // layer swallows the legacy back key before onBackPressed runs, so route
        // Back through the back-invoked dispatcher instead. With an overlay open
        // (terms/licenses, folder browser, tag panel, onboarding past step 1),
        // close it; otherwise leave the app.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT,
            ) {
                if (App.hasOverlay) Engine.nativeBack() else finish()
            }
        }
        // Once the first-launch onboarding is done, make sure storage access is
        // in place (downloads land in Download/Yoink and fail without it; the
        // call is a no-op when it's already granted). Notifications are NOT
        // re-requested here: the onboarding asks once, and after that the user
        // controls them in Ajustes — nagging on every launch would be annoying.
        val onbDone = getSharedPreferences("yoink", MODE_PRIVATE).getBoolean("onboarding_done", false)
        if (onbDone) {
            ensureStoragePermission()
        }
        // A share that cold-starts the app: the native UI isn't up yet, so the
        // URL is stashed on the Rust side and the first frame picks it up.
        handleShare(intent)
        handleShowUpdate(intent)
    }

    // A tap on the "new version" notification carries this extra: ask the UI to
    // jump to the in-app update (the Inicio banner).
    private fun handleShowUpdate(intent: Intent?) {
        if (intent?.getBooleanExtra(Notifications.EXTRA_SHOW_UPDATE, false) == true) {
            Engine.nativeShowUpdate()
        }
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

    // The "System" theme follows dark mode; uiMode is in configChanges, so a
    // switch arrives here instead of recreating the activity.
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        pushDarkMode(newConfig)
    }

    override fun onResume() {
        super.onResume()
        // The app is on screen: a finished/failed download is visible in the UI,
        // so its notification is suppressed while we're in the foreground.
        App.inForeground = true
        pushDarkMode(resources.configuration)
        // Re-read the battery-optimization state (the user may have just granted
        // it in the system dialog) so Settings / onboarding reflect it.
        Engine.pushBatteryState(this)
        peekClipboard()
    }

    // With "detect copied links" on, peek at the clipboard when we come to the
    // foreground and, if it holds a new http(s) link, offer it to the UI (which
    // prefills the Inicio bar only if it's empty). Posted so the window has focus
    // (Android only lets the focused app read the clipboard). Checking the clip's
    // description first avoids reading text we don't need.
    private fun peekClipboard() {
        if (!App.clipboardDetect) return
        Handler(Looper.getMainLooper()).post {
            try {
                val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                if (!cm.hasPrimaryClip()) return@post
                val desc = cm.primaryClipDescription
                if (desc == null || !desc.hasMimeType(ClipDescription.MIMETYPE_TEXT_PLAIN)) return@post
                val text = cm.primaryClip?.takeIf { it.itemCount > 0 }
                    ?.getItemAt(0)?.coerceToText(this)?.toString()?.trim() ?: return@post
                val url = Regex("""https?://\S+""").find(text)?.value ?: return@post
                if (url == App.lastClipboardUrl) return@post
                App.lastClipboardUrl = url
                Engine.nativeClipboardSuggestion(url)
            } catch (t: Throwable) {
                Log.w("yoink", "peekClipboard failed", t)
            }
        }
    }

    override fun onPause() {
        super.onPause()
        App.inForeground = false
    }

    // Hardware Back: when the native UI has an overlay open (terms/licenses, the
    // folder browser, the tag panel, onboarding past its first step), close it
    // instead of leaving the app; otherwise fall back to the default (exit).
    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        if (App.hasOverlay) {
            Engine.nativeBack()
        } else {
            @Suppress("DEPRECATION")
            super.onBackPressed()
        }
    }

    // Match the status / navigation bar icons to the app's theme: dark icons on
    // the light theme, light ones on the dark (the UI draws under both bars).
    private fun applyBars() {
        val light = !darkBars
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val mask = android.view.WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or
                android.view.WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
            window.insetsController?.setSystemBarsAppearance(if (light) mask else 0, mask)
        } else {
            @Suppress("DEPRECATION")
            val flags = android.view.View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR or
                (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) android.view.View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR else 0)
            @Suppress("DEPRECATION")
            val v = window.decorView.systemUiVisibility
            @Suppress("DEPRECATION")
            window.decorView.systemUiVisibility = if (light) v or flags else v and flags.inv()
        }
    }

    companion object {
        @Volatile
        private var darkBars = true
        private var current: java.lang.ref.WeakReference<MainActivity>? = null

        // Called from Rust (through Engine) when the app's theme changes.
        fun setDarkBars(dark: Boolean) {
            darkBars = dark
            val activity = current?.get() ?: return
            activity.runOnUiThread { activity.applyBars() }
        }

        private const val REQ_NOTIFICATIONS = 42

        // Ask for POST_NOTIFICATIONS on Android 13+ if not already granted. A no-op
        // on older versions (the permission is implicit) and when already granted.
        fun requestNotificationPermission() {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
            val activity = current?.get() ?: return
            activity.runOnUiThread {
                if (activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                    == PackageManager.PERMISSION_GRANTED
                ) {
                    return@runOnUiThread
                }
                val prefs = activity.getSharedPreferences("yoink", MODE_PRIVATE)
                // The system shows the prompt only if we've never asked, or it
                // deems a rationale warranted; once permanently denied neither
                // holds and a request is silently refused.
                val canAsk = !prefs.getBoolean("notif_perm_asked", false) ||
                    activity.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS)
                if (canAsk) {
                    prefs.edit().putBoolean("notif_perm_asked", true).apply()
                    activity.requestPermissions(
                        arrayOf(Manifest.permission.POST_NOTIFICATIONS),
                        REQ_NOTIFICATIONS,
                    )
                } else {
                    // Permanently denied: open the app's notification settings so
                    // the user can switch it on there (the dialog won't show again).
                    try {
                        activity.startActivity(
                            Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                                .putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName),
                        )
                    } catch (_: Exception) {
                    }
                }
            }
        }

        // Open the system "All files access" screen (Android 11+), from onboarding.
        fun requestStorageAccess() {
            val activity = current?.get() ?: return
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && !Environment.isExternalStorageManager()) {
                try {
                    activity.startActivity(
                        Intent(
                            Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                            Uri.parse("package:${activity.packageName}"),
                        ),
                    )
                } catch (_: Exception) {
                }
            }
        }

        // Ask the OS to exempt Yoink from battery optimization (so the background
        // update check can run). Tries the direct request dialog first, then falls
        // back to the battery-optimization list. onResume re-pushes the new state.
        fun requestBatteryExemption() {
            val activity = current?.get() ?: return
            val pm = activity.getSystemService(Context.POWER_SERVICE) as android.os.PowerManager
            if (pm.isIgnoringBatteryOptimizations(activity.packageName)) return
            try {
                activity.startActivity(
                    @Suppress("BatteryLife")
                    Intent(
                        Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                        Uri.parse("package:${activity.packageName}"),
                    ),
                )
            } catch (_: Exception) {
                try {
                    activity.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
                } catch (_: Exception) {
                }
            }
        }
    }

    private fun pushDarkMode(config: Configuration) {
        val night = config.uiMode and Configuration.UI_MODE_NIGHT_MASK
        Engine.nativeSystemDark(night == Configuration.UI_MODE_NIGHT_YES)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        // A share while Yoink is already running; resuming the activity drives a
        // repaint, so the UI consumes the stashed URL on the next frame.
        handleShare(intent)
        handleShowUpdate(intent)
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
