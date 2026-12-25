//! Lightweight VS Code-style raw-Markdown syntax highlighter for the Raw `.md` editor.
//! Supports Dark/Light mode palettes plus live case-insensitive search match highlighting.

use iced::advanced::text::highlighter::{Format, Highlighter};
use iced::{Color, Font};
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdToken {
    Heading,
    Bullet,
    Text,
    Url,
    Pipe,
    Archived,
}

impl MdToken {
    pub fn to_format(&self, font: Font, light_mode: bool) -> Format<Font> {
        let color = if light_mode {
            match self {
                MdToken::Heading => Some(Color::from_rgb8(4, 81, 165)),
                MdToken::Bullet => Some(Color::from_rgb8(163, 21, 21)),
                MdToken::Text => Some(Color::from_rgb8(24, 26, 31)),
                MdToken::Url => Some(Color::from_rgb8(0, 106, 177)),
                MdToken::Pipe => Some(Color::from_rgb8(110, 118, 129)),
                MdToken::Archived => Some(Color::from_rgb8(154, 103, 0)),
            }
        } else {
            match self {
                MdToken::Heading => Some(Color::from_rgb8(86, 156, 214)),
                MdToken::Bullet => Some(Color::from_rgb8(206, 145, 120)),
                MdToken::Text => Some(Color::from_rgb8(212, 212, 212)),
                MdToken::Url => Some(Color::from_rgb8(118, 178, 232)),
                MdToken::Pipe => Some(Color::from_rgb8(130, 134, 142)),
                MdToken::Archived => Some(Color::from_rgb8(220, 220, 170)),
            }
        };
        Format {
            color,
            font: Some(font),
        }
    }
}

pub struct MarkdownHighlighter {
    current_line: usize,
    spans: Vec<(Range<usize>, MdToken)>,
}

impl Highlighter for MarkdownHighlighter {
    type Settings = String;
    type Highlight = MdToken;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, MdToken)>;

    fn new(_settings: &Self::Settings) -> Self {
        Self {
            current_line: 0,
            spans: Vec::new(),
        }
    }

    fn update(&mut self, _new_settings: &Self::Settings) {
        self.current_line = 0;
    }

    fn change_line(&mut self, line: usize) {
        self.current_line = line;
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        self.current_line += 1;
        self.spans.clear();

        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            if let Some(mid) = line.rfind("](") {
                if let Some(close_rel) = line[mid + 2..].find(')') {
                    let prefix_end = line[..mid].find('[').unwrap_or(mid);
                    self.spans.push((0..prefix_end, MdToken::Heading));
                    self.spans.push((prefix_end..mid + 2, MdToken::Text));
                    let url_start = mid + 2;
                    let url_end = url_start + close_rel;
                    self.spans.push((url_start..url_end, MdToken::Url));
                    self.spans.push((url_end..line.len(), MdToken::Text));
                    return self.spans.clone().into_iter();
                }
            }
            self.spans.push((0..line.len(), MdToken::Heading));
            return self.spans.clone().into_iter();
        }

        let mut pos = 0usize;
        if trimmed.starts_with("* ") || trimmed.starts_with("- ") {
            let lead = line.len() - trimmed.len();
            self.spans.push((0..lead + 2, MdToken::Bullet));
            pos = lead + 2;
        }

        if let Some(open_rel) = line[pos..].find('[') {
            let abs_open = pos + open_rel;
            if let Some(mid_rel) = line[abs_open..].rfind("](") {
                let abs_mid = abs_open + mid_rel;
                let url_start = abs_mid + 2;
                if let Some(close_rel) = line[url_start..].find(')') {
                    if pos < abs_open {
                        self.spans.push((pos..abs_open, MdToken::Text));
                    }
                    self.spans.push((abs_open..url_start, MdToken::Text));
                    let url_end = url_start + close_rel;
                    self.spans.push((url_start..url_end, MdToken::Url));
                    self.spans.push((url_end..url_end + 1, MdToken::Text));
                    pos = url_end + 1;
                }
            }
        }

        if let Some(pipe_rel) = line[pos..].find('|') {
            let abs_pipe = pos + pipe_rel;
            if pos < abs_pipe {
                self.spans.push((pos..abs_pipe, MdToken::Text));
            }
            self.spans.push((abs_pipe..abs_pipe + 1, MdToken::Pipe));
            pos = abs_pipe + 1;
        }

        if let Some(arch_rel) = line[pos..].find("`ARCHIVED`") {
            let abs_arch = pos + arch_rel;
            if pos < abs_arch {
                self.spans.push((pos..abs_arch, MdToken::Text));
            }
            self.spans.push((abs_arch..abs_arch + 10, MdToken::Archived));
            pos = abs_arch + 10;
        }
        if pos < line.len() {
            self.spans.push((pos..line.len(), MdToken::Text));
        }

        self.spans.clone().into_iter()
    }

    fn current_line(&self) -> usize {
        self.current_line
    }
}

