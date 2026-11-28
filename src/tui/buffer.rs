//! Multi-line text buffer with a cursor, undo and line operations.

const UNDO_LIMIT: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LastEdit {
    None,
    Typing,
}

#[derive(Debug, Clone)]
pub struct TextBuffer {
    lines: Vec<String>,
    saved: Vec<String>,
    pub row: usize,
    pub col: usize,
    pub scroll: usize,
    undo: Vec<(Vec<String>, usize, usize)>,
    last: LastEdit,
}

impl Default for TextBuffer {
    fn default() -> Self {
        TextBuffer::new(Vec::new())
    }
}

fn byte_index(line: &str, col: usize) -> usize {
    line.char_indices()
        .nth(col)
        .map(|(i, _)| i)
        .unwrap_or(line.len())
}

fn char_len(line: &str) -> usize {
    line.chars().count()
}

fn non_empty(lines: Vec<String>) -> Vec<String> {
    if !lines.is_empty() {
        return lines;
    }
    vec![String::new()]
}

impl TextBuffer {
    pub fn new(lines: Vec<String>) -> TextBuffer {
        let lines = non_empty(lines);
        TextBuffer {
            saved: lines.clone(),
            lines,
            row: 0,
            col: 0,
            scroll: 0,
            undo: Vec::new(),
            last: LastEdit::None,
        }
    }

