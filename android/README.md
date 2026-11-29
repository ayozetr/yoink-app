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
- [ ] Gradle wrapper committed + first full `assembleDebug` on this machine
- [ ] Real on-device download verified end to end
- [ ] Port Yoink's real UI (theme.rs / i18n.rs / screens), adapted to touch
- [ ] Reuse `yoink-core` (matching, autotag, VR, nfo) as a Rust lib for post-processing
- [ ] SAF / scoped storage for the Downloads folder
- [ ] APK self-update from GitHub releases + minisign verification
- [ ] PO-token handling (check whether youtubedl-android already covers it)
- [ ] Switch NativeActivity → GameActivity for better lifecycle/IME
