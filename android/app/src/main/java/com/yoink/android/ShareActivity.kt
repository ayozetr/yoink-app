// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

package com.yoink.android

import android.app.Activity
import android.content.Intent
import android.graphics.BitmapFactory
import android.os.Bundle
import android.view.View
import android.widget.Button
import android.widget.ImageView
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.Executors

// A small popup shown over the app you shared a link from (ACTION_SEND): a quick
// preview of the link with a Vídeo/Audio choice and a one-tap background
// download, so you don't have to open the full app. "Abrir en Yoink" hands the
// link to the main app for the full set of options.
class ShareActivity : Activity() {
    private var url: String = ""
    private var audioOnly = true
    private val io = Executors.newSingleThreadExecutor()

    @Volatile
    private var thumbShown = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        url = extractUrl(intent)
        if (url.isEmpty()) {
            finish()
            return
        }
        setContentView(R.layout.activity_share)
        audioOnly = lastKindAudio()
        updateToggle()

        // A tap on the scrim (outside the card) dismisses the popup, like a dialog.
        findViewById<View>(R.id.share_root).setOnClickListener { finish() }
        findViewById<TextView>(R.id.share_video).setOnClickListener { audioOnly = false; updateToggle() }
        findViewById<TextView>(R.id.share_audio).setOnClickListener { audioOnly = true; updateToggle() }
        findViewById<Button>(R.id.share_download).setOnClickListener { startDownload() }
        findViewById<Button>(R.id.share_open).setOnClickListener { openInApp() }

        // For a YouTube link the thumbnail URL is derivable from the video id, so
        // show the cover at once instead of waiting for the full analyze.
        youtubeThumb(url)?.let { loadThumb(it) }
        analyze()
    }

    // The hqdefault thumbnail for a YouTube video id pulled from the URL, or null.
    private fun youtubeThumb(u: String): String? {
        val id = Regex("""(?:v=|/shorts/|/embed/|youtu\.be/)([A-Za-z0-9_-]{11})""")
            .find(u)?.groupValues?.getOrNull(1) ?: return null
        return "https://i.ytimg.com/vi/$id/hqdefault.jpg"
    }

    private fun extractUrl(intent: Intent?): String {
        intent ?: return ""
        if (intent.action != Intent.ACTION_SEND || intent.type != "text/plain") return ""
        val shared = intent.getStringExtra(Intent.EXTRA_TEXT) ?: return ""
        // Share text often wraps the link in a title, so pull the first URL out.
        return Regex("""https?://\S+""").find(shared)?.value ?: shared.trim()
    }

    // The app's last Vídeo/Audio choice, so the popup defaults to it. Field 1 of
    // yoink-ui's prefs_blob is the kind ("1" = audio, "0" = video).
    private fun lastKindAudio(): Boolean = try {
        val blob = getSharedPreferences("yoink", MODE_PRIVATE).getString("prefs", "") ?: ""
        blob.split('\u001f').getOrNull(1) != "0"
    } catch (t: Throwable) {
        true
    }

    private fun updateToggle() {
        val video = findViewById<TextView>(R.id.share_video)
        val audio = findViewById<TextView>(R.id.share_audio)
        video.setBackgroundResource(if (!audioOnly) R.drawable.bg_toggle_on else android.R.color.transparent)
        audio.setBackgroundResource(if (audioOnly) R.drawable.bg_toggle_on else android.R.color.transparent)
        video.setTextColor(getColor(if (!audioOnly) R.color.yoink_text else R.color.yoink_text_dim))
        audio.setTextColor(getColor(if (audioOnly) R.color.yoink_text else R.color.yoink_text_dim))
    }

    private fun analyze() {
        Engine.analyzeForShare(url) { ok, title, thumb ->
            runOnUiThread {
                if (isFinishing) return@runOnUiThread
                findViewById<TextView>(R.id.share_label).text =
                    if (ok) title.ifEmpty { url } else getString(R.string.share_failed)
                // The preview is ready once the title is in; drop the spinner.
                // The cover, if it isn't shown yet, fills in when its load ends.
                if (!thumbShown) findViewById<ProgressBar>(R.id.share_spinner).visibility = View.GONE
            }
            if (ok && thumb.isNotEmpty() && !thumbShown) loadThumb(thumb)
        }
    }

    private fun loadThumb(thumbUrl: String) {
        if (thumbShown) return
        io.execute {
            val bmp = try {
                val c = (URL(thumbUrl).openConnection() as HttpURLConnection).apply {
                    connectTimeout = 8000
                    readTimeout = 8000
                }
                c.inputStream.use { BitmapFactory.decodeStream(it) }
            } catch (t: Throwable) {
                null
            }
            runOnUiThread {
                if (isFinishing || thumbShown || bmp == null) return@runOnUiThread
                findViewById<ImageView>(R.id.share_thumb).setImageBitmap(bmp)
                findViewById<ProgressBar>(R.id.share_spinner).visibility = View.GONE
                thumbShown = true
            }
        }
    }

    private fun startDownload() {
        // Works whether or not the analyze has finished: the download re-runs
        // yt-dlp on the URL anyway. The foreground service + notifications
        // (already set up) report progress and completion.
        Engine.enqueueShare(url, audioOnly)
        Toast.makeText(this, R.string.share_queued, Toast.LENGTH_SHORT).show()
        finish()
    }

    private fun openInApp() {
        startActivity(
            Intent(this, MainActivity::class.java).apply {
                action = Intent.ACTION_SEND
                type = "text/plain"
                putExtra(Intent.EXTRA_TEXT, url)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
            },
        )
        finish()
    }
}