    /// Replace the content and treat it as saved; keeps the cursor in range.
    pub fn reset(&mut self, lines: Vec<String>) {
        let (row, col) = (self.row, self.col);
        *self = TextBuffer::new(lines);
        self.row = row.min(self.lines.len() - 1);
        self.col = col.min(char_len(&self.lines[self.row]));
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Lines without trailing blank ones.
    pub fn content(&self) -> Vec<String> {
        let mut out = self.lines.clone();
        while out.last().is_some_and(|l| l.trim().is_empty()) {
            out.pop();
        }
        out
    }

    pub fn is_modified(&self) -> bool {
        let mut saved = self.saved.clone();
        while saved.last().is_some_and(|l| l.trim().is_empty()) {
            saved.pop();
        }
        self.content() != saved
    }

    pub fn current_line(&self) -> &str {
        &self.lines[self.row]
    }

    /// Text of the current line before the cursor.
    pub fn before_cursor(&self) -> &str {
        let line = self.current_line();
        &line[..byte_index(line, self.col)]
    }

    fn snapshot(&mut self, edit: LastEdit) {
        let coalesce = edit == LastEdit::Typing && self.last == LastEdit::Typing;
        self.last = edit;
        if coalesce {
            return;
        }
        self.undo.push((self.lines.clone(), self.row, self.col));
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some((lines, row, col)) = self.undo.pop() else {
            return false;
        };
        self.lines = lines;
        self.row = row;
        self.col = col;
        self.last = LastEdit::None;
        true
    }

    pub fn insert_char(&mut self, c: char) {
        self.snapshot(LastEdit::Typing);
        let at = byte_index(&self.lines[self.row], self.col);
        self.lines[self.row].insert(at, c);
        self.col += 1;
    }

    /// Insert text that may contain newlines (a paste).
    pub fn insert_str(&mut self, text: &str) {
        self.snapshot(LastEdit::None);
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let at = byte_index(&self.lines[self.row], self.col);
        let tail = self.lines[self.row].split_off(at);
        let mut pieces = text.split('\n');
        let first = pieces.next().unwrap_or_default();
        self.lines[self.row].push_str(first);
        self.col = char_len(&self.lines[self.row]);
        for piece in pieces {
            self.row += 1;
            self.lines.insert(self.row, piece.to_string());
            self.col = char_len(piece);
        }
        self.lines[self.row].push_str(&tail);
    }

    /// Split the line at the cursor; the new line starts with `indent` spaces.
    pub fn newline(&mut self, indent: usize) {
        self.snapshot(LastEdit::None);
        let at = byte_index(&self.lines[self.row], self.col);
        let tail = self.lines[self.row].split_off(at);
        self.row += 1;
        self.lines.insert(
            self.row,
            format!("{}{}", " ".repeat(indent), tail.trim_start()),
        );
        self.col = indent;
    }

    pub fn backspace(&mut self) {
        if self.col == 0 && self.row == 0 {
            return;
        }
        self.snapshot(LastEdit::None);
        if self.col == 0 {
            let line = self.lines.remove(self.row);
            self.row -= 1;
            self.col = char_len(&self.lines[self.row]);
            self.lines[self.row].push_str(&line);
            return;
        }
        let end = byte_index(&self.lines[self.row], self.col);
        if self.lines[self.row][..end].trim().is_empty() {
            self.lines[self.row].replace_range(..end, "");
            self.col = 0;
            return;
        }
        let at = byte_index(&self.lines[self.row], self.col - 1);
        self.lines[self.row].remove(at);
        self.col -= 1;
    }

    /// Clear a line that holds only indentation; false when it holds text.
    pub fn clear_indent_line(&mut self) -> bool {
        let line = &self.lines[self.row];
        if line.is_empty() || !line.trim().is_empty() {
            return false;
        }
        self.snapshot(LastEdit::None);
        self.lines[self.row].clear();
        self.col = 0;
        true
    }

    pub fn delete(&mut self) {
        let len = char_len(&self.lines[self.row]);
        if self.col >= len && self.row + 1 >= self.lines.len() {
            return;
        }
        self.snapshot(LastEdit::None);
        if self.col >= len {
            let next = self.lines.remove(self.row + 1);
            self.lines[self.row].push_str(&next);
            return;
        }
        let at = byte_index(&self.lines[self.row], self.col);
        self.lines[self.row].remove(at);
    }

    /// Replace the text between char columns `from` and the cursor.
    pub fn replace_before_cursor(&mut self, from: usize, text: &str) {
        self.snapshot(LastEdit::None);
        let line = &mut self.lines[self.row];
        let start = byte_index(line, from);
        let end = byte_index(line, self.col);
        line.replace_range(start..end, text);
        self.col = from + char_len(text);
    }

    pub fn delete_line(&mut self) {
        self.snapshot(LastEdit::None);
        self.lines.remove(self.row);
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.row = self.row.min(self.lines.len() - 1);
        self.col = self.col.min(char_len(&self.lines[self.row]));
    }

    pub fn delete_lines(&mut self, start: usize, end: usize) {
        if start >= end || end > self.lines.len() {
            return;
        }
        self.snapshot(LastEdit::None);
        self.lines.drain(start..end);
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.row = start.min(self.lines.len() - 1);
        self.col = 0;
    }

    pub fn duplicate_line(&mut self) {
        self.snapshot(LastEdit::None);
        let line = self.lines[self.row].clone();
        self.lines.insert(self.row + 1, line);
        self.row += 1;
    }

    pub fn move_line_up(&mut self) {
        if self.row == 0 {
            return;
        }
        self.snapshot(LastEdit::None);
        self.lines.swap(self.row - 1, self.row);
        self.row -= 1;
    }

    pub fn move_line_down(&mut self) {
        if self.row + 1 >= self.lines.len() {
            return;
        }
        self.snapshot(LastEdit::None);
        self.lines.swap(self.row, self.row + 1);
        self.row += 1;
    }

    pub fn append_line(&mut self, text: &str) {
        self.snapshot(LastEdit::None);
        if !self.lines[self.lines.len() - 1].trim().is_empty() {
            self.lines.push(String::new());
        }
        let target = self.lines.len() - 1;
        self.lines[target] = text.to_string();
        self.row = target;
        self.col = char_len(text);
    }

    fn stop_typing(&mut self) {
        self.last = LastEdit::None;
    }

    pub fn left(&mut self) {
        self.stop_typing();
        if self.col > 0 {
            self.col -= 1;
            return;
        }
        if self.row == 0 {
            return;
        }
        self.row -= 1;
        self.col = char_len(&self.lines[self.row]);
    }

    pub fn right(&mut self) {
        self.stop_typing();
        if self.col < char_len(&self.lines[self.row]) {
            self.col += 1;
            return;
        }
        if self.row + 1 >= self.lines.len() {
            return;
        }
        self.row += 1;
        self.col = 0;
    }

    pub fn up(&mut self, n: usize) {
        self.stop_typing();
        self.row = self.row.saturating_sub(n);
        self.col = self.col.min(char_len(&self.lines[self.row]));
    }

    pub fn down(&mut self, n: usize) {
        self.stop_typing();
        self.row = (self.row + n).min(self.lines.len() - 1);
        self.col = self.col.min(char_len(&self.lines[self.row]));
    }

    pub fn home(&mut self) {
        self.stop_typing();
        self.col = 0;
    }

    pub fn end(&mut self) {
        self.stop_typing();
        self.col = char_len(&self.lines[self.row]);
    }

    pub fn goto(&mut self, row: usize) {
        self.stop_typing();
        self.row = row.min(self.lines.len() - 1);
        self.col = 0;
    }

    /// Adjust `scroll` so the cursor row is visible in `height` rows.
    pub fn scroll_into_view(&mut self, height: usize) {
        if height == 0 {
            return;
        }
        if self.row < self.scroll {
            self.scroll = self.row;
        }
        if self.row >= self.scroll + height {
            self.scroll = self.row + 1 - height;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(text: &str) -> TextBuffer {
        TextBuffer::new(text.lines().map(str::to_string).collect())
    }

    #[test]
    fn typing_unicode_and_backspace() {
        let mut b = buf("");
        for c in "äb".chars() {
            b.insert_char(c);
        }
        b.left();
        b.insert_char('x');
        assert_eq!(b.lines(), &["äxb"]);
        b.backspace();
        b.backspace();
        assert_eq!(b.lines(), &["b"]);
        assert_eq!(b.col, 0);
    }

    #[test]
    fn backspace_at_line_start_joins_lines() {
        let mut b = buf("ab\ncd");
        b.goto(1);
        b.backspace();
        assert_eq!(b.lines(), &["abcd"]);
        assert_eq!((b.row, b.col), (0, 2));
    }

    #[test]
    fn delete_at_line_end_joins_next() {
        let mut b = buf("ab\ncd");
        b.end();
        b.delete();
        assert_eq!(b.lines(), &["abcd"]);
    }

    #[test]
    fn newline_with_indent_moves_tail() {
        let mut b = buf("PATH = /a");
        b.end();
        b.newline(7);
        b.insert_char('/');
        assert_eq!(b.lines(), &["PATH = /a", "       /"]);
        assert_eq!((b.row, b.col), (1, 8));
    }

    #[test]
    fn paste_with_newlines() {
        let mut b = buf("A = x");
        b.end();
        b.insert_str("1\r\n  2\n  3");
        assert_eq!(b.lines(), &["A = x1", "  2", "  3"]);
        assert_eq!((b.row, b.col), (2, 3));
    }

    #[test]
    fn line_operations_and_undo() {
        let mut b = buf("a\nb\nc");
        b.goto(1);
        b.duplicate_line();
        assert_eq!(b.lines(), &["a", "b", "b", "c"]);
        b.move_line_up();
        b.move_line_up();
        assert_eq!(b.lines(), &["b", "a", "b", "c"]);
        b.delete_line();
        assert_eq!(b.lines(), &["a", "b", "c"]);
        b.undo();
        b.undo();
        b.undo();
        b.undo();
        assert_eq!(b.lines(), &["a", "b", "c"]);
        assert!(!b.undo());
    }

    #[test]
    fn typing_undoes_as_one_step() {
        let mut b = buf("");
        b.insert_char('a');
        b.insert_char('b');
        b.left();
        b.insert_char('c');
        b.undo();
        assert_eq!(b.lines(), &["ab"]);
        b.undo();
        assert_eq!(b.lines(), &[""]);
    }

    #[test]
    fn modified_ignores_trailing_blank_lines() {
        let mut b = buf("a");
        b.end();
        b.newline(0);
        assert!(!b.is_modified());
        b.insert_char('x');
        assert!(b.is_modified());
    }

    #[test]
    fn backspace_in_indent_removes_the_whole_indent() {
        let mut b = buf("a");
        b.end();
        b.newline(7);
        b.backspace();
        assert_eq!(b.lines(), &["a", ""]);
        assert_eq!(b.col, 0);
        b.insert_str("  x");
        b.backspace();
        assert_eq!(b.current_line(), "  ");
    }

    #[test]
    fn clear_indent_line_only_clears_whitespace() {
        let mut b = buf("a");
        b.end();
        assert!(!b.clear_indent_line());
        b.newline(4);
        assert!(b.clear_indent_line());
        assert_eq!(b.lines(), &["a", ""]);
    }

    #[test]
    fn delete_last_line_keeps_one_empty_line() {
        let mut b = buf("a");
        b.delete_line();
        assert_eq!(b.lines(), &[""]);
    }

    #[test]
    fn replace_before_cursor_completes_a_word() {
        let mut b = buf("PGH");
        b.end();
        b.replace_before_cursor(0, "PGHOST = ");
        assert_eq!(b.lines(), &["PGHOST = "]);
        assert_eq!(b.col, 9);
    }

    #[test]
    fn scroll_follows_cursor() {
        let mut b = buf("1\n2\n3\n4\n5");
        b.goto(4);
        b.scroll_into_view(2);
        assert_eq!(b.scroll, 3);
        b.goto(0);
        b.scroll_into_view(2);
        assert_eq!(b.scroll, 0);
    }

    #[test]
    fn append_line_reuses_trailing_blank() {
        let mut b = buf("a\n");
        b.append_line("X ");
        assert_eq!(b.lines(), &["a", "X "]);
        b.append_line("Y");
        assert_eq!(b.lines(), &["a", "X ", "Y"]);
    }
}
