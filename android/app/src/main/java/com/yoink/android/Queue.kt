// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.content.Context
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.atomic.AtomicInteger

// The live download queue shown in the Cola tab. A download gets its Item when
// it's asked for (so ones waiting behind another show as queued), and the item
// follows it: queued, running (with yt-dlp's percent, size, speed and ETA),
// processing (merging, converting, normalizing, tagging), then done, failed or
// canceled. The whole list is pushed to the Rust UI as JSON, and saved to the
// app's files on every change of state (not on every progress tick): finished
// items come back on the next launch, and ones it interrupted start again from
// their spec (yt-dlp carries on from the partial file).
object Queue {
    enum class State(val key: String) {
        QUEUED("queued"),
        RUNNING("running"),
        PROCESSING("processing"),
        DONE("done"),
        FAILED("failed"),
        CANCELED("canceled"),
    }

    class Item internal constructor(
        val id: String,
        var title: String,
        val url: String,
        val audio: Boolean,
        val thumb: String,
        // What Engine.rerun needs to run the same download again; null when it can't.
        val spec: JSONObject?,
    ) {
        var state = State.QUEUED
        var percent = 0
        var size = ""
        var speed = ""
        var eta = ""
        var detail = ""

        @Volatile
        var canceled = false
    }

    private const val FILE = "queue.json"
    // How long a finished download stays visible in the Cola before it's dropped
    // (it remains in the Historial).
    private const val AUTOCLEAR_MS = 4000L
    private val items = ArrayList<Item>()
    private val nextId = AtomicInteger(1)

    // Load the saved queue (called once at startup): finished items as they
    // were, and the downloads the last run left unfinished queued again, in the
    // order they were asked for.
    fun init(ctx: Context) {
        val resume = ArrayList<JSONObject>()
        synchronized(this) {
            try {
                val f = File(ctx.filesDir, FILE)
                if (!f.exists()) return@synchronized
                val arr = JSONArray(f.readText())
                for (i in 0 until arr.length()) {
                    val o = arr.getJSONObject(i)
                    val id = o.optString("id")
                    id.removePrefix("q").toIntOrNull()?.let { n -> if (n >= nextId.get()) nextId.set(n + 1) }
                    val spec = o.optJSONObject("spec")
                    val state = State.entries.firstOrNull { it.key == o.optString("state") } ?: State.FAILED
                    if (state.ordinal < State.DONE.ordinal) {
                        // Newest first in the file; resumed oldest first below.
                        if (spec != null) resume.add(0, spec)
                        continue
                    }
                    items.add(
                        Item(id, o.optString("title"), o.optString("url"), o.optBoolean("audio"), o.optString("thumb"), spec)
                            .apply {
                                this.state = state
                                percent = if (state == State.DONE) 100 else o.optInt("percent")
                                detail = o.optString("detail")
                            },
                    )
                }
            } catch (t: Throwable) {
                Log.w("yoink", "queue: couldn't load", t)
            }
            push()
        }
        for (spec in resume) Engine.rerun(spec)
        if (resume.isNotEmpty()) Log.i("yoink", "queue: resuming ${resume.size} download(s)")
    }

    // Add a download at the front, waiting, and return its handle.
    @Synchronized
    fun add(title: String, url: String, audio: Boolean, thumb: String, spec: JSONObject?): Item {
        val item = Item("q${nextId.getAndIncrement()}", title, url, audio, thumb, spec)
        items.add(0, item)
        // Keep the list bounded, dropping the oldest finished ones first.
        while (items.size > 100) {
            val old = items.indexOfLast { it.state.ordinal >= State.DONE.ordinal }
            if (old < 0) break
            items.removeAt(old)
        }
        push()
        save()
        return item
    }

    @Synchronized
    fun find(id: String): Item? = items.firstOrNull { it.id == id }

    // What's in flight, for the download foreground service: the current item's
    // title, its percent, whether its bar is indeterminate (resolving / post-
    // processing vs downloading), and how many are active. Null when idle.
    class Active(val title: String, val percent: Int, val indeterminate: Boolean, val count: Int)

    @Synchronized
    fun activeSummary(): Active? {
        val active = items.filter { it.state.ordinal < State.DONE.ordinal }
        if (active.isEmpty()) return null
        val cur = active.firstOrNull { it.state == State.RUNNING || it.state == State.PROCESSING }
            ?: active.first()
        val indeterminate = cur.state != State.RUNNING || cur.percent <= 0
        return Active(cur.title, cur.percent, indeterminate, active.size)
    }

    // The download began (a resolving step or yt-dlp itself).
    @Synchronized
    fun running(item: Item, detail: String = "") {
        item.state = State.RUNNING
        item.detail = detail
        push()
        save()
    }

    // youtubedl-android's progress callback: its percent (negative while it
    // extracts) and yt-dlp's own line, from which the size, speed and ETA of a
    // "[download]" line are read; other lines ("[Merger]", "[ExtractAudio]"…)
    // mean post-processing.
    private val DOWNLOAD_LINE =
        Regex("""\[download]\s+[\d.]+%\s+of\s+~?\s*([\d.]+\s*\w+)(?:\s+at\s+([\d.]+\s*\w+/s))?(?:\s+ETA\s+([\d:]+))?""")

