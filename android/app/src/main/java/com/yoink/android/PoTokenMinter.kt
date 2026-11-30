// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
package com.yoink.android

import android.annotation.SuppressLint
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.webkit.JavascriptInterface
import android.webkit.WebView
import android.webkit.WebViewClient
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

// Mints a YouTube PO (proof-of-origin) token in an offscreen WebView, the same
// approach as the desktop's hidden minter (desktop-minter): bgutils-js runs
// Google's BotGuard attestation and mints a session GVS token bound to a fresh
// visitor_data. yt-dlp is then handed both via --extractor-args, which clears the
// "Sign in to confirm you're not a bot" wall without cookies.
//
// The web GVS token is bound to the session visitor_data (not the video), so one
// token is reused for every video for a while (6 h, like the desktop). Minting
// runs the bundled po_minter.js (app/src/main/assets, built from android/minter);
// it talks to Google directly. The page is loaded via loadDataWithBaseURL with a
// https://www.youtube.com base origin (not file://) — BotGuard refuses to run
// under file:// and that origin is what Google's WAA CORS expects.
@SuppressLint("SetJavaScriptEnabled")
object PoTokenMinter {
    // A minted session token is reused this long before re-minting.
    private const val TTL_MS = 6L * 3600 * 1000
    // How long to wait for the WebView to mint before giving up (a cold mint runs
    // the BotGuard attestation, a few seconds).
    private const val MINT_TIMEOUT_MS = 25_000L
    // After a failure, don't attempt again for this long (a broken minter must not
    // add a failed round-trip to every download).
    private const val BACKOFF_MS = 5L * 60 * 1000
    // yt-dlp authorizes a <client>.gvs token only when it uses that client; mweb
    // is the one that reliably yields the GVS-gated formats logged out, so it's
    // also added to player_client. Mirrors the backend.
    private val WEB_CLIENTS = listOf("mweb", "web", "web_safari", "web_embedded")

    @Volatile private var token: String? = null
    @Volatile private var visitorData: String? = null
    @Volatile private var expiresAt = 0L
    @Volatile private var backoffUntil = 0L
    @Volatile private var webView: WebView? = null
    @Volatile private var latch: CountDownLatch? = null
    @Volatile private var html: String? = null

    // True for the YouTube hosts a PO token applies to.
    fun isYouTube(url: String): Boolean {
        val host = try {
            java.net.URI(url).host?.lowercase() ?: return false
        } catch (e: Exception) {
            return false
        }
        return host == "youtube.com" || host.endsWith(".youtube.com") ||
            host == "youtu.be" || host.endsWith(".youtu.be")
    }

    // The youtube --extractor-args (po_token for the web clients + visitor_data +
    // mweb in player_client), or null when minting is off, backed off, timed out
    // or failed. For callers that already know the target is YouTube (a ytsearch
    // query, a matched music source). Blocks on a cold mint; call off the main
    // thread.
    fun youtubeArgs(context: Context, enabled: Boolean): String? {
        if (!enabled) return null
        val (t, vd) = session(context.applicationContext) ?: return null
        val po = WEB_CLIENTS.joinToString(",") { "$it.gvs+$t" }
        return "youtube:po_token=$po;player_client=default,mweb;visitor_data=$vd"
    }

    // Same, gated on the URL actually being a YouTube link (the normal download
    // path, where the URL can be any site).
    fun extractorArgs(context: Context, enabled: Boolean, url: String): String? =
        if (enabled && isYouTube(url)) youtubeArgs(context, enabled) else null

    @Synchronized
    private fun session(context: Context): Pair<String, String>? {
        val now = System.currentTimeMillis()
        val t = token
        val vd = visitorData
        if (t != null && vd != null && now < expiresAt) return t to vd
        if (now < backoffUntil) return null
        return mint(context)
    }

    // The minter page with po_minter.js inlined. Loaded with a youtube.com base
    // URL (see mint) rather than an external script, so the page's origin is
    // https://www.youtube.com — BotGuard refuses to run under a file:// origin
    // ("trayride"), and the youtube.com origin is what its attestation + the
    // Google WAA endpoints' CORS expect.
    private fun page(context: Context): String {
        html?.let { return it }
        val js = context.assets.open("po_minter.js").bufferedReader().use { it.readText() }
        val p = "<!doctype html><html><head><meta charset=\"utf-8\"></head><body>" +
            "<script>$js</script></body></html>"
        html = p
        return p
    }

    // Drive one mint: load the host page on the main thread (its onPageFinished
    // calls mintPoToken()), then block until the bridge reports a result.
    private fun mint(context: Context): Pair<String, String>? {
        val l = CountDownLatch(1)
        latch = l
        Handler(Looper.getMainLooper()).post {
            try {
                ensureWebView(context).loadDataWithBaseURL(
                    "https://www.youtube.com/",
                    page(context),
                    "text/html",
                    "utf-8",
                    null,
                )
            } catch (e: Throwable) {
                Log.w("yoink", "po webview failed", e)
                l.countDown()
            }
        }
        val signalled = try {
            l.await(MINT_TIMEOUT_MS, TimeUnit.MILLISECONDS)
        } catch (e: InterruptedException) {
            false
        }
        // Drop the reference so a late bridge callback from this (possibly timed
        // out) attempt can't release a future attempt's latch.
        if (latch === l) latch = null
        val now = System.currentTimeMillis()
        val t = token
        val vd = visitorData
        if (signalled && t != null && vd != null && now < expiresAt) return t to vd
        backoffUntil = now + BACKOFF_MS
        Log.w("yoink", "po mint ${if (signalled) "failed" else "timed out"}")
        return null
    }

    private fun ensureWebView(context: Context): WebView {
        webView?.let { return it }
        val wv = WebView(context)
        wv.settings.javaScriptEnabled = true
        wv.settings.domStorageEnabled = true
        wv.settings.userAgentString =
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 " +
            "(KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36"
        wv.webViewClient = object : WebViewClient() {
            override fun onPageFinished(view: WebView, url: String) {
                view.evaluateJavascript("mintPoToken()", null)
            }
            // The minter only does fetches (XHR); it never navigates. Block any
            // navigation so eval'd BotGuard code can't drive this WebView — which
            // holds the AndroidMinter bridge — to another page.
            override fun shouldOverrideUrlLoading(
                view: WebView,
                request: android.webkit.WebResourceRequest,
            ): Boolean = true
        }
        wv.addJavascriptInterface(Bridge, "AndroidMinter")
        webView = wv
        return wv
    }

    // Record a mint result and release the waiter.
    private fun onMinted(t: String, vd: String) {
        if (t.isNotEmpty() && vd.isNotEmpty()) {
            token = t
            visitorData = vd
            expiresAt = System.currentTimeMillis() + TTL_MS
            Log.i("yoink", "po token minted (token ${t.length}c, visitor_data ${vd.length}c)")
        }
        latch?.countDown()
    }

    private fun onError(msg: String) {
        Log.w("yoink", "po mint error: $msg")
        latch?.countDown()
    }

    // The JS bridge (runs on a WebView-internal thread). Forwards to the object.
    private object Bridge {
        @JavascriptInterface
        fun onMinted(t: String, vd: String) = PoTokenMinter.onMinted(t, vd)

        @JavascriptInterface
        fun onError(msg: String) = PoTokenMinter.onError(msg)
    }
}
