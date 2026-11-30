#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright (C) 2026 Ayoze Torres
#
# Smoke-test the Linux AppImage on several distros: does the window come up?
#
#   bash scripts/smoke_test_appimage.sh <Yoink.AppImage | AppDir> [distro...]
#
# For each distro image (default: all of DISTROS below) it starts a throwaway
# Docker container, installs what a normal desktop already has (Mesa with
# software rendering, GTK3, a Wayland compositor and an X server), and launches
# the app twice: under Wayland (headless weston) and under X11 (Xvfb). A run
# passes if the app is still alive after $SMOKE_SECONDS. That catches the
# "exits right at startup" class of bugs a bundled library can cause on a host
# newer or older than the build runner, e.g. the bundled libwayland making wgpu
# fail with `CreateSurfaceError(FailedToCreateSurfaceForAnyBackend)` on Arch.
#
# Also accepts an extracted AppDir (squashfs-root), handy to try a fix locally.
# Needs Docker. CI runs one distro per matrix job (release.yml).
set -euo pipefail

DISTROS=(ubuntu:22.04 ubuntu:24.04 debian:12 fedora:latest archlinux:latest)
SMOKE_SECONDS="${SMOKE_SECONDS:-12}"

# --- inside the container -----------------------------------------------------
if [[ "${1:-}" == "--inner" ]]; then
  target="$2"

  echo "> Installing desktop runtime packages"
  install_pkgs() {
    if command -v apt-get >/dev/null; then
      export DEBIAN_FRONTEND=noninteractive
      apt-get update -qq
      apt-get install -y -qq --no-install-recommends \
        weston xvfb libgl1-mesa-dri libegl1 libegl-mesa0 mesa-vulkan-drivers \
        libgtk-3-0 libxkbcommon-x11-0 ca-certificates
    elif command -v dnf >/dev/null; then
      dnf install -y -q weston xorg-x11-server-Xvfb mesa-dri-drivers \
        mesa-vulkan-drivers mesa-libEGL gtk3 libxkbcommon-x11
    elif command -v pacman >/dev/null; then
      pacman -Syu --noconfirm --needed weston xorg-server-xvfb mesa \
        vulkan-swrast gtk3 libxkbcommon-x11
    else
      echo "ERROR: unknown package manager" >&2
      return 2
    fi
  }
  if ! install_pkgs >/tmp/install.log 2>&1; then
    tail -30 /tmp/install.log >&2
    exit 2
  fi

  if [[ -d "$target" ]]; then
    run=("$target/AppRun")
  else
    # Containers have no FUSE: let the AppImage runtime extract itself instead.
    export APPIMAGE_EXTRACT_AND_RUN=1
    run=("$target")
  fi

  # Job control: each background job gets its own process group, so killing the
  # group also stops the yoink-core backend the app spawns (it holds port 8756).
  set -m

  export XDG_RUNTIME_DIR=/tmp/xdg-runtime
  mkdir -p -m 700 "$XDG_RUNTIME_DIR"

  # Launch the app and check it's still alive after SMOKE_SECONDS.
  try_app() { # session
    local log="/tmp/yoink-$1.log"
    "${run[@]}" >"$log" 2>&1 &
    local pid=$!
    sleep "$SMOKE_SECONDS"
    if kill -0 "$pid" 2>/dev/null; then
      { # (braces + redirect also silence bash's "Terminated" job notice)
        kill -TERM -- "-$pid" || true
        sleep 1
        kill -KILL -- "-$pid" || true
        wait "$pid" || true
      } 2>/dev/null
      echo "PASS [$1]"
      return 0
    fi
    wait "$pid" 2>/dev/null || true
    echo "FAIL [$1]: the app exited at startup. Log:"
    grep -v 'xkbcommon: ERROR' "$log" | tail -20 | sed 's/^/    /'
    return 1
  }

  failed=0

  # weston >= 10 takes "headless"; older ones (Ubuntu 22.04, Debian 12) need the .so name.
  weston_ok=0
  for backend in headless headless-backend.so; do
    weston --backend="$backend" --socket=wl-smoke --idle-time=0 >/tmp/weston.log 2>&1 &
    wpid=$!
    for _ in $(seq 1 20); do
      [[ -S "$XDG_RUNTIME_DIR/wl-smoke" ]] && break
      sleep 0.5
    done
    if [[ -S "$XDG_RUNTIME_DIR/wl-smoke" ]]; then weston_ok=1; break; fi
    kill "$wpid" 2>/dev/null || true
  done
  if [[ $weston_ok == 1 ]]; then
    WAYLAND_DISPLAY=wl-smoke try_app wayland || failed=1
    kill "$wpid" 2>/dev/null || true
  else
    echo "FAIL [wayland]: weston didn't start:"
    tail -20 /tmp/weston.log | sed 's/^/    /'
    failed=1
  fi

  Xvfb :99 -screen 0 1280x800x24 >/tmp/xvfb.log 2>&1 &
  xpid=$!
  sleep 2
  # No subshell here: it would lose job control (set -m) and the group kill.
  DISPLAY=:99 try_app x11 || failed=1
  kill "$xpid" 2>/dev/null || true

  exit $failed
fi

# --- on the host: one container per distro ------------------------------------
if [[ $# -lt 1 ]]; then
  echo "usage: $0 <Yoink.AppImage | AppDir> [distro...]" >&2
  exit 2
fi
target="$(realpath "$1")"
shift
[[ $# -gt 0 ]] && DISTROS=("$@")
script="$(realpath "$0")"

overall=0
for distro in "${DISTROS[@]}"; do
  echo "=== $distro"
  if ! docker run --rm \
      -e SMOKE_SECONDS="$SMOKE_SECONDS" \
      -v "$target:/smoke/$(basename "$target"):ro" \
      -v "$script:/smoke/smoke.sh:ro" \
      "$distro" bash /smoke/smoke.sh --inner "/smoke/$(basename "$target")"; then
    overall=1
  fi
done

if [[ $overall == 0 ]]; then
  echo "[OK] the app starts on: ${DISTROS[*]}"
else
  echo "[FAIL] the app didn't start on at least one distro (see above)" >&2
fi
exit $overall
