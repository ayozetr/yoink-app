// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

// The live download queue shown in the Cola tab. Each download gets an Item
// whose progress is updated as it runs; the whole list is pushed to the Rust UI
// as a delimited string (U+001E between records, U+001F between the fields
// title / detail / percent). Not persisted — it reflects the current session.
object Queue {
    class Item internal constructor(
        var title: String,
        var detail: String,
        var percent: Int,
    )

    private val items = ArrayList<Item>()

    // Add a download at the front and return its handle.
    @Synchronized
    fun start(title: String): Item {
        val item = Item(title, "", 0)
        items.add(0, item)
        while (items.size > 100) items.removeAt(items.size - 1)
        push()
        return item
    }

    // Update a running download's progress and status line. youtubedl reports a
    // negative percent during extraction (indeterminate), which we clamp to 0 so
    // only a real failure (via fail) shows the error state.
    @Synchronized
    fun update(item: Item, percent: Int, detail: String) {
        item.percent = percent.coerceAtLeast(0)
        item.detail = detail
        push()
    }

    // Mark a download finished (title becomes the saved file's name).
    @Synchronized
    fun finish(item: Item, title: String) {
        item.title = title
        item.percent = 100
        item.detail = ""
        push()
    }

    // Mark a download failed with a message (percent < 0 renders as an error).
    @Synchronized
    fun fail(item: Item, detail: String) {
        item.percent = -1
        item.detail = detail
        push()
    }

    private fun push() {
        val data = items.joinToString("\u001e") { "${it.title}\u001f${it.detail}\u001f${it.percent}" }
        try {
            Engine.nativeQueue(data)
        } catch (_: Throwable) {
        }
    }
}
