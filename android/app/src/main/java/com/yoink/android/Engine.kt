// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.os.Environment
import android.util.Log
import com.yausername.youtubedl_android.YoutubeDL
import com.yausername.youtubedl_android.YoutubeDLRequest
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.Executors

// The download engine, called from Rust (Engine.startDownload) and reporting
// progress back to Rust (nativeProgress). youtubedl-android does the real work.
object Engine {
    @Volatile
    var ready = false

    private val io = Executors.newSingleThreadExecutor()
    // Metadata lookups run off their own thread so analyzing a link never queues
    // behind an in-flight download.
    private val meta = Executors.newSingleThreadExecutor()

    // Implemented in Rust (libyoink_android.so).
    @JvmStatic
    external fun nativeProgress(pct: Int, line: String)

    // Hands the Rust UI the system-bar heights (px) so it can inset its chrome
    // out from under the status/navigation bars (see App.onCreate).
    @JvmStatic
    external fun nativeInsets(statusPx: Int, navPx: Int)

    // Hands the Rust UI a URL shared into Yoink from another app (ACTION_SEND);
    // the UI jumps to Inicio with it prefilled (see MainActivity).
    @JvmStatic
    external fun nativeSharedUrl(url: String)

    // Hands the Rust UI a finished metadata lookup. On failure ok=false and
    // title carries the error message (see requestInfo).
    @JvmStatic
    external fun nativeInfo(ok: Boolean, title: String, uploader: String, durationSec: Int, thumbnail: String)

    // Hands the Rust UI a decoded thumbnail: width×height row-major RGBA8 bytes.
    @JvmStatic
    external fun nativeThumbnail(width: Int, height: Int, pixels: ByteArray)

    // Hands the Rust UI the whole download history, newest first (U+001E between
    // records, U+001F between fields), for the Historial tab.
    @JvmStatic
    external fun nativeHistory(data: String)

    // Hands the Rust UI the saved preferences blob at startup to restore state.
    @JvmStatic
    external fun nativePrefs(data: String)

    // Hands the Rust UI the device locale code (e.g. "es") to seed the language.
    @JvmStatic
    external fun nativeLang(code: String)

    // Hands the Rust UI the live download queue (U+001E between records, U+001F
    // between title/detail/percent), for the Cola tab.
    @JvmStatic
    external fun nativeQueue(data: String)

    // Auto-tags a just-downloaded audio file in Rust (shared yoink-tag: catalogue
    // lookup + cover/tag writing + LRCLIB lyrics). Blocks the calling thread, so
    // it's invoked from the download worker. Returns the matched "artist - title"
    // or an empty string when nothing was tagged.
    @JvmStatic
    external fun nativeAutotag(path: String, source: String, wantLyrics: Boolean): String

    // Music source for a URL ("spotify"/"deezer"/"apple"/"tidal"/"amazon") or ""
    // when it is not a resolvable music link. Pure/fast (no network) in Rust.
    @JvmStatic
    external fun nativeDetectMusic(url: String): String

    // Resolves a music link to its first track in Rust (shared yoink-music),
    // returned as title/artists/album/year/isrc/durationMs/coverUrl/count joined
    // by U+001F, or "ERR\u001F<message>". Blocks (network).
    @JvmStatic
    external fun nativeResolveMusic(url: String): String

    // Ranks a yt-dlp "-J --flat-playlist" search dump against a track (spotDL
    // scorer) and returns the best YouTube watch URL, or "". Pure (no network).
    @JvmStatic
    external fun nativeBestMatch(entriesJson: String, title: String, artists: String, durationMs: Long): String

    // Writes explicit source metadata (+ cover, + lyrics) into a downloaded file
    // in Rust (shared yoink-tag). Blocks. Returns "ok" or "".
    @JvmStatic
    external fun nativeTagWith(
        path: String,
        title: String,
        artist: String,
        album: String,
        year: String,
        isrc: String,
        coverUrl: String,
        wantLyrics: Boolean,
    ): String

