use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Default)]
pub struct TextField {
    text: String,
    cursor: usize,
}

impl TextField {
    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn set(&mut self, text: &str) {
        self.clear();
        self.insert(text);
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    pub fn path_on_submit(&self) -> &str {
        let text = self.text.trim();
        for quote in ['"', '\''] {
            if let Some(unquoted) = text.strip_prefix(quote).and_then(|s| s.strip_suffix(quote)) {
                return unquoted;
            }
        }
        text
    }

    pub fn insert(&mut self, input: &str) {
        let sanitized: String = input
            .graphemes(true)
            .flat_map(|grapheme| {
                let single_line = if matches!(
                    grapheme,
                    "\r\n" | "\r" | "\n" | "\u{85}" | "\u{2028}" | "\u{2029}" | "\t"
                ) {
                    " "
                } else {
                    grapheme
                };
                single_line.chars().filter(|c| !c.is_control())
            })
            .collect();
        self.text.insert_str(self.cursor, &sanitized);
        self.snap_cursor(self.cursor + sanitized.len());
    }

    fn snap_cursor(&mut self, byte: usize) {
        self.cursor = self
            .text
            .grapheme_indices(true)
            .find(|&(index, _)| index >= byte)
            .map_or(self.text.len(), |(index, _)| index);
    }

    /// Returns true only when the text changes.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release {
            return false;
        }
        let modifiers = key.modifiers - KeyModifiers::SHIFT;
        // Windows can report printable AltGr input as Ctrl+Alt.
        if let KeyCode::Char(ch) = key.code
            && !ch.is_control()
            && (modifiers.is_empty() || modifiers == (KeyModifiers::CONTROL | KeyModifiers::ALT))
        {
            self.insert(ch.encode_utf8(&mut [0; 4]));
            return true;
        }
        if !modifiers.is_empty() {
            return false;
        }
        let (before, after) = self.text.split_at(self.cursor);
        let prev = self.cursor - before.graphemes(true).next_back().map_or(0, str::len);
        let next = self.cursor + after.graphemes(true).next().map_or(0, str::len);
        match key.code {
            KeyCode::Left => self.cursor = prev,
            KeyCode::Right => self.cursor = next,
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            KeyCode::Backspace if prev != self.cursor => {
                self.text.replace_range(prev..self.cursor, "");
                self.snap_cursor(prev);
                return true;
            }
            KeyCode::Delete if next != self.cursor => {
                self.text.replace_range(self.cursor..next, "");
                self.snap_cursor(self.cursor);
                return true;
            }
            _ => {}
        }
        false
    }

    /// Keeps the cursor visible within the available cells, including its marker.
    pub fn visible_parts(&self, width: u16) -> (&str, &str) {
        let (before, after) = self.text.split_at(self.cursor);
        let mut left = self.cursor;
        let mut right = 0;
        let mut remaining = usize::from(width).saturating_sub("▌".width());
        for grapheme in before.graphemes(true).rev() {
            let Some(rest) = remaining.checked_sub(grapheme.width()) else {
                break;
            };
            remaining = rest;
            left -= grapheme.len();
        }
        for grapheme in after.graphemes(true) {
            let Some(rest) = remaining.checked_sub(grapheme.width()) else {
                break;
            };
            remaining = rest;
            right += grapheme.len();
        }
        (&self.text[left..self.cursor], &after[..right])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn raw_unicode_events_retain_cyrillic_and_spaces() {
        let mut field = TextField::default();
        let path = r"Д:\Музыка\Мой плейлист";
        for ch in path.chars() {
            assert!(field.handle_key(key(KeyCode::Char(ch))));
        }
        assert_eq!(field.as_str(), path);
        assert!(!field.handle_key(KeyEvent::new_with_kind(
            KeyCode::Char('я'),
            KeyModifiers::NONE,
            KeyEventKind::Release
        )));
        assert_eq!(field.as_str(), path);
    }

    #[test]
    fn paste_preserves_quotes_and_spaces_until_path_submission() {
        let mut field = TextField::default();
        let pasted = r#"  "Д:\Музыка\Мой плейлист"  "#;
        field.insert(pasted);
        assert_eq!(field.as_str(), pasted);
        assert_eq!(field.path_on_submit(), r"Д:\Музыка\Мой плейлист");
        field.set(r#"'"внутренние кавычки"'"#);
        assert_eq!(field.path_on_submit(), r#""внутренние кавычки""#);
        field.set(r#""непарная"#);
        assert_eq!(field.path_on_submit(), r#""непарная"#);
    }

    #[test]
    fn paste_sanitizes_newlines_and_keeps_remaining_whitespace() {
        let mut field = TextField::default();
        field.insert(" один\r\nдва\nтри\rчетыре\u{2028}пять\t шесть ");
        assert_eq!(field.as_str(), " один два три четыре пять  шесть ");
    }

    #[test]
    fn cursor_backspace_and_delete_use_grapheme_boundaries() {
        let mut field = TextField::default();
        field.insert("Ае\u{301}👩‍🎤Б");
        field.handle_key(KeyEvent::new_with_kind(
            KeyCode::Left,
            KeyModifiers::NONE,
            KeyEventKind::Repeat,
        ));
        assert!(field.handle_key(key(KeyCode::Backspace)));
        assert_eq!(field.as_str(), "Ае\u{301}Б");
        assert!(field.handle_key(key(KeyCode::Backspace)));
        assert_eq!(field.as_str(), "АБ");
        field.handle_key(key(KeyCode::Home));
        assert!(field.handle_key(key(KeyCode::Delete)));
        field.handle_key(key(KeyCode::End));
        field.insert("я");
        assert_eq!(field.as_str(), "Бя");
    }

    #[test]
    fn viewport_follows_cursor_without_splitting_graphemes() {
        let mut field = TextField::default();
        field.insert("abcd界е\u{301}");
        assert_eq!(field.visible_parts(4), ("界е\u{301}", ""));
        field.handle_key(key(KeyCode::Home));
        assert_eq!(field.visible_parts(4), ("", "abc"));
        field.handle_key(key(KeyCode::Right));
        field.insert("я");
        assert_eq!(field.as_str(), "aяbcd界е\u{301}");
    }
}
