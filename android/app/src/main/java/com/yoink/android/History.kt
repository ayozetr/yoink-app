// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.content.Context
import android.content.Intent
import android.media.MediaScannerConnection
import android.net.Uri
import android.util.Log
import android.webkit.MimeTypeMap
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale
import java.util.UUID

// The persistent list of finished downloads shown in the Historial tab, stored
// as JSON in the app's private files dir and pushed whole to the Rust UI. Each
// entry keeps what the screen shows and acts on: the file (open / share), the
// source link (download again) and the thumbnail. Entries from before these
// fields existed keep their title and date line and nothing else.
object History {
    private const val FILE = "history.json"
    private const val MAX = 300

    class Entry(
        val id: String,
        val title: String,
        val uploader: String,
        val url: String,
        val path: String,
        val audio: Boolean,
        val thumb: String,
        val time: Long, // epoch ms; 0 for an old entry
        val legacyWhen: String, // an old entry's preformatted date line
    )

    private val entries = ArrayList<Entry>()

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
                    entries.add(
                        Entry(
                            id = o.optString("id").ifEmpty { UUID.randomUUID().toString() },
                            title = o.optString("title"),
                            uploader = o.optString("uploader"),
                            url = o.optString("url"),
                            path = o.optString("path"),
                            audio = o.optBoolean("audio", false),
                            thumb = o.optString("thumb"),
                            time = o.optLong("time", 0L),
                            legacyWhen = o.optString("subtitle"),
                        ),
                    )
                }
            }
        } catch (_: Exception) {
            // A corrupt/empty file just means no history.
        }
        push()
    }

    // Record a finished download at the front (newest first), persist, and push.
    @Synchronized
    fun add(
        ctx: Context,
        title: String,
        file: File?,
        url: String,
        audio: Boolean,
        uploader: String,
        thumb: String,
    ): String {
        val id = UUID.randomUUID().toString()
        entries.add(
            0,
            Entry(
                id = id,
                title = title,
                uploader = uploader,
                url = url,
                path = file?.absolutePath ?: "",
                audio = audio,
                thumb = thumb,
                time = System.currentTimeMillis(),
                legacyWhen = "",
            ),
        )
        while (entries.size > MAX) entries.removeAt(entries.size - 1)
        save(ctx)
        push()
        return id
    }

    @Synchronized
    fun remove(ctx: Context, id: String) {
        if (entries.removeAll { it.id == id }) {
            save(ctx)
            push()
        }
    }

    @Synchronized
    fun clear(ctx: Context) {
        entries.clear()
        save(ctx)
        push()
    }

    @Synchronized
    fun find(id: String): Entry? = entries.firstOrNull { it.id == id }

    // Replace an entry's tags after a manual re-tag: the file may have moved
    // (music folders) and its title/artist/cover changed. Keeps everything else.
    @Synchronized
    fun retag(ctx: Context, id: String, newPath: String, title: String, artist: String, cover: String) {
        val i = entries.indexOfFirst { it.id == id }
        if (i < 0) return
        val e = entries[i]
        entries[i] = Entry(
            id = e.id,
            title = title.ifEmpty { e.title },
            uploader = artist.ifEmpty { e.uploader },
            url = e.url,
            path = newPath.ifEmpty { e.path },
            audio = e.audio,
            thumb = cover.ifEmpty { e.thumb },
            time = e.time,
            legacyWhen = e.legacyWhen,
        )
        save(ctx)
        push()
    }

    // Open the entry's file in the app the system picks for its type. The file
    // goes through the media store (a content:// link other apps may read), which
    // also makes it show up in the gallery / music apps.
    fun open(ctx: Context, id: String) = withMediaUri(ctx, id) { uri, mime ->
        Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri, mime)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }

    // Hand the entry's file to the system share sheet.
    fun share(ctx: Context, id: String) = withMediaUri(ctx, id) { uri, mime ->
        Intent.createChooser(
            Intent(Intent.ACTION_SEND)
                .setType(mime)
                .putExtra(Intent.EXTRA_STREAM, uri)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION),
            null,
        )
    }

    private fun withMediaUri(ctx: Context, id: String, intent: (Uri, String) -> Intent) {
        val e = find(id) ?: return
        val f = File(e.path)
        if (e.path.isEmpty() || !f.isFile) return
        val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(f.extension.lowercase())
            ?: if (e.audio) "audio/*" else "video/*"
        MediaScannerConnection.scanFile(ctx, arrayOf(f.absolutePath), arrayOf(mime)) { _, uri ->
            if (uri == null) {
                Log.w("yoink", "history: no media uri for ${f.name}")
                return@scanFile
            }
            try {
                ctx.startActivity(intent(uri, mime).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            } catch (t: Throwable) {
                Log.w("yoink", "history: no app for ${f.name}", t)
            }
        }
    }

    private fun save(ctx: Context) {
        try {
            val arr = JSONArray()
            for (e in entries) {
                arr.put(
                    JSONObject()
                        .put("id", e.id)
                        .put("title", e.title)
                        .put("uploader", e.uploader)
                        .put("url", e.url)
                        .put("path", e.path)
                        .put("audio", e.audio)
                        .put("thumb", e.thumb)
                        .put("time", e.time)
                        .put("subtitle", e.legacyWhen),
                )
            }
            File(ctx.filesDir, FILE).writeText(arr.toString())
        } catch (_: Exception) {
        }
    }

    // Days between the start of `time`'s day and today's, in local time.
    private fun daysAgo(time: Long): Int {
        fun dayStart(ms: Long) = Calendar.getInstance().apply {
            timeInMillis = ms
            set(Calendar.HOUR_OF_DAY, 0)
            set(Calendar.MINUTE, 0)
            set(Calendar.SECOND, 0)
            set(Calendar.MILLISECOND, 0)
        }.timeInMillis
        val diff = dayStart(System.currentTimeMillis()) - dayStart(time)
        return Math.round(diff / 86_400_000.0).toInt().coerceAtLeast(0)
    }

    @Synchronized
    fun push() {
        val fmt = SimpleDateFormat("d MMM yyyy · HH:mm", Locale.getDefault())
        val today = SimpleDateFormat("HH:mm", Locale.getDefault())
        val arr = JSONArray()
        for (e in entries) {
            val f = if (e.path.isEmpty()) null else File(e.path)
            val exists = f?.isFile == true
            val days = if (e.time > 0) daysAgo(e.time) else -1
            arr.put(
                JSONObject()
                    .put("id", e.id)
                    .put("title", e.title)
                    .put("uploader", e.uploader)
                    .put("url", e.url)
                    .put("audio", e.audio)
                    .put("format", f?.extension?.lowercase() ?: "")
                    .put("size", if (exists) f!!.length() else 0L)
                    .put("days", days)
                    .put(
                        "when",
                        when {
                            e.time <= 0 -> e.legacyWhen
                            days <= 1 -> today.format(Date(e.time))
                            else -> fmt.format(Date(e.time))
                        },
                    )
                    .put("exists", exists)
                    .put("thumb", e.thumb.startsWith("https://")),
            )
        }
        try {
            Engine.nativeHistory(arr.toString())
        } catch (_: Throwable) {
        }
    }
}
