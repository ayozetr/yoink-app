// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Build
import android.util.Log

// Receives the PackageInstaller session status when installing a downloaded
// update APK. The system asks for the user's confirmation via
// STATUS_PENDING_USER_ACTION, handing us the confirm Intent to launch.
class InstallReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, -1)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                val confirm = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(Intent.EXTRA_INTENT)
                }
                try {
                    confirm?.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    context.startActivity(confirm)
                } catch (t: Throwable) {
                    Log.w("yoink", "update confirm launch failed", t)
                }
            }
            PackageInstaller.STATUS_SUCCESS -> Log.i("yoink", "update installed")
            PackageInstaller.STATUS_FAILURE_ABORTED -> {
                // The user dismissed the system installer — drop the toast's
                // progress so it shows the "Actualizar" button again.
                Log.i("yoink", "update install canceled")
                Engine.resetUpdateProgress()
            }
            else -> {
                val msg = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)
                Log.w("yoink", "update install failed: $msg")
                Engine.reportUpdate(-1)
            }
        }
    }
}
