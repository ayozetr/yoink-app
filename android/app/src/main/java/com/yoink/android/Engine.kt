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
import org.json.JSONObject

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

    // Hands the Rust UI the current download folder (absolute path) to show in
    // Settings; "" means the default (Download/Yoink).
    @JvmStatic
    external fun nativeDownloadDir(path: String)

    // Hands the Rust UI the live download queue (U+001E between records, U+001F
    // between title/detail/percent), for the Cola tab.
    @JvmStatic
    external fun nativeQueue(data: String)

    // Auto-tags a just-downloaded audio file in Rust (shared yoink-tag: catalogue
    // lookup + cover/tag writing + LRCLIB lyrics). Blocks the calling thread, so
    // it's invoked from the download worker. Returns the matched "artist - title"
    // or an empty string when nothing was tagged.
    @JvmStatic
    external fun nativeAutotag(
        path: String,
        source: String,
        wantLyrics: Boolean,
        musicFolders: Boolean,
        downloadDir: String,
    ): String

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
        musicFolders: Boolean,
        downloadDir: String,
    ): String

    // One resolved music-import track.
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

    // A resolved music link: its tracklist plus a header for the Inicio card.
    // Cached so analysis and the download don't resolve the link twice.
    private class MusicInfo(
        val url: String,
        val name: String,
        val coverUrl: String,
        val tracks: List<TrackMeta>,
    )

    @Volatile
    private var pendingMusic: MusicInfo? = null

    // A JSON string field, mapping an explicit null to "".
    private fun jstr(o: JSONObject, key: String): String =
        if (o.isNull(key)) "" else o.optString(key, "")

    // Resolve a music link to its full tracklist (reusing the last analysis when
    // it matches the URL). Returns null on an unsupported link or a failure. The
    // Rust side returns the MusicImportInfo as JSON (or {"error": ...}).
    private fun resolveMusic(url: String): MusicInfo? {
        pendingMusic?.let { if (it.url == url) return it }
        val json = try {
            nativeResolveMusic(url)
        } catch (t: Throwable) {
            Log.w("yoink", "resolveMusic failed", t)
            return null
        }
        val info = try {
            val obj = JSONObject(json)
            if (obj.has("error")) {
                Log.w("yoink", "resolve error: ${obj.optString("error")}")
                return null
            }
            val arr = obj.optJSONArray("tracks") ?: return null
            val list = ArrayList<TrackMeta>(arr.length())
            for (i in 0 until arr.length()) {
                val t = arr.getJSONObject(i)
                list.add(
                    TrackMeta(
                        url,
                        jstr(t, "title"),
                        jstr(t, "artists"),
                        jstr(t, "album"),
                        jstr(t, "year"),
                        jstr(t, "isrc"),
                        if (t.isNull("duration_ms")) 0L else t.optLong("duration_ms", 0L),
                        jstr(t, "cover_url"),
                    ),
                )
            }
            if (list.isEmpty()) return null
            MusicInfo(
                url,
                jstr(obj, "name").ifEmpty { list[0].title },
                jstr(obj, "cover_url").ifEmpty { list[0].coverUrl },
                list,
            )
        } catch (e: Exception) {
            Log.w("yoink", "parse resolve failed", e)
            return null
        }
        pendingMusic = info
        return info
    }

    // Run a yt-dlp search and return its raw "-J --flat-playlist" JSON for the
    // Rust scorer. Empty on failure. ytsearch is YouTube, so a PO token applies.
    private fun searchJson(query: String, poToken: Boolean): String {
        return try {
            val req = YoutubeDLRequest(query)
            req.addOption("-J")
            req.addOption("--flat-playlist")
            req.addOption("--no-warnings")
            PoTokenMinter.youtubeArgs(App.appContext, poToken)?.let {
                req.addOption("--extractor-args", it)
            }
            YoutubeDL.getInstance().execute(req).out ?: ""
        } catch (e: Exception) {
            Log.w("yoink", "search failed", e)
            ""
        }
    }

    // Find the best YouTube source for a resolved track: a tight top-5 search,
    // widening to top-10, each ranked by the shared scorer. "" if none matches.
    private fun findYoutubeSource(track: TrackMeta, poToken: Boolean): String {
        for (n in intArrayOf(5, 10)) {
            val json = searchJson("ytsearch$n:${track.title} ${track.artists}", poToken)
            val url = try {
                nativeBestMatch(json, track.title, track.artists, track.durationMs)
            } catch (t: Throwable) {
                ""
            }
            if (url.isNotEmpty()) return url
        }
        return ""
    }

    // The download destination: the user-picked folder (persisted) or the default
    // Download/Yoink. Created if missing.
    fun downloadDir(): File {
        val custom = try {
            App.appContext.getSharedPreferences("yoink", Context.MODE_PRIVATE)
                .getString("download_dir", null)
        } catch (t: Throwable) {
            null
        }
        val dir = if (!custom.isNullOrEmpty()) {
            File(custom)
        } else {
            File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "Yoink")
        }
        dir.mkdirs()
        return dir
    }

    // Called from Rust (the in-app folder browser's "Use this folder"): persist
    // the chosen folder and tell the UI about it.
    @JvmStatic
    fun setDownloadDir(path: String) {
        try {
            App.appContext.getSharedPreferences("yoink", Context.MODE_PRIVATE)
                .edit().putString("download_dir", path).apply()
        } catch (t: Throwable) {
            Log.e("yoink", "setDownloadDir failed", t)
        }
        pushDownloadDir()
        report(0, "carpeta de descargas: $path")
    }

    // Push the current folder (or "" for the default) to the Rust UI.
    fun pushDownloadDir() {
        val path = try {
            App.appContext.getSharedPreferences("yoink", Context.MODE_PRIVATE)
                .getString("download_dir", "") ?: ""
        } catch (t: Throwable) {
            ""
        }
        try {
            nativeDownloadDir(path)
        } catch (t: Throwable) {
            Log.e("yoink", "nativeDownloadDir failed", t)
        }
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
                    val m = resolveMusic(url)
                    when {
                        m == null ->
                            nativeInfoSafe(false, "no se pudo resolver el enlace de música", "", 0, "")
                        m.tracks.size == 1 -> {
                            val t = m.tracks[0]
                            nativeInfoSafe(true, t.title, t.artists, (t.durationMs / 1000).toInt(), t.coverUrl)
                            pushThumbnail(t.coverUrl)
                        }
                        else -> {
                            // Album/playlist: show the collection and its track count.
                            nativeInfoSafe(true, m.name, "${m.tracks.size} canciones", 0, m.coverUrl)
                            pushThumbnail(m.coverUrl)
                        }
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
        poToken: Boolean,
        musicFolders: Boolean,
    ) {
        io.execute {
            if (!waitUntilReady()) {
                Queue.fail(Queue.start(url), "el motor aún no está listo")
                report(-1, "el motor aún no está listo, prueba en unos segundos")
                return@execute
            }
            // Music import: resolve the link (one or many tracks) and download
            // each from its best-matching YouTube source, tagged with the track's
            // own metadata. Music is always audio, whatever the Vídeo/Audio toggle.
            if (nativeDetectMusic(url).isNotEmpty()) {
                val m = resolveMusic(url)
                if (m == null || m.tracks.isEmpty()) {
                    Queue.fail(Queue.start(url), "no se pudo resolver el enlace de música")
                    report(-1, "no se pudo resolver el enlace de música")
                    return@execute
                }
                for (t in m.tracks) {
                    downloadMusicTrack(
                        t, audioFormat, audioBitrate, embedLyrics, poToken, musicFolders,
                        Queue.start("${t.artists} - ${t.title}"),
                    )
                }
                pendingMusic = null
                return@execute
            }
            // Normal yt-dlp download (video or audio).
            val queued = Queue.start(url)
            try {
                val dir = downloadDir()
                val req = YoutubeDLRequest(url)
                req.addOption("-o", dir.absolutePath + "/%(title)s.%(ext)s")
                PoTokenMinter.extractorArgs(App.appContext, poToken, url)?.let {
                    req.addOption("--extractor-args", it)
                }
                if (audioOnly) {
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
                    "yt-dlp: " + if (audioOnly) "audio $audioFormat $audioBitrate"
                    else "video $quality $container subs=$embedSubs chapters=$embedChapters",
                )
                report(0, "iniciando: $url")
                YoutubeDL.getInstance().execute(req) { progress, _, line ->
                    val pct = progress.toInt()
                    Queue.update(queued, pct, if (line.isNullOrBlank()) "" else line)
                    report(pct, if (line.isNullOrBlank()) "descargando…" else line)
                }
                report(100, "completado → ${dir.absolutePath}")
                // Record it in the history (title = the file that just landed).
                val newest = dir.listFiles()?.filter { it.isFile }?.maxByOrNull { it.lastModified() }
                val title = newest?.nameWithoutExtension ?: url
                // Auto-tag a plain audio download from the catalogue. Best-effort.
                if (newest != null && audioOnly) {
                    try {
                        Queue.update(queued, 100, "⋯")
                        val matched = nativeAutotag(
                            newest.absolutePath, "auto", embedLyrics, musicFolders, dir.absolutePath,
                        )
                        if (matched.isNotEmpty()) Log.i("yoink", "autotag: $matched")
                    } catch (t: Throwable) {
                        Log.w("yoink", "autotag failed", t)
                    }
                }
                Queue.finish(queued, title)
                History.add(App.appContext, title)
            } catch (e: Exception) {
                Log.e("yoink", "download failed", e)
                Queue.fail(queued, "error: ${e.message}")
                report(-1, "error: ${e.message}")
            }
        }
    }

    // Download one resolved music track from its best YouTube source, then tag it
    // with the track's own metadata (+ cover, + lyrics). Runs on the io worker,
    // with its own queue item. Best-effort: a no-match or error fails the item.
    private fun downloadMusicTrack(
        track: TrackMeta,
        audioFormat: String,
        audioBitrate: String,
        embedLyrics: Boolean,
        poToken: Boolean,
        musicFolders: Boolean,
        queued: Queue.Item,
    ) {
        try {
            val dir = downloadDir()
            Queue.update(queued, 0, "buscando fuente…")
            report(0, "buscando fuente para: ${track.artists} - ${track.title}")
            val src = findYoutubeSource(track, poToken)
            if (src.isEmpty()) {
                Queue.fail(queued, "sin coincidencia en YouTube")
                report(-1, "sin coincidencia: ${track.artists} - ${track.title}")
                return
            }
            val req = YoutubeDLRequest(src)
            req.addOption("-o", dir.absolutePath + "/%(title)s.%(ext)s")
            // The source is a YouTube video, so attach the PO token too.
            PoTokenMinter.youtubeArgs(App.appContext, poToken)?.let {
                req.addOption("--extractor-args", it)
            }
            req.addOption("-x")
            req.addOption("--audio-format", audioFormat)
            val kbps = audioBitrate.filter { it.isDigit() }
            if (kbps.isNotEmpty()) req.addOption("--audio-quality", kbps + "K")
            Log.i("yoink", "yt-dlp: audio $audioFormat $audioBitrate (music ${track.artists} - ${track.title})")
            report(0, "iniciando: ${track.artists} - ${track.title}")
            YoutubeDL.getInstance().execute(req) { progress, _, line ->
                val pct = progress.toInt()
                Queue.update(queued, pct, if (line.isNullOrBlank()) "" else line)
                report(pct, if (line.isNullOrBlank()) "descargando…" else line)
            }
            val newest = dir.listFiles()?.filter { it.isFile }?.maxByOrNull { it.lastModified() }
            if (newest != null) {
                Queue.update(queued, 100, "⋯")
                try {
                    val ok = nativeTagWith(
                        newest.absolutePath, track.title, track.artists, track.album,
                        track.year, track.isrc, track.coverUrl, embedLyrics,
                        musicFolders, dir.absolutePath,
                    )
                    Log.i("yoink", "tagWith ${track.artists} - ${track.title}: $ok")
                } catch (t: Throwable) {
                    Log.w("yoink", "tagWith failed", t)
                }
            }
            val title = "${track.artists} - ${track.title}"
            Queue.finish(queued, title)
            History.add(App.appContext, title)
        } catch (e: Exception) {
            Log.e("yoink", "music download failed", e)
            Queue.fail(queued, "error: ${e.message}")
            report(-1, "error: ${e.message}")
        }
    }
}
