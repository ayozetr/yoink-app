# Yoink for Android (skeleton)

Experimental, **work in progress**. A native Android app that reuses Yoink's
egui UI (Rust) on top of [`youtubedl-android`](https://github.com/JunkFood02/youtubedl-android)
(the library Seal uses, which packages Python + yt-dlp + ffmpeg) as the download
engine, bridged over JNI. Distribution is meant to mirror the desktop app:
sideloaded APK that self-updates from GitHub releases (Play Store bans yt-dlp
apps), verifying the same minisign signature.

This directory is the scaffold only. Two feasibility probes passed before it was
written: egui renders + takes touch/keyboard on Android, and a Rust worker thread
can stream progress back into Java over JNI (the shape `YoutubeDL.execute` needs).

## Architecture

```
android/
├── rust/                       # egui UI + JNI bridge (cdylib → libyoink_android.so)
│   └── src/lib.rs              #   YoinkApp (egui), JNI_OnLoad, nativeProgress, trigger_download
├── app/                        # Gradle Android app (Kotlin, thin shell)
│   └── src/main/
│       ├── AndroidManifest.xml #   NativeActivity hosting egui (android.app.lib_name = yoink_android)
│       └── java/com/yoink/android/
│           ├── App.kt          #   Application: inits youtubedl-android + ffmpeg
│           └── Engine.kt       #   startDownload(url) ← Rust ; nativeProgress(pct,line) → Rust
└── build_rust.sh               # builds the Rust crate per ABI into app/src/main/jniLibs
```

Flow: egui "Descargar" → (JNI) `Engine.startDownload` → `YoutubeDL.execute` off-thread
→ progress → (JNI) `Engine.nativeProgress` → shared buffer → egui shows it.

## Prerequisites

- Rust targets: `rustup target add x86_64-linux-android aarch64-linux-android`
- Android SDK + NDK (set `ANDROID_HOME`; NDK auto-detected under `$ANDROID_HOME/ndk`)
- JDK 17 (Android Gradle Plugin does not accept JDK 27) — e.g. `JAVA_HOME=/usr/lib/jvm/java-17-openjdk`

## Build

```bash
cd android
JAVA_HOME=/usr/lib/jvm/java-17-openjdk ANDROID_HOME=/opt/android-sdk ./gradlew assembleDebug
```

`gradlew`/`build_rust.sh` build the Rust `.so` for each ABI into `jniLibs`, then
AGP packages the APK (`app/build/outputs/apk/debug/`).

## Status / TODO

- [x] Scaffold: egui UI, JNI bridge, youtubedl-android wiring, Gradle + cargo build glue
- [x] Shared `yoink-ui` crate (design tokens + engine trait + screen), reused by Android
- [x] Gradle wrapper + first full `assembleDebug` → 65 MB debug APK (x86_64 + arm64-v8a)
- [x] End-to-end pipeline proven on the emulator: the shared egui screen renders with
      Yoink's theme, and tap → JNI → `Engine.startDownload` → youtubedl-android runs
      yt-dlp, whose live output streams back through `nativeProgress` into the UI
- [x] Real end-to-end download works: bumped youtubedl-android to 0.18.1 (bundles
      Python 3.11+, required by current yt-dlp; 0.16.0 shipped Python 3.8) and call
      `YoutubeDL.updateYoutubeDL(NIGHTLY)` on first run. Verified downloading a real
      YouTube video to `Download/Yoink/` with live % progress streamed into the UI.
- [x] Port Yoink's real UI into `yoink-ui`, adapted to touch: bottom nav
      (Inicio/Cola/Historial/Ajustes, Registro inside Ajustes), Inicio with
      Vídeo/Audio + quality/container/format + switches + Descargar, the Cola with
      a card + progress bar per download, Ajustes with a working theme toggle, and
      system-bar insets.
- [x] Storage: request All-files access (MANAGE_EXTERNAL_STORAGE on Android 11+,
      legacy WRITE_EXTERNAL_STORAGE below) so downloads save to Download/Yoink. A
      SAF folder-picker to let the user choose the location is a possible later
      enhancement.
- [x] i18n (14 languages): the translations are single-sourced in `yoink-ui`
      (i18n.rs moved there; desktop re-exports it), the mobile UI renders through
      `tl(lang, key)`, Ajustes has a language picker, the choice persists, and the
      initial language is seeded from the device locale.
- [x] Real download history: finished downloads are persisted as JSON in the
      app's files dir and listed in the Historial tab (newest first), surviving
      relaunches (DownloadEngine::history + the Kotlin History object).
- [x] Persisted preferences: the theme and the Inicio download defaults survive
      a restart (DownloadEngine::take_prefs/save_prefs ↔ SharedPreferences). The
      eframe wrapper's clear_color follows the theme so the light canvas is light.
- [x] "Compartir a Yoink" share intent: an ACTION_SEND / text/plain target
      (singleTop MainActivity) extracts the shared URL and opens Inicio with it
      prefilled, for both a cold-start share and a share while Yoink is running.
- [x] Download options honoured: Inicio's choices (Vídeo/Audio, quality,
      container, audio format/bitrate, subtitles, chapters) are marshalled over
      JNI as a DownloadRequest and translated into the yt-dlp request, instead of
      a fixed `-f best`.
