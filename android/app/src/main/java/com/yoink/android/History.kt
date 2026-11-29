// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

// The persistent list of finished downloads shown in the Historial tab. Stored
// as JSON in the app's private files dir, and pushed to the Rust UI as a
// delimited string (U+001E between records, U+001F between the two fields).
object History {
    private const val FILE = "history.json"
    private const val MAX = 200
    private val entries = ArrayList<Pair<String, String>>() // title, subtitle

    // Load the persisted history and hand it to the UI (called once at startup).
    @Synchronized
    fun init(ctx: Context) {
        try {
            val f = File(ctx.filesDir, FILE)
            if (f.exists()) {
                val arr = JSONArray(f.readText())
                entries.clear()
                for (i in 0 until arr.length()) {
                    val o = arr.getJSONObject(i)
                    entries.add(o.getString("title") to o.optString("subtitle"))
                }
            }
        } catch (_: Exception) {
            // A corrupt/empty file just means no history.
        }
        push()
    }

    // Record a finished download at the front (newest first), persist, and push.
    @Synchronized
    fun add(ctx: Context, title: String) {
        val stamp = SimpleDateFormat("d MMM HH:mm", Locale.getDefault()).format(Date())
        entries.add(0, title to stamp)
        while (entries.size > MAX) entries.removeAt(entries.size - 1)
        save(ctx)
        push()
    }

    private fun save(ctx: Context) {
        try {
            val arr = JSONArray()
            for ((t, s) in entries) arr.put(JSONObject().put("title", t).put("subtitle", s))
            File(ctx.filesDir, FILE).writeText(arr.toString())
        } catch (_: Exception) {
        }
    }

    private fun push() {
        val data = entries.joinToString("\u001e") { (t, s) -> "$t\u001f$s" }
        try {
            Engine.nativeHistory(data)
        } catch (_: Throwable) {
        }
    }
}