/// Finds ASCII/Unicode case-insensitive byte ranges matching `query_lower` within `line`.
pub fn find_line_match_ranges(line: &str, query_lower: &str) -> Vec<Range<usize>> {
    if query_lower.is_empty() || line.is_empty() {
        return Vec::new();
    }
    // Lowercasing per character preserves exact original byte offsets when 1:1, with safe fallback for multi-char case folds.
    let mut matches = Vec::new();
    let lower = line.to_lowercase();
    let is_ascii_only = line.is_ascii() && query_lower.is_ascii();
    if is_ascii_only {
        let mut from = 0usize;
        while let Some(rel) = lower[from..].find(query_lower) {
            let start = from + rel;
            let end = (start + query_lower.len()).min(line.len());
            matches.push(start..end);
            from = end;
        }
        return matches;
    }

    // Unicode-safe byte scan on original `line` char boundaries
    let indices: Vec<(usize, &str)> = line.char_indices().map(|(i, c)| {
        let end = i + c.len_utf8();
        (i, &line[i..end])
    }).collect();
    let q_chars: Vec<char> = query_lower.chars().collect();
    let mut ci = 0usize;
    while ci + q_chars.len() <= indices.len() {
        let slice_start = indices[ci].0;
        let slice_end = if ci + q_chars.len() < indices.len() {
            indices[ci + q_chars.len()].0
        } else {
            line.len()
        };
        if line[slice_start..slice_end].to_lowercase() == query_lower {
            matches.push(slice_start..slice_end);
            ci += q_chars.len();
        } else {
            ci += 1;
        }
    }
    matches
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushDiffSettings {
    pub kinds: Vec<crate::push::DiffKind>,
    pub query: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushDiffToken {
    Hunk,
    Context,
    Delete,
    Add,
    Move,
}

impl PushDiffToken {
    pub fn to_format(&self, font: Font, light_mode: bool) -> Format<Font> {
        let color = if light_mode {
            match self {
                PushDiffToken::Hunk => Some(Color::from_rgb8(9, 105, 218)),
                PushDiffToken::Context => Some(Color::from_rgb(0.322, 0.345, 0.400)),
                PushDiffToken::Delete | PushDiffToken::Add | PushDiffToken::Move => {
                    Some(Color::from_rgb(0.094, 0.102, 0.122))
                }
            }
        } else {
            match self {
                PushDiffToken::Hunk => Some(Color::from_rgb8(121, 192, 255)),
                PushDiffToken::Context => Some(Color::from_rgb(0.580, 0.600, 0.640)),
                PushDiffToken::Delete | PushDiffToken::Add | PushDiffToken::Move => {
                    Some(Color::from_rgb(0.945, 0.953, 0.965))
                }
            }
        };
        Format {
            color,
            font: Some(font),
        }
    }
}

pub struct PushDiffHighlighter {
    kinds: Vec<crate::push::DiffKind>,
    current_line: usize,
    spans: Vec<(Range<usize>, PushDiffToken)>,
}

impl Highlighter for PushDiffHighlighter {
    type Settings = PushDiffSettings;
    type Highlight = PushDiffToken;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, PushDiffToken)>;

    fn new(settings: &Self::Settings) -> Self {
        Self {
            kinds: settings.kinds.clone(),
            current_line: 0,
            spans: Vec::new(),
        }
    }

    fn update(&mut self, new_settings: &Self::Settings) {
        self.kinds = new_settings.kinds.clone();
        self.current_line = 0;
    }

    fn change_line(&mut self, line: usize) {
        self.current_line = line;
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        self.spans.clear();
        let base_tok = match self
            .kinds
            .get(self.current_line)
            .copied()
            .unwrap_or(crate::push::DiffKind::Context)
        {
            crate::push::DiffKind::Hunk => PushDiffToken::Hunk,
            crate::push::DiffKind::Context => PushDiffToken::Context,
            crate::push::DiffKind::Delete => PushDiffToken::Delete,
            crate::push::DiffKind::Add => PushDiffToken::Add,
            crate::push::DiffKind::Move => PushDiffToken::Move,
        };
        self.current_line += 1;

        if line.is_empty() {
            return Vec::new().into_iter();
        }
        self.spans.push((0..line.len(), base_tok));
        self.spans.clone().into_iter()
    }

    fn current_line(&self) -> usize {
        self.current_line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_line_match_ranges_handles_ascii_and_unicode() {
        let line = "* [Sample Track](https://example.com/v1) | 測試";
        let ascii = find_line_match_ranges(line, "track");
        assert_eq!(ascii.len(), 1);
        assert_eq!(&line[ascii[0].clone()], "Track");

        let uni = find_line_match_ranges(line, "測試");
        assert_eq!(uni.len(), 1);
        assert_eq!(&line[uni[0].clone()], "測試");
    }
}