    // A resolved music-import track, kept so the download reuses the analysis
    // instead of resolving the link twice. Keyed by the original music URL.
    private class TrackMeta(
        val url: String,
        val title: String,
        val artists: String,
        val album: String,
        val year: String,
        val isrc: String,
        val durationMs: Long,
        val coverUrl: String,
    )

    @Volatile
    private var pendingTrack: TrackMeta? = null

    // Resolve a music link to its first track (reusing the last analysis when it
    // matches). Returns null on an unsupported link or a resolve failure.
    private fun resolveTrack(url: String): TrackMeta? {
        pendingTrack?.let { if (it.url == url) return it }
        val blob = try {
            nativeResolveMusic(url)
        } catch (t: Throwable) {
            Log.w("yoink", "resolveMusic failed", t)
            return null
        }
        val f = blob.split('\u001f')
        if (f.isEmpty() || f[0] == "ERR" || f.size < 7) return null
        val track = TrackMeta(url, f[0], f[1], f[2], f[3], f[4], f[5].toLongOrNull() ?: 0L, f[6])
        pendingTrack = track
        return track
    }

    // Run a yt-dlp search and return its raw "-J --flat-playlist" JSON for the
    // Rust scorer. Empty on failure.
    private fun searchJson(query: String): String {
        return try {
            val req = YoutubeDLRequest(query)
            req.addOption("-J")
            req.addOption("--flat-playlist")
            req.addOption("--no-warnings")
            YoutubeDL.getInstance().execute(req).out ?: ""
        } catch (e: Exception) {
            Log.w("yoink", "search failed", e)
            ""
        }
    }

    // Find the best YouTube source for a resolved track: a tight top-5 search,
    // widening to top-10, each ranked by the shared scorer. "" if none matches.
    private fun findYoutubeSource(track: TrackMeta): String {
        for (n in intArrayOf(5, 10)) {
            val json = searchJson("ytsearch$n:${track.title} ${track.artists}")
            val url = try {
                nativeBestMatch(json, track.title, track.artists, track.durationMs)
            } catch (t: Throwable) {
                ""
            }
            if (url.isNotEmpty()) return url
        }
        return ""
    }

    // Called from Rust when a preference changes; persist the opaque blob.
    @JvmStatic
    fun savePrefs(blob: String) {
        try {
            App.appContext.getSharedPreferences("yoink", Context.MODE_PRIVATE)
                .edit().putString("prefs", blob).apply()
        } catch (t: Throwable) {
            Log.e("yoink", "savePrefs failed", t)
        }
    }

    // Convenience so Kotlin-side events also surface in the UI.
    fun report(pct: Int, line: String) {
        try {
            nativeProgress(pct, line)
        } catch (t: Throwable) {
            Log.e("yoink", "nativeProgress failed", t)
        }
    }

    // Blocks until the engine finishes its one-time init (unpacking Python +
    // updating yt-dlp), or the timeout. Analysis fired at share/launch time
    // would otherwise race that init and fail.
    private fun waitUntilReady(timeoutMs: Long = 45_000): Boolean {
        val deadline = System.currentTimeMillis() + timeoutMs
        while (!ready && System.currentTimeMillis() < deadline) {
            try {
                Thread.sleep(200)
            } catch (e: InterruptedException) {
                return ready
            }
        }
        return ready
    }

