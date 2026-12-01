// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! Text from the web as the screen shows it.

/// `text` with Unicode's "mathematical" letters and digits (U+1D400–U+1D7FF:
/// 𝐁𝐨𝐥𝐝, 𝘐𝘵𝘢𝘭𝘪𝘤, 𝕯𝖔𝖚𝖇𝖑𝖊… which titles use to fake bold or fancy type) as the
/// plain letters and digits they stand for, as Unicode's NFKC folding does. No
/// platform font the app falls back to has them, so they'd show as boxes.
/// Display only: file names keep the original.
pub fn plain_letters(text: &str) -> String {
    if !text.chars().any(|c| ('\u{1D400}'..='\u{1D7FF}').contains(&c)) {
        return text.to_string();
    }
    text.chars()
        .map(|c| {
            let u = c as u32;
            // 13 styles of A–Z then a–z, 52 code points each.
            if (0x1D400..0x1D400 + 13 * 52).contains(&u) {
                let i = (u - 0x1D400) % 52;
                let base = if i < 26 { b'A' as u32 + i } else { b'a' as u32 + i - 26 };
                return char::from_u32(base).unwrap_or(c);
            }
            // 5 styles of 0–9.
            if (0x1D7CE..=0x1D7FF).contains(&u) {
                return char::from_u32(b'0' as u32 + (u - 0x1D7CE) % 10).unwrap_or(c);
            }
            c
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::plain_letters;

    #[test]
    fn folds_math_letters_and_digits() {
        assert_eq!(plain_letters("𝐏𝐥𝐚𝐲𝐥𝐢𝐬𝐭 │ Daft Punk"), "Playlist │ Daft Punk");
        assert_eq!(plain_letters("𝘐𝘵𝘢𝘭𝘪𝘤 𝟐𝟎𝟐𝟒"), "Italic 2024");
        assert_eq!(plain_letters("𝕯𝖔𝖚𝖇𝖑𝖊"), "Double");
    }

    #[test]
    fn leaves_other_text_alone() {
        assert_eq!(plain_letters("Café 🔥 다프트 펑크"), "Café 🔥 다프트 펑크");
    }
}
