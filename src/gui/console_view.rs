//! Read-only, selectable console log widget that never steals cursor focus from the `>` prompt.

use super::state::LogLine;
use super::style;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::text::{self, Hit, Paragraph as _, Text};
use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::keyboard::{self, key};
use iced::mouse;
use iced::{Color, Element, Event, Font, Length, Padding, Point, Rectangle, Size};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct LogPos {
    line: usize,
    byte: usize,
}

struct CachedLogLine<P: text::Paragraph> {
    kind: style::LogKind,
    text: String,
    para: P,
    y: f32,
    height: f32,
}

struct ConsoleViewState<P: text::Paragraph> {
    lines: Vec<CachedLogLine<P>>,
    last_rev: u64,
    last_width: f32,
    last_size: f32,
    last_line_h: f32,
    last_text_color: Color,
    last_muted_color: Color,
    selection: Option<(LogPos, LogPos)>,
    dragging: bool,
    content_h: f32,
}

impl<P: text::Paragraph> Default for ConsoleViewState<P> {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            last_rev: u64::MAX,
            last_width: -1.0,
            last_size: 0.0,
            last_line_h: 0.0,
            last_text_color: Color::TRANSPARENT,
            last_muted_color: Color::TRANSPARENT,
            selection: None,
            dragging: false,
            content_h: 0.0,
        }
    }
}

pub struct ConsoleView<'a, Message> {
    logs: &'a [LogLine],
    rev: u64,
    font: Font,
    text_size: f32,
    line_height: f32,
    padding: Padding,
    palette: style::Palette,
    on_focus_input: Message,
    on_copy: fn(String) -> Message,
}

