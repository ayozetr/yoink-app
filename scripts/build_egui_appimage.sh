#!/usr/bin/env bash
# Build the egui desktop app as a self-contained Linux AppImage.
#
# Lays out an AppDir with the egui binary (yoink-desktop) and, beside it, the
# backend it spawns: yoink-core + the pinned standalone yt-dlp + the minimal
# ffmpeg/ffprobe (backend_proc.rs finds them as siblings of the executable).
# linuxdeploy bundles the runtime libraries (incl. GTK, used by the tray) and
# appimagetool packs it. The result is `Yoink_<version>_amd64.AppImage`.
#
# Prereqgs (the release runner installs these): a Rust toolchain, Python 3,
# libgtk-3-dev + libayatana-appindicator3-dev, patchelf, file, curl.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' desktop/Cargo.toml | head -1)"
WORK="$ROOT/desktop/target/appimage"
APPDIR="$WORK/AppDir"
TOOLS="$WORK/tools"
OUT="Yoink_${VERSION}_amd64.AppImage"

echo "> Building Yoink $VERSION AppImage"
rm -rf "$WORK"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" \
         "$APPDIR/usr/share/icons/hicolor/512x512/apps" "$TOOLS"

# 1) The egui binary + the backend bundle (yoink-core + yt-dlp + ffmpeg/ffprobe).
cargo build --release --locked --manifest-path desktop/Cargo.toml
python3 scripts/build_core.py   # fills desktop/target/core/

install -m755 desktop/target/release/yoink-desktop "$APPDIR/usr/bin/yoink-desktop"
for b in yoink-core yt-dlp ffmpeg ffprobe; do
  install -m755 "desktop/target/core/$b" "$APPDIR/usr/bin/$b"
done

# 2) Desktop entry + icon (AppImage needs both; names must match the icon).
install -m644 desktop/packaging/yoink.desktop "$APPDIR/usr/share/applications/yoink.desktop"
install -m644 desktop/assets/icon.png "$APPDIR/usr/share/icons/hicolor/512x512/apps/yoink.png"

# 3) Fetch the packaging tools (pinned) and bundle.
dl() { # url dest
  if [[ ! -x "$TOOLS/$2" ]]; then
    curl -fsSL "$1" -o "$TOOLS/$2"
    chmod +x "$TOOLS/$2"
  fi
}
LD_VER="1-alpha-20240109-1"
dl "https://github.com/linuxdeploy/linuxdeploy/releases/download/$LD_VER/linuxdeploy-x86_64.AppImage" linuxdeploy
# The GTK plugin ships only as a script (no release asset) from the repo.
dl "https://raw.githubusercontent.com/linuxdeploy/linuxdeploy-plugin-gtk/master/linuxdeploy-plugin-gtk.sh" linuxdeploy-plugin-gtk.sh

export PATH="$TOOLS:$PATH"
export APPIMAGE_EXTRACT_AND_RUN=1   # no FUSE on CI
export NO_STRIP=1                    # some runners' strip chokes on the bundled libs
export OUTPUT="$OUT"
export VERSION

# winit dlopen()s libxkbcommon-x11 at runtime (it is not a linked NEEDED entry),
# so linuxdeploy's dependency scanner misses it and the app panics on a minimal
# system that lacks it ("Library libxkbcommon-x11.so could not be loaded" — e.g.
# the AppImage catalog's test runner). Bundle it explicitly; linuxdeploy pulls in
# its own deps too. Path differs across distros (Arch /usr/lib vs Debian/Ubuntu
# /usr/lib/x86_64-linux-gnu), so resolve it through ldconfig.
EXTRA_LIBS=()
# grep/sed read all of ldconfig (no early exit, so ldconfig isn't SIGPIPE'd under
# `set -o pipefail`); take the first match in the shell.
xkb_x11="$(ldconfig -p 2>/dev/null | grep 'libxkbcommon-x11\.so\.0' | sed -n 's/.*=> //p' || true)"
xkb_x11="${xkb_x11%%$'\n'*}"
if [[ -n "$xkb_x11" && -e "$xkb_x11" ]]; then
  EXTRA_LIBS+=(--library "$xkb_x11")
else
  echo "WARN: libxkbcommon-x11.so.0 not found to bundle; the AppImage may crash on minimal systems" >&2
fi

# Don't ship the build host's libwayland: the bundled copy (from the Ubuntu 22.04
# runner) ends up loaded alongside a newer host's Mesa EGL/Vulkan WSI, and wgpu
# then can't create a surface on any backend, so the app exits at startup with
# `CreateSurfaceError(FailedToCreateSurfaceForAnyBackend)` on rolling distros
# (Arch, CachyOS, Fedora...) under Wayland. Every desktop that can run this
# AppImage (glibc >= 2.35) has a libwayland at least as new, and GTK3 already
# depends on it, so always use the host's.
# First pass: deploy the app + GTK (the gtk plugin, fetched from master, now
# re-bundles libwayland despite --exclude-library). No --output yet.
"$TOOLS/linuxdeploy" \
  --appdir "$APPDIR" \
  --exclude-library 'libwayland-*' \
  --executable "$APPDIR/usr/bin/yoink-desktop" \
  --desktop-file "$APPDIR/usr/share/applications/yoink.desktop" \
  --icon-file "$APPDIR/usr/share/icons/hicolor/512x512/apps/yoink.png" \
  "${EXTRA_LIBS[@]}" \
  --plugin gtk

# Drop the libwayland the gtk plugin added (it must come from the host — see
# above), then pack in a second pass WITHOUT the gtk plugin, so it isn't re-added.
rm -f "$APPDIR"/usr/lib/libwayland-*
"$TOOLS/linuxdeploy" \
  --appdir "$APPDIR" \
  --exclude-library 'libwayland-*' \
  --output appimage

if compgen -G "$APPDIR/usr/lib/libwayland-*" >/dev/null; then
  echo "ERROR: libwayland got bundled into the AppDir; it must come from the host" >&2
  exit 1
fi

mv -f "$OUT" "$WORK/$OUT"
echo "[OK] $WORK/$OUT ($(du -h "$WORK/$OUT" | cut -f1))"
