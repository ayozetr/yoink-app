// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! Text from the web as the screen shows it.

/// `text` folded for display: Unicode's "mathematical" letters and digits
/// (U+1D400–U+1D7FF: 𝐁𝐨𝐥𝐝, 𝘐𝘵𝘢𝘭𝘪𝘤, 𝕯𝖔𝖚𝖇𝖑𝖊… which titles use to fake bold or
/// fancy type) become the plain letters and digits they stand for, as Unicode's
/// NFKC folding does, and the big-solidus lookalikes yt-dlp swaps a filename's
/// `/` and `\` for (⧸ U+29F8, ⧹ U+29F9) become `/` and `\` again. No platform
/// font the app falls back to has any of these, so a title taken from a file
/// name would otherwise show a box. Display only: file names keep the original.
pub fn plain_letters(text: &str) -> String {
    fn fold(c: char) -> Option<char> {
        // yt-dlp's filename stand-ins for the path separators (see utils'
        // sanitize_filename). Only these two; its other swaps (：＊？…) are
        // ordinary CJK punctuation that real titles use and fonts render.
        match c {
            '\u{29F8}' => return Some('/'),
            '\u{29F9}' => return Some('\\'),
            _ => {}
        }
        let u = c as u32;
        // 13 styles of A–Z then a–z, 52 code points each.
        if (0x1D400..0x1D400 + 13 * 52).contains(&u) {
            let i = (u - 0x1D400) % 52;
            let base = if i < 26 {
                b'A' as u32 + i
            } else {
                b'a' as u32 + i - 26
            };
            return char::from_u32(base);
        }
        // 5 styles of 0–9.
        if (0x1D7CE..=0x1D7FF).contains(&u) {
            return char::from_u32(b'0' as u32 + (u - 0x1D7CE) % 10);
        }
        None
    }
    if !text.chars().any(|c| fold(c).is_some()) {
        return text.to_string();
    }
    text.chars().map(|c| fold(c).unwrap_or(c)).collect()
}

#[cfg(test)]
mod tests {
    use super::plain_letters;

    #[test]
    fn folds_math_letters_and_digits() {
        assert_eq!(
            plain_letters("𝐏𝐥𝐚𝐲𝐥𝐢𝐬𝐭 │ Daft Punk"),
            "Playlist │ Daft Punk"
        );
        assert_eq!(plain_letters("𝘐𝘵𝘢𝘭𝘪𝘤 𝟐𝟎𝟐𝟒"), "Italic 2024");
        assert_eq!(plain_letters("𝕯𝖔𝖚𝖇𝖑𝖊"), "Double");
    }

    #[test]
    fn folds_filename_solidus_lookalikes() {
        // yt-dlp wrote "M/V" as "M⧸V" in the file name; show it as "M/V" again.
        assert_eq!(
            plain_letters("GANGNAM STYLE M\u{29F8}V"),
            "GANGNAM STYLE M/V"
        );
        assert_eq!(plain_letters("AC\u{29F9}DC"), "AC\\DC");
    }

    #[test]
    fn leaves_other_text_alone() {
        assert_eq!(plain_letters("Café 🔥 다프트 펑크"), "Café 🔥 다프트 펑크");
        // Real CJK punctuation (fullwidth colon) is left as-is, not ASCII-folded.
        assert_eq!(
            plain_letters("名探偵コナン：紺青の拳"),
            "名探偵コナン：紺青の拳"
        );
    }
}
