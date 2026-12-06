// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.app.PendingIntent
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.MediaScannerConnection
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.webkit.MimeTypeMap
import com.yausername.aria2c.Aria2c
import com.yausername.youtubedl_android.YoutubeDL
import com.yausername.youtubedl_android.YoutubeDLRequest
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.Executors
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.atomic.AtomicInteger

// The download engine, called from Rust (Engine.startDownload) and reporting
// progress back to Rust (nativeProgress). youtubedl-android does the real work.
object Engine {
    @Volatile
    var ready = false

    // Control tasks (yt-dlp update, the self-update download/install).
    private val io = Executors.newSingleThreadExecutor()
    // Actual downloads run on a small pool, so a queue (or a playlist/album)
    // downloads a few at a time instead of strictly one after another. Each
    // download writes into its own temp subdir (see downloadLink), so the files
    // of concurrent downloads never get mixed up.
    private val downloads = Executors.newFixedThreadPool(2)
    // Metadata lookups run off their own thread so analyzing a link never queues
    // behind an in-flight download.
    private val meta = Executors.newSingleThreadExecutor()
    // What the last analyses said about each link, for its queue item and the
    // history entry its download leaves.
    private class LinkInfo(
        val title: String,
        val uploader: String,
        val thumb: String,
        val isPlaylist: Boolean = false,
    )
    private val infoCache = java.util.Collections.synchronizedMap(
        object : LinkedHashMap<String, LinkInfo>(16, 0.75f, true) {
            override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, LinkInfo>?) = size > 64
        },
    )

    // Implemented in Rust (libyoink_android.so).
    @JvmStatic
    external fun nativeProgress(pct: Int, line: String)

    // Self-update progress for the UI's update toast (separate from the download
    // progress log): 0..=99 downloading, 100 handed to the installer, <0 failed.
    @JvmStatic
    external fun nativeUpdateProgress(pct: Int)

    // Hands the Rust UI the system-bar heights (px) so it can inset its chrome
    // out from under the status/navigation bars (see App.onCreate).
    @JvmStatic
    external fun nativeInsets(statusPx: Int, navPx: Int)

    // Hands the Rust UI a URL shared into Yoink from another app (ACTION_SEND);
    // the UI jumps to Inicio with it prefilled (see MainActivity).
    @JvmStatic
    external fun nativeSharedUrl(url: String)

    // Hands the Rust UI a URL found on the clipboard (opt-in auto-detect, from
    // MainActivity.onResume); the UI prefills Inicio only if the bar is empty.
    @JvmStatic
    external fun nativeClipboardSuggestion(url: String)

    // Tells the Rust UI whether to run the first-launch onboarding (pushed once
    // at startup from App.onCreate).
    @JvmStatic
    external fun nativeOnboarding(show: Boolean)

    // Onboarding buttons (called from Rust): ask for each permission with context,
    // and mark the flow finished so it won't show again.
    @JvmStatic
    fun onboardNotifications(@Suppress("UNUSED_PARAMETER") ignored: String) =
        MainActivity.requestNotificationPermission()

    @JvmStatic
    fun onboardStorage(@Suppress("UNUSED_PARAMETER") ignored: String) =
        MainActivity.requestStorageAccess()

    // Called from Rust (Settings / onboarding button): open the system dialog to
    // exempt Yoink from battery optimization, so the background update check can
    // run reliably. The user still confirms; onResume re-pushes the new state.
    @JvmStatic
    fun requestBatteryExemption(@Suppress("UNUSED_PARAMETER") ignored: String) =
        MainActivity.requestBatteryExemption()

    @JvmStatic
    fun onboardDone(@Suppress("UNUSED_PARAMETER") ignored: String) {
        try {
            App.appContext.getSharedPreferences("yoink", Context.MODE_PRIVATE)
                .edit().putBoolean("onboarding_done", true).apply()
        } catch (_: Throwable) {
        }
    }

    // Called from Rust when the UI's overlay state changes ("1" an overlay is
    // open — terms/licenses, folder browser, tag panel, onboarding past step 1 —
    // "0" none), so MainActivity's Back button knows whether to close it.
    @JvmStatic
    fun setOverlay(flag: String) {
        App.hasOverlay = flag == "1"
    }

    // Tell the Rust UI the hardware Back button was pressed (close the top-most
    // overlay). Only called while App.hasOverlay is true.
    @JvmStatic
    external fun nativeBack()

    // Hands the Rust UI a finished metadata lookup. On failure ok=false and
    // title carries the error message (see requestInfo).
    @JvmStatic
    external fun nativeInfo(
        ok: Boolean,
        title: String,
        uploader: String,
        durationSec: Int,
        thumbnail: String,
        hasSubs: Boolean,
        hasChapters: Boolean,
        hasLossless: Boolean,
        heights: String,
    )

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

    // Fetches latest.json in Rust and, if a newer APK is published for this ABI,
    // returns "version\u001Furl\u001Fsignature" (and stashes it for the UI banner);
    // "" when up to date/offline. Blocks (network).
    @JvmStatic
    external fun nativeCheckUpdate(currentVersion: String, abi: String): String

    // Verifies a downloaded update APK's minisign signature in Rust (fail-closed).
    @JvmStatic
    external fun nativeVerifyApk(path: String, signature: String): Boolean

    // Asks the Rust UI to surface the in-app update (from tapping the "new
    // version" notification): it jumps to the Inicio update banner.
    @JvmStatic
    external fun nativeShowUpdate()

    // Hands the Rust UI live-search results as a JSON array of {title,url,subtitle}.
    @JvmStatic
    external fun nativeSearchResults(json: String)

    // Hands the Rust UI one search result's thumbnail (keyed by the hit's url) as
    // width x height RGBA8 pixels.
    @JvmStatic
    external fun nativeSearchThumb(url: String, width: Int, height: Int, pixels: ByteArray)

    // Hands the Rust UI one history entry's thumbnail (keyed by the entry's id).
    @JvmStatic
    external fun nativeHistoryThumb(id: String, width: Int, height: Int, pixels: ByteArray)

    // Tells the Rust UI the app's version, its yt-dlp's and the last yt-dlp action.
    @JvmStatic
    external fun nativeAbout(app: String, ytdlp: String, status: String)

    // Tells the Rust UI whether the system is in dark mode (the "System" theme).
    @JvmStatic
    external fun nativeSystemDark(dark: Boolean)

    // Whether the app is exempt from the OS battery optimizer (for Settings /
    // onboarding). Pushed at startup and on resume.
    @JvmStatic
    external fun nativeBatteryState(exempt: Boolean)

    // Read the current battery-optimization exemption and hand it to the Rust UI.
    fun pushBatteryState(ctx: Context) {
        try {
            val pm = ctx.getSystemService(Context.POWER_SERVICE) as android.os.PowerManager
            nativeBatteryState(pm.isIgnoringBatteryOptimizations(ctx.packageName))
        } catch (t: Throwable) {
            Log.w("yoink", "pushBatteryState failed", t)
        }
    }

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

    // Live search from the Inicio bar: a dedicated executor so it doesn't queue
    // behind downloads, and a generation guard so a slow result can't overwrite a
    // newer query's.
    private val searchExec = Executors.newSingleThreadExecutor()
    private val searchGen = AtomicInteger(0)
    // The results' thumbnails load three at a time, beside the search itself.
    private val thumbExec = Executors.newFixedThreadPool(3)

    // Called from Rust with "source\u001Fquery"; runs yt/sc search and pushes a
    // JSON array of {title,url,subtitle} back for the dropdown.
    @JvmStatic
    fun search(arg: String) {
        val parts = arg.split('\u001f')
        if (parts.size < 2) return
        val source = parts[0]
        val query = parts[1].trim()
        if (query.isEmpty()) return
        val gen = searchGen.incrementAndGet()
        searchExec.execute {
            if (gen != searchGen.get()) return@execute
            try {
                // Ask for a few more than shown: channels and playlists are left out.
                val prefix = if (source == "soundcloud") "scsearch10:" else "ytsearch10:"
                val raw = searchJson("$prefix$query", false)
                if (gen != searchGen.get()) return@execute
                val out = JSONArray()
                val thumbs = ArrayList<Pair<String, String>>() // hit url -> thumbnail url
                val entries = JSONObject(raw).optJSONArray("entries")
                if (entries != null) {
                    for (i in 0 until entries.length()) {
                        if (out.length() >= 8) break
                        val e = entries.optJSONObject(i) ?: continue
                        if (!isPlayableEntry(e)) continue
                        val title = e.optString("title")
                        if (title.isEmpty()) continue
                        var url = e.optString("url")
                        if (!url.startsWith("http") && source != "soundcloud") {
                            val id = e.optString("id")
                            if (id.isNotEmpty()) url = "https://www.youtube.com/watch?v=$id"
                        }
                        if (!url.startsWith("http")) continue
                        val who = e.optString("uploader").ifEmpty { e.optString("channel") }
                        val dur = e.optDouble("duration", 0.0).toInt()
                        val sub = buildString {
                            if (who.isNotEmpty()) append(who)
                            if (dur > 0) {
                                if (isNotEmpty()) append(" · ")
                                append(
                                    if (dur >= 3600) "%d:%02d:%02d".format(dur / 3600, dur / 60 % 60, dur % 60)
                                    else "%d:%02d".format(dur / 60, dur % 60),
                                )
                            }
                        }
                        out.put(JSONObject().put("title", title).put("url", url).put("subtitle", sub))
                        searchThumb(e)?.let { thumbs.add(url to it) }
                    }
                }
                if (gen == searchGen.get()) nativeSearchResults(out.toString())
                // The results show at once; their thumbnails pop in as they load,
                // a few at a time, unless a newer search has replaced them.
                for ((hit, thumb) in thumbs) {
                    thumbExec.execute {
                        if (gen != searchGen.get()) return@execute
                        val (w, h, rgba) = fetchRgba(thumb, 240) ?: return@execute
                        if (gen == searchGen.get()) {
                            try {
                                nativeSearchThumb(hit, w, h, rgba)
                            } catch (t: Throwable) {
                                Log.e("yoink", "nativeSearchThumb failed", t)
                            }
                        }
                    }
                }
            } catch (t: Throwable) {
                Log.w("yoink", "search error", t)
                if (gen == searchGen.get()) nativeSearchResults("[]")
            }
        }
    }

    // Whether a search entry is something to download (a video or a track), not a
    // channel, user or playlist page, which a search for an artist's name brings
    // up first (yt-dlp's YoutubeTab / SoundcloudUser / SoundcloudSet entries).
    private fun isPlayableEntry(e: JSONObject): Boolean {
        val ie = e.optString("ie_key")
        if (ie.isNotEmpty()) return ie == "Youtube" || ie == "Soundcloud"
        val url = e.optString("url")
        return listOf("/channel/", "/@", "/c/", "/user/", "/playlist", "/sets/")
            .none { url.contains(it) }
    }

    // A search entry's thumbnail for the results list: the smallest one at least
    // 200 px wide (YouTube gives 360 and 720, SoundCloud 16 to 500), else the
    // widest there is. Null when the entry has none.
    private fun searchThumb(e: JSONObject): String? {
        val list = e.optJSONArray("thumbnails")
        var best: Pair<Int, String>? = null
        var widest: Pair<Int, String>? = null
        if (list != null) {
            for (i in 0 until list.length()) {
                val t = list.optJSONObject(i) ?: continue
                val u = t.optString("url")
                if (!u.startsWith("https://")) continue
                val w = t.optInt("width", 0)
                if (w >= 200 && (best == null || w < best.first)) best = w to u
                if (widest == null || w > widest.first) widest = w to u
            }
        }
        return (best ?: widest)?.second
            ?: e.optString("thumbnail").takeIf { it.startsWith("https://") }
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

    // A real http(s) link (the only thing we hand to yt-dlp as a positional, to
    // keep a "-"-prefixed value from being read as a yt-dlp option).
    private fun isHttpUrl(s: String): Boolean =
        s.startsWith("http://") || s.startsWith("https://")

    // The file a download produced: the largest file in `dir` that wasn't in
    // `before` (bigger than any subtitle/thumbnail sidecar), or null if nothing
    // new appeared (e.g. the file already existed and yt-dlp skipped it). This
    // avoids a scan by mtime, which is unreliable — yt-dlp stamps the finished
    // file with the source's Last-Modified (often years old), so the just-
    // downloaded file is frequently NOT the newest in the folder, and tagging or
    // relocating "the newest" would clobber an unrelated pre-existing file.
    private fun producedFile(dir: File, before: Set<String>): File? =
        dir.listFiles()?.filter { it.isFile && it.name !in before }?.maxByOrNull { it.length() }

    // Delete any per-download temp subdirs left behind by a crash or force-stop
    // (normally each download's own finally block removes its own). Called once
    // at startup.
    fun cleanupTempDirs() {
        try {
            downloadDir().listFiles()
                ?.filter { it.isDirectory && it.name.startsWith(".yoink_tmp_") }
                ?.forEach { it.deleteRecursively() }
        } catch (_: Throwable) {
        }
    }

    // Move a just-downloaded file out of its temp subdir into the download folder,
    // replacing any same-named file there. A rename within the same folder is
    // instant; the copy is only a cross-filesystem fallback that shouldn't happen.
    private fun moveIntoDownloads(file: File, dir: File): File {
        val dest = File(dir, file.name)
        if (dest.absolutePath == file.absolutePath) return dest
        if (dest.exists()) dest.delete()
        if (!file.renameTo(dest)) {
            file.copyTo(dest, overwrite = true)
            file.delete()
        }
        return dest
    }

    // Index a finished download in Android's MediaStore, so it shows up in the
    // gallery and in other apps' media pickers (WhatsApp, etc.) right away. We
    // write the file directly (MANAGE_EXTERNAL_STORAGE), which doesn't register
    // it, so without this a fresh download stays invisible until something else
    // scans it (the user hit this: a just-downloaded video wasn't shareable until
    // they shared it from the history, which scans). Best-effort.
    private fun scanMedia(f: File?) {
        f ?: return
        try {
            val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(f.extension.lowercase())
            MediaScannerConnection.scanFile(
                App.appContext, arrayOf(f.absolutePath), mime?.let { arrayOf(it) }, null,
            )
        } catch (t: Throwable) {
            Log.w("yoink", "media scan failed for ${f.name}", t)
        }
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

    // Called from Rust (the paste button beside the link bar): read the clipboard
    // and hand its text to the UI the way a share does. Android only lets the
    // focused app read it, from the main thread.
    @JvmStatic
    fun pasteClipboard(@Suppress("UNUSED_PARAMETER") ignored: String) {
        Handler(Looper.getMainLooper()).post {
            try {
                val cm = App.appContext.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                val clip = cm.primaryClip
                val text = clip?.takeIf { it.itemCount > 0 }
                    ?.getItemAt(0)?.coerceToText(App.appContext)?.toString()?.trim()
                if (text.isNullOrEmpty()) {
                    Log.i("yoink", "pasteClipboard: no text on the clipboard")
                    return@post
                }
                nativeSharedUrl(text)
            } catch (t: Throwable) {
                Log.w("yoink", "pasteClipboard failed", t)
            }
        }
    }

    // Called from Rust when the app's theme changes ("1" dark, "0" light).
    @JvmStatic
    fun setDarkBars(dark: String) = MainActivity.setDarkBars(dark == "1")

    // A failed download's message for its queue card: yt-dlp's own "ERROR:" line
    // when there is one (its exceptions carry the whole log), else the message.
    private fun errorLine(e: Exception): String {
        val msg = e.message.orEmpty()
        val line = msg.lineSequence().lastOrNull { it.contains("ERROR:") } ?: msg.lineSequence().firstOrNull()
        return line.orEmpty().substringAfter("ERROR:").trim().take(300)
    }

    // --- Ajustes: about and yt-dlp ------------------------------------------------

    @Volatile
    private var ytdlpStatus = ""

    // Hand Ajustes the versions and the last yt-dlp action's state.
    fun pushAbout(status: String = ytdlpStatus) {
        ytdlpStatus = status
        val ctx = App.appContext
        val app = try {
            @Suppress("DEPRECATION")
            ctx.packageManager.getPackageInfo(ctx.packageName, 0).versionName ?: ""
        } catch (_: Throwable) {
            ""
        }
        val ytdlp = if (ready) (try { YoutubeDL.getInstance().version(ctx) } catch (_: Throwable) { null } ?: "") else ""
        try {
            nativeAbout(app, ytdlp, status)
        } catch (_: Throwable) {
        }
    }

    // Called from Rust (Ajustes): update yt-dlp now, after any running download
    // (on the io worker), and say how it went.
    @JvmStatic
    fun ytdlpUpdate(@Suppress("UNUSED_PARAMETER") ignored: String) {
        pushAbout("updating")
        io.execute {
            val status = try {
                val before = YoutubeDL.getInstance().version(App.appContext)
                YoutubeDL.getInstance().updateYoutubeDL(App.appContext, YoutubeDL.UpdateChannel.NIGHTLY)
                App.markYtdlpUpdated(App.appContext)
                if (YoutubeDL.getInstance().version(App.appContext) != before) "updated" else "uptodate"
            } catch (t: Throwable) {
                Log.w("yoink", "yt-dlp update failed", t)
                "failed"
            }
            pushAbout(status)
        }
    }

    // Called from Rust (Ajustes): clear yt-dlp's cache (signature / PO token
    // caches that can go stale), after any running download.
    @JvmStatic
    fun ytdlpClearCache(@Suppress("UNUSED_PARAMETER") ignored: String) {
        pushAbout("clearing")
        io.execute {
            val status = try {
                val req = YoutubeDLRequest(emptyList())
                req.addOption("--rm-cache-dir")
                YoutubeDL.getInstance().execute(req)
                "cleared"
            } catch (t: Throwable) {
                Log.w("yoink", "yt-dlp cache clear failed", t)
                "failed"
            }
            pushAbout(status)
        }
    }

    // Called from Rust (Ajustes › About): open a web page in the browser.
    @JvmStatic
    fun openUrl(url: String) {
        if (!url.startsWith("https://")) return
        try {
            App.appContext.startActivity(
                Intent(Intent.ACTION_VIEW, android.net.Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            )
        } catch (t: Throwable) {
            Log.w("yoink", "openUrl failed", t)
        }
    }

    // --- Cola ---------------------------------------------------------------------

    // Called from Rust (the queue card's actions), each with the item's id.
    @JvmStatic
    fun queueCancel(id: String) = Queue.cancel(id)

    @JvmStatic
    fun queueRetry(id: String) = Queue.retry(id)

    @JvmStatic
    fun queueRemove(id: String) = Queue.remove(id)

    @JvmStatic
    fun queueClearFinished(@Suppress("UNUSED_PARAMETER") ignored: String) = Queue.clearFinished()

    // --- Historial ------------------------------------------------------------

    // Called from Rust (the history card's actions), each with the entry's id.
    @JvmStatic
    fun historyOpen(id: String) = History.open(App.appContext, id)

    @JvmStatic
    fun historyShare(id: String) = History.share(App.appContext, id)

    @JvmStatic
    fun historyRemove(id: String) = History.remove(App.appContext, id)

    @JvmStatic
    fun historyClear(@Suppress("UNUSED_PARAMETER") ignored: String) = History.clear(App.appContext)

    // Called from Rust (the manual tag panel's "Aplicar"): payload is
    // "id\u1Ftitle\u1Fartist\u1Falbum\u1Fyear\u1Fcover". Applies the chosen tags +
    // cover to the entry's file (reusing nativeTagWith, which also fetches lyrics
    // and relocates into Artist/Album when that's on), then updates the history.
    @JvmStatic
    fun tagApply(data: String) {
        val f = data.split('\u001f')
        val id = f.getOrNull(0) ?: return
        val title = f.getOrNull(1).orEmpty()
        val artist = f.getOrNull(2).orEmpty()
        val album = f.getOrNull(3).orEmpty()
        val year = f.getOrNull(4).orEmpty()
        val cover = f.getOrNull(5).orEmpty()
        val entry = History.find(id) ?: return
        if (entry.path.isEmpty()) return
        io.execute {
            try {
                // Honour the same lyrics / music-folders prefs as a download.
                val blob = App.appContext.getSharedPreferences("yoink", Context.MODE_PRIVATE)
                    .getString("prefs", "").orEmpty()
                val p = blob.split('\u001f')
                val musicFolders = p.getOrNull(9) == "1"
                val lyrics = p.getOrNull(10) == "1"
                val newPath = nativeTagWith(
                    entry.path, title, artist, album, year, "", cover, lyrics, musicFolders,
                    downloadDir().absolutePath,
                )
                val finalPath = newPath.ifEmpty { entry.path }
                scanMedia(File(finalPath))
                History.retag(App.appContext, id, finalPath, title, artist, cover)
                report(0, "etiquetado: $artist - $title")
            } catch (t: Throwable) {
                Log.w("yoink", "tagApply failed", t)
            }
        }
    }

    // Called from Rust when a card without its thumbnail scrolls into view: "h:"
    // plus a history entry's id, or "q:" plus a queue item's.
    @JvmStatic
    fun historyThumb(id: String) {
        val thumb = when {
            // The tag panel keys covers by their URL directly.
            id.startsWith("http") -> id
            id.startsWith("h:") -> History.find(id.removePrefix("h:"))?.thumb
            id.startsWith("q:") -> Queue.find(id.removePrefix("q:"))?.thumb
            else -> null
        } ?: return
        thumbExec.execute {
            val (w, h, rgba) = fetchRgba(thumb, 240) ?: return@execute
            try {
                nativeHistoryThumb(id, w, h, rgba)
            } catch (t: Throwable) {
                Log.e("yoink", "nativeHistoryThumb failed", t)
            }
        }
    }

    // --- Loudness normalization -------------------------------------------------

    // Bring an audio file to `lufs` integrated loudness with ffmpeg's two-pass
    // loudnorm, as the desktop's yoink-core does (audio_normalize.rs): measure,
    // then re-encode applying the measured values. In place; any failure leaves
    // the file untouched. Runs youtubedl-android's own ffmpeg build.
    private fun normalizeLoudness(file: File, audioFormat: String, audioBitrate: String, lufs: Int): Boolean {
        val encoder = when (audioFormat) {
            "mp3" -> listOf("-c:a", "libmp3lame")
            "m4a" -> listOf("-c:a", "aac")
            "flac" -> listOf("-c:a", "flac")
            "wav" -> listOf("-c:a", "pcm_s16le")
            "opus" -> listOf("-c:a", "libopus")
            else -> return false
        }
        val target = "I=$lufs:TP=-1.5:LRA=11"
        val pass1 = runFfmpeg(
            listOf("-i", file.absolutePath, "-af", "loudnorm=$target:print_format=json", "-f", "null", "-"),
        ) ?: return false
        // loudnorm prints its measurements as the last {...} block of the log.
        val measured = Regex("\\{[^{}]+\\}").findAll(pass1.second).toList().asReversed()
            .firstNotNullOfOrNull { m ->
                try {
                    JSONObject(m.value).takeIf { it.has("input_i") && it.has("target_offset") }
                } catch (_: Exception) {
                    null
                }
            } ?: return false
        val keys = listOf("input_i", "input_tp", "input_lra", "input_thresh", "target_offset")
        if (keys.any { measured.optString(it).toDoubleOrNull() == null }) return false
        val filter = "loudnorm=$target:measured_I=${measured.getString("input_i")}" +
            ":measured_TP=${measured.getString("input_tp")}:measured_LRA=${measured.getString("input_lra")}" +
            ":measured_thresh=${measured.getString("input_thresh")}:offset=${measured.getString("target_offset")}" +
            ":linear=true"
        val args = mutableListOf("-y", "-i", file.absolutePath, "-af", filter)
        // Keep the source sample rate (loudnorm works at 192 kHz), except for
        // Opus, which only takes a few rates and resamples itself.
        if (audioFormat != "opus") {
            Regex("Audio:[^\\n]*?(\\d{4,6}) Hz").find(pass1.second)?.let {
                args += listOf("-ar", it.groupValues[1])
            }
        }
        args += listOf("-map_metadata", "0")
        // Carry an embedded cover through, where the container can hold one.
        if (audioFormat != "wav" && audioFormat != "opus" &&
            Regex("Stream #0:\\d+[^\\n]*: Video:").containsMatchIn(pass1.second)
        ) {
            args += listOf("-map", "0:a", "-map", "0:v", "-c:v", "copy", "-disposition:v:0", "attached_pic")
        }
        args += encoder
        val best = mapOf("mp3" to "320", "m4a" to "256", "opus" to "192")[audioFormat]
        if (best != null) {
            val kbps = audioBitrate.filter { it.isDigit() }.ifEmpty { best }
            args += listOf("-b:a", "${kbps}k")
        }
        val tmp = File(file.parentFile, "${file.nameWithoutExtension}.loudnorm.${file.extension}")
        args += tmp.absolutePath
        val pass2 = runFfmpeg(args)
        if (pass2 == null || pass2.first != 0 || !tmp.isFile || tmp.length() == 0L) {
            tmp.delete()
            return false
        }
        return tmp.renameTo(file)
    }

    // Run youtubedl-android's ffmpeg with `args`: (exit code, its log), or null
    // when it can't start or runs past half an hour (a corrupt file can hang it).
    private fun runFfmpeg(args: List<String>): Pair<Int, String>? {
        val ctx = App.appContext
        val bin = File(ctx.applicationInfo.nativeLibraryDir, "libffmpeg.so")
        val packages = File(ctx.noBackupFilesDir, "youtubedl-android/packages")
        return try {
            val pb = ProcessBuilder(listOf(bin.absolutePath, "-hide_banner", "-nostdin") + args)
                .redirectErrorStream(true)
            pb.environment()["LD_LIBRARY_PATH"] =
                "${packages.absolutePath}/ffmpeg/usr/lib:${packages.absolutePath}/python/usr/lib"
            val p = pb.start()
            val log = StringBuilder()
            val reader = Thread {
                p.inputStream.bufferedReader().forEachLine { line ->
                    // Only the tail matters (loudnorm's JSON comes last).
                    if (log.length > 256 * 1024) log.delete(0, 128 * 1024)
                    log.append(line).append('\n')
                }
            }.apply { start() }
            if (!p.waitFor(30, java.util.concurrent.TimeUnit.MINUTES)) {
                p.destroyForcibly()
                reader.join(2000)
                return null
            }
            reader.join(5000)
            p.exitValue() to log.toString()
        } catch (t: Throwable) {
            Log.w("yoink", "ffmpeg failed", t)
            null
        }
    }

    // --- APK self-update -----------------------------------------------------

    // A pending update's (download url, minisign signature), set by checkUpdate
    // and consumed by installUpdate.
    @Volatile
    private var pendingUpdate: Pair<String, String>? = null

    // Called from Rust at startup (when update-checking is on): fetch latest.json
    // in Rust and, if a newer APK exists for this device's ABI, stash it. Rust
    // also sets the UI banner.
    @JvmStatic
    fun checkUpdate(@Suppress("UNUSED_PARAMETER") ignored: String) {
        io.execute {
            try {
                val ctx = App.appContext
                @Suppress("DEPRECATION")
                val version = ctx.packageManager.getPackageInfo(ctx.packageName, 0).versionName
                    ?: return@execute
                val abi = Build.SUPPORTED_ABIS.firstOrNull() ?: return@execute
                val info = nativeCheckUpdate(version, abi)
                val f = info.split('\u001f')
                if (f.size >= 3 && f[1].startsWith("https://")) {
                    pendingUpdate = f[1] to f[2]
                    Log.i("yoink", "update available: ${f[0]}")
                    Notifications.updateAvailable(App.appContext, f[0])
                }
            } catch (t: Throwable) {
                Log.w("yoink", "checkUpdate failed", t)
            }
        }
    }

    // Called from Rust (the "Update" banner): download the APK, verify its
    // minisign signature (fail-closed), then launch the system installer.
    @JvmStatic
    fun installUpdate(@Suppress("UNUSED_PARAMETER") ignored: String) {
        val update = pendingUpdate ?: return
        io.execute {
            try {
                reportUpdate(0)
                val apk = downloadApk(update.first) { pct -> reportUpdate(pct.coerceIn(0, 99)) }
                if (apk == null) {
                    reportUpdate(-1)
                    Log.w("yoink", "update download failed")
                    return@execute
                }
                if (!nativeVerifyApk(apk.absolutePath, update.second)) {
                    apk.delete()
                    reportUpdate(-1)
                    Log.w("yoink", "update signature verification failed")
                    return@execute
                }
                installApk(App.appContext, apk)
                reportUpdate(100)
            } catch (t: Throwable) {
                Log.e("yoink", "installUpdate failed", t)
                reportUpdate(-1)
            }
        }
    }

    // Called from Rust (the "Notifications" toggle, and once at startup): persist
    // whether the app may post notifications, and when turning it on, ask for the
    // POST_NOTIFICATIONS runtime permission on Android 13+.
    @JvmStatic
    fun setNotifications(enabled: String) {
        val on = enabled == "1"
        Notifications.setEnabled(App.appContext, on)
        if (on) MainActivity.requestNotificationPermission()
    }

    // Called from Rust (startup + language change): the localized notification
    // strings in the UI's language, so a notification reads in the user's tongue.
    @JvmStatic
    fun setNotificationStrings(blob: String) {
        Notifications.setStrings(App.appContext, blob)
    }

    // The aria2c external downloader (opt-in, off by default). Enabling it is
    // worthwhile for faster/less-throttled downloads but not the default path,
    // so a download only uses it once its binary has finished initializing;
    // until then (or if init fails) it falls back to the built-in downloader.
    @Volatile
    private var aria2cEnabled = false

    @Volatile
    private var aria2cReady = false

    // Called from Rust (the "aria2c" toggle, and once at startup with the saved
    // value). Initializing aria2c extracts its binary, so do it lazily — only the
    // first time it's switched on — and off the main thread.
    @JvmStatic
    fun setAria2c(enabled: String) {
        aria2cEnabled = enabled == "1"
        // Persist so it survives a restart (the engine reads it back at startup).
        try {
            App.appContext.getSharedPreferences("yoink", Context.MODE_PRIVATE)
                .edit().putBoolean("aria2c_enabled", aria2cEnabled).apply()
        } catch (_: Throwable) {
        }
        if (aria2cEnabled && !aria2cReady) {
            io.execute {
                try {
                    Aria2c.getInstance().init(App.appContext)
                    aria2cReady = true
                    Log.i("yoink", "aria2c ready")
                } catch (t: Throwable) {
                    Log.w("yoink", "aria2c init failed; using the built-in downloader", t)
                }
            }
        }
    }

    // The yt-dlp option that routes a download through aria2c, or null when it's
    // off or not ready yet (so the download quietly uses the built-in downloader).
    // Scoped to http/https only: aria2c can't handle fragmented streams (HLS/DASH,
    // as TikTok/Instagram/live serve), so those stay on yt-dlp's native downloader.
    private fun aria2cOption(): String? =
        if (aria2cEnabled && aria2cReady) "http,https:libaria2c.so" else null

    // Run a download, and if aria2c was in play and it fails (not a cancel), retry
    // once with the built-in downloader — so turning aria2c on can never make a
    // download fail, only ever speed it up. Only aria2c adds "--downloader", so
    // its presence flags that first attempt; the retry rebuilds the exact same
    // command without that option.
    private fun executeWithAriaFallback(
        req: YoutubeDLRequest,
        id: String,
        canceled: () -> Boolean,
        cb: (Float, Long, String?) -> Unit,
    ) {
        try {
            YoutubeDL.getInstance().execute(req, id, cb)
        } catch (e: Exception) {
            if (!req.hasOption("--downloader") || canceled() || e is YoutubeDL.CanceledException) {
                throw e
            }
            Log.w("yoink", "aria2c download failed; retrying with the built-in downloader", e)
            val args = req.buildCommand().toMutableList()
            val i = args.indexOf("--downloader")
            if (i >= 0) {
                if (i + 1 < args.size) args.removeAt(i + 1)
                args.removeAt(i)
            }
            YoutubeDL.getInstance().execute(YoutubeDLRequest(args), id, cb)
        }
    }

    // Called from Rust (the "detect copied links" toggle, and once at startup with
    // the saved value). Persist it so MainActivity.onResume knows whether to peek
    // at the clipboard.
    @JvmStatic
    fun setClipboardDetect(enabled: String) {
        App.clipboardDetect = enabled == "1"
        try {
            App.appContext.getSharedPreferences("yoink", Context.MODE_PRIVATE)
                .edit().putBoolean("clipboard_detect", App.clipboardDetect).apply()
        } catch (_: Throwable) {
        }
    }

    // Download the update APK to the cache dir (https + github host only, size-capped).
    private fun downloadApk(url: String, onProgress: (Int) -> Unit = {}): File? {
        if (!url.startsWith("https://")) return null
        // Pin the asset host (defense-in-depth on top of the minisign check): a
        // tampered latest.json can't point the fetch at an arbitrary server.
        // GitHub redirects the release asset to its CDN, so redirects stay enabled.
        val host = try {
            URL(url).host?.lowercase()
        } catch (_: Exception) {
            null
        }
        if (host != "github.com") return null
        var conn: HttpURLConnection? = null
        return try {
            conn = (URL(url).openConnection() as HttpURLConnection).apply {
                connectTimeout = 15_000
                readTimeout = 30_000
                instanceFollowRedirects = true
            }
            if (conn.responseCode !in 200..299) return null
            val len = conn.contentLengthLong
            val out = File(App.appContext.cacheDir, "update.apk")
            var total = 0L
            var lastPct = -1
            conn.inputStream.use { input ->
                out.outputStream().use { o ->
                    val buf = ByteArray(64 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n < 0) break
                        total += n
                        if (total > 300L * 1024 * 1024) return null // sanity cap
                        o.write(buf, 0, n)
                        if (len > 0) {
                            val pct = ((total * 100) / len).toInt()
                            if (pct != lastPct) {
                                lastPct = pct
                                onProgress(pct)
                            }
                        }
                    }
                }
            }
            out
        } catch (e: Exception) {
            Log.w("yoink", "update download failed", e)
            null
        } finally {
            conn?.disconnect()
        }
    }

    // Stream the verified APK into a PackageInstaller session and commit; the
    // system shows the confirm prompt (routed via InstallReceiver).
    private fun installApk(context: Context, apk: File) {
        val pi = context.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
        val sessionId = pi.createSession(params)
        pi.openSession(sessionId).use { session ->
            session.openWrite("yoink-update", 0, apk.length()).use { out ->
                apk.inputStream().use { it.copyTo(out) }
                session.fsync(out)
            }
            val intent = Intent(context, InstallReceiver::class.java)
            val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0)
            val pending = PendingIntent.getBroadcast(context, sessionId, intent, flags)
            session.commit(pending.intentSender)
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

    // Surface self-update progress to the UI's update toast (separate from the
    // download progress log): 0..=99 downloading, 100 handed to the installer,
    // <0 failed.
    fun reportUpdate(pct: Int) {
        try {
            nativeUpdateProgress(pct)
        } catch (t: Throwable) {
            Log.e("yoink", "nativeUpdateProgress failed", t)
        }
    }

    // Clear the update toast's progress back to idle (shows the "Actualizar"
    // button again), e.g. when the user cancels the system installer.
    fun resetUpdateProgress() = reportUpdate(Int.MIN_VALUE)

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
    // Lightweight analyze for the share popup (ShareActivity): resolve a link to
    // its title + thumbnail URL and hand them back on `cb` (called off the UI
    // thread). Reuses the cache, so a link the main app already analyzed is
    // instant, and populates it so opening the app afterwards is too.
    fun analyzeForShare(url: String, cb: (ok: Boolean, title: String, thumb: String) -> Unit) {
        meta.execute {
            try {
                if (!isHttpUrl(url)) {
                    cb(false, ":err_url", ""); return@execute
                }
                infoCache[url]?.let { cb(true, it.title, it.thumb); return@execute }
                if (!waitUntilReady()) {
                    cb(false, ":err_not_ready", ""); return@execute
                }
                if (nativeDetectMusic(url).isNotEmpty()) {
                    val m = resolveMusic(url)
                    if (m == null || m.tracks.isEmpty()) {
                        cb(false, ":err_music", "")
                    } else if (m.tracks.size == 1) {
                        cb(true, "${m.tracks[0].artists} - ${m.tracks[0].title}", m.tracks[0].coverUrl)
                    } else {
                        cb(true, m.name, m.coverUrl)
                    }
                    return@execute
                }
                val req = YoutubeDLRequest(url)
                req.addOption("-J")
                req.addOption("--no-playlist")
                req.addOption("--flat-playlist")
                req.addOption("--no-warnings")
                val j = JSONObject(ytdlpMeta(req))
                val title = j.optString("title")
                val thumb = j.optString("thumbnail").takeIf { it.startsWith("http") }
                    ?: j.optJSONArray("thumbnails")?.let { t ->
                        (t.length() - 1 downTo 0).firstNotNullOfOrNull {
                            t.optJSONObject(it)?.optString("url")?.takeIf { u -> u.startsWith("http") }
                        }
                    } ?: ""
                val playlist = j.optString("_type") == "playlist"
                infoCache[url] = LinkInfo(title, j.optString("uploader"), thumb, playlist)
                cb(true, title, thumb)
            } catch (t: Throwable) {
                Log.w("yoink", "analyzeForShare failed", t)
                cb(false, ":err_analyze", "")
            }
        }
    }

    // Queue a download straight from the share popup, using the options the user
    // last set in the app (read from the saved prefs blob, whose field order
    // matches yoink-ui's prefs_blob). `audioOnly` comes from the popup's toggle.
    fun enqueueShare(url: String, audioOnly: Boolean) {
        val blob = try {
            App.appContext.getSharedPreferences("yoink", Context.MODE_PRIVATE).getString("prefs", "")
        } catch (t: Throwable) {
            ""
        }.orEmpty()
        val f = blob.split('\u001f')
        fun at(i: Int, d: String) = f.getOrNull(i)?.takeIf { it.isNotEmpty() } ?: d
        fun boolAt(i: Int, d: Boolean) = when (f.getOrNull(i)) {
            "1" -> true
            "0" -> false
            else -> d
        }
        val spec = JSONObject()
            .put("type", "link")
            .put("url", url)
            .put("audioOnly", audioOnly)
            .put("quality", at(2, "Mejor"))
            .put("container", at(3, "mp4"))
            .put("videoCodec", at(18, "H.264"))
            .put("audioFormat", at(4, "mp3"))
            .put("audioBitrate", at(5, "320 kbps"))
            .put("embedSubs", boolAt(6, false))
            .put("embedChapters", boolAt(7, false))
            .put("embedLyrics", boolAt(10, true))
            .put("poToken", boolAt(13, false))
            .put("musicFolders", boolAt(9, true))
            .put("normalizeLufs", if (boolAt(8, false)) at(14, "-14").toIntOrNull() ?: 0 else 0)
            .put("sponsorBlock", boolAt(16, false))
        enqueueLink(spec)
    }

    @JvmStatic
    fun requestInfo(url: String) {
        meta.execute {
            if (!isHttpUrl(url)) {
                nativeInfoSafe(false, ":err_url", "", 0, "")
                return@execute
            }
            if (!waitUntilReady()) {
                nativeInfoSafe(false, ":err_not_ready", "", 0, "")
                return@execute
            }
            try {
                // A Spotify/Deezer/… link resolves to its track metadata (shared
                // yoink-music) instead of going through yt-dlp getInfo.
                if (nativeDetectMusic(url).isNotEmpty()) {
                    val m = resolveMusic(url)
                    when {
                        m == null ->
                            nativeInfoSafe(false, ":err_music", "", 0, "")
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
                // yt-dlp's own JSON rather than getInfo's model, which drops the
                // subtitles and chapters the options below depend on.
                val started = System.currentTimeMillis()
                val req = YoutubeDLRequest(url)
                req.addOption("-J")
                req.addOption("--no-playlist")
                req.addOption("--flat-playlist")
                req.addOption("--no-warnings")
                val j = JSONObject(ytdlpMeta(req))
                Log.i("yoink", "analyzed in ${System.currentTimeMillis() - started} ms")
                val playlist = j.optString("_type") == "playlist"
                val entries = j.optJSONArray("entries")?.length() ?: 0
                val uploader = if (playlist) {
                    // A code the shared UI localizes ("N videos" / "N vídeos").
                    ":entries:$entries"
                } else {
                    j.optString("uploader").ifEmpty { j.optString("channel") }
                }
                // Subtitles the uploader made (the --write-subs kind; automatic
                // captions don't count): a language counts only with at least one
                // subtitle file, and a stream's live chat isn't one. Chapters need
                // two or more: a single one spanning the video adds nothing.
                val subs = j.optJSONObject("subtitles")
                val hasSubs = !playlist && subs != null &&
                    subs.keys().asSequence().any { lang ->
                        lang != "live_chat" && (subs.optJSONArray(lang)?.length() ?: 0) > 0
                    }
                val hasChapters = !playlist && (j.optJSONArray("chapters")?.length() ?: 0) >= 2
                // A lossless source (SoundCloud/Bandcamp FLAC, etc.): any format with
                // a lossless audio codec. YouTube has none, so FLAC/WAV there just
                // upscales a lossy stream — the UI warns about that.
                val hasLossless = !playlist && j.optJSONArray("formats")?.let { fmts ->
                    (0 until fmts.length()).any { i ->
                        val fo = fmts.optJSONObject(i) ?: return@any false
                        val ac = fo.optString("acodec").lowercase()
                        val ext = fo.optString("ext").lowercase()
                        val aext = fo.optString("audio_ext").lowercase()
                        ac.startsWith("flac") || ac.startsWith("alac") || ac.startsWith("pcm") ||
                            ext == "flac" || ext == "wav" || aext == "flac" || aext == "wav"
                    }
                } ?: false
                // The distinct video heights the source actually offers (tallest
                // first), so the quality picker lists real options, not fixed tiers.
                val heights = if (playlist) {
                    ""
                } else {
                    j.optJSONArray("formats")?.let { fmts ->
                        (0 until fmts.length())
                            .mapNotNull { fmts.optJSONObject(it)?.optInt("height", 0)?.takeIf { h -> h > 0 } }
                            .distinct()
                            .sortedDescending()
                            .joinToString(",")
                    } ?: ""
                }
                val thumb = j.optString("thumbnail").takeIf { it.startsWith("http") }
                    ?: j.optJSONArray("thumbnails")?.let { t ->
                        (t.length() - 1 downTo 0).firstNotNullOfOrNull {
                            t.optJSONObject(it)?.optString("url")?.takeIf { u -> u.startsWith("http") }
                        }
                    } ?: ""
                infoCache[url] = LinkInfo(j.optString("title"), if (playlist) "" else uploader, thumb, playlist)
                nativeInfoSafe(
                    true,
                    j.optString("title"),
                    uploader,
                    j.optDouble("duration", 0.0).toInt(),
                    thumb,
                    hasSubs,
                    hasChapters,
                    hasLossless,
                    heights,
                )
                pushThumbnail(thumb)
            } catch (e: Exception) {
                Log.e("yoink", "getInfo failed", e)
                nativeInfoSafe(false, ":err_analyze", "", 0, "")
            }
        }
    }

    private fun nativeInfoSafe(
        ok: Boolean,
        title: String,
        uploader: String,
        dur: Int,
        thumb: String,
        hasSubs: Boolean = false,
        hasChapters: Boolean = false,
        hasLossless: Boolean = false,
        heights: String = "",
    ) {
        try {
            nativeInfo(ok, title, uploader, dur, thumb, hasSubs, hasChapters, hasLossless, heights)
        } catch (t: Throwable) {
            Log.e("yoink", "nativeInfo failed", t)
        }
    }

    // Downloads and decodes a thumbnail, then hands its RGBA pixels to Rust.
    // Runs on the caller's thread (the metadata executor), after the text card
    // is already up, so the image just pops in when ready.
    private fun pushThumbnail(thumbUrl: String) {
        val (w, h, rgba) = fetchRgba(thumbUrl, 640) ?: return
        try {
            nativeThumbnail(w, h, rgba)
        } catch (t: Throwable) {
            Log.e("yoink", "nativeThumbnail failed", t)
        }
    }

    // Downloads an image and decodes it to (width, height, RGBA8 pixels), at most
    // `maxW` wide. Null on any failure. Runs on the caller's thread.
    private fun fetchRgba(thumbUrl: String, maxW: Int): Triple<Int, Int, ByteArray>? {
        if (thumbUrl.isEmpty()) return null
        var conn: HttpURLConnection? = null
        try {
            conn = (URL(thumbUrl).openConnection() as HttpURLConnection).apply {
                connectTimeout = 10_000
                readTimeout = 10_000
            }
            // Read the bytes first, capped: an attacker-influenceable thumbnail/
            // cover URL must not balloon memory or (via a tiny image declaring
            // huge dimensions) OOM-crash the app on decode.
            val bytes = conn.inputStream.use { input ->
                val buf = java.io.ByteArrayOutputStream()
                val chunk = ByteArray(16 * 1024)
                var total = 0
                while (true) {
                    val n = input.read(chunk)
                    if (n < 0) break
                    total += n
                    if (total > 10 * 1024 * 1024) return null // a cover is never this big
                    buf.write(chunk, 0, n)
                }
                buf.toByteArray()
            }
            // First pass: just the dimensions; reject a decompression bomb.
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
            if (bounds.outWidth <= 0 || bounds.outHeight <= 0 ||
                bounds.outWidth > 12000 || bounds.outHeight > 12000
            ) {
                return null
            }
            // Cap the width so the JNI copy and texture stay small. Downsample
            // while decoding so a large image never fully inflates.
            var sample = 1
            while (bounds.outWidth / sample > maxW * 2) sample *= 2
            val opts = BitmapFactory.Options().apply { inSampleSize = sample }
            val bmp = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts) ?: return null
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
            return Triple(w, h, rgba)
        } catch (e: Exception) {
            Log.w("yoink", "thumbnail fetch failed", e)
            return null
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
        normalizeLufs: Int, // 0: leave the loudness as it is
        sponsorBlock: Boolean,
        videoCodec: String,
        trimStart: Int, // seconds; -1 = no bound
        trimEnd: Int, // seconds; -1 = no bound
    ) {
        // Everything needed to run this download again (retry, or after a
        // restart), with what its analysis said about the link.
        val info = infoCache[url]
        enqueueLink(
            JSONObject()
                .put("type", "link")
                .put("url", url)
                .put("audioOnly", audioOnly)
                .put("quality", quality)
                .put("container", container)
                .put("videoCodec", videoCodec)
                .put("audioFormat", audioFormat)
                .put("audioBitrate", audioBitrate)
                .put("embedSubs", embedSubs)
                .put("embedChapters", embedChapters)
                .put("embedLyrics", embedLyrics)
                .put("poToken", poToken)
                .put("musicFolders", musicFolders)
                .put("normalizeLufs", normalizeLufs)
                .put("sponsorBlock", sponsorBlock)
                .put("trimStart", trimStart)
                .put("trimEnd", trimEnd)
                .put("title", info?.title ?: "")
                .put("uploader", info?.uploader ?: "")
                .put("thumb", info?.thumb ?: ""),
        )
    }

    // Run a queued download again from its spec (Queue.retry, or one a restart
    // interrupted): a "link" from startDownload or a music "track".
    fun rerun(spec: JSONObject) {
        when (spec.optString("type")) {
            "link" -> enqueueLink(spec)
            "track" -> {
                val t = TrackMeta(
                    spec.optString("trackUrl"), spec.optString("trackTitle"), spec.optString("artists"),
                    spec.optString("album"), spec.optString("year"), spec.optString("isrc"),
                    spec.optLong("durationMs"), spec.optString("cover"),
                )
                val item = trackItem(t, spec)
                downloads.execute { downloadMusicTrack(t, spec, item) }
            }
        }
    }

    // A music track's queue item; its spec carries the link's options too.
    private fun trackItem(t: TrackMeta, options: JSONObject): Queue.Item {
        val spec = JSONObject(options.toString())
            .put("type", "track")
            .put("trackUrl", t.url)
            .put("trackTitle", t.title)
            .put("artists", t.artists)
            .put("album", t.album)
            .put("year", t.year)
            .put("isrc", t.isrc)
            .put("durationMs", t.durationMs)
            .put("cover", t.coverUrl)
        return Queue.add("${t.artists} - ${t.title}", spec.optString("url"), true, t.coverUrl, spec)
    }

    // Queue a link download and run it on the download pool (a few at a time).
    private fun enqueueLink(spec: JSONObject) {
        val url = spec.optString("url")
        val audioOnly = spec.optBoolean("audioOnly")
        val title0 = spec.optString("title").ifEmpty { infoCache[url]?.title.orEmpty() }
        val thumb = spec.optString("thumb").ifEmpty { infoCache[url]?.thumb.orEmpty() }
        // The queue item exists from now, waiting behind any download before it.
        val queued = Queue.add(title0.ifEmpty { url }, url, audioOnly, thumb, spec)
        downloads.execute {
            if (queued.canceled) return@execute
            // Only real http(s) links: the URL becomes yt-dlp's first argv entry,
            // so a value starting with "-" (e.g. "--exec=…", "-o …") would be
            // parsed as a yt-dlp option — arbitrary file writes or command exec.
            if (!isHttpUrl(url)) {
                Queue.fail(queued, ":err_url")
                report(-1, "enlace no válido")
                return@execute
            }
            Queue.running(queued)
            if (!waitUntilReady()) {
                Queue.fail(queued, ":err_not_ready")
                report(-1, "el motor aún no está listo, prueba en unos segundos")
                return@execute
            }
            // Music import: resolve the link (one or many tracks) and download
            // each from its best-matching YouTube source, tagged with the track's
            // own metadata. Music is always audio, whatever the Vídeo/Audio toggle.
            if (nativeDetectMusic(url).isNotEmpty()) {
                Queue.running(queued, ":resolve")
                val m = resolveMusic(url)
                if (m == null || m.tracks.isEmpty()) {
                    Queue.fail(queued, ":err_music")
                    report(-1, "no se pudo resolver el enlace de música")
                    return@execute
                }
                if (queued.canceled) {
                    Queue.fail(queued, "")
                    return@execute
                }
                // The link's item gives way to one per track, all queued at once
                // so the whole album shows; each can be canceled or retried.
                Queue.removeItem(queued)
                // Added last-first, so the queue (newest on top) reads in album order.
                val items = m.tracks.reversed().map { t -> t to trackItem(t, spec) }.reversed()
                for ((t, item) in items) {
                    if (item.canceled) continue
                    downloads.execute { downloadMusicTrack(t, spec, item) }
                }
                pendingMusic = null
                return@execute
            }
            // A YouTube/SoundCloud playlist or album page: expand it into one item
            // per entry (like a streaming album), unless this is already a single
            // entry being downloaded. Each entry then downloads on its own. Keyed
            // on the URL shape (not the cached analysis) so it works even if the
            // analysis failed or never ran (e.g. a share). A /watch?v= link with a
            // &list= is a single video and is left alone.
            if (!spec.optBoolean("single") && isPlaylistUrl(url)) {
                expandPlaylist(url, spec, queued)
                return@execute
            }
            downloadLink(spec, queued)
        }
    }

    // Download a single video/audio link (not music, not a playlist) with yt-dlp
    // and, for audio, normalize + auto-tag it. Runs on the io worker — called
    // from enqueueLink for a lone link, or once per entry from expandPlaylist.
    private fun downloadLink(spec: JSONObject, queued: Queue.Item) {
        val url = spec.optString("url")
        val audioOnly = spec.optBoolean("audioOnly")
        val quality = spec.optString("quality")
        val container = spec.optString("container")
        val videoCodec = spec.optString("videoCodec")
        val audioFormat = spec.optString("audioFormat")
        val audioBitrate = spec.optString("audioBitrate")
        val embedSubs = spec.optBoolean("embedSubs")
        val embedChapters = spec.optBoolean("embedChapters")
        val embedLyrics = spec.optBoolean("embedLyrics")
        val poToken = spec.optBoolean("poToken")
        val musicFolders = spec.optBoolean("musicFolders")
        val normalizeLufs = spec.optInt("normalizeLufs")
        val sponsorBlock = spec.optBoolean("sponsorBlock")
        val trimStart = spec.optInt("trimStart", -1) // seconds; -1 = no bound
        val trimEnd = spec.optInt("trimEnd", -1)
        val trimming = trimStart >= 0 || trimEnd >= 0
        val uploader = spec.optString("uploader").ifEmpty { infoCache[url]?.uploader.orEmpty() }
        val thumb = spec.optString("thumb").ifEmpty { infoCache[url]?.thumb.orEmpty() }
        Queue.running(queued)
        val dir = downloadDir()
        // Each download writes into its own temp subdir, so concurrent downloads
        // can't pick up each other's files; the result is moved out afterwards.
        val tmp = File(dir, ".yoink_tmp_${queued.id}")
        try {
            tmp.mkdirs()
            val req = YoutubeDLRequest(url)
            req.addOption("-o", tmp.absolutePath + "/%(title)s.%(ext)s")
            // Resilience: let yt-dlp retry the download and its fragments on a
            // network blip instead of failing the item.
            req.addOption("--retries", "10")
            req.addOption("--fragment-retries", "10")
            // aria2c can't fetch a byte range for --download-sections, so when
            // trimming we stay on the default downloader (ffmpeg does the cut).
            if (!trimming) aria2cOption()?.let { req.addOption("--downloader", it) }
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
                val hsel = if (h.isEmpty()) "" else "[height<=$h]"
                // Prefer the chosen codec; "Auto"/unknown means no preference.
                // H.264 (avc) is the default — the most widely playable.
                val vc = when (videoCodec) {
                    "H.264" -> "[vcodec^=avc]"
                    "H.265" -> "[vcodec^=hev]"
                    "VP9" -> "[vcodec^=vp]"
                    "AV1" -> "[vcodec^=av01]"
                    else -> ""
                }
                // Chosen codec at the chosen height, then any codec, then any
                // single file — so an unavailable codec/height never fails.
                req.addOption("-f", "bv*$hsel$vc+ba/bv*$hsel+ba/b$hsel/b")
                req.addOption("--merge-output-format", container)
                if (embedSubs) {
                    req.addOption("--write-subs")
                    req.addOption("--embed-subs")
                }
                if (embedChapters) req.addOption("--embed-chapters")
            }
            // SponsorBlock (needs ffmpeg): drop the non-music parts of an audio
            // rip, or the sponsor-type segments of a video.
            if (sponsorBlock) {
                req.addOption(
                    "--sponsorblock-remove",
                    if (audioOnly) "music_offtopic" else "sponsor,selfpromo,interaction",
                )
            }
            // Trim to a time window (opt-in; both unset = whole file). yt-dlp cuts
            // with ffmpeg at the nearest keyframes (fast, no re-encode). Seconds;
            // an unset end becomes "inf" (to the end).
            if (trimming) {
                val from = if (trimStart >= 0) trimStart else 0
                val to = if (trimEnd >= 0) trimEnd.toString() else "inf"
                req.addOption("--download-sections", "*$from-$to")
            }
            Log.i(
                "yoink",
                "yt-dlp: " + if (audioOnly) "audio $audioFormat $audioBitrate"
                else "video $quality $container subs=$embedSubs chapters=$embedChapters",
            )
            report(0, "iniciando: $url")
            executeWithAriaFallback(req, queued.id, { queued.canceled }) { progress, _, line ->
                Queue.progress(queued, progress, line)
                report(progress.toInt(), if (line.isNullOrBlank()) "descargando…" else line)
            }
            report(100, "completado → ${dir.absolutePath}")
            // Only this download's file is in its temp dir; move it into place.
            val newest = producedFile(tmp, emptySet())?.let { moveIntoDownloads(it, dir) }
            val title = newest?.nameWithoutExtension ?: url
            var finalFile = newest
            if (newest != null && audioOnly && normalizeLufs != 0) {
                Queue.processing(queued, ":normalize")
                val ok = normalizeLoudness(newest, audioFormat, audioBitrate, normalizeLufs)
                Log.i("yoink", "loudnorm $normalizeLufs LUFS: $ok")
            }
            // Auto-tag a plain audio download from the catalogue. Best-effort.
            if (newest != null && audioOnly) {
                try {
                    Queue.processing(queued, ":tag")
                    val matched = nativeAutotag(
                        newest.absolutePath, "auto", embedLyrics, musicFolders, dir.absolutePath,
                    )
                    if (matched.isNotEmpty()) {
                        Log.i("yoink", "autotag: ${matched.substringBefore('\u001f')}")
                        matched.substringAfter('\u001f', "").takeIf { it.isNotEmpty() }
                            ?.let { finalFile = File(it) }
                    }
                } catch (t: Throwable) {
                    Log.w("yoink", "autotag failed", t)
                }
            }
            scanMedia(finalFile)
            Queue.finish(queued, title)
            Notifications.downloadDone(App.appContext, title)
            History.add(App.appContext, title, finalFile, url, audioOnly, uploader, thumb)
        } catch (e: Exception) {
            Log.e("yoink", "download failed", e)
            // A real failure (not a user cancel) is worth a notification.
            if (!queued.canceled) {
                Notifications.downloadFailed(App.appContext, queued.title.ifEmpty { url })
            }
            Queue.fail(queued, errorLine(e))
            report(-1, "error: ${e.message}")
        } finally {
            // Clears the temp dir, including any partial files on cancel/failure.
            tmp.deleteRecursively()
        }
    }

    // Run a yt-dlp metadata call (analyze, playlist listing), retrying a few
    // times with a short backoff on a transient failure (YouTube rate-limit,
    // network blip), so a flaky query doesn't just surface as an error. Returns
    // the stdout, or rethrows the last failure after all attempts.
    private fun ytdlpMeta(req: YoutubeDLRequest, tries: Int = 3): String {
        var last: Throwable? = null
        for (attempt in 1..tries) {
            try {
                return YoutubeDL.getInstance().execute(req).out ?: ""
            } catch (t: Throwable) {
                last = t
                Log.w("yoink", "yt-dlp meta try $attempt/$tries: ${t.message?.take(100)}")
                if (attempt < tries) {
                    try {
                        Thread.sleep(700L * attempt)
                    } catch (_: InterruptedException) {
                        break
                    }
                }
            }
        }
        throw last ?: RuntimeException("yt-dlp failed")
    }

    // A pure playlist / album page (download it all), as opposed to a single
    // video that merely carries a &list= (download just that video). YouTube's
    // "/playlist?" page and SoundCloud's "/sets/" are the whole-list URLs.
    private fun isPlaylistUrl(url: String): Boolean {
        val u = url.lowercase()
        return u.contains("/playlist?") || u.contains("/sets/")
    }

    // Expand a YouTube/SoundCloud playlist or album into one download item per
    // entry (like a streaming album): fetch the flat entry list, swap the single
    // playlist item for one per entry (added last-first so the queue reads in
    // list order), and download them in order. Runs inside enqueueLink's worker.
    // The best thumbnail URL for a flat-playlist entry: its `thumbnail`, else the
    // last (largest) of its `thumbnails` array, else empty.
    private fun entryThumb(e: JSONObject): String {
        e.optString("thumbnail").takeIf { it.startsWith("http") }?.let { return it }
        val arr = e.optJSONArray("thumbnails") ?: return ""
        var best = ""
        for (j in 0 until arr.length()) {
            arr.optJSONObject(j)?.optString("url")?.takeIf { it.startsWith("http") }?.let { best = it }
        }
        return best
    }

    private fun expandPlaylist(url: String, spec: JSONObject, queued: Queue.Item) {
        Queue.running(queued, ":resolve")
        val entries = try {
            val req = YoutubeDLRequest(url)
            req.addOption("-J")
            req.addOption("--flat-playlist")
            req.addOption("--no-warnings")
            JSONObject(ytdlpMeta(req)).optJSONArray("entries")
        } catch (t: Throwable) {
            Log.w("yoink", "playlist expand failed", t)
            null
        }
        if (entries == null || entries.length() == 0) {
            if (queued.canceled) Queue.fail(queued, "") else {
                Queue.fail(queued, "no se pudo abrir la lista")
                report(-1, "no se pudo abrir la lista")
            }
            return
        }
        if (queued.canceled) {
            Queue.fail(queued, "")
            return
        }
        Queue.removeItem(queued)
        // One spec per entry, in list order (only http(s) entries; others skipped).
        val specs = ArrayList<JSONObject>()
        for (i in 0 until entries.length()) {
            val e = entries.optJSONObject(i) ?: continue
            val eu = e.optString("url").takeIf { it.startsWith("http") } ?: continue
            specs.add(
                JSONObject(spec.toString())
                    .put("url", eu)
                    .put("single", true)
                    .put("title", e.optString("title"))
                    .put("uploader", "")
                    // The flat listing carries each entry's thumbnail, so the
                    // queue shows real cover art instead of the kind's icon.
                    .put("thumb", entryThumb(e)),
            )
        }
        // Add items last-first so the queue shows list order, then download in order.
        val items = specs.reversed()
            .map { es -> es to Queue.add(es.optString("title").ifEmpty { es.optString("url") }, es.optString("url"), spec.optBoolean("audioOnly"), es.optString("thumb"), es) }
            .reversed()
        Log.i("yoink", "playlist: queued ${items.size} item(s)")
        for ((es, item) in items) {
            if (item.canceled) continue
            downloads.execute { downloadLink(es, item) }
        }
    }

    // Download one resolved music track from its best YouTube source, then tag it
    // with the track's own metadata (+ cover, + lyrics). Runs on the io worker,
    // with its own queue item. Best-effort: a no-match or error fails the item.
    // A retry runs it again from the item's spec (rerun).
    private fun downloadMusicTrack(track: TrackMeta, options: JSONObject, queued: Queue.Item) {
        val audioFormat = options.optString("audioFormat")
        val audioBitrate = options.optString("audioBitrate")
        val embedLyrics = options.optBoolean("embedLyrics")
        val poToken = options.optBoolean("poToken")
        val musicFolders = options.optBoolean("musicFolders")
        val normalizeLufs = options.optInt("normalizeLufs")
        val sourceUrl = options.optString("url") // the music link the user gave (download again)
        if (queued.canceled) return
        val dir = downloadDir()
        val tmp = File(dir, ".yoink_tmp_${queued.id}")
        try {
            tmp.mkdirs()
            Queue.running(queued, ":source")
            report(0, "buscando fuente para: ${track.artists} - ${track.title}")
            val src = findYoutubeSource(track, poToken)
            if (src.isEmpty()) {
                Queue.fail(queued, ":err_no_match")
                report(-1, "sin coincidencia: ${track.artists} - ${track.title}")
                return
            }
            val req = YoutubeDLRequest(src)
            req.addOption("-o", tmp.absolutePath + "/%(title)s.%(ext)s")
            req.addOption("--retries", "10")
            req.addOption("--fragment-retries", "10")
            aria2cOption()?.let { req.addOption("--downloader", it) }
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
            if (queued.canceled) {
                Queue.fail(queued, "")
                return
            }
            Queue.running(queued)
            executeWithAriaFallback(req, queued.id, { queued.canceled }) { progress, _, line ->
                Queue.progress(queued, progress, line)
                report(progress.toInt(), if (line.isNullOrBlank()) "descargando…" else line)
            }
            val newest = producedFile(tmp, emptySet())?.let { moveIntoDownloads(it, dir) }
            var finalFile = newest
            if (newest != null && normalizeLufs != 0) {
                Queue.processing(queued, ":normalize")
                val ok = normalizeLoudness(newest, audioFormat, audioBitrate, normalizeLufs)
                Log.i("yoink", "loudnorm $normalizeLufs LUFS: $ok")
            }
            if (newest != null) {
                Queue.processing(queued, ":tag")
                try {
                    val tagged = nativeTagWith(
                        newest.absolutePath, track.title, track.artists, track.album,
                        track.year, track.isrc, track.coverUrl, embedLyrics,
                        musicFolders, dir.absolutePath,
                    )
                    Log.i("yoink", "tagWith ${track.artists} - ${track.title}: ${tagged.isNotEmpty()}")
                    if (tagged.isNotEmpty()) finalFile = File(tagged)
                } catch (t: Throwable) {
                    Log.w("yoink", "tagWith failed", t)
                }
            }
            val title = "${track.artists} - ${track.title}"
            scanMedia(finalFile)
            Queue.finish(queued, title)
            History.add(App.appContext, title, finalFile, sourceUrl, true, track.artists, track.coverUrl)
        } catch (e: Exception) {
            Log.e("yoink", "music download failed", e)
            Queue.fail(queued, errorLine(e))
            report(-1, "error: ${e.message}")
        } finally {
            tmp.deleteRecursively()
        }
    }
}
