# Flathub packaging (work in progress)

This directory holds a Flatpak for the Yoink **desktop** app, aimed at
[Flathub](https://flathub.org/) so Yoink shows up in GNOME Software and KDE
Discover. **It builds green on CI** (`.github/workflows/flatpak.yml` compiles the
app offline in the Flatpak sandbox, packages it and passes AppStream validation,
producing an installable `.flatpak` bundle artifact). What's left is the one-time
submission to Flathub, which needs your GitHub account.

- `io.github.ayozetr.yoink.metainfo.xml` — AppStream metadata.
- `io.github.ayozetr.yoink.yml` — the Flatpak manifest.

## Is Flathub even viable for Yoink?

Yes. The blocker people expect — bundling yt-dlp + ffmpeg — is already solved on
Flathub by other yt-dlp front ends (Parabolic / NickvisionTubeConverter), which
ship the yt-dlp binary and use the `ffmpeg-full` runtime extension. Yoink's model
of updating yt-dlp per app release matches how those apps work on Flathub, so it
fits. This is the same "bundled binaries" question as F-Droid, but Flathub is far
more permissive about it than the official F-Droid repo.

## Coexistence with the AppImage

The Flatpak is a **separate distribution channel**, not a replacement: AppImage
(and Windows) users carry on exactly as before. Nothing in the Flatpak touches
their build. The only app-side concession Flathub needs — not self-updating — is
done at **runtime** by detecting the sandbox (`api::running_in_flatpak()`, a
`FLATPAK_ID` check), so the very same binary keeps its full updater outside
Flatpak and goes quiet inside it. Users simply pick whichever package they
prefer.

## App ID

`io.github.ayozetr.yoink`. Ownership is verified on flathub.org by signing in
with the GitHub account that owns `github.com/ayozetr`; no file in the repo is
needed for that. The `.desktop`, the icon and the metainfo must all be named
after this ID.

## What's left to finish

1. **Offline cargo sources** — do this **on the build machine, right before
   building**, not in advance: the file is large (10k+ lines) and tied to the
   exact lockfiles, so a committed copy goes stale every release. There is no
   cargo workspace, so feed it **both** lockfiles the build uses:
   ```bash
   pip install aiohttp toml      # its deps
   # from https://github.com/flatpak/flatpak-builder-tools (cargo/)
   python flatpak-cargo-generator.py desktop/Cargo.lock backend-rs/Cargo.lock \
     -o packaging/flatpak/cargo-sources.json
   ```
   (If that version of the generator takes only one lockfile, run it twice and
   merge the two JSON arrays, de-duplicating by `dest`+`url`.)

2. **Pin yt-dlp — done.** The `yt-dlp` module is pinned to `yt-dlp_linux`
   2026.12.06 (matching `scripts/ytdlp-version.txt`) with its sha256. Re-pin both
   together whenever the release bumps yt-dlp.

3. **Self-updater — already handled.** `api::running_in_flatpak()` (a `FLATPAK_ID`
   check) makes the update check and in-place self-update inert inside Flatpak,
   with zero change to the AppImage/Windows builds. The manual "check" in About
   just reports up to date. Nothing to do here.

4. **Icon + .desktop — wired in the manifest.** It installs `yoink.desktop`
   renamed to the app-id and `icon.png` at 512×512. Optional polish: ship a sized
   PNG set or an SVG, which reads better in the software centres than one 512²
   raster.

5. **PO-token minter.** `desktop-minter` needs a WebView (webkit2gtk) that the
   freedesktop runtime doesn't provide, so v1 is built without it (the app still
   works; PO tokens only matter for some YouTube cases). Re-adding it later means
   either the webkit baseapp or switching to the GNOME runtime.

**Automated check:** `.github/workflows/flatpak.yml` already does steps 1 and 6
on CI — it generates `cargo-sources.json`, builds the current checkout in the
Flatpak sandbox and lints it (on demand via *Run workflow*, and whenever the
packaging changes). Use it to prove the manifest before submitting; the steps
below are the same thing by hand.

6. **Build and validate locally:**
   ```bash
   flatpak install flathub org.freedesktop.Sdk//24.08 org.freedesktop.Platform//24.08 \
     org.freedesktop.Sdk.Extension.rust-nightly//24.08 org.freedesktop.Platform.ffmpeg-full//24.08
   flatpak-builder --user --install --force-clean build-dir packaging/flatpak/io.github.ayozetr.yoink.yml
   flatpak run io.github.ayozetr.yoink
   flatpak run --command=flatpak-builder-lint org.flatpak.Builder manifest packaging/flatpak/io.github.ayozetr.yoink.yml
   flatpak run --command=flatpak-builder-lint org.flatpak.Builder appstream packaging/flatpak/io.github.ayozetr.yoink.metainfo.xml
   ```
   The sandbox is the real test: confirm downloads land in `~/Downloads`, ffmpeg
   merging works, and the tray icon appears.

7. **Submit.** First point the manifest's `git` source `tag` at a real release
   that contains this `packaging/` dir and the metainfo (the first one cut after
   Flatpak support landed — **not** v5.2.0), and generate `cargo-sources.json` at
   that same tag. Then open a PR against `github.com/flathub/flathub` (a new branch
   named `io.github.ayozetr.yoink`) with the manifest, metainfo and
   `cargo-sources.json`. A bot builds it; once it passes and a reviewer approves,
   Flathub creates a dedicated `flathub/io.github.ayozetr.yoink` repo you maintain.

## Sandbox permissions (why each one)

`network` (yt-dlp), `xdg-download` (the default output folder), `wayland` +
`fallback-x11` + `dri` (the egui window), `pulseaudio` (preview playback),
`StatusNotifierWatcher` + `Notifications` (tray + progress). No broad `--filesystem=home`.