impl<'a, Message> ConsoleView<'a, Message> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        logs: &'a [LogLine],
        rev: u64,
        font: Font,
        text_size: f32,
        line_height: f32,
        padding: Padding,
        palette: style::Palette,
        on_focus_input: Message,
        on_copy: fn(String) -> Message,
    ) -> Self {
        Self {
            logs,
            rev,
            font,
            text_size,
            line_height,
            padding,
            palette,
            on_focus_input,
            on_copy,
        }
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer> for ConsoleView<'_, Message>
where
    Message: Clone,
    Renderer: text::Renderer<Font = Font>,
{
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<ConsoleViewState<Renderer::Paragraph>>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(ConsoleViewState::<Renderer::Paragraph>::default())
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: Length::Fill,
            height: Length::Shrink,
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree
            .state
            .downcast_mut::<ConsoleViewState<Renderer::Paragraph>>();
        let max_w = limits.max().width;
        let inner_w = (max_w - self.padding.x()).max(1.0);
        let width_changed = (state.last_width - inner_w).abs() > 0.5;
        let metrics_changed = (state.last_size - self.text_size).abs() > 0.01
            || (state.last_line_h - self.line_height).abs() > 0.01;
        let colors_changed = state.last_text_color != self.palette.text
            || state.last_muted_color != self.palette.muted;

        if state.last_rev != self.rev || width_changed || metrics_changed || colors_changed {
            // Clear selection when log buffer contents change so indices stay valid.
            if state.last_rev != self.rev {
                state.selection = None;
                state.dragging = false;
            }
            state.lines.clear();
            let mut y = 0.0;
            for entry in self.logs {
                let base_color = style::log_color(self.palette, entry.kind);
                for raw_line in entry.text.split('\n') {
                    let (clean, spans) = parse_ansi_spans(
                        raw_line,
                        self.font,
                        base_color,
                        self.palette,
                    );
                    let para = if spans.is_empty() {
                        Renderer::Paragraph::with_text(Text {
                            content: &clean,
                            bounds: Size::new(inner_w, f32::INFINITY),
                            size: iced::Pixels(self.text_size),
                            line_height: text::LineHeight::Absolute(iced::Pixels(self.line_height)),
                            font: self.font,
                            align_x: text::Alignment::Left,
                            align_y: iced::alignment::Vertical::Top,
                            shaping: text::Shaping::Advanced,
                            wrapping: text::Wrapping::WordOrGlyph,
                        })
                    } else {
                        Renderer::Paragraph::with_spans(Text {
                            content: spans.as_slice(),
                            bounds: Size::new(inner_w, f32::INFINITY),
                            size: iced::Pixels(self.text_size),
                            line_height: text::LineHeight::Absolute(iced::Pixels(self.line_height)),
                            font: self.font,
                            align_x: text::Alignment::Left,
                            align_y: iced::alignment::Vertical::Top,
                            shaping: text::Shaping::Advanced,
                            wrapping: text::Wrapping::WordOrGlyph,
                        })
                    };
                    let h = para.min_height().max(self.line_height);
                    state.lines.push(CachedLogLine {
                        kind: entry.kind,
                        text: clean,
                        para,
                        y,
                        height: h,
                    });
                    y += h;
                }
            }
            state.content_h = y;
            state.last_rev = self.rev;
            state.last_width = inner_w;
            state.last_size = self.text_size;
            state.last_line_h = self.line_height;
            state.last_text_color = self.palette.text;
            state.last_muted_color = self.palette.muted;
        }

        let total_h = state.content_h + self.padding.y();
        layout::Node::new(Size::new(max_w, total_h))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree
            .state
            .downcast_ref::<ConsoleViewState<Renderer::Paragraph>>();
        let bounds = layout.bounds();
        let origin_x = bounds.x + self.padding.left;
        let origin_y = bounds.y + self.padding.top;
        let sel = state.selection.map(ordered_pair);

        for (idx, line) in state.lines.iter().enumerate() {
            let line_top = origin_y + line.y;
            let line_bot = line_top + line.height;
            if line_bot < viewport.y || line_top > viewport.y + viewport.height {
                continue;
            }

            if let Some((a, b)) = sel
                && idx >= a.line
                && idx <= b.line
            {
                let start_b = if idx == a.line { a.byte } else { 0 };
                let end_b = if idx == b.line {
                    b.byte
                } else {
                    line.text.len()
                };
                if start_b < end_b {
                    draw_line_selection(
                        renderer,
                        line,
                        start_b,
                        end_b,
                        origin_x,
                        line_top,
                        self.line_height,
                        style::SELECTION_COLOR,
                    );
                }
            }

            renderer.fill_paragraph(
                &line.para,
                Point::new(origin_x, line_top),
                style::log_color(self.palette, line.kind),
                *viewport,
            );
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree
            .state
            .downcast_mut::<ConsoleViewState<Renderer::Paragraph>>();
        let bounds = layout.bounds();
        let origin_x = bounds.x + self.padding.left;
        let origin_y = bounds.y + self.padding.top;

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(pos) = cursor.position_in(bounds) else {
                    return;
                };
                let pt = Point::new(
                    (pos.x - self.padding.left).max(0.0),
                    (pos.y - self.padding.top).max(0.0),
                );
                let hit = hit_log_pos(&state.lines, pt);
                state.selection = Some((hit, hit));
                state.dragging = true;
                // Keep `>` focused and blinking even while selecting/clicking output text.
                shell.publish(self.on_focus_input.clone());
                shell.capture_event();
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if !state.dragging {
                    return;
                }
                let abs = match cursor {
                    mouse::Cursor::Available(p) | mouse::Cursor::Levitating(p) => p,
                    mouse::Cursor::Unavailable => return,
                };
                let pt = Point::new((abs.x - origin_x).max(0.0), (abs.y - origin_y).max(0.0));
                let hit = hit_log_pos(&state.lines, pt);
                if let Some((anchor, _)) = state.selection {
                    state.selection = Some((anchor, hit));
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if !state.dragging {
                    return;
                }
                state.dragging = false;
                if let Some((a, b)) = state.selection
                    && a == b
                {
                    state.selection = None;
                }
                shell.request_redraw();
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Character(c),
                modifiers,
                ..
            }) => {
                if modifiers.command()
                    && c.eq_ignore_ascii_case("c")
                    && let Some((a, b)) = state.selection.map(ordered_pair)
                    && a != b
                {
                    let copied = extract_selected_text(&state.lines, a, b);
                    if !copied.is_empty() {
                        shell.publish((self.on_copy)(copied));
                        shell.capture_event();
                    }
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(key::Named::Escape),
                ..
            }) => {
                if state.selection.take().is_some() {
                    shell.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::default()
        }
    }
}

impl<'a, Message, Theme, Renderer> From<ConsoleView<'a, Message>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: Clone + 'a,
    Renderer: text::Renderer<Font = Font> + 'a,
{
    fn from(widget: ConsoleView<'a, Message>) -> Self {
        Element::new(widget)
    }
}

fn ordered_pair((a, b): (LogPos, LogPos)) -> (LogPos, LogPos) {
    if a <= b { (a, b) } else { (b, a) }
}

fn hit_log_pos<P: text::Paragraph>(lines: &[CachedLogLine<P>], pt: Point) -> LogPos {
    if lines.is_empty() {
        return LogPos { line: 0, byte: 0 };
    }
    let idx = lines
        .iter()
        .position(|l| pt.y < l.y + l.height)
        .unwrap_or(lines.len() - 1);
    let line = &lines[idx];
    let local_y = (pt.y - line.y).clamp(0.0, (line.height - 0.1).max(0.0));
    let byte = match line.para.hit_test(Point::new(pt.x.max(0.0), local_y)) {
        Some(Hit::CharOffset(offset)) => clamp_char_boundary(&line.text, offset),
        None => line.text.len(),
    };
    LogPos { line: idx, byte }
}

/// Parses ANSI SGR codes (`0`, `1`, `4`, `31`, `32`, `33`, `90`) into clean text + styled iced spans.
fn parse_ansi_spans(
    raw: &str,
    base_font: Font,
    base_color: Color,
    palette: style::Palette,
) -> (String, Vec<text::Span<'static, (), Font>>) {
    if !raw.contains('\x1b') {
        return (raw.to_string(), Vec::new());
    }
    let mut clean = String::with_capacity(raw.len());
    let mut spans = Vec::new();
    let mut seg = String::new();
    let mut bold = false;
    let mut underline = false;
    let mut fg_override: Option<Color> = None;
    let flush = |seg: &mut String,
                 spans: &mut Vec<text::Span<'static, (), Font>>,
                 bold: bool,
                 underline: bool,
                 fg_override: Option<Color>| {
        if seg.is_empty() {
            return;
        }
        let color = fg_override.unwrap_or(if bold { palette.text } else { base_color });
        // Stay on `base_font` for bold ANSI spans: `cosmic-text` falls back to a proportional bold font for `Font::MONOSPACE`, breaking column alignment.
        let mut span = text::Span::new(std::mem::take(seg))
            .color(color)
            .font(base_font);
        if underline {
            span = span.underline(true);
        }
        spans.push(span);
    };

    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.as_str().starts_with('[') {
            chars.next();
            let mut code = String::new();
            for c in chars.by_ref() {
                if c == 'm' {
                    break;
                }
                code.push(c);
            }
            flush(&mut seg, &mut spans, bold, underline, fg_override);
            for part in code.split(';') {
                match part {
                    "" | "0" => {
                        bold = false;
                        underline = false;
                        fg_override = None;
                    }
                    "1" => bold = true,
                    "4" => underline = true,
                    "31" => fg_override = Some(palette.red_text),
                    "32" => fg_override = Some(palette.green_text),
                    "33" => fg_override = Some(palette.yellow_text),
                    "90" => fg_override = Some(palette.dim),
                    _ => {}
                }
            }
            continue;
        }
        clean.push(ch);
        seg.push(ch);
    }
    flush(&mut seg, &mut spans, bold, underline, fg_override);
    (clean, spans)
}

