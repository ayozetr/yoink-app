# Flathub packaging (work in progress)

This directory holds the start of a Flatpak for the Yoink **desktop** app, aimed
at [Flathub](https://flathub.org/) so Yoink shows up in GNOME Software and KDE
Discover. It is **not finished and not yet built** — the machine it was drafted
on has no `flatpak-builder`. Treat the manifest as a reviewed skeleton, not a
working build.

- `io.github.ayozetr.yoink.metainfo.xml` — AppStream metadata (complete).
- `io.github.ayozetr.yoink.yml` — the Flatpak manifest (draft; has `TODO`s).

## Is Flathub even viable for Yoink?

Yes. The blocker people expect — bundling yt-dlp + ffmpeg — is already solved on
Flathub by other yt-dlp front ends (Parabolic / NickvisionTubeConverter), which
ship the yt-dlp binary and use the `ffmpeg-full` runtime extension. Yoink's model
of updating yt-dlp per app release matches how those apps work on Flathub, so it
fits. This is the same "bundled binaries" question as F-Droid, but Flathub is far
more permissive about it than the official F-Droid repo.

## App ID

`io.github.ayozetr.yoink`. Ownership is verified on flathub.org by signing in
with the GitHub account that owns `github.com/ayozetr`; no file in the repo is
needed for that. The `.desktop`, the icon and the metainfo must all be named
after this ID.

## What's left to finish

1. **Offline cargo sources.** Flathub builds have no network, so every crate must
   be vendored. Install the generator and run it over each workspace lockfile:
   ```bash
   pip install aiohttp toml      # its deps
   # from https://github.com/flatpak/flatpak-builder-tools (cargo/)
   python flatpak-cargo-generator.py desktop/Cargo.lock -o cargo-sources.json
   ```
   `desktop/Cargo.lock` already resolves the whole workspace (~6,450 lines), so
   one file should cover the desktop + backend build. Drop it beside the manifest.

2. **Pin yt-dlp.** Put the same yt-dlp version the release bundles (see `scripts/`)
   and its `sha256` into the `yt-dlp` module's source.

3. **Disable the self-updater.** On Flathub the app must not check for or install
   its own updates. There is no switch for this yet — add one (a `self-update`
   cargo feature that compiles out the check/banner in `desktop/src/api.rs`, or an
   env var like `YOINK_NO_UPDATE_CHECK` read at startup) and set it in the
   manifest's `finish-args`.

4. **Icon + .desktop.** Install `desktop/packaging/yoink.desktop` renamed to
   `io.github.ayozetr.yoink.desktop` and the icon under
   `share/icons/hicolor/.../apps/io.github.ayozetr.yoink.png`. A sized PNG set or
   an SVG reads better in the software centres than the single raster we ship now.

5. **PO-token minter.** `desktop-minter` needs a WebView (webkit2gtk) that the
   freedesktop runtime doesn't provide, so v1 is built without it (the app still
   works; PO tokens only matter for some YouTube cases). Re-adding it later means
   either the webkit baseapp or switching to the GNOME runtime.

6. **Build and validate locally:**
   ```bash
   flatpak install flathub org.freedesktop.Sdk//24.08 org.freedesktop.Platform//24.08 \
     org.freedesktop.Sdk.Extension.rust-stable//24.08 org.freedesktop.Platform.ffmpeg-full//24.08
   flatpak-builder --user --install --force-clean build-dir packaging/flatpak/io.github.ayozetr.yoink.yml
   flatpak run io.github.ayozetr.yoink
   flatpak run --command=flatpak-builder-lint org.flatpak.Builder manifest packaging/flatpak/io.github.ayozetr.yoink.yml
   flatpak run --command=flatpak-builder-lint org.flatpak.Builder appstream packaging/flatpak/io.github.ayozetr.yoink.metainfo.xml
   ```
   The sandbox is the real test: confirm downloads land in `~/Downloads`, ffmpeg
   merging works, and the tray icon appears.

7. **Submit.** Open a PR against `github.com/flathub/flathub` (a new branch named
   `io.github.ayozetr.yoink`) with the manifest, metainfo and `cargo-sources.json`.
   A bot builds it; once it passes and a reviewer approves, Flathub creates a
   dedicated `flathub/io.github.ayozetr.yoink` repo that you maintain.

## Sandbox permissions (why each one)

`network` (yt-dlp), `xdg-download` (the default output folder), `wayland` +
`fallback-x11` + `dri` (the egui window), `pulseaudio` (preview playback),
`StatusNotifierWatcher` + `Notifications` (tray + progress). No broad `--filesystem=home`.