    @Synchronized
    fun progress(item: Item, percent: Float, line: String?) {
        if (item.state != State.RUNNING && item.state != State.PROCESSING) return
        val text = line.orEmpty()
        val m = DOWNLOAD_LINE.find(text)
        if (m != null) {
            item.state = State.RUNNING
            item.percent = percent.toInt().coerceIn(0, 100)
            item.size = m.groupValues[1].replace(" ", "")
            item.speed = m.groupValues[2].replace(" ", "")
            item.eta = m.groupValues[3]
            item.detail = ""
        } else if (text.startsWith("[") && !text.startsWith("[download]") &&
            !text.startsWith("[youtube") && !text.startsWith("[info]") && item.percent >= 99
        ) {
            processing(item, "")
            return
        }
        push()
    }

    // Past the download itself: merging, converting, normalizing, tagging.
    @Synchronized
    fun processing(item: Item, detail: String) {
        if (item.canceled) return
        item.state = State.PROCESSING
        item.percent = 100
        item.speed = ""
        item.eta = ""
        item.detail = detail
        push()
        save()
    }

    // Mark a download finished (title becomes the saved file's name).
    @Synchronized
    fun finish(item: Item, title: String) {
        item.title = title
        item.state = State.DONE
        item.percent = 100
        item.speed = ""
        item.eta = ""
        item.detail = ""
        push()
        save()
        // A finished download lives on in the Historial, so it needn't linger in
        // the Cola — drop it after a moment (the user sees it complete first),
        // leaving the Cola for what's still downloading/pending. Failed and
        // canceled ones stay put, for retry.
        android.os.Handler(android.os.Looper.getMainLooper()).postDelayed({
            removeItem(item)
        }, AUTOCLEAR_MS)
    }

    // Mark a download failed with a message, or canceled if it was.
    @Synchronized
    fun fail(item: Item, detail: String) {
        item.state = if (item.canceled) State.CANCELED else State.FAILED
        item.detail = if (item.canceled) "" else detail
        item.speed = ""
        item.eta = ""
        push()
        save()
    }

    // Stop a download: one still waiting never starts, a running one has its
    // yt-dlp process killed (its execute call then throws and fails the item).
    fun cancel(id: String) {
        val item = synchronized(this) {
            val it = find(id) ?: return
            if (it.state.ordinal >= State.DONE.ordinal) return
            it.canceled = true
            if (it.state == State.QUEUED) {
                it.state = State.CANCELED
                push()
                save()
            }
            it
        }
        if (item.state != State.CANCELED) {
            try {
                com.yausername.youtubedl_android.YoutubeDL.getInstance().destroyProcessById(item.id)
            } catch (_: Throwable) {
            }
        }
    }

    // Start a failed / canceled download again, as a new item in its place.
    fun retry(id: String) {
        val item = synchronized(this) {
            val it = find(id) ?: return
            if (it.state != State.FAILED && it.state != State.CANCELED) return
            items.remove(it)
            push()
            save()
            it
        }
        item.spec?.let { Engine.rerun(it) }
    }

    @Synchronized
    fun remove(id: String) {
        val it = find(id) ?: return
        if (it.state.ordinal < State.DONE.ordinal) return // cancel it first
        items.remove(it)
        push()
        save()
    }

    @Synchronized
    fun removeItem(item: Item) {
        if (items.remove(item)) {
            push()
            save()
        }
    }

    // Clear every finished, failed and canceled download.
    @Synchronized
    fun clearFinished() {
        if (items.removeAll { it.state.ordinal >= State.DONE.ordinal }) {
            push()
            save()
        }
    }

    @Synchronized
    private fun save() {
        try {
            val arr = JSONArray()
            for (it in items) {
                arr.put(
                    JSONObject()
                        .put("id", it.id)
                        .put("title", it.title)
                        .put("url", it.url)
                        .put("audio", it.audio)
                        .put("thumb", it.thumb)
                        .put("state", it.state.key)
                        .put("percent", it.percent)
                        .put("detail", it.detail)
                        .put("spec", it.spec ?: JSONObject.NULL),
                )
            }
            File(App.appContext.filesDir, FILE).writeText(arr.toString())
        } catch (t: Throwable) {
            Log.w("yoink", "queue: couldn't save", t)
        }
    }

    @Synchronized
    private fun push() {
        val arr = JSONArray()
        for (it in items) {
            arr.put(
                JSONObject()
                    .put("id", it.id)
                    .put("title", it.title)
                    .put("audio", it.audio)
                    // The chosen output format, for the queue card's badge
                    // (audio codec for audio, container for video).
                    .put(
                        "format",
                        it.spec?.optString(if (it.audio) "audioFormat" else "container").orEmpty(),
                    )
                    .put("thumb", it.thumb.startsWith("https://"))
                    .put("state", it.state.key)
                    .put("percent", it.percent)
                    .put("size", it.size)
                    .put("speed", it.speed)
                    .put("eta", it.eta)
                    .put("detail", it.detail)
                    .put("retry", it.spec != null),
            )
        }
        try {
            Engine.nativeQueue(arr.toString())
        } catch (_: Throwable) {
        }
        // Keep the download foreground service in step with the queue: up (with
        // live progress) while anything is active, gone when the queue is idle.
        try {
            DownloadService.sync(App.appContext)
        } catch (_: Throwable) {
        }
    }
}
