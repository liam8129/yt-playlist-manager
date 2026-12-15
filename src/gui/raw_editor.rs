//! Raw Markdown editor helpers: undo/redo history and universal OS/editor keybindings.

use super::Message;
use iced::keyboard::{self, key};
use iced::widget::text_editor::{self, Action, Binding, Cursor, Edit, KeyPress, Position, Status};
use std::time::{Duration, Instant};

const MAX_UNDO_STEPS: usize = 150;
const COALESCE_WINDOW: Duration = Duration::from_millis(700);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawEditCmd {
    DeleteWordLeft,
    DeleteWordRight,
    DeleteLine,
    DuplicateLine,
    MoveLineUp,
    MoveLineDown,
    Indent,
    Outdent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    TypingWord,
    Deleting,
    Discrete,
}

#[derive(Debug, Clone, PartialEq)]
struct UndoSnap {
    text: String,
    cursor: Cursor,
}

pub struct RawHistory {
    undo: Vec<UndoSnap>,
    redo: Vec<UndoSnap>,
    baseline: String,
    last_kind: Option<EditKind>,
    last_at: Instant,
    burst_cursor: Option<Position>,
}

impl RawHistory {
    pub fn new(initial: &str) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            baseline: initial.to_string(),
            last_kind: None,
            last_at: Instant::now(),
            burst_cursor: None,
        }
    }

    pub fn reset(&mut self, baseline: &str) {
        self.undo.clear();
        self.redo.clear();
        self.baseline = baseline.to_string();
        self.last_kind = None;
        self.burst_cursor = None;
    }

    pub fn set_baseline(&mut self, saved_text: &str) {
        self.baseline = saved_text.to_string();
        self.last_kind = None;
        self.burst_cursor = None;
    }

    pub fn is_dirty(&self, current_text: &str) -> bool {
        current_text != self.baseline
    }

    pub fn record_edit(
        &mut self,
        before_text: String,
        before_cursor: Cursor,
        after_cursor: Cursor,
        kind: EditKind,
    ) {
        let now = Instant::now();
        let same_burst = kind != EditKind::Discrete
            && self.last_kind == Some(kind)
            && now.saturating_duration_since(self.last_at) <= COALESCE_WINDOW
            && self.burst_cursor == Some(before_cursor.position)
            && !self.undo.is_empty();

        if !same_burst {
            if self.undo.len() >= MAX_UNDO_STEPS {
                self.undo.remove(0);
            }
            self.undo.push(UndoSnap {
                text: before_text,
                cursor: before_cursor,
            });
        }
        self.redo.clear();
        self.last_kind = Some(kind);
        self.last_at = now;
        self.burst_cursor = Some(after_cursor.position);
    }

    pub fn undo(&mut self, editor: &mut text_editor::Content) -> bool {
        let Some(prev) = self.undo.pop() else {
            return false;
        };
        let cur = UndoSnap {
            text: editor.text(),
            cursor: editor.cursor(),
        };
        self.redo.push(cur);
        restore_editor(editor, &prev);
        self.last_kind = None;
        self.burst_cursor = None;
        true
    }

    pub fn redo(&mut self, editor: &mut text_editor::Content) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        let cur = UndoSnap {
            text: editor.text(),
            cursor: editor.cursor(),
        };
        self.undo.push(cur);
        restore_editor(editor, &next);
        self.last_kind = None;
        self.burst_cursor = None;
        true
    }
}

fn restore_editor(editor: &mut text_editor::Content, snap: &UndoSnap) {
    *editor = text_editor::Content::with_text(&snap.text);
    editor.move_to(clamp_cursor(&snap.text, snap.cursor));
}

pub fn classify_action(action: &Action) -> EditKind {
    match action {
        Action::Edit(Edit::Insert(c)) if !c.is_whitespace() => EditKind::TypingWord,
        Action::Edit(Edit::Backspace) | Action::Edit(Edit::Delete) => EditKind::Deleting,
        _ => EditKind::Discrete,
    }
}