- [x] Metadata card on Inicio: a link is analyzed via youtubedl-android getInfo
      (DownloadEngine::request_info/take_info) and its thumbnail + title + uploader
      · duration shown above the options. The thumbnail is downloaded and decoded
      in Kotlin (BitmapFactory) and uploaded as an egui texture
      (DownloadEngine::take_thumbnail).
- [~] Have the desktop app adopt `yoink-ui` too (single-source the UI): the
      **theme** (palette + egui style mapping) is now shared — `desktop/src/theme.rs`
      is a thin shim over `yoink_ui::theme`. Still to share: the screens themselves.
- [x] Auto-tag audio after a download, reusing the backend's logic (now split
      into the shared `yoink-tag` crate): derive artist/title from the filename,
      look the track up on Apple Music / Deezer / MusicBrainz, write the tags +
      front cover, and — with lyrics on — embed LRCLIB plain lyrics and write a
      synced `.lrc` sidecar. The pipeline runs in Rust on a blocking tokio
      runtime (Engine.nativeAutotag) after youtubedl-android finishes. Verified
      on the emulator (a real mp3 came out fully tagged, cover + `.lrc` included).
- [x] Music import (tracks, albums and playlists): paste/share a Spotify/Deezer/
      Apple/Tidal/Amazon link → resolve the whole tracklist (shared `yoink-music`,
      returned as JSON) and show it on Inicio (a track, or a collection with its
      cover + "N canciones") → on download, for each track search YouTube
      (youtubedl-android `ytsearch`), rank with the spotDL-ported scorer, download
      the winner, and tag the file with that track's own metadata + cover + lyrics
      (shared `yoink-tag`). Each track is its own queue item. Verified on the
      emulator: a Deezer track (tagged with Deezer's album + ISRC + cover) and a
      5-track Deezer album (all tracks matched, downloaded and tagged).
- [x] Download-folder picker: choose where downloads go (persisted; default
      Download/Yoink). It's an **in-app** browser, not the system picker —
      ACTION_OPEN_DOCUMENT_TREE backgrounds the NativeActivity and eframe 0.37
      aborts (SIGABRT in android_main) when its GL surface is destroyed for the
      picker, so instead egui lists directories under shared storage with
      `std::fs` (All-files access) and the user navigates + "use this folder".
      Verified a download lands in the chosen folder.
- [x] Music-folder relocation: with "music folders" on, a tagged audio file is
      moved into `<download dir>/<Artist>/<Album>/<Title>.ext` (+ its `.lrc`),
      reusing the backend's layout logic (now in `yoink-tag::library`). `.nfo`
      sidecars stay off mobile. Verified on the emulator.
- VR immersive handling and `.nfo` sidecars are intentionally out of scope on
  mobile (headset playback / media-server workflows); revisit only on request.
- [ ] APK self-update from GitHub releases + minisign verification
- [x] PO-token handling (opt-in, like the desktop): an offscreen WebView mints a
      YouTube session PO token with bgutils-js (bundled from `android/minter` to
      `assets/po_minter.js`; run `npm install && npm run build` there to
      regenerate) so yt-dlp clears the "confirm you're not a bot" wall without
      cookies. PoTokenMinter.kt caches it 6 h and Engine attaches it via
      `--extractor-args` to YouTube downloads, music sources and the match search.
      Toggle in Ajustes (off by default). Verified minting + reuse on the emulator.
- [ ] Switch NativeActivity → GameActivity for better lifecycle/IME
- [ ] Per-ABI APK split (halves the ~65 MB) + `useLegacyPackaging`/strip tuning
