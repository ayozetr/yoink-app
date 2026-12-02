// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! Media-server music-library layout. The pure filename sanitising, renaming to
//! "Artist - Title" and the `<download dir>/<Artist>/<Album>/` relocation live in
//! the shared `yoink-tag` crate (so the Android engine reuses them); this layer
//! adds the folder-level `album.nfo`/`artist.nfo` the backend writes on top.

use std::path::{Path, PathBuf};

use crate::nfo;

pub use yoink_tag::library::{rename_to_tagged, sanitize_filename};

/// Move a tagged track (+ sidecars) into `<download dir>/<Artist>/<Album>/<stem>.ext`
/// and, when `nfo_sidecars`, write folder-level album/artist .nfo. Returns the new
/// path, or the original when it can't move.
#[allow(clippy::too_many_arguments)]
pub fn organize_music_library(
    path: &Path,
    artist: &str,
    album: &str,
    year: &str,
    stem: &str,
    cover_url: Option<&str>,
    download_root: &Path,
    nfo_sidecars: bool,
) -> PathBuf {
    let target =
        yoink_tag::library::organize_into_library(path, artist, album, stem, download_root);
    // The .nfo sidecars only when the file actually moved into a new folder.
    if nfo_sidecars && target.as_path() != path {
        if let Some(folder) = target.parent() {
            write_folder_nfo(
                folder,
                &sanitize_filename(album),
                album,
                artist,
                year,
                cover_url.unwrap_or(""),
            );
        }
    }
    target
}

/// `album.nfo` (album folder) + `artist.nfo` (artist folder). Best-effort.
fn write_folder_nfo(
    album_folder: &Path,
    safe_album: &str,
    album: &str,
    artist: &str,
    year: &str,
    thumb: &str,
) {
    // With no album the track sits directly in the artist folder.
    let artist_folder = if album.is_empty() {
        album_folder
    } else {
        album_folder.parent().unwrap_or(album_folder)
    };
    if !safe_album.is_empty() {
        let _ = std::fs::write(
            album_folder.join("album.nfo"),
            nfo::build_album(album, artist, year, thumb),
        );
    }
    let _ = std::fs::write(
        artist_folder.join("artist.nfo"),
        nfo::build_artist(artist, thumb),
    );
}