    // Called from Rust when a link needs analyzing (metadata card on Inicio).
    @JvmStatic
    fun requestInfo(url: String) {
        meta.execute {
            if (!waitUntilReady()) {
                nativeInfoSafe(false, "el motor aún no está listo", "", 0, "")
                return@execute
            }
            try {
                // A Spotify/Deezer/… link resolves to its track metadata (shared
                // yoink-music) instead of going through yt-dlp getInfo.
                if (nativeDetectMusic(url).isNotEmpty()) {
                    val t = resolveTrack(url)
                    if (t == null) {
                        nativeInfoSafe(false, "no se pudo resolver el enlace de música", "", 0, "")
                    } else {
                        nativeInfoSafe(true, t.title, t.artists, (t.durationMs / 1000).toInt(), t.coverUrl)
                        pushThumbnail(t.coverUrl)
                    }
                    return@execute
                }
                val info = YoutubeDL.getInstance().getInfo(url)
                val thumb = info.thumbnail ?: ""
                nativeInfoSafe(true, info.title ?: "", info.uploader ?: "", info.duration, thumb)
                pushThumbnail(thumb)
            } catch (e: Exception) {
                Log.e("yoink", "getInfo failed", e)
                nativeInfoSafe(false, "no se pudo analizar el enlace", "", 0, "")
            }
        }
    }

    private fun nativeInfoSafe(ok: Boolean, title: String, uploader: String, dur: Int, thumb: String) {
        try {
            nativeInfo(ok, title, uploader, dur, thumb)
        } catch (t: Throwable) {
            Log.e("yoink", "nativeInfo failed", t)
        }
    }

    // Downloads and decodes a thumbnail, then hands its RGBA pixels to Rust.
    // Runs on the caller's thread (the metadata executor), after the text card
    // is already up, so the image just pops in when ready.
    private fun pushThumbnail(thumbUrl: String) {
        if (thumbUrl.isEmpty()) return
        var conn: HttpURLConnection? = null
        try {
            conn = (URL(thumbUrl).openConnection() as HttpURLConnection).apply {
                connectTimeout = 10_000
                readTimeout = 10_000
            }
            val bmp = conn.inputStream.use { BitmapFactory.decodeStream(it) } ?: return
            // Cap the width so the JNI copy and texture stay small.
            val maxW = 640
            val scaled = if (bmp.width > maxW) {
                Bitmap.createScaledBitmap(bmp, maxW, bmp.height * maxW / bmp.width, true)
            } else {
                bmp
            }
            val w = scaled.width
            val h = scaled.height
            val argb = IntArray(w * h)
            scaled.getPixels(argb, 0, w, 0, 0, w, h)
            val rgba = ByteArray(w * h * 4)
            for (i in argb.indices) {
                val p = argb[i]
                rgba[i * 4] = ((p shr 16) and 0xFF).toByte() // R
                rgba[i * 4 + 1] = ((p shr 8) and 0xFF).toByte() // G
                rgba[i * 4 + 2] = (p and 0xFF).toByte() // B
                rgba[i * 4 + 3] = ((p shr 24) and 0xFF).toByte() // A
            }
            try {
                nativeThumbnail(w, h, rgba)
            } catch (t: Throwable) {
                Log.e("yoink", "nativeThumbnail failed", t)
            }
        } catch (e: Exception) {
            Log.w("yoink", "thumbnail fetch failed", e)
        } finally {
            conn?.disconnect()
        }
    }