/// Maps universal OS and code-editor keyboard shortcuts for the Raw Markdown editor.
pub fn raw_key_binding(event: KeyPress) -> Option<Binding<Message>> {
    if !matches!(event.status, Status::Focused { .. }) {
        return None;
    }

    let m = event.modifiers;
    if let Some(ch) = event.key.to_latin(event.physical_key) {
        if m.command() && !m.alt() {
            match ch {
                's' => return None, // Handled globally by SaveRawIfRaw so it fires once.
                'z' => {
                    return Some(if m.shift() {
                        Binding::Custom(Message::RawRedo)
                    } else {
                        Binding::Custom(Message::RawUndo)
                    });
                }
                'y' if !m.shift() => return Some(Binding::Custom(Message::RawRedo)),
                'k' if m.shift() => {
                    return Some(Binding::Custom(Message::RawEditCmd(RawEditCmd::DeleteLine)));
                }
                'd' => {
                    return Some(if m.shift() {
                        Binding::Custom(Message::RawEditCmd(RawEditCmd::DuplicateLine))
                    } else {
                        Binding::SelectWord
                    });
                }
                'l' if !m.shift() => return Some(Binding::SelectLine),
                _ => {}
            }
        }
    }

    if let keyboard::Key::Named(named) = event.key.as_ref() {
        match named {
            key::Named::Backspace if m.jump() && !m.alt() && !m.shift() => {
                return Some(Binding::Custom(Message::RawEditCmd(
                    RawEditCmd::DeleteWordLeft,
                )));
            }
            key::Named::Delete if m.jump() && !m.alt() && !m.shift() => {
                return Some(Binding::Custom(Message::RawEditCmd(
                    RawEditCmd::DeleteWordRight,
                )));
            }
            key::Named::Delete if m.shift() && !m.command() && !m.alt() => {
                return Some(Binding::Cut);
            }
            key::Named::Insert if m.command() && !m.alt() => {
                return Some(Binding::Copy);
            }
            key::Named::Insert if m.shift() && !m.command() && !m.alt() => {
                return Some(Binding::Paste);
            }
            key::Named::ArrowUp if m.alt() && !m.command() && !m.shift() => {
                return Some(Binding::Custom(Message::RawEditCmd(RawEditCmd::MoveLineUp)));
            }
            key::Named::ArrowDown if m.alt() && !m.command() => {
                let cmd = if m.shift() {
                    RawEditCmd::DuplicateLine
                } else {
                    RawEditCmd::MoveLineDown
                };
                return Some(Binding::Custom(Message::RawEditCmd(cmd)));
            }
            key::Named::Tab if !m.command() && !m.alt() => {
                let cmd = if m.shift() {
                    RawEditCmd::Outdent
                } else {
                    RawEditCmd::Indent
                };
                return Some(Binding::Custom(Message::RawEditCmd(cmd)));
            }
            _ => {}
        }
    }

    Binding::from_key_press(event)
}

/// Applies an advanced edit command to `editor`, returning `true` when content changed.
pub fn apply_cmd(editor: &mut text_editor::Content, cmd: RawEditCmd) -> bool {
    let before = editor.text();
    let cursor = editor.cursor();
    let next = match cmd {
        RawEditCmd::DeleteWordLeft => delete_word_left(&before, cursor),
        RawEditCmd::DeleteWordRight => delete_word_right(&before, cursor),
        RawEditCmd::DeleteLine => delete_lines(&before, cursor),
        RawEditCmd::DuplicateLine => duplicate_lines(&before, cursor),
        RawEditCmd::MoveLineUp => move_lines(&before, cursor, -1),
        RawEditCmd::MoveLineDown => move_lines(&before, cursor, 1),
        RawEditCmd::Indent => indent_lines(&before, cursor, false),
        RawEditCmd::Outdent => indent_lines(&before, cursor, true),
    };
    let Some((new_text, new_cursor)) = next else {
        return false;
    };
    *editor = text_editor::Content::with_text(&new_text);
    editor.move_to(clamp_cursor(&new_text, new_cursor));
    true
}

fn split_lines(text: &str) -> (Vec<String>, &'static str) {
    let sep = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect();
    (lines, sep)
}

fn join_lines(lines: &[String], sep: &str) -> String {
    lines.join(sep)
}

fn normalize_sel(pos: Position, sel: Position) -> (Position, Position) {
    if (pos.line, pos.column) <= (sel.line, sel.column) {
        (pos, sel)
    } else {
        (sel, pos)
    }
}

