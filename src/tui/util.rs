use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Key(KeyEvent),
    Paste(String),
}

/// Key presses and pastes; release/repeat key events (crossterm emits them on
/// Windows) and other events are dropped.
pub fn input_filter(ev: Event) -> Option<Input> {
    match ev {
        Event::Key(key) if key.kind == KeyEventKind::Press => Some(Input::Key(key)),
        Event::Paste(text) => Some(Input::Paste(text)),
        _ => None,
    }
}

pub fn next_input(timeout: Duration) -> Result<Option<Input>> {
    if !event::poll(timeout)? {
        return Ok(None);
    }
    Ok(input_filter(event::read()?))
}

pub fn next_key_press(timeout: Duration) -> Result<Option<KeyEvent>> {
    match next_input(timeout)? {
        Some(Input::Key(key)) => Ok(Some(key)),
        _ => Ok(None),
    }
}

pub fn is_ctrl_c(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C'))
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_symbol(pad: bool, sextet: u32) -> char {
    if pad {
        return '=';
    }
    BASE64[sextet as usize] as char
}

pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let symbols = [(n >> 18) & 63, (n >> 12) & 63, (n >> 6) & 63, n & 63];
        for (i, s) in symbols.iter().enumerate() {
            let pad = i > chunk.len();
            out.push(base64_symbol(pad, *s));
        }
    }
    out
}

/// Terminal escape that puts `text` on the system clipboard.
pub fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64(text.as_bytes()))
}

/// A `width` x `height` rect centered in `area`, clipped to it.
pub fn centered(width: u16, height: u16, area: Rect) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEventState;

    fn key_event(kind: KeyEventKind) -> Event {
        Event::Key(KeyEvent {
            code: KeyCode::Char('j'),
            modifiers: KeyModifiers::NONE,
            kind,
            state: KeyEventState::NONE,
        })
    }

    #[test]
    fn input_filter_keeps_presses_and_pastes() {
        assert!(matches!(
            input_filter(key_event(KeyEventKind::Press)),
            Some(Input::Key(_))
        ));
        assert_eq!(
            input_filter(Event::Paste("a\nb".into())),
            Some(Input::Paste("a\nb".into()))
        );
    }

    #[test]
    fn input_filter_drops_release_repeat_and_other_events() {
        assert!(input_filter(key_event(KeyEventKind::Release)).is_none());
        assert!(input_filter(key_event(KeyEventKind::Repeat)).is_none());
        assert!(input_filter(Event::Resize(80, 24)).is_none());
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn centered_clips_to_area() {
        let area = Rect::new(0, 0, 10, 4);
        assert_eq!(centered(20, 2, area), Rect::new(0, 1, 10, 2));
    }
}
