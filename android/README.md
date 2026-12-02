# Yoink for Android

A native Android app that reuses Yoink's egui UI (Rust, the shared **`yoink-ui`**
crate) on top of [`youtubedl-android`](https://github.com/JunkFood02/youtubedl-android)
(the library Seal uses, which packages Python + yt-dlp + ffmpeg) as the download
engine, bridged over **JNI**. A thin Kotlin `NativeActivity` shell hosts egui and
backs the `DownloadEngine` trait; there is no backend process and no server —
downloads run in-process and stream progress back to the UI through JNI.

It is **feature-complete**: paste or share a link (or search YouTube/SoundCloud),
video up to 4K (MP4/MKV/WebM, codec pick, trim) or audio (MP3/M4A/Opus/FLAC/WAV);
music import from Spotify/Apple Music/TIDAL/Deezer/Amazon with auto-tagging (cover,
artist, album, lyrics) and Artist/Album folders; playlists and a queue with retry;
SponsorBlock; aria2c multi-connection downloads ("Descargas simultáneas", on by
default, scoped to http/https with an automatic fall-back to the built-in
downloader so it can never break a download); a first-launch onboarding; a local
history with re-tagging; notifications; 14 languages; and hardware-Back that
closes overlays.

Distribution mirrors the desktop app: a sideloaded, signed APK that **self-updates
from GitHub releases** (the Play Store bans yt-dlp apps), verifying the signature
before installing. Install via [Obtainium](https://github.com/ImranR98/Obtainium)
(tracks GitHub releases), IzzyOnDroid (F-Droid-compatible, inclusion in progress),
or the direct APK. The store listing lives in `fastlane/metadata/android/{en-US,es}/`.

## Architecture

```
android/
├── rust/                       # egui UI + JNI bridge (cdylib → libyoink_android.so)
│   └── src/lib.rs              #   renders yoink-ui, JNI_OnLoad, the engine<->Kotlin bridge
├── app/                        # Gradle Android app (Kotlin, thin shell)
│   └── src/main/
│       ├── AndroidManifest.xml #   NativeActivity hosting egui (android.app.lib_name = yoink_android)
│       └── java/com/yoink/android/
│           ├── App.kt          #   Application: inits youtubedl-android + ffmpeg, restores prefs
│           ├── Engine.kt       #   the DownloadEngine impl: downloads, info, autotag, aria2c, …
│           ├── MainActivity.kt #   share intent, permissions, hardware Back, system-bar insets
│           ├── History.kt / Queue.kt / Notifications.kt / PoTokenMinter.kt
│           └── …
├── minter/                     # bgutils-js PO-token minter, built to assets/po_minter.js
├── fastlane/metadata/android/  # store listing (IzzyOnDroid/F-Droid): en-US + es
└── build_rust.sh               # builds the Rust crate per ABI into app/src/main/jniLibs
```

Flow: egui "Descargar" → (JNI) `Engine.startDownload` → `YoutubeDL.execute`
off-thread → progress → (JNI) `Engine.nativeProgress` → shared buffer → egui
shows it. Metadata, music import, auto-tagging and the manual tag panel follow the
same in-process JNI pattern, each backed by a shared Rust crate (`yoink-tag`,
`yoink-music`).

## Prerequisites

- Rust targets: `rustup target add x86_64-linux-android aarch64-linux-android`
- Android SDK + NDK (set `ANDROID_HOME`; point `ANDROID_NDK_HOME` at the pinned NDK)
- JDK 17 (the Android Gradle Plugin does not accept newer JDKs) — e.g. `JAVA_HOME=/usr/lib/jvm/java-17-openjdk`

## Build

```bash
cd android
JAVA_HOME=/usr/lib/jvm/java-17-openjdk ANDROID_HOME=/opt/android-sdk \
  ANDROID_NDK_HOME=/opt/android-sdk/ndk/29.0.14206865 \
  ./gradlew assembleDebug -PyoinkVersion=X.Y.Z
```

`gradlew`/`build_rust.sh` build the Rust `.so` for each ABI into `jniLibs`, then
AGP packages per-ABI APKs (`app/build/outputs/apk/debug/app-<abi>-debug.apk`).
`-PyoinkVersion` sets `versionName`; the `versionCode` is derived as
`major*10000 + minor*100 + patch` (bump it for every APK the device must accept as
an update). Clippy the shared screen logic with
`cargo clippy --manifest-path yoink-ui/Cargo.toml -- -D warnings`. Real downloads
can only be verified on a device or an **ARM** emulator — the x86_64 emulator
can't run the bundled yt-dlp (ARM Python).

## Status

Feature-complete and in distribution prep. Shipped: the full touch UI (bottom nav,
Inicio with Vídeo/Audio + options, Cola, Historial, Ajustes, onboarding); metadata
cards and search; download options honoured over JNI; All-files storage with an
in-app folder picker; persisted prefs + history; the share-to-Yoink intent; music
import + auto-tagging + the manual tag panel + Artist/Album folders; SponsorBlock,
trim, aria2c, PO-token minting; APK self-update from GitHub releases; and per-ABI
APK splits. In progress: store listings (Obtainium + IzzyOnDroid) and the signed
release pipeline. Intentionally out of scope on mobile: VR immersive handling and
`.nfo` sidecars (headset / media-server workflows). Optional future work: migrating
`NativeActivity` → `GameActivity` for better lifecycle/IME handling.