fn clamp_char_boundary(s: &str, mut byte: usize) -> usize {
    byte = byte.min(s.len());
    while byte > 0 && !s.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

fn extract_selected_text<P: text::Paragraph>(
    lines: &[CachedLogLine<P>],
    a: LogPos,
    b: LogPos,
) -> String {
    let mut out = Vec::new();
    for (idx, line) in lines.iter().enumerate().take(b.line + 1).skip(a.line) {
        let s = if idx == a.line {
            clamp_char_boundary(&line.text, a.byte)
        } else {
            0
        };
        let e = if idx == b.line {
            clamp_char_boundary(&line.text, b.byte)
        } else {
            line.text.len()
        };
        if s <= e {
            out.push(&line.text[s..e]);
        }
    }
    out.join("\n")
}

#[allow(clippy::too_many_arguments)]
fn draw_line_selection<Renderer: text::Renderer<Font = Font>>(
    renderer: &mut Renderer,
    line: &CachedLogLine<Renderer::Paragraph>,
    start_b: usize,
    end_b: usize,
    origin_x: f32,
    line_top: f32,
    line_h: f32,
    color: Color,
) {
    let rows = ((line.height / line_h).round() as usize).max(1);
    let max_x = line.para.min_width().max(1.0);
    for r in 0..rows {
        let mid_y = r as f32 * line_h + line_h * 0.5;
        let row_start = match line.para.hit_test(Point::new(0.0, mid_y)) {
            Some(Hit::CharOffset(off)) => clamp_char_boundary(&line.text, off),
            None => 0,
        };
        let row_end = if r + 1 == rows {
            line.text.len()
        } else {
            match line.para.hit_test(Point::new(max_x + 4096.0, mid_y)) {
                Some(Hit::CharOffset(off)) => clamp_char_boundary(&line.text, off),
                None => line.text.len(),
            }
        };
        let a = start_b.max(row_start);
        let b = end_b.min(row_end);
        if a >= b {
            continue;
        }
        let row_text = &line.text[row_start..row_end];
        let local_a = a - row_start;
        let local_b = b - row_start;
        let char_a = row_text[..local_a].chars().count();
        let char_b = row_text[..local_b].chars().count();
        let x0 = if char_a == 0 {
            0.0
        } else {
            line.para
                .grapheme_position(r, char_a)
                .map(|p| p.x)
                .unwrap_or(0.0)
        };
        let x1 = line
            .para
            .grapheme_position(r, char_b)
            .map(|p| p.x)
            .unwrap_or(max_x);
        if x1 > x0 {
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle {
                        x: origin_x + x0,
                        y: line_top + r as f32 * line_h,
                        width: x1 - x0,
                        height: line_h,
                    },
                    border: iced::Border {
                        radius: iced::border::Radius::from(0.0),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                iced::Background::Color(color),
            );
        }
    }
}
