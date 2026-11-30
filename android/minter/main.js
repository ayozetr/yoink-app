// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
//
// The PO-token minter for the Android app's offscreen WebView. A port of the
// desktop minter (desktop-minter/web/main.js) that drops the backend broker: the
// desktop tunnels bgutils-js' network through the backend proxy and runs a
// long-poll loop, but on Android the WebView talks to Google directly (the page
// is loaded from file:// with allowUniversalAccessFromFileURLs, so CORS doesn't
// block it) and Kotlin drives one mint at a time through window.mintPoToken(),
// receiving the result on the AndroidMinter JS interface.
//
// Vite bundles this (+ bgutils-js) into one self-contained IIFE at
// app/src/main/assets/po_minter.js (see vite.config.mjs); regenerate after edits.

import { getChallenge, BotGuardClient } from "bgutils-js/botguard";
import { WebPoMinter } from "bgutils-js/webpo";
import { buildURL, GOOG_API_KEY } from "bgutils-js/utils";

const REQUEST_KEY = "O43z0dpjhgX20SCx4KAo";

// Run the BotGuard attestation and build a WebPoMinter for this session. Mirrors
// the desktop minter (desktop-minter/web/main.js), bgutils-js 4.x subpath API.
async function buildMinter() {
  const challenge = await getChallenge({
    requestKey: REQUEST_KEY,
    fetchFunction: (input, init) => fetch(input, init),
  });
  const interpreterJs =
    challenge.interpreterJavascript?.privateDoNotAccessOrElseSafeScriptWrappedValue;
  if (!interpreterJs || !challenge.program || !challenge.globalName) {
    throw new Error("BotGuard challenge missing interpreter/program");
  }
  // The BotGuard VM runs via new Function(...) — WebView allows eval by default.
  // eslint-disable-next-line no-new-func
  new Function(interpreterJs)();
  const client = await BotGuardClient.create({
    program: challenge.program,
    globalName: challenge.globalName,
    globalObject: window,
  });
  const webPoSignalOutput = [];
  const botguardResponse = await client.snapshot({ webPoSignalOutput });
  const res = await fetch(buildURL("GenerateIT", false), {
    method: "POST",
    headers: {
      "content-type": "application/json+protobuf",
      "x-goog-api-key": GOOG_API_KEY,
      "x-user-agent": "grpc-web-javascript/0.1",
    },
    body: JSON.stringify([REQUEST_KEY, botguardResponse]),
  });
  const it = await res.json();
  const integrityToken = it[0];
  const estimatedTtlSecs = it[1] ?? 3600;
  return await WebPoMinter.create({ integrityToken, estimatedTtlSecs }, webPoSignalOutput);
}

// The session visitor_data the GVS token is bound to, read off youtube.com.
async function fetchVisitorData() {
  const res = await fetch("https://www.youtube.com/?hl=en", {
    headers: { "accept-language": "en-US,en;q=0.9" },
  });
  const html = await res.text();
  const m =
    html.match(/"visitorData"\s*:\s*"([^"]+)"/) || html.match(/"VISITOR_DATA"\s*:\s*"([^"]+)"/);
  if (!m) throw new Error("visitor_data not found on youtube.com");
  return JSON.parse(`"${m[1]}"`);
}

// Called from Kotlin. Mints a session GVS PO token bound to a fresh visitor_data
// and hands both back over the AndroidMinter bridge (onMinted / onError).
window.mintPoToken = async function mintPoToken() {
  try {
    const visitorData = await fetchVisitorData();
    const minter = await buildMinter();
    const token = await minter.mintAsWebsafeString(visitorData);
    // eslint-disable-next-line no-undef
    AndroidMinter.onMinted(token, visitorData);
  } catch (err) {
    const msg = err instanceof Error ? `${err.name}: ${err.message}` : String(err);
    // eslint-disable-next-line no-undef
    AndroidMinter.onError(msg);
  }
};
