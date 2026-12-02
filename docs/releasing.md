# Releasing

Yoink ships as a signed Linux **AppImage** that self-updates in place. Releases
are built by GitHub Actions (`.github/workflows/release.yml`). A Windows build is
being ported.

## Cut a release

1. **Smoke-test the engine** (catches runtime breakage the unit tests can't —
   trimming, formats, VR metadata, tag writing, through the real yt-dlp + bundled
   ffmpeg): `bash scripts/smoke_test.sh`. It downloads short clips to a temp dir
   and verifies each with ffprobe; needs the network and a built `yoink-core`.
2. **Bump the version** in `desktop/Cargo.toml`, `backend-rs/Cargo.toml` and
   `desktop-minter/Cargo.toml` (keep them in sync). The updater manifest reads the
   version from `desktop/Cargo.toml` (`make_latest_json_egui.py`).
3. **Tag and push:** `git tag v<ver> && git push origin v<ver>`.
4. CI builds + signs the AppImage, **launches it on several distros**
   (`smoke-linux`, see below) and, if they all pass, **drafts** the release with
   `latest.json`.
5. **Edit the draft's notes** (keep the hidden `<!-- /whatsnew -->` marker before
   the Downloads section — the "What's new" popup trims to the part before it) and
   **publish**. Publishing makes `latest.json` live for the in-app updater and for
   the legacy→egui migration.

Running the workflow manually (`workflow_dispatch`) builds the AppImage and
uploads it as an artifact without drafting a release.

## What the build does

`scripts/build_egui_appimage.sh` (run by the workflow):

1. `cargo build --release` the egui app, and `scripts/build_core.py` builds
   `yoink-core`, fetches the pinned standalone `yt-dlp` (version in
   `scripts/ytdlp-version.txt`) and copies the minimal `ffmpeg`/`ffprobe` from
   `backend/vendor/ffmpeg/` (built once by `scripts/build_ffmpeg.sh`) into
   `desktop/target/core/`.
2. Lays out an AppDir with `yoink-desktop` and those four binaries beside it
   (`backend_proc.rs` finds `yoink-core` + yt-dlp/ffmpeg as siblings), plus the
   `.desktop` entry and icon.
3. `linuxdeploy` (+ the GTK plugin) bundles the runtime libraries and
   `appimagetool` packs `Yoink_<ver>_amd64.AppImage`. No WebKit — far smaller than
   the old Tauri bundle (~100 MB vs ~210 MB). `libwayland-*` is excluded
   (`--exclude-library`) so the host's is always used (see Troubleshooting).

## Distro smoke test

`scripts/smoke_test_appimage.sh` starts the AppImage in throwaway Docker
containers (Ubuntu 22.04 and 24.04, Debian 12, Fedora, Arch) under Wayland
(headless weston) and X11 (Xvfb), with Mesa software rendering, and fails if the
app doesn't stay up. It catches the "won't open on distro X" bugs a library
bundled from the build runner can cause. CI runs one distro per matrix job
(`smoke-linux`), and the release is only drafted if all of them pass. Locally:

```bash
bash scripts/smoke_test_appimage.sh desktop/target/appimage/Yoink_<ver>_amd64.AppImage
bash scripts/smoke_test_appimage.sh <AppImage> archlinux:latest   # just one distro
bash scripts/smoke_test_appimage.sh squashfs-root                 # an extracted AppDir
```

## Signing & the updater

The AppImage is signed with **minisign** (`cargo tauri signer sign`, which reads
the key from the `TAURI_SIGNING_PRIVATE_KEY` + `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
repo secrets — the **same key** the legacy app used). `make_latest_json_egui.py`
puts the signature (inline, base64) and the download URL into `latest.json`.

The egui updater (`desktop/src/api.rs`) reads `latest.json`, downloads the
AppImage (https + GitHub host pinned), and **verifies the minisign signature
against the embedded public key** (`UPDATE_PUBKEY`) before replacing `$APPIMAGE`
and relaunching — fail-closed, so a tampered or wrong-host download never runs.
Because it's the same key the legacy Tauri app embedded, that one signed AppImage
is also accepted by the legacy app's own updater (reading the same `latest.json`),
which is how existing users migrate to the egui build; from then on the egui app
updates itself.

## Android APK

The `build-android` job builds one release APK per ABI (`arm64-v8a` for phones,
`x86_64` for the emulator), **release-signs** each with the project's Android
keystore, then **minisigns** them with the same updater key as the other
platforms. `make_latest_json_egui.py` adds the `android-<abi>` targets, and the
in-app updater (`android/.../Engine.kt` + `nativeCheckUpdate`/`nativeVerifyApk`)
checks `latest.json` on launch, downloads the matching APK, verifies the minisign
signature against the embedded `UPDATE_PUBKEY` (fail-closed, same key), and hands
it to a `PackageInstaller` session for the user to confirm.

**Two independent signatures, two purposes.** Android itself only installs an
update whose **APK signature** matches the installed app — so the release
keystore must stay the same across versions (losing it means users must uninstall
and reinstall). The **minisign** signature is the updater's own integrity check,
layered on top.

**Required repo secrets** (the job is skipped, not failed, when they're absent —
so Linux/Windows releases keep working until these are set):

| Secret | What it is |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | the release keystore (`.jks`), base64-encoded |
| `ANDROID_KEYSTORE_PASSWORD` | the keystore (store) password |
| `ANDROID_KEY_ALIAS` | the key alias inside the keystore |
| `ANDROID_KEY_PASSWORD` | that key's password |

Create the keystore **once** (keep it safe and backed up — it's forever tied to
the app's identity):

```bash
keytool -genkeypair -v -keystore yoink-release.jks -alias yoink \
  -keyalg RSA -keysize 4096 -validity 10000
base64 -w0 yoink-release.jks   # -> ANDROID_KEYSTORE_BASE64
```

The APK `versionName`/`versionCode` come from the release tag
(`-PyoinkVersion=<x.y.z>`), so the tag, `desktop/Cargo.toml` and the APK stay in
lockstep — the updater compares `latest.json`'s version against the installed
APK's `versionName`.

## Troubleshooting

- **AppImage won't start on another machine:** a system library wasn't bundled.
  Confirm the GitHub runner installed `libgtk-3-dev`,
  `libayatana-appindicator3-dev`, `libxdo-dev` and that the GTK plugin ran. Build
  on the oldest supported runner (`ubuntu-22.04`) for glibc compatibility.
- **AppImage exits at startup with `CreateSurfaceError(FailedToCreateSurfaceForAnyBackend)`**
  (rolling distros under Wayland): an old `libwayland-*` from the build runner
  got bundled and clashes with the host's Mesa. The build script excludes them
  and fails if any ends up in the AppDir.
- **Update rejected ("signature verification failed"):** the AppImage was signed
  with a different key than `UPDATE_PUBKEY`, or re-compressed after signing. Sign
  the final AppImage and don't modify it afterwards.
- **`cargo tauri signer sign` not found:** the workflow installs `tauri-cli` via
  `taiki-e/install-action`; locally, `cargo install tauri-cli`.