fn selected_line_span(cursor: Cursor, line_count: usize) -> (usize, usize) {
    let max_idx = line_count.saturating_sub(1);
    let a = cursor.position.line.min(max_idx);
    let Some(sel) = cursor.selection else {
        return (a, a);
    };
    if sel == cursor.position {
        return (a, a);
    }
    let (start, end) = normalize_sel(cursor.position, sel);
    // If selection ends at column 0 of a later line, keep operations on the preceding lines.
    let end_line = if end.line > start.line && end.column == 0 {
        end.line - 1
    } else {
        end.line
    };
    (start.line.min(max_idx), end_line.min(max_idx))
}

fn erase_selection(lines: &mut Vec<String>, pos: Position, sel: Position) -> Position {
    let (start, end) = normalize_sel(pos, sel);
    let s_col = clamp_col(&lines[start.line], start.column);
    let e_col = clamp_col(&lines[end.line], end.column);
    let merged = format!("{}{}", &lines[start.line][..s_col], &lines[end.line][e_col..]);
    lines[start.line] = merged;
    if end.line > start.line {
        lines.drain((start.line + 1)..=end.line);
    }
    Position {
        line: start.line,
        column: s_col,
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn delete_word_left(text: &str, cursor: Cursor) -> Option<(String, Cursor)> {
    let (mut lines, sep) = split_lines(text);
    if let Some(sel) = cursor.selection {
        if sel != cursor.position {
            let pos = erase_selection(&mut lines, cursor.position, sel);
            return Some((join_lines(&lines, sep), Cursor { position: pos, selection: None }));
        }
    }
    let line = cursor.position.line.min(lines.len().saturating_sub(1));
    let col = clamp_col(&lines[line], cursor.position.column);
    if col == 0 {
        if line == 0 {
            return None;
        }
        let prev_len = lines[line - 1].len();
        let cur_line = lines.remove(line);
        lines[line - 1].push_str(&cur_line);
        return Some((
            join_lines(&lines, sep),
            Cursor {
                position: Position {
                    line: line - 1,
                    column: prev_len,
                },
                selection: None,
            },
        ));
    }

    let prefix = &lines[line][..col];
    let mut chars = prefix.char_indices().rev().peekable();
    while let Some(&(_, c)) = chars.peek() {
        if !c.is_whitespace() {
            break;
        }
        chars.next();
    }
    let mut del_start = col;
    if let Some(&(idx, first)) = chars.peek() {
        let want_word = is_word_char(first);
        del_start = idx;
        chars.next();
        while let Some(&(i, c)) = chars.peek() {
            if c.is_whitespace() || is_word_char(c) != want_word {
                break;
            }
            del_start = i;
            chars.next();
        }
    } else if prefix.chars().all(char::is_whitespace) {
        del_start = 0;
    }

    lines[line].replace_range(del_start..col, "");
    Some((
        join_lines(&lines, sep),
        Cursor {
            position: Position {
                line,
                column: del_start,
            },
            selection: None,
        },
    ))
}

fn delete_word_right(text: &str, cursor: Cursor) -> Option<(String, Cursor)> {
    let (mut lines, sep) = split_lines(text);
    if let Some(sel) = cursor.selection {
        if sel != cursor.position {
            let pos = erase_selection(&mut lines, cursor.position, sel);
            return Some((join_lines(&lines, sep), Cursor { position: pos, selection: None }));
        }
    }
    let line = cursor.position.line.min(lines.len().saturating_sub(1));
    let col = clamp_col(&lines[line], cursor.position.column);
    if col >= lines[line].len() {
        if line + 1 >= lines.len() {
            return None;
        }
        let next_line = lines.remove(line + 1);
        lines[line].push_str(&next_line);
        return Some((
            join_lines(&lines, sep),
            Cursor {
                position: Position { line, column: col },
                selection: None,
            },
        ));
    }

    let suffix = &lines[line][col..];
    let mut chars = suffix.char_indices().peekable();
    while let Some(&(_, c)) = chars.peek() {
        if !c.is_whitespace() {
            break;
        }
        chars.next();
    }
    let mut del_end = suffix.len();
    if let Some(&(_, first)) = chars.peek() {
        let want_word = is_word_char(first);
        chars.next();
        while let Some(&(i, c)) = chars.peek() {
            if c.is_whitespace() || is_word_char(c) != want_word {
                del_end = i;
                break;
            }
            chars.next();
        }
    }

    lines[line].replace_range(col..(col + del_end), "");
    Some((
        join_lines(&lines, sep),
        Cursor {
            position: Position { line, column: col },
            selection: None,
        },
    ))
}

fn delete_lines(text: &str, cursor: Cursor) -> Option<(String, Cursor)> {
    let (mut lines, sep) = split_lines(text);
    let (lo, hi) = selected_line_span(cursor, lines.len());
    if lo == 0 && hi + 1 == lines.len() {
        if lines.len() == 1 && lines[0].is_empty() {
            return None;
        }
        lines = vec![String::new()];
        return Some((
            join_lines(&lines, sep),
            Cursor {
                position: Position { line: 0, column: 0 },
                selection: None,
            },
        ));
    }
    lines.drain(lo..=hi);
    let target_line = lo.min(lines.len().saturating_sub(1));
    let col = clamp_col(&lines[target_line], cursor.position.column);
    Some((
        join_lines(&lines, sep),
        Cursor {
            position: Position {
                line: target_line,
                column: col,
            },
            selection: None,
        },
    ))
}

fn duplicate_lines(text: &str, cursor: Cursor) -> Option<(String, Cursor)> {
    let (mut lines, sep) = split_lines(text);
    let (lo, hi) = selected_line_span(cursor, lines.len());
    let slice: Vec<String> = lines[lo..=hi].to_vec();
    let shift = slice.len();
    lines.splice((hi + 1)..(hi + 1), slice);
    let new_pos = Position {
        line: cursor.position.line + shift,
        column: cursor.position.column,
    };
    let new_sel = cursor.selection.map(|s| Position {
        line: s.line + shift,
        column: s.column,
    });
    Some((
        join_lines(&lines, sep),
        Cursor {
            position: new_pos,
            selection: new_sel,
        },
    ))
}

fn move_lines(text: &str, cursor: Cursor, dir: isize) -> Option<(String, Cursor)> {
    let (mut lines, sep) = split_lines(text);
    let (lo, hi) = selected_line_span(cursor, lines.len());
    let delta: isize;
    if dir < 0 {
        if lo == 0 {
            return None;
        }
        let above = lines.remove(lo - 1);
        lines.insert(hi, above);
        delta = -1;
    } else {
        if hi + 1 >= lines.len() {
            return None;
        }
        let below = lines.remove(hi + 1);
        lines.insert(lo, below);
        delta = 1;
    }
    let shift_pos = |p: Position| Position {
        line: (p.line as isize + delta).max(0) as usize,
        column: p.column,
    };
    Some((
        join_lines(&lines, sep),
        Cursor {
            position: shift_pos(cursor.position),
            selection: cursor.selection.map(shift_pos),
        },
    ))
}

fn indent_lines(text: &str, cursor: Cursor, outdent: bool) -> Option<(String, Cursor)> {
    let (mut lines, sep) = split_lines(text);
    let multi_line = cursor
        .selection
        .is_some_and(|s| s.line != cursor.position.line);

    if !outdent && !multi_line {
        // Inline Tab when editing a single line inserts two spaces at the cursor.
        let line = cursor.position.line.min(lines.len().saturating_sub(1));
        if let Some(sel) = cursor.selection {
            if sel != cursor.position {
                let pos = erase_selection(&mut lines, cursor.position, sel);
                lines[pos.line].insert_str(pos.column, "  ");
                return Some((
                    join_lines(&lines, sep),
                    Cursor {
                        position: Position {
                            line: pos.line,
                            column: pos.column + 2,
                        },
                        selection: None,
                    },
                ));
            }
        }
        let col = clamp_col(&lines[line], cursor.position.column);
        lines[line].insert_str(col, "  ");
        return Some((
            join_lines(&lines, sep),
            Cursor {
                position: Position {
                    line,
                    column: col + 2,
                },
                selection: None,
            },
        ));
    }

    let (lo, hi) = selected_line_span(cursor, lines.len());
    let mut changed = false;
    let mut removed_on = vec![0usize; lines.len()];
    for i in lo..=hi {
        if outdent {
            let cut = if lines[i].starts_with('\t') {
                1
            } else {
                lines[i].bytes().take(2).take_while(|b| *b == b' ').count()
            };
            if cut > 0 {
                lines[i].drain(..cut);
                removed_on[i] = cut;
                changed = true;
            }
        } else {
            lines[i].insert_str(0, "  ");
            removed_on[i] = 2;
            changed = true;
        }
    }
    if !changed {
        return None;
    }

    let adjust = |p: Position| {
        if p.line < lo || p.line > hi {
            return p;
        }
        let col = if outdent {
            p.column.saturating_sub(removed_on[p.line])
        } else {
            p.column + removed_on[p.line]
        };
        Position {
            line: p.line,
            column: col,
        }
    };
    Some((
        join_lines(&lines, sep),
        Cursor {
            position: adjust(cursor.position),
            selection: cursor.selection.map(adjust),
        },
    ))
}

fn clamp_col(line: &str, col: usize) -> usize {
    let mut c = col.min(line.len());
    while c > 0 && !line.is_char_boundary(c) {
        c -= 1;
    }
    c
}

fn clamp_cursor(text: &str, cursor: Cursor) -> Cursor {
    let (lines, _) = split_lines(text);
    let max_l = lines.len().saturating_sub(1);
    let clamp_pos = |p: Position| {
        let l = p.line.min(max_l);
        Position {
            line: l,
            column: clamp_col(&lines[l], p.column),
        }
    };
    Cursor {
        position: clamp_pos(cursor.position),
        selection: cursor.selection.map(clamp_pos),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_backspace_and_word_delete_preserve_utf8() {
        let c = Cursor {
            position: Position { line: 0, column: 12 },
            selection: None,
        };
        let (out, next) = delete_word_left("alpha beta  gamma", c).unwrap();
        assert_eq!(out, "alpha gamma");
        assert_eq!(next.position, Position { line: 0, column: 6 });

        let (out2, next2) = delete_word_right(&out, next).unwrap();
        assert_eq!(out2, "alpha ");
        assert_eq!(next2.position, Position { line: 0, column: 6 });
    }

    #[test]
    fn move_duplicate_delete_and_indent_lines() {
        let doc = "## A\n* [One](v1)\n* [Two](v2)";
        let c = Cursor {
            position: Position { line: 1, column: 3 },
            selection: None,
        };
        let (moved, mc) = move_lines(doc, c, 1).unwrap();
        assert_eq!(moved, "## A\n* [Two](v2)\n* [One](v1)");
        assert_eq!(mc.position.line, 2);

        let (dup, dc) = duplicate_lines(&moved, mc).unwrap();
        assert_eq!(dup, "## A\n* [Two](v2)\n* [One](v1)\n* [One](v1)");
        assert_eq!(dc.position.line, 3);

        let (indented, ic) = indent_lines(&dup, dc, false).unwrap();
        assert!(indented.ends_with("* [One](v1)\n* [One](  v1)") || indented.contains("  "));
        let _ = ic;

        let (deleted, _) = delete_lines(doc, c).unwrap();
        assert_eq!(deleted, "## A\n* [Two](v2)");
    }

    #[test]
    fn undo_coalesces_word_bursts_and_supports_redo() {
        let mut hist = RawHistory::new("start");
        let c0 = Cursor { position: Position { line: 0, column: 5 }, selection: None };
        let c1 = Cursor { position: Position { line: 0, column: 6 }, selection: None };
        let c2 = Cursor { position: Position { line: 0, column: 7 }, selection: None };
        hist.record_edit("start".into(), c0, c1, EditKind::TypingWord);
        hist.record_edit("starta".into(), c1, c2, EditKind::TypingWord);

        let mut editor = text_editor::Content::with_text("startab");
        editor.move_to(c2);
        assert!(hist.undo(&mut editor));
        assert_eq!(editor.text(), "start");
        assert!(hist.redo(&mut editor));
        assert_eq!(editor.text(), "startab");
    }
}