    // Called from Rust when the user taps "Descargar", carrying the chosen
    // options. Translates them into the yt-dlp request.
    @JvmStatic
    fun startDownload(
        url: String,
        audioOnly: Boolean,
        quality: String,
        container: String,
        audioFormat: String,
        audioBitrate: String,
        embedSubs: Boolean,
        embedChapters: Boolean,
        embedLyrics: Boolean,
    ) {
        val queued = Queue.start(url)
        io.execute {
            if (!waitUntilReady()) {
                Queue.fail(queued, "el motor aún no está listo")
                report(-1, "el motor aún no está listo, prueba en unos segundos")
                return@execute
            }
            try {
                val dir = File(
                    Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS),
                    "Yoink",
                )
                dir.mkdirs()
                // Music import: a Spotify/Deezer/… link resolves to a track, and
                // we download the best-matching YouTube source instead, then tag
                // it with the track's own metadata.
                val track = if (nativeDetectMusic(url).isNotEmpty()) resolveTrack(url) else null
                if (nativeDetectMusic(url).isNotEmpty() && track == null) {
                    Queue.fail(queued, "no se pudo resolver el enlace de música")
                    report(-1, "no se pudo resolver el enlace de música")
                    return@execute
                }
                var downloadUrl = url
                if (track != null) {
                    Queue.update(queued, 0, "buscando fuente…")
                    report(0, "buscando fuente para: ${track.artists} - ${track.title}")
                    downloadUrl = findYoutubeSource(track)
                    if (downloadUrl.isEmpty()) {
                        Queue.fail(queued, "sin coincidencia en YouTube")
                        report(-1, "sin coincidencia en YouTube")
                        return@execute
                    }
                }
                // A music link always yields audio, whatever the Vídeo/Audio toggle.
                val wantAudio = audioOnly || track != null
                val req = YoutubeDLRequest(downloadUrl)
                req.addOption("-o", dir.absolutePath + "/%(title)s.%(ext)s")
                if (wantAudio) {
                    req.addOption("-x")
                    req.addOption("--audio-format", audioFormat)
                    // "320 kbps" -> "320K"
                    val kbps = audioBitrate.filter { it.isDigit() }
                    if (kbps.isNotEmpty()) req.addOption("--audio-quality", kbps + "K")
                } else {
                    // "1080p" -> 1080; "Mejor" / anything non-numeric -> best.
                    val h = quality.takeWhile { it.isDigit() }
                    req.addOption(
                        "-f",
                        if (h.isEmpty()) "bv*+ba/b" else "bv*[height<=$h]+ba/b[height<=$h]/b",
                    )
                    req.addOption("--merge-output-format", container)
                    if (embedSubs) {
                        req.addOption("--write-subs")
                        req.addOption("--embed-subs")
                    }
                    if (embedChapters) req.addOption("--embed-chapters")
                }
                Log.i(
                    "yoink",
                    "yt-dlp: " + if (wantAudio) {
                        "audio $audioFormat $audioBitrate" +
                            if (track != null) " (music ${track.artists} - ${track.title})" else ""
                    } else {
                        "video $quality $container subs=$embedSubs chapters=$embedChapters"
                    },
                )
                report(0, "iniciando: $downloadUrl")
                YoutubeDL.getInstance().execute(req) { progress, _, line ->
                    val pct = progress.toInt()
                    Queue.update(queued, pct, if (line.isNullOrBlank()) "" else line)
                    report(pct, if (line.isNullOrBlank()) "descargando…" else line)
                }
                report(100, "completado → ${dir.absolutePath}")
                val newest = dir.listFiles()?.filter { it.isFile }?.maxByOrNull { it.lastModified() }
                // Tag audio: a music import writes the resolved track's own
                // metadata (title/artist/album/cover + lyrics); a plain audio
                // download is auto-tagged from the catalogue. Best-effort.
                if (newest != null && wantAudio) {
                    try {
                        Queue.update(queued, 100, "⋯")
                        if (track != null) {
                            val ok = nativeTagWith(
                                newest.absolutePath, track.title, track.artists, track.album,
                                track.year, track.isrc, track.coverUrl, embedLyrics,
                            )
                            Log.i("yoink", "tagWith ${track.artists} - ${track.title}: $ok")
                        } else {
                            val matched = nativeAutotag(newest.absolutePath, "auto", embedLyrics)
                            if (matched.isNotEmpty()) Log.i("yoink", "autotag: $matched")
                        }
                    } catch (t: Throwable) {
                        Log.w("yoink", "tagging failed", t)
                    }
                }
                // History/queue title: the resolved track for a music import, else
                // the file that just landed.
                val title = if (track != null) {
                    "${track.artists} - ${track.title}"
                } else {
                    newest?.nameWithoutExtension ?: url
                }
                if (track != null) pendingTrack = null
                Queue.finish(queued, title)
                History.add(App.appContext, title)
            } catch (e: Exception) {
                Log.e("yoink", "download failed", e)
                Queue.fail(queued, "error: ${e.message}")
                report(-1, "error: ${e.message}")
            }
        }
    }
}
