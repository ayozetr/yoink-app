// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import android.util.Log
import java.util.Calendar

// Posts a New Year greeting. Inexact alarms (scheduled below) wake the app even
// if it's closed: one around 23:55 on Dec 31 (Gregorian, for everyone) and, when
// the app is in Chinese, one on the eve of the Lunar New Year (春节). The receiver
// shows the greeting (once per year, in the app's language) and re-arms the next.
class NewYearReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        val ctx = context.applicationContext
        val lunar = intent?.getBooleanExtra(EXTRA_LUNAR, false) == true
        try {
            if (lunar) Notifications.lunarNewYear(ctx) else Notifications.newYear(ctx)
        } catch (t: Throwable) {
            Log.w("yoink", "new-year notification failed", t)
        }
        // Arm the next occurrence (this year's has just fired).
        if (lunar) scheduleLunar(ctx) else scheduleGregorian(ctx)
    }

    companion object {
        private const val EXTRA_LUNAR = "yoink_lunar"
        private const val REQ_GREGORIAN = 73
        private const val REQ_LUNAR = 74

        // Gregorian New Year, 春节 eve dates (first day of the lunar new year; the
        // greeting fires the evening before). Verified Gregorian dates, 2026–2036.
        private val LUNAR_NEW_YEAR = mapOf(
            2026 to (Calendar.FEBRUARY to 17),
            2027 to (Calendar.FEBRUARY to 6),
            2028 to (Calendar.JANUARY to 26),
            2029 to (Calendar.FEBRUARY to 13),
            2030 to (Calendar.FEBRUARY to 3),
            2031 to (Calendar.JANUARY to 23),
            2032 to (Calendar.FEBRUARY to 11),
            2033 to (Calendar.JANUARY to 31),
            2034 to (Calendar.FEBRUARY to 19),
            2035 to (Calendar.FEBRUARY to 8),
            2036 to (Calendar.JANUARY to 28),
        )

        // Arm both greetings. Called on every app launch, so a reboot (which clears
        // alarms) re-arms them next time the app is opened.
        fun scheduleAll(ctx: Context) {
            scheduleGregorian(ctx)
            scheduleLunar(ctx)
        }

        // Dec 31 at 23:55 local. Inexact (no SCHEDULE_EXACT_ALARM); the 23:55
        // leaves margin for the slack so it still lands near midnight.
        fun scheduleGregorian(ctx: Context) {
            val target = Calendar.getInstance().apply {
                set(Calendar.MONTH, Calendar.DECEMBER)
                set(Calendar.DAY_OF_MONTH, 31)
                set(Calendar.HOUR_OF_DAY, 23)
                set(Calendar.MINUTE, 55)
                set(Calendar.SECOND, 0)
                set(Calendar.MILLISECOND, 0)
            }
            if (target.timeInMillis <= System.currentTimeMillis()) target.add(Calendar.YEAR, 1)
            setAlarm(ctx, REQ_GREGORIAN, false, target.timeInMillis)
        }

        // The eve of the next Lunar New Year at 23:55, but only while the app is in
        // Chinese; otherwise cancel any pending one.
        fun scheduleLunar(ctx: Context) {
            if (!Notifications.chinese) {
                cancel(ctx, REQ_LUNAR, true)
                return
            }
            val now = System.currentTimeMillis()
            var next = Long.MAX_VALUE
            for ((year, md) in LUNAR_NEW_YEAR) {
                val eve = Calendar.getInstance().apply {
                    set(Calendar.YEAR, year)
                    set(Calendar.MONTH, md.first)
                    set(Calendar.DAY_OF_MONTH, md.second)
                    set(Calendar.HOUR_OF_DAY, 23)
                    set(Calendar.MINUTE, 55)
                    set(Calendar.SECOND, 0)
                    set(Calendar.MILLISECOND, 0)
                    add(Calendar.DAY_OF_MONTH, -1) // the eve, the evening before
                }.timeInMillis
                if (eve > now && eve < next) next = eve
            }
            if (next != Long.MAX_VALUE) setAlarm(ctx, REQ_LUNAR, true, next)
        }

        private fun pendingIntent(ctx: Context, req: Int, lunar: Boolean): PendingIntent {
            var flags = PendingIntent.FLAG_UPDATE_CURRENT
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                flags = flags or PendingIntent.FLAG_IMMUTABLE
            }
            val intent = Intent(ctx, NewYearReceiver::class.java).putExtra(EXTRA_LUNAR, lunar)
            return PendingIntent.getBroadcast(ctx, req, intent, flags)
        }

        private fun setAlarm(ctx: Context, req: Int, lunar: Boolean, atMillis: Long) {
            val mgr = ctx.getSystemService(Context.ALARM_SERVICE) as? AlarmManager ?: return
            try {
                mgr.set(AlarmManager.RTC_WAKEUP, atMillis, pendingIntent(ctx, req, lunar))
            } catch (t: Throwable) {
                Log.w("yoink", "could not schedule new-year alarm", t)
            }
        }

        private fun cancel(ctx: Context, req: Int, lunar: Boolean) {
            val mgr = ctx.getSystemService(Context.ALARM_SERVICE) as? AlarmManager ?: return
            try {
                mgr.cancel(pendingIntent(ctx, req, lunar))
            } catch (_: Throwable) {
            }
        }
    }
}
