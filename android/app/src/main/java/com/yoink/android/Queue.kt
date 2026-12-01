// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.atomic.AtomicInteger

// The live download queue shown in the Cola tab. A download gets its Item when
// it's asked for (so ones waiting behind another show as queued), and the item
// follows it: queued, running (with yt-dlp's percent, size, speed and ETA),
// processing (merging, converting, normalizing, tagging), then done, failed or
// canceled. The whole list is pushed to the Rust UI as JSON. Not persisted: it
// reflects the current session.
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
        // Starts the same download again (a new item); null when it can't be.
        val retry: (() -> Unit)?,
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

    private val items = ArrayList<Item>()
    private val nextId = AtomicInteger(1)

    // Add a download at the front, waiting, and return its handle.
    @Synchronized
    fun add(title: String, url: String, audio: Boolean, thumb: String, retry: (() -> Unit)?): Item {
        val item = Item("q${nextId.getAndIncrement()}", title, url, audio, thumb, retry)
        items.add(0, item)
        // Keep the list bounded, dropping the oldest finished ones first.
        while (items.size > 100) {
            val old = items.indexOfLast { it.state.ordinal >= State.DONE.ordinal }
            if (old < 0) break
            items.removeAt(old)
        }
        push()
        return item
    }

    @Synchronized
    fun find(id: String): Item? = items.firstOrNull { it.id == id }

    // The download began (a resolving step or yt-dlp itself).
    @Synchronized
    fun running(item: Item, detail: String = "") {
        item.state = State.RUNNING
        item.detail = detail
        push()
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
    }

    // Mark a download failed with a message, or canceled if it was.
    @Synchronized
    fun fail(item: Item, detail: String) {
        item.state = if (item.canceled) State.CANCELED else State.FAILED
        item.detail = if (item.canceled) "" else detail
        item.speed = ""
        item.eta = ""
        push()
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
            it
        }
        item.retry?.invoke()
    }

    @Synchronized
    fun remove(id: String) {
        val it = find(id) ?: return
        if (it.state.ordinal < State.DONE.ordinal) return // cancel it first
        items.remove(it)
        push()
    }

    @Synchronized
    fun removeItem(item: Item) {
        if (items.remove(item)) push()
    }

    // Clear every finished, failed and canceled download.
    @Synchronized
    fun clearFinished() {
        if (items.removeAll { it.state.ordinal >= State.DONE.ordinal }) push()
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
                    .put("thumb", it.thumb.startsWith("https://"))
                    .put("state", it.state.key)
                    .put("percent", it.percent)
                    .put("size", it.size)
                    .put("speed", it.speed)
                    .put("eta", it.eta)
                    .put("detail", it.detail)
                    .put("retry", it.retry != null),
            )
        }
        try {
            Engine.nativeQueue(arr.toString())
        } catch (_: Throwable) {
        }
    }
}
