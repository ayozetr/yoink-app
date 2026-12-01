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

// Posts a festive greeting. Inexact alarms (scheduled below) wake the app even if
// it's closed: the Gregorian New Year (Dec 31 ~23:55, for everyone) and, by the
// app's language, the Lunar New Year eve (春节 / 설날) or Diwali. The receiver shows
// the greeting (once per year, in the app's language) and re-arms the next one.
class NewYearReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        val ctx = context.applicationContext
        when (intent?.getStringExtra(EXTRA_KIND)) {
            KIND_LUNAR -> {
                runCatching { Notifications.lunarNewYear(ctx) }
                scheduleLunar(ctx)
            }
            KIND_DIWALI -> {
                runCatching { Notifications.diwali(ctx) }
                scheduleDiwali(ctx)
            }
            else -> {
                runCatching { Notifications.newYear(ctx) }
                scheduleGregorian(ctx)
            }
        }
    }

    companion object {
        private const val EXTRA_KIND = "yoink_kind"
        private const val KIND_GREGORIAN = "greg"
        private const val KIND_LUNAR = "lunar"
        private const val KIND_DIWALI = "diwali"
        private const val REQ_GREGORIAN = 73
        private const val REQ_LUNAR = 74
        private const val REQ_DIWALI = 75

        // First day of the Lunar New Year (春节 / 설날 share the date); the greeting
        // fires the evening before. Verified Gregorian dates.
        private val LUNAR_NEW_YEAR = mapOf(
            2026 to (Calendar.FEBRUARY to 17), 2027 to (Calendar.FEBRUARY to 6),
            2028 to (Calendar.JANUARY to 26), 2029 to (Calendar.FEBRUARY to 13),
            2030 to (Calendar.FEBRUARY to 3), 2031 to (Calendar.JANUARY to 23),
            2032 to (Calendar.FEBRUARY to 11), 2033 to (Calendar.JANUARY to 31),
            2034 to (Calendar.FEBRUARY to 19), 2035 to (Calendar.FEBRUARY to 8),
            2036 to (Calendar.JANUARY to 28),
        )

        // Diwali (Lakshmi Puja) main day; the greeting fires that evening.
        private val DIWALI = mapOf(
            2026 to (Calendar.NOVEMBER to 8), 2027 to (Calendar.OCTOBER to 29),
            2028 to (Calendar.OCTOBER to 17), 2029 to (Calendar.NOVEMBER to 5),
            2030 to (Calendar.OCTOBER to 26), 2031 to (Calendar.NOVEMBER to 14),
            2032 to (Calendar.NOVEMBER to 2), 2033 to (Calendar.OCTOBER to 22),
            2034 to (Calendar.NOVEMBER to 10), 2035 to (Calendar.OCTOBER to 30),
            2036 to (Calendar.OCTOBER to 18),
        )

        // Arm everything. Called on each app launch, so a reboot (which clears
        // alarms) re-arms them next time the app is opened.
        fun scheduleAll(ctx: Context) {
            scheduleGregorian(ctx)
            scheduleCultural(ctx)
        }

        // The language-dependent greetings (re-armed when the language changes).
        fun scheduleCultural(ctx: Context) {
            scheduleLunar(ctx)
            scheduleDiwali(ctx)
        }

        // Dec 31 at 23:55 local. Inexact (no SCHEDULE_EXACT_ALARM); 23:55 leaves
        // margin for the slack so it still lands near midnight.
        fun scheduleGregorian(ctx: Context) {
            val target = at(Calendar.DECEMBER, 31, 23, 55)
            if (target <= System.currentTimeMillis()) {
                setAlarm(ctx, REQ_GREGORIAN, KIND_GREGORIAN, atNextYear(Calendar.DECEMBER, 31, 23, 55))
            } else {
                setAlarm(ctx, REQ_GREGORIAN, KIND_GREGORIAN, target)
            }
        }

        // The eve of the next Lunar New Year at 23:55, while the app is in Chinese
        // or Korean; otherwise cancel any pending one.
        fun scheduleLunar(ctx: Context) {
            if (!Notifications.lunarApplies) {
                cancel(ctx, REQ_LUNAR, KIND_LUNAR); return
            }
            nextFromTable(LUNAR_NEW_YEAR, 23, 55, eve = true)
                ?.let { setAlarm(ctx, REQ_LUNAR, KIND_LUNAR, it) }
        }

        // Diwali evening (19:00) of the next date, while the app is in Hindi;
        // otherwise cancel any pending one.
        fun scheduleDiwali(ctx: Context) {
            if (!Notifications.diwaliApplies) {
                cancel(ctx, REQ_DIWALI, KIND_DIWALI); return
            }
            nextFromTable(DIWALI, 19, 0, eve = false)
                ?.let { setAlarm(ctx, REQ_DIWALI, KIND_DIWALI, it) }
        }

        // The soonest future instant from a {year -> (month, day)} table, at the
        // given hour/minute (optionally the evening before).
        private fun nextFromTable(
            table: Map<Int, Pair<Int, Int>>,
            hour: Int,
            minute: Int,
            eve: Boolean,
        ): Long? {
            val now = System.currentTimeMillis()
            var next = Long.MAX_VALUE
            for ((year, md) in table) {
                val cal = Calendar.getInstance().apply {
                    set(Calendar.YEAR, year)
                    set(Calendar.MONTH, md.first)
                    set(Calendar.DAY_OF_MONTH, md.second)
                    set(Calendar.HOUR_OF_DAY, hour)
                    set(Calendar.MINUTE, minute)
                    set(Calendar.SECOND, 0)
                    set(Calendar.MILLISECOND, 0)
                    if (eve) add(Calendar.DAY_OF_MONTH, -1)
                }
                val t = cal.timeInMillis
                if (t > now && t < next) next = t
            }
            return if (next == Long.MAX_VALUE) null else next
        }

        private fun at(month: Int, day: Int, hour: Int, minute: Int): Long =
            Calendar.getInstance().apply {
                set(Calendar.MONTH, month)
                set(Calendar.DAY_OF_MONTH, day)
                set(Calendar.HOUR_OF_DAY, hour)
                set(Calendar.MINUTE, minute)
                set(Calendar.SECOND, 0)
                set(Calendar.MILLISECOND, 0)
            }.timeInMillis

        private fun atNextYear(month: Int, day: Int, hour: Int, minute: Int): Long =
            Calendar.getInstance().apply {
                timeInMillis = at(month, day, hour, minute)
                add(Calendar.YEAR, 1)
            }.timeInMillis

        private fun pendingIntent(ctx: Context, req: Int, kind: String): PendingIntent {
            var flags = PendingIntent.FLAG_UPDATE_CURRENT
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                flags = flags or PendingIntent.FLAG_IMMUTABLE
            }
            val intent = Intent(ctx, NewYearReceiver::class.java).putExtra(EXTRA_KIND, kind)
            return PendingIntent.getBroadcast(ctx, req, intent, flags)
        }

        private fun setAlarm(ctx: Context, req: Int, kind: String, atMillis: Long) {
            val mgr = ctx.getSystemService(Context.ALARM_SERVICE) as? AlarmManager ?: return
            try {
                // allowWhileIdle so Doze doesn't defer a 23:55 greeting past
                // midnight; still inexact, so no SCHEDULE_EXACT_ALARM is needed.
                mgr.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, atMillis, pendingIntent(ctx, req, kind))
            } catch (t: Throwable) {
                Log.w("yoink", "could not schedule greeting alarm", t)
            }
        }

        private fun cancel(ctx: Context, req: Int, kind: String) {
            val mgr = ctx.getSystemService(Context.ALARM_SERVICE) as? AlarmManager ?: return
            try {
                mgr.cancel(pendingIntent(ctx, req, kind))
            } catch (_: Throwable) {
            }
        }
    }
}
