//! Cached background highlight overlay for Raw `.md` and Push diff search matches.

use super::highlight;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::text::{self, Paragraph as _, Text};
use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::mouse;
use iced::widget::text_editor;
use iced::{Background, Border, Color, Element, Event, Font, Length, Padding, Point, Rectangle, Size};

#[derive(Default)]
struct OverlayState {
    last_rev: u64,
    last_query: String,
    rects: Vec<Rectangle>,
}

pub struct SearchHighlightOverlay<'a, Message> {
    content: &'a text_editor::Content,
    query: &'a str,
    rev: u64,
    font: Font,
    text_size: f32,
    line_height: f32,
    padding: Padding,
    color: Color,
    dragging: bool,
    on_drag: Option<fn(text_editor::Action) -> Message>,
}

impl<'a, Message> SearchHighlightOverlay<'a, Message> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        content: &'a text_editor::Content,
        query: &'a str,
        rev: u64,
        font: Font,
        text_size: f32,
        line_height: f32,
        padding: Padding,
        color: Color,
        dragging: bool,
        on_drag: Option<fn(text_editor::Action) -> Message>,
    ) -> Self {
        Self {
            content,
            query,
            rev,
            font,
            text_size,
            line_height,
            padding,
            color,
            dragging,
            on_drag,
        }
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer> for SearchHighlightOverlay<'_, Message>
where
    Renderer: text::Renderer<Font = Font>,
{
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<OverlayState>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(OverlayState::default())
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: Length::Fill,
            height: Length::Fill,
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<OverlayState>();
        let q = self.query.trim().to_lowercase();
        if state.last_rev != self.rev || state.last_query != q {
            state.rects.clear();
            if !q.is_empty() {
                for (line_idx, line) in self.content.lines().enumerate() {
                    let ranges = highlight::find_line_match_ranges(&line.text, &q);
                    if ranges.is_empty() {
                        continue;
                    }
                    // Shape only matching lines so non-matching lines cost zero layout work.
                    let para = Renderer::Paragraph::with_text(Text {
                        content: line.text.as_ref(),
                        bounds: Size::new(f32::INFINITY, f32::INFINITY),
                        size: iced::Pixels(self.text_size),
                        line_height: text::LineHeight::Absolute(iced::Pixels(self.line_height)),
                        font: self.font,
                        align_x: text::Alignment::Left,
                        align_y: iced::alignment::Vertical::Top,
                        shaping: text::Shaping::Advanced,
                        wrapping: text::Wrapping::None,
                    });
                    let y = self.padding.top + line_idx as f32 * self.line_height;
                    for range in ranges {
                        let start_ch = line.text[..range.start].chars().count();
                        let end_ch = line.text[..range.end].chars().count();
                        let x0 = if start_ch == 0 {
                            0.0
                        } else {
                            para.grapheme_position(0, start_ch)
                                .map(|p| p.x)
                                .unwrap_or(0.0)
                        };
                        let x1 = para
                            .grapheme_position(0, end_ch)
                            .map(|p| p.x)
                            .unwrap_or_else(|| para.min_width());
                        if x1 > x0 {
                            state.rects.push(Rectangle {
                                x: self.padding.left + x0,
                                y,
                                width: x1 - x0,
                                height: self.line_height,
                            });
                        }
                    }
                }
            }
            state.last_rev = self.rev;
            state.last_query = q;
        }
        layout::Node::new(limits.max())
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
        let state = tree.state.downcast_ref::<OverlayState>();
        if state.rects.is_empty() {
            return;
        }
        let bounds = layout.bounds();
        for r in &state.rects {
            let rect = Rectangle {
                x: bounds.x + r.x,
                y: bounds.y + r.y,
                width: r.width,
                height: r.height,
            };
            if !rect.intersects(viewport) {
                continue;
            }
            renderer.fill_quad(
                Quad {
                    bounds: rect,
                    border: Border {
                        radius: iced::border::Radius::from(2.0),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Background::Color(self.color),
            );
        }
    }
    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let Some(on_drag) = self.on_drag else {
            return;
        };
        if !self.dragging {
            return;
        }
        if !matches!(event, Event::Mouse(mouse::Event::CursorMoved { .. })) {
            return;
        }
        let bounds = layout.bounds();
        // Inside bounds, `text_editor` handles dragging natively.
        if cursor.position_in(bounds).is_some() {
            return;
        }
        // `scrollable` wraps out-of-viewport pointers in `Levitating`, still translated into content space.
        let abs = match cursor {
            mouse::Cursor::Available(p) | mouse::Cursor::Levitating(p) => p,
            mouse::Cursor::Unavailable => return,
        };
        let inner_w = (bounds.width - self.padding.x()).max(0.0);
        let inner_h = (bounds.height - self.padding.y()).max(0.0);
        let clamped = Point::new(
            (abs.x - bounds.x - self.padding.left).clamp(0.0, inner_w),
            (abs.y - bounds.y - self.padding.top).clamp(0.0, inner_h),
        );
        shell.publish(on_drag(text_editor::Action::Drag(clamped)));
    }
}

impl<'a, Message, Theme, Renderer> From<SearchHighlightOverlay<'a, Message>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Renderer: text::Renderer<Font = Font> + 'a,
{
    fn from(widget: SearchHighlightOverlay<'a, Message>) -> Self {
        Element::new(widget)
    }
}
