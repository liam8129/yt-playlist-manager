//! Playlist workspace: sections pane, track list/grid, hover `+` Add Song modal, and Raw editor.

use super::highlight::{MarkdownHighlighter, PushDiffHighlighter, PushDiffSettings};
use super::persist::StatusFilter;
use super::style;
use super::views;
use super::views_home;
use super::{AppState, DragPane, Message, ScrollTarget, TrackLayout, ViewMode};
use crate::push::{DiffKind, DiffLine};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, button, column, container, image, mouse_area, opaque, row, rule, scrollable,
    space, stack, text, text_editor, text_input,
};
use iced::advanced::layout::{Limits, Node};
use iced::advanced::renderer as adv_renderer;
use iced::advanced::text::Text as AdvText;
use iced::advanced::widget::tree;
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::{Color, ContentFit, Element, Length, Padding, Pixels};

struct TrackEntry<'a> {
    num: Option<usize>,
    raw_num: usize,
    section_idx: Option<usize>,
    item_idx: usize,
    sec_name: &'a str,
    track: &'a crate::markdown::Track,
}

pub fn view_playlists_workspace(state: &AppState) -> Element<'_, Message> {
    let p = state.palette();
    let Some(pl) = state.playlists.get(state.active_pl) else {
        return views_home::view_add_playlist_page(state);
    };

    let sections_raw = view_sections_pane(state, p, pl);
    let mut sections_ma = mouse_area(sections_raw);
    if state.moving_track.is_some() {
        sections_ma = sections_ma.on_press(Message::CancelChangePosition);
    }
    let sections_pane: Element<'_, Message> = sections_ma.into();
    let sec_handle = views::resize_divider(DragPane::Sections, p, state.show_pane_borders);
    let main_pane = view_playlist_main(state, p, pl);

    row![sections_pane, sec_handle, main_pane]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn view_missing_file_banner<'a>(
    state: &'a AppState,
    p: style::Palette,
) -> Element<'a, Message> {
    let banner_btn = |icon: &'a iced::widget::svg::Handle, label: &'a str, msg: Message| {
        container(
            button(
                container(
                    row![
                        super::tint_svg(icon, 13.0, p.text),
                        text(label).size(11.5).color(p.text),
                    ]
                    .spacing(6)
                    .align_y(Vertical::Center),
                )
                .height(Length::Fill)
                .center_y(Length::Fill),
            )
            .height(22)
            .padding([0, 8])
            .on_press(msg)
            .style(move |_, s| {
                style::segment_button(p, false, matches!(s, button::Status::Hovered))
            }),
        )
        .height(28)
        .padding(2)
        .center_y(28)
        .style(move |_| style::search_box(p))
    };

    let body = column![
        text("Playlist file not found").size(12.5).color(p.red_text),
        text("Playlist file not found, may have been moved or deleted. Functions are unavailable until file is located or rebuilt.")
            .size(11.0)
            .color(p.muted),
        container(
            row![
                banner_btn(&state.icons.folder, "Locate", Message::PickPlaylistFile),
                text("Or").size(11.0).color(p.dim),
                banner_btn(&state.icons.wrench, "Rebuild", Message::OpenRebuildPlaylistModal),
            ]
            .spacing(6)
            .align_y(Vertical::Center),
        )
        .width(Length::Fill)
        .center_x(Length::Fill),
    ]
    .spacing(6)
    .width(Length::Fill);

    container(body)
        .width(Length::Fill)
        .padding(10)
        .style(move |_| style::missing_file_banner(p))
        .into()
}

fn view_sections_pane<'a>(
    state: &'a AppState,
    p: style::Palette,
    pl: &'a super::LoadedPlaylist,
) -> Element<'a, Message> {
    let total = pl.total_count();
    let (_, sections_w) = state.clamped_pane_widths();
    let inner_w = (sections_w - 24.0).max(150.0);

    let pl_settings_active = state.is_active_pl_settings_open();
    let settings_fg = if pl_settings_active { p.text } else { p.muted };
    let settings_btn = button(
        Row::new()
            .push(super::tint_svg(&state.icons.settings, 13.0, settings_fg))
            .push(text("Settings").size(11.5))
            .spacing(5)
            .align_y(Vertical::Center),
    )
    .padding([2, 2])
    .on_press(Message::TogglePlaylistSettings)
    .style(move |_, s| {
        let hov = matches!(s, button::Status::Hovered);
        if pl_settings_active {
            style::tray_nav_button(p, true, hov)
        } else {
            style::flat_link_button(p, hov)
        }
    });

    let updated_label = if pl.last_synced_at_epoch == 0 {
        "Not updated yet".to_string()
    } else {
        format!(
            "Updated {}",
            crate::cache::format_relative_age(pl.last_synced_at_epoch, crate::cache::now_epoch())
        )
    };
    let meta_row = Row::new()
        .push(settings_btn)
        .push(text("|").size(11.5).color(p.dim))
        .push(text(updated_label).size(11.5).color(p.muted))
        .spacing(6)
        .align_y(Vertical::Center);

    let owner_clean = pl.owner_name.trim();
    let owner_line: Option<Element<'_, Message>> = if !state.gui_cfg.show_playlist_owner {
        None
    } else if !pl.editors.is_empty() {
        let mut editors_row = Row::new().spacing(4).align_y(Vertical::Center);
        for ed in &pl.editors {
            if let Some(av) = &ed.avatar_handle {
                editors_row = editors_row.push(
                    image(av.clone())
                        .width(16)
                        .height(16)
                        .content_fit(ContentFit::Contain),
                );
            }
        }
        editors_row = editors_row.push(text("Editors:").size(11.5).color(p.muted));
        for (i, ed) in pl.editors.iter().enumerate() {
            let label = if i + 1 < pl.editors.len() {
                format!("{},", ed.name)
            } else {
                ed.name.clone()
            };
            let target_url = if !ed.url.trim().is_empty() {
                ed.url.trim().to_string()
            } else {
                channel_search_url(&ed.name)
            };
            editors_row = editors_row.push(
                button(text(label).size(11.5))
                    .padding([1, 0])
                    .on_press(Message::OpenUrl(target_url))
                    .style(move |_, s| {
                        style::flat_link_button(p, matches!(s, button::Status::Hovered))
                    }),
            );
        }
        Some(editors_row.into())
    } else if !owner_clean.is_empty() {
        let mut owner_row = Row::new().spacing(6).align_y(Vertical::Center);
        if let Some(av) = &pl.avatar_handle {
            owner_row = owner_row.push(
                image(av.clone())
                    .width(16)
                    .height(16)
                    .content_fit(ContentFit::Contain),
            );
        }
        let target_url = if !pl.owner_url.trim().is_empty() {
            pl.owner_url.trim().to_string()
        } else {
            channel_search_url(owner_clean)
        };
        owner_row = owner_row.push(text(format!("Editors: {owner_clean}")).size(11.5));

        Some(
            button(owner_row)
                .padding([1, 0])
                .on_press(Message::OpenUrl(target_url))
                .style(move |_, s| {
                    style::flat_link_button(p, matches!(s, button::Status::Hovered))
                })
                .into(),
        )
    } else {
        None
    };

    let title_w = (sections_w - 38.0).max(120.0);
    let est_units = pl
        .name
        .chars()
        .map(|c| {
            if matches!(c, 'i' | 'l' | 'I' | '!' | '.' | ',' | ':' | ';' | ' ' | '(' | ')') {
                0.38
            } else if c.is_ascii_uppercase() {
                0.72
            } else {
                0.60
            }
        })
        .sum::<f32>()
        .max(1.0);
    let title_size = (title_w / est_units).clamp(13.0, 24.0);

    // Fixed title slot height so smaller/larger scaled names never shift rows below it.
    let playlist_url = if !pl.url.trim().is_empty() {
        pl.url.trim()
    } else {
        pl.doc.url.trim()
    };
    let title_label = text(pl.title())
        .size(title_size)
        .font(style::bold_font())
        .wrapping(text::Wrapping::None);
    let title_el: Element<'_, Message> = if playlist_url.is_empty() {
        title_label.color(p.text).into()
    } else {
        let target_url = crate::sync::normalize_playlist_url(playlist_url);
        button(title_label)
            .padding(0)
            .on_press(Message::OpenUrl(target_url))
            .style(move |_, s| button::Style {
                background: None,
                border: iced::Border::default(),
                text_color: if matches!(s, button::Status::Hovered) {
                    p.muted
                } else {
                    p.text
                },
                ..Default::default()
            })
            .into()
    };
    let title_box = container(title_el)
        .width(Length::Fill)
        .height(32)
        .align_y(Vertical::Bottom)
        .clip(true);

    let mut title_inner = column![title_box, meta_row]
        .spacing(3)
        .width(Length::Fill);
    if let Some(owner_el) = owner_line {
        title_inner = title_inner.push(owner_el);
    }
    let title_col = container(title_inner)
    .width(Length::Fill)
    .padding(Padding {
        top: 4.0,
        right: 0.0,
        bottom: 2.0,
        left: 8.0,
    })
    .clip(true);

    let header_divider = rule::horizontal(1).style(move |_| style::divider_rule(p));

    let missing_file = pl.file_missing || !pl.md_path.is_file();
    let mut header_col = column![title_col, header_divider].spacing(10);
    if missing_file {
        header_col = header_col.push(view_missing_file_banner(state, p));
    }
    header_col = header_col.push(
        container(playlist_toolbar_controls(state, p)).width(Length::Fill),
    );

    let tools_toggle = button(
        row![
            super::tint_svg(&state.icons.wrench, 14.0, p.text),
            text("Tools").size(12.5).color(p.text),
            super::tint_svg(
                if state.tools_open {
                    &state.icons.chevron_up
                } else {
                    &state.icons.chevron_down
                },
                12.0,
                p.muted,
            ),
        ]
        .spacing(7)
        .align_y(Vertical::Center),
    )
    .width(Length::Fill)
    .padding([6, 8])
    .on_press(Message::ToggleTools)
    .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered)));
    header_col = header_col.push(tools_toggle);

    if state.tools_open {
        let sync_btn = || {
            centered_mgmt_btn(
                p,
                Some(&state.icons.sync),
                "Force Pull",
                (!missing_file && !state.busy && !state.updating_ytdlp).then_some(Message::RunSync),
            )
        };
        let ai_btn = || {
            centered_mgmt_btn(
                p,
                Some(&state.icons.ai),
                "AI-Organize",
                (!missing_file).then_some(Message::AiOrganizeNotice),
            )
        };
        let cleanup_btn = || {
            centered_mgmt_btn(
                p,
                Some(&state.icons.wrench),
                "Metadata Cleanup",
                (!missing_file).then_some(Message::Ignore),
            )
        };
        if inner_w >= 334.0 {
            header_col = header_col.push(row![sync_btn(), ai_btn(), cleanup_btn()].spacing(6));
        } else if inner_w >= 224.0 {
            header_col = header_col.push(
                column![row![sync_btn(), ai_btn()].spacing(6), cleanup_btn()].spacing(6),
            );
        } else {
            header_col = header_col.push(column![sync_btn(), ai_btn(), cleanup_btn()].spacing(6));
        }
    }

    let header_block = container(header_col).width(Length::Fill).padding(Padding {
        top: 0.0,
        right: 8.0,
        bottom: 0.0,
        left: 0.0,
    });

    let sections_toggle = container(
        button(
            row![
                super::tint_svg(&state.icons.sections, 14.0, p.text),
                text("Sections").size(12.5).color(p.text),
                text(pl.doc.sections.len().to_string())
                    .size(11)
                    .font(state.mono_font)
                    .color(p.dim),
                super::tint_svg(
                    if state.sections_open {
                        &state.icons.chevron_up
                    } else {
                        &state.icons.chevron_down
                    },
                    12.0,
                    p.muted,
                ),
            ]
            .spacing(7)
            .align_y(Vertical::Center),
        )
        .width(Length::Fill)
        .padding([6, 8])
        .on_press(Message::ToggleSections)
        .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 0.0,
        right: 8.0,
        bottom: 0.0,
        left: 0.0,
    });

    let mut pane_col = column![header_block, sections_toggle]
        .spacing(10)
        .height(Length::Fill);

    if state.sections_open {
        let mut dl_count = 0usize;
        let mut del_count = 0usize;
        let mut pend_count = 0usize;
        let mut arch_count = 0usize;
        for t in pl.doc.all_tracks() {
            match track_status_for(state, pl, t) {
                StatusFilter::Downloaded => dl_count += 1,
                StatusFilter::Deleted => del_count += 1,
                StatusFilter::Pending => pend_count += 1,
                StatusFilter::Archived => arch_count += 1,
            }
        }

        let dl_btn = status_filter_btn(
            state,
            p,
            StatusFilter::Downloaded,
            &state.icons.checkmark,
            "Downloaded",
            dl_count,
        );
        let del_btn = status_filter_btn(
            state,
            p,
            StatusFilter::Deleted,
            &state.icons.x,
            "Unavailable",
            del_count,
        );
        let pend_btn = status_filter_btn(
            state,
            p,
            StatusFilter::Pending,
            &state.icons.reload,
            "Pending",
            pend_count,
        );
        let arch_btn = status_filter_btn(
            state,
            p,
            StatusFilter::Archived,
            &state.icons.archive,
            "Archived",
            arch_count,
        );

        let status_grid = if inner_w >= 256.0 {
            column![
                row![dl_btn, del_btn].spacing(6),
                row![pend_btn, arch_btn].spacing(6),
            ]
        } else {
            column![dl_btn, del_btn, pend_btn, arch_btn]
        }
        .spacing(6)
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 6.0,
            left: 0.0,
        });

        let mut sec_list = Column::new().spacing(2).padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 12.0,
            left: 0.0,
        });
        sec_list = sec_list.push(status_grid);

        let all_active = state.active_section.is_none() && state.active_status.is_none();
        sec_list = sec_list.push(section_row_btn(state, p, "All", total, 0, all_active, None));

        for (idx, sec) in pl.doc.sections.iter().enumerate() {
            let indent = sec.level.saturating_sub(2) * 10;
            let active = state.active_status.is_none() && state.active_section == Some(idx);
            sec_list = sec_list.push(section_row_btn(
                state,
                p,
                &sec.title,
                sec.tracks.len(),
                indent,
                active,
                Some(idx),
            ));
        }

        pane_col = pane_col.push(
            scrollable(sec_list)
                .id(state.sections_scroll_id.clone())
                .on_scroll(|vp| {
                    Message::Scrolled(ScrollTarget::Sections, vp.absolute_offset().y)
                })
                .height(Length::Fill)
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new().width(5).scroller_width(5),
                ))
                .style(move |t, s| style::clean_scrollbar(p, t, s)),
        );
    }

    container(pane_col)
        .width(sections_w)
        .height(Length::Fill)
        .padding(Padding {
            top: 10.0,
            right: 0.0,
            bottom: 0.0,
            left: 22.0,
        })
        .style(move |_| style::pane_bg(p.main_bg))
        .into()
}

fn channel_search_url(name: &str) -> String {
    let encoded: String = name
        .bytes()
        .flat_map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                vec![b as char]
            }
            b' ' => vec!['+'],
            other => format!("%{other:02X}").chars().collect(),
        })
        .collect();
    format!("https://www.youtube.com/results?search_query={encoded}&sp=EgIQAg%3D%3D")
}

fn centered_mgmt_btn<'a>(
    p: style::Palette,
    icon: Option<&'a iced::widget::svg::Handle>,
    label: &'a str,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let fg = if on_press.is_none() { p.dim } else { p.text };
    let mut inner = Row::new().spacing(5).align_y(Vertical::Center);
    if let Some(handle) = icon {
        inner = inner.push(super::tint_svg(handle, 12.0, fg));
    }
    inner = inner.push(
        text(label)
            .size(11)
            .color(fg)
            .wrapping(text::Wrapping::None)
            .align_x(Horizontal::Center),
    );

    button(
        container(inner)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .clip(true),
    )
    .width(Length::Fill)
    .height(34)
    .padding([4, 6])
    .on_press_maybe(on_press)
    .style(move |_, s| style::tray_nav_button(p, false, matches!(s, button::Status::Hovered)))
    .into()
}

fn section_row_btn<'a>(
    state: &'a AppState,
    p: style::Palette,
    title: &'a str,
    count: usize,
    indent: usize,
    active: bool,
    target: Option<usize>,
) -> Element<'a, Message> {
    button(
        row![
            space().width(indent as f32),
            container(
                text(title)
                    .size(12.5)
                    .color(if active { p.text } else { p.muted })
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
            text(count.to_string())
                .size(11)
                .font(state.mono_font)
                .color(if active { p.text } else { p.dim }),
        ]
        .spacing(7)
        .align_y(Vertical::Center),
    )
    .width(Length::Fill)
    .padding([6, 8])
    .on_press(Message::SelectSection(target))
    .style(move |_, s| {
        let hovered = matches!(s, button::Status::Hovered);
        button::Style {
            background: (active || hovered)
                .then_some(iced::Background::Color(style::neutral_hover(p))),
            border: iced::Border {
                radius: iced::border::Radius::from(6.0),
                ..Default::default()
            },
            text_color: p.text,
            ..Default::default()
        }
    })
    .into()
}

fn status_filter_btn<'a>(
    state: &'a AppState,
    p: style::Palette,
    filter: StatusFilter,
    icon: &'a iced::widget::svg::Handle,
    label: &'a str,
    count: usize,
) -> Element<'a, Message> {
    let active = state.active_status == Some(filter);
    button(
        row![
            super::tint_svg(icon, 12.0, if active { p.text } else { p.muted }),
            container(
                text(label)
                    .size(11.5)
                    .color(if active { p.text } else { p.muted })
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
            text(count.to_string())
                .size(10.5)
                .font(state.mono_font)
                .color(if active { p.text } else { p.dim }),
        ]
        .spacing(6)
        .align_y(Vertical::Center),
    )
    .width(Length::Fill)
    .padding([6, 8])
    .on_press(Message::SelectStatusFilter(filter))
    .style(move |_, s| style::tray_nav_button(p, active, matches!(s, button::Status::Hovered)))
    .into()
}

fn view_playlist_main<'a>(
    state: &'a AppState,
    p: style::Palette,
    pl: &'a super::LoadedPlaylist,
) -> Element<'a, Message> {
    let body: Element<'_, Message> = if let Some(modal) = &state.push_modal {
        view_push_diff_modal(state, modal)
    } else {
        match state.mode {
            ViewMode::Visual => view_visual_tracks(state, p, pl),
            ViewMode::Raw => view_raw_editor(state, p),
        }
    };

    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: 18.0,
            bottom: 0.0,
            left: 8.0,
        })
        .style(move |_| style::pane_bg(p.main_bg))
        .into()
}

pub fn layout_icon_btn<'a>(
    p: style::Palette,
    icon: &'a iced::widget::svg::Handle,
    active: bool,
    msg: Message,
) -> Element<'a, Message> {
    button(
        container(super::tint_svg(
            icon,
            13.0,
            if active { p.text } else { p.muted },
        ))
        .width(Length::Shrink)
        .height(Length::Fill)
        .center_y(Length::Fill),
    )
    .height(22)
    .padding([0, 6])
    .on_press(msg)
    .style(move |_, s| style::segment_button(p, active, matches!(s, button::Status::Hovered)))
    .into()
}

pub fn mode_btn<'a>(
    p: style::Palette,
    label: &'a str,
    active: bool,
    msg: Option<Message>,
) -> Element<'a, Message> {
    let disabled = msg.is_none();
    button(
        container(
            text(label)
                .size(11.5)
                .color(if disabled {
                    p.dim
                } else if active {
                    p.text
                } else {
                    p.muted
                }),
        )
        .height(Length::Fill)
        .center_y(Length::Fill),
    )
    .height(22)
    .padding([0, 8])
    .on_press_maybe(msg)
    .style(move |_, s| {
        style::segment_button(p, active, !disabled && matches!(s, button::Status::Hovered))
    })
    .into()
}

pub fn playlist_toolbar_controls<'a>(
    state: &'a AppState,
    p: style::Palette,
) -> Element<'a, Message> {
    let grid_active = state.mode == ViewMode::Visual && state.track_layout == TrackLayout::Grid;
    let list_active = state.mode == ViewMode::Visual && state.track_layout == TrackLayout::List;
    let push_pill = push_status_pill(state, p);

    let layout_toggle = container(
        row![
            layout_icon_btn(
                p,
                &state.icons.grid,
                grid_active,
                Message::SetTrackLayout(TrackLayout::Grid),
            ),
            layout_icon_btn(
                p,
                &state.icons.list,
                list_active,
                Message::SetTrackLayout(TrackLayout::List),
            ),
        ]
        .spacing(2)
        .align_y(Vertical::Center),
    )
    .height(28)
    .padding(2)
    .center_y(28)
    .style(move |_| style::search_box(p));

    let missing_file = state
        .playlists
        .get(state.active_pl)
        .is_some_and(|pl| pl.file_missing || !pl.md_path.is_file());
    let mode_toggle = container(
        row![
            mode_btn(
                p,
                "Visual",
                state.mode == ViewMode::Visual,
                Some(Message::SetMode(ViewMode::Visual)),
            ),
            mode_btn(
                p,
                "Raw",
                state.mode == ViewMode::Raw,
                (!missing_file).then_some(Message::SetMode(ViewMode::Raw)),
            ),
        ]
        .spacing(2)
        .align_y(Vertical::Center),
    )
    .height(28)
    .padding(2)
    .center_y(28)
    .style(move |_| style::search_box(p));

    row![push_pill, layout_toggle, mode_toggle]
        .spacing(6)
        .width(Length::Fill)
        .align_y(Vertical::Center)
        .into()
}

pub(super) fn active_track_counts(state: &AppState) -> (usize, usize) {
    let Some(pl) = state.playlists.get(state.active_pl) else {
        return (0, 0);
    };
    let q = state.query.trim().to_lowercase();
    let status_matches = |t: &crate::markdown::Track| {
        let Some(want) = state.active_status else {
            return true;
        };
        track_status_for(state, pl, t) == want
    };
    let active_sec = if state.active_status.is_some() {
        None
    } else {
        state.active_section
    };
    let mut matched = 0usize;
    let mut unavail = 0usize;
    let mut count_track = |sec_name: &str, t: &crate::markdown::Track| {
        if track_matches_query(pl, sec_name, t, &q) {
            matched += 1;
            if track_status_for(state, pl, t) == StatusFilter::Deleted {
                unavail += 1;
            }
        }
    };
    match active_sec {
        None => {
            for t in &pl.doc.root_tracks {
                if status_matches(t) {
                    count_track(&pl.name, t);
                }
            }
            for sec in &pl.doc.sections {
                for t in &sec.tracks {
                    if status_matches(t) {
                        count_track(&sec.title, t);
                    }
                }
            }
        }
        Some(idx) => {
            if let Some(sec) = pl.doc.sections.get(idx) {
                for t in &sec.tracks {
                    count_track(&sec.title, t);
                }
            }
        }
    }
    let shown = if state.active_status == Some(StatusFilter::Deleted) {
        matched
    } else {
        matched.saturating_sub(unavail)
    };
    (shown, pl.total_count())
}

fn view_visual_tracks<'a>(
    state: &'a AppState,
    p: style::Palette,
    pl: &'a super::LoadedPlaylist,
) -> Element<'a, Message> {
    let q = state.query.trim().to_lowercase();
    let mut matching: Vec<TrackEntry<'a>> = Vec::new();
    let mut track_num = 0usize;
    let mut raw_num = 0usize;

    let include_queued = state
        .cfg
        .playlists
        .get(state.active_pl)
        .is_some_and(|c| c.source_of_truth != crate::config::SourceOfTruth::Remote);
    let next_display_num = |t: &crate::markdown::Track, track_num: &mut usize| {
        if counts_in_remote_order(pl, t, include_queued) {
            *track_num += 1;
            Some(*track_num)
        } else {
            None
        }
    };

    let status_matches = |t: &crate::markdown::Track| {
        let Some(want) = state.active_status else {
            return true;
        };
        track_status_for(state, pl, t) == want
    };

    let active_sec = if state.active_status.is_some() {
        None
    } else {
        state.active_section
    };

    match active_sec {
        None => {
            for (item_idx, t) in pl.doc.root_tracks.iter().enumerate() {
                raw_num += 1;
                let num = next_display_num(t, &mut track_num);
                if status_matches(t) && track_matches_query(pl, &pl.name, t, &q) {
                    matching.push(TrackEntry {
                        num,
                        raw_num,
                        section_idx: None,
                        item_idx,
                        sec_name: &pl.name,
                        track: t,
                    });
                }
            }
            for (sec_idx, sec) in pl.doc.sections.iter().enumerate() {
                for (item_idx, t) in sec.tracks.iter().enumerate() {
                    raw_num += 1;
                    let num = next_display_num(t, &mut track_num);
                    if status_matches(t) && track_matches_query(pl, &sec.title, t, &q) {
                        matching.push(TrackEntry {
                            num,
                            raw_num,
                            section_idx: Some(sec_idx),
                            item_idx,
                            sec_name: &sec.title,
                            track: t,
                        });
                    }
                }
            }
        }
        Some(idx) => {
            raw_num = pl.doc.root_tracks.len();
            track_num = pl
                .doc
                .root_tracks
                .iter()
                .filter(|t| counts_in_remote_order(pl, t, include_queued))
                .count();
            for (sec_idx, sec) in pl.doc.sections.iter().enumerate() {
                if sec_idx < idx {
                    raw_num += sec.tracks.len();
                    track_num += sec
                        .tracks
                        .iter()
                        .filter(|t| counts_in_remote_order(pl, t, include_queued))
                        .count();
                } else if sec_idx == idx {
                    for (item_idx, t) in sec.tracks.iter().enumerate() {
                        raw_num += 1;
                        let num = next_display_num(t, &mut track_num);
                        if track_matches_query(pl, &sec.title, t, &q) {
                            matching.push(TrackEntry {
                                num,
                                raw_num,
                                section_idx: Some(idx),
                                item_idx,
                                sec_name: &sec.title,
                                track: t,
                            });
                        }
                    }
                    break;
                }
            }
        }
    }

    let show_reason = matches!(
        state.active_status,
        Some(StatusFilter::Pending) | Some(StatusFilter::Deleted)
    );

    let list_el: Element<'_, Message> = match state.track_layout {
        TrackLayout::List => {
            let mut rows = Column::new().spacing(0).padding(Padding {
                top: 10.0,
                right: 14.0,
                bottom: 14.0,
                left: 0.0,
            });

            if matching.is_empty() {
                let (sec_opt, sec_name) = match state.active_section {
                    Some(idx) => (
                        Some(idx),
                        pl.doc
                            .sections
                            .get(idx)
                            .map(|s| s.title.as_str())
                            .unwrap_or("Playlist"),
                    ),
                    None if !pl.doc.sections.is_empty() => {
                        (Some(0), pl.doc.sections[0].title.as_str())
                    }
                    None => (None, pl.name.as_str()),
                };
                rows = rows.push(insert_gap_slot(state, p, sec_opt, 0, sec_name));
            } else {
                // Virtualize List rows around the scroll viewport so large playlists stay instant per frame.
                let item_stride = if show_reason { 88.0 } else { 62.0 };
                let view_h = state.window_height.max(600.0);
                let overscan = 6usize;
                let mut vis_start = ((state.tracks_scroll_y - 32.0).max(0.0) / item_stride).floor() as usize;
                let vis_count = (view_h / item_stride).ceil() as usize + 2;
                if vis_start >= matching.len() {
                    vis_start = 0;
                }
                let lo = vis_start.saturating_sub(overscan).min(matching.len());
                let hi = (vis_start + vis_count + overscan).min(matching.len());

                if lo > 0 {
                    rows = rows.push(space().height(lo as f32 * item_stride));
                }
                if let Some(first) = matching.get(lo) {
                    rows = rows.push(insert_gap_slot(
                        state,
                        p,
                        first.section_idx,
                        first.item_idx,
                        first.sec_name,
                    ));
                }
                for entry in &matching[lo..hi] {
                    rows = rows.push(view_compact_track_row(state, p, pl, entry));
                    rows = rows.push(insert_gap_slot(
                        state,
                        p,
                        entry.section_idx,
                        entry.item_idx + 1,
                        entry.sec_name,
                    ));
                }
                let rem = matching.len().saturating_sub(hi);
                if rem > 0 {
                    rows = rows.push(space().height(rem as f32 * item_stride));
                }
            }

            scrollable(rows)
                .id(state.tracks_scroll_id.clone())
                .on_scroll(|vp| {
                    Message::Scrolled(ScrollTarget::Tracks, vp.absolute_offset().y)
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new().width(6).scroller_width(6),
                ))
                .style(move |t, s| style::clean_scrollbar(p, t, s))
                .into()
        }
        TrackLayout::Grid => view_track_grid(state, p, pl, &matching),
    };

    // Floating overlay keeps list and grid scroll positions untouched when Change Position opens.
    let moving_overlay_slot: Element<'_, Message> = if let Some(moving) = &state.moving_track {
        let thumb_el: Element<'_, Message> = match state.track_thumbs.get(&moving.id) {
            Some(handle) => image(handle.clone())
                .width(36)
                .height(26)
                .border_radius(4.0)
                .content_fit(ContentFit::Cover)
                .into(),
            None => container(space())
                .width(36)
                .height(26)
                .style(move |_| style::pane_bg(p.console_dark_bg))
                .into(),
        };
        let card = opaque(
            container(
                row![
                    thumb_el,
                    column![
                        text(truncate_title(&moving.title, 42))
                            .size(12.5)
                            .color(p.text)
                            .wrapping(text::Wrapping::None),
                        text("Click where to place it")
                            .size(11)
                            .color(p.muted)
                            .wrapping(text::Wrapping::None),
                    ]
                    .spacing(1)
                    .width(Length::Fill),
                    button(text("Cancel").size(11).color(p.muted))
                        .padding([4, 10])
                        .on_press(Message::CancelChangePosition)
                        .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
                ]
                .spacing(10)
                .align_y(Vertical::Center),
            )
            .width(Length::Shrink)
            .max_width(420)
            .padding([8, 10])
            .style(move |_| style::modal_card(p)),
        );
        container(card)
            .width(Length::Fill)
            .padding(Padding {
                top: 10.0,
                right: 16.0,
                bottom: 0.0,
                left: 8.0,
            })
            .align_x(Horizontal::Right)
            .into()
    } else {
        container(space()).width(0).height(0).into()
    };

    stack![list_el, moving_overlay_slot]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn is_noop_track_gap(state: &AppState, sec_idx: Option<usize>, insert_idx: usize) -> bool {
    let src = state
        .drag_track
        .as_ref()
        .filter(|d| d.active)
        .map(|d| (d.section_idx, d.item_idx))
        .or_else(|| state.moving_track.as_ref().map(|m| (m.section_idx, m.item_idx)));
    let Some((src_sec, src_idx)) = src else {
        return false;
    };
    sec_idx == src_sec && (insert_idx == src_idx || insert_idx == src_idx + 1)
}

fn insert_gap_slot<'a>(
    state: &'a AppState,
    p: style::Palette,
    section_idx: Option<usize>,
    item_idx: usize,
    sec_name: &'a str,
) -> Element<'a, Message> {
    let is_moving = state.moving_track.is_some();
    let is_dragging = state.drag_track.as_ref().is_some_and(|d| d.active);
    let is_reordering = is_moving || is_dragging;
    let is_hovered = state.hovered_gap == Some((section_idx, item_idx));

    if is_reordering {
        let is_target = (state.drag_target == Some((section_idx, item_idx)) || is_hovered)
            && !is_noop_track_gap(state, section_idx, item_idx);
        let line: Element<'_, Message> = if is_target {
            container(space())
                .width(Length::Fill)
                .height(2)
                .style(move |_| iced::widget::container::Style {
                    background: Some(iced::Background::Color(p.text)),
                    border: iced::Border {
                        radius: iced::border::Radius::from(1.0),
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .into()
        } else {
            space().width(Length::Fill).height(2).into()
        };
        return container(line)
            .width(Length::Fill)
            .height(22)
            .center_y(22)
            .into();
    }

    let inner: Element<'_, Message> = if is_hovered {
        let press_msg = Message::OpenAddSongModal(section_idx, item_idx, sec_name.to_string());
        let plus_btn = button(
            container(super::tint_svg(&state.icons.plus, 12.0, p.text))
                .width(22)
                .height(22)
                .center_x(22)
                .center_y(22),
        )
        .width(22)
        .height(22)
        .padding(0)
        .on_press(press_msg)
        .style(move |_, s| {
            style::insert_plus_button(p, matches!(s, button::Status::Hovered))
        });

        container(plus_btn)
            .width(Length::Fill)
            .height(22)
            .center_x(Length::Fill)
            .center_y(22)
            .into()
    } else {
        // Keep identical 22px height when unhovered so scrolling never shifts tracks down/up.
        container(space()).width(Length::Fill).height(22).into()
    };

    mouse_area(inner)
        .on_enter(Message::HoverGap(Some((section_idx, item_idx))))
        .on_exit(Message::HoverGap(None))
        .into()
}

fn display_track_title<'a>(
    pl: &'a super::LoadedPlaylist,
    t: &'a crate::markdown::Track,
) -> &'a str {
    crate::sync::display_track_title(
        &t.title,
        &t.id,
        pl.cached_titles.get(&t.id).map(String::as_str),
    )
}

fn track_uploader<'a>(pl: &'a super::LoadedPlaylist, t: &'a crate::markdown::Track) -> &'a str {
    crate::sync::display_track_uploader(
        &t.uploader,
        pl.uploaders.get(&t.id).map(String::as_str),
    )
}

fn track_channel_url(pl: &super::LoadedPlaylist, video_id: &str, uploader: &str) -> String {
    if let Some(cid) = pl
        .cached_tracks
        .iter()
        .find(|t| t.id == video_id)
        .map(|t| t.channel_id.trim())
        .filter(|s| !s.is_empty())
    {
        return format!("https://www.youtube.com/channel/{cid}");
    }
    let mut encoded = String::with_capacity(uploader.len());
    for b in uploader.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            encoded.push(b as char);
        } else if b == b' ' {
            encoded.push('+');
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    format!("https://www.youtube.com/results?search_query={encoded}&sp=EgIQAg%3D%3D")
}

fn track_matches_query(
    pl: &super::LoadedPlaylist,
    sec_name: &str,
    t: &crate::markdown::Track,
    q: &str,
) -> bool {
    if q.is_empty() {
        return true;
    }
    let up = track_uploader(pl, t);
    let shown = display_track_title(pl, t);
    shown.to_lowercase().contains(q)
        || t.title.to_lowercase().contains(q)
        || up.to_lowercase().contains(q)
        || t.id.to_lowercase().contains(q)
        || sec_name.to_lowercase().contains(q)
}

#[derive(Default)]
struct EllipsisState {
    text: String,
    size_bits: u32,
    max_w_q: i32,
    shown: String,
    shown_w: f32,
}

struct EllipsisText {
    content: String,
    size: f32,
    color: Color,
    hover_color: Option<Color>,
    font: iced::Font,
    shrink: bool,
}

impl EllipsisText {
    fn fit_string<P: iced::advanced::text::Paragraph<Font = iced::Font>>(
        &self,
        max_w: f32,
    ) -> (String, f32) {
        let measure = |s: &str| {
            P::with_text(AdvText {
                content: s,
                bounds: iced::Size::new(10_000.0, self.size * 2.0),
                size: Pixels(self.size),
                line_height: text::LineHeight::Relative(1.25),
                font: self.font,
                align_x: text::Alignment::Left,
                align_y: Vertical::Top,
                shaping: text::Shaping::Auto,
                wrapping: text::Wrapping::None,
            })
            .min_width()
        };
        if max_w <= 0.0 {
            return (String::new(), 0.0);
        }
        let fit_w = (max_w - 0.5).max(0.0);
        let full_w = measure(&self.content);
        if full_w <= fit_w {
            return (self.content.clone(), full_w);
        }
        let char_ends: Vec<usize> = self
            .content
            .char_indices()
            .map(|(i, c)| i + c.len_utf8())
            .collect();
        let (mut lo, mut hi) = (0usize, char_ends.len());
        let mut best = "...".to_string();
        let mut best_w = measure("...");
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let mut candidate = self.content[..char_ends[mid - 1]].trim_end().to_string();
            candidate.push_str("...");
            let w = measure(&candidate);
            if w <= fit_w {
                best = candidate;
                best_w = w;
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        (best, best_w)
    }
}

impl<Theme, Renderer> Widget<Message, Theme, Renderer> for EllipsisText
where
    Renderer: iced::advanced::text::Renderer<Font = iced::Font>,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<EllipsisState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(EllipsisState::default())
    }

    fn size(&self) -> iced::Size<Length> {
        iced::Size::new(
            if self.shrink {
                Length::Shrink
            } else {
                Length::Fill
            },
            Length::Shrink,
        )
    }

    fn layout(
        &mut self,
        tree: &mut tree::Tree,
        _renderer: &Renderer,
        limits: &Limits,
    ) -> Node {
        let max_w = limits.max().width.max(0.0);
        let line_h = (self.size * 1.25).ceil();
        let size_bits = self.size.to_bits();
        let max_w_q = (max_w * 2.0).round() as i32;
        let st = tree.state.downcast_mut::<EllipsisState>();
        if st.text != self.content || st.size_bits != size_bits || st.max_w_q != max_w_q {
            let (shown, shown_w) = self.fit_string::<Renderer::Paragraph>(max_w);
            st.text = self.content.clone();
            st.size_bits = size_bits;
            st.max_w_q = max_w_q;
            st.shown = shown;
            st.shown_w = shown_w;
        }
        let w = if self.shrink {
            st.shown_w.ceil().min(max_w)
        } else {
            max_w
        };
        Node::new(iced::Size::new(w, line_h))
    }

    fn draw(
        &self,
        tree: &tree::Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &adv_renderer::Style,
        layout: Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let draw_color = self
            .hover_color
            .filter(|_| cursor.is_over(bounds))
            .unwrap_or(self.color);
        let st = tree.state.downcast_ref::<EllipsisState>();
        renderer.fill_text(
            AdvText {
                content: st.shown.clone(),
                bounds: iced::Size::new(bounds.width + 200.0, bounds.height),
                size: Pixels(self.size),
                line_height: text::LineHeight::Relative(1.25),
                font: self.font,
                align_x: text::Alignment::Left,
                align_y: Vertical::Center,
                shaping: text::Shaping::Auto,
                wrapping: text::Wrapping::None,
            },
            iced::Point::new(bounds.x, bounds.y + bounds.height * 0.5),
            draw_color,
            clip,
        );
    }

    fn update(
        &mut self,
        _tree: &mut tree::Tree,
        _event: &iced::Event,
        _layout: Layout<'_>,
        _cursor: iced::mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        _shell: &mut Shell<'_, Message>,
        _viewport: &iced::Rectangle,
    ) {
    }
}

/// Renders single-line text using the real font shaper so `...` lands cleanly at the exact right edge.
pub fn ellipsis_text<'a>(
    content: impl Into<String>,
    size: f32,
    color: Color,
) -> Element<'a, Message> {
    Element::new(EllipsisText {
        content: content.into(),
        size,
        color,
        hover_color: None,
        font: iced::Font::DEFAULT,
        shrink: false,
    })
}

/// Shrink-wrapped variant of `ellipsis_text` for inline right-aligned labels.
pub fn ellipsis_text_shrink<'a>(
    content: impl Into<String>,
    size: f32,
    color: Color,
) -> Element<'a, Message> {
    Element::new(EllipsisText {
        content: content.into(),
        size,
        color,
        hover_color: None,
        font: iced::Font::DEFAULT,
        shrink: true,
    })
}

/// Shrink-wrapped `ellipsis_text` that swaps to `hover_color` while the cursor is over it.
fn ellipsis_text_link<'a>(
    content: impl Into<String>,
    size: f32,
    color: Color,
    hover_color: Color,
) -> Element<'a, Message> {
    Element::new(EllipsisText {
        content: content.into(),
        size,
        color,
        hover_color: Some(hover_color),
        font: iced::Font::DEFAULT,
        shrink: true,
    })
}

fn measure_text_px(s: &str, size: f32) -> f32 {
    use iced::advanced::text::Paragraph;
    <iced::Renderer as iced::advanced::text::Renderer>::Paragraph::with_text(AdvText {
        content: s,
        bounds: iced::Size::new(10_000.0, size * 2.0),
        size: Pixels(size),
        line_height: text::LineHeight::Relative(1.25),
        font: iced::Font::DEFAULT,
        align_x: text::Alignment::Left,
        align_y: Vertical::Top,
        shaping: text::Shaping::Auto,
        wrapping: text::Wrapping::None,
    })
    .min_width()
}

pub fn truncate_title(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars || s.trim_end().ends_with("...") {
        return s.to_string();
    }
    let keep = max_chars.saturating_sub(3);
    let mut out: String = s.chars().take(keep).collect();
    let trimmed_len = out.trim_end().len();
    out.truncate(trimmed_len);
    out.push_str("...");
    out
}

fn is_track_selected(state: &AppState, entry: &TrackEntry<'_>) -> bool {
    let moving = state.moving_track.as_ref().is_some_and(|m| {
        m.playlist_idx == state.active_pl
            && m.section_idx == entry.section_idx
            && m.item_idx == entry.item_idx
    });
    let right_clicked = state.context_menu.as_ref().is_some_and(|m| {
        m.playlist_idx == state.active_pl
            && m.section_idx == entry.section_idx
            && m.item_idx == entry.item_idx
    });
    moving || right_clicked
}

fn view_compact_track_row<'a>(
    state: &'a AppState,
    p: style::Palette,
    pl: &'a super::LoadedPlaylist,
    entry: &TrackEntry<'a>,
) -> Element<'a, Message> {
    let t = entry.track;
    let is_selected = is_track_selected(state, entry);

    let side_line = container(space())
        .width(2)
        .height(28)
        .style(move |_| {
            style::pane_bg(if is_selected {
                p.text
            } else {
                p.border_strong
            })
        });

    let thumb: Element<'_, Message> = match state.track_thumbs.get(&t.id) {
        Some(handle) => container(
            image(handle.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .border_radius(3.5)
                .content_fit(ContentFit::Cover),
        )
        .width(42)
        .height(32)
        .padding(1)
        .clip(true)
        .style(move |_| iced::widget::container::Style {
            border: iced::Border {
                color: p.border_strong,
                width: 1.0,
                radius: iced::border::Radius::from(4.0),
            },
            ..Default::default()
        })
        .into(),
        None => container(text(""))
            .width(42)
            .height(32)
            .style(move |_| style::panel(p, p.tray_bg, 4.0))
            .into(),
    };

    let dur = pl
        .durations
        .get(&t.id)
        .and_then(|d| *d)
        .map(|sec| format!("{}:{:02}", sec / 60, sec % 60))
        .unwrap_or_else(|| "--:--".to_string());
    let uploader = track_uploader(pl, t);
    let sub = if uploader.is_empty() {
        dur.clone()
    } else {
        format!("{uploader} · {dur}")
    };

    let (rail_w, sections_w) = state.clamped_pane_widths();
    let status_w = if state.hovered_status_track.as_deref() == Some(t.id.as_str()) {
        104.0
    } else {
        26.0
    };
    // Exact fixed px outside title + optional section:
    // border(2) + dividers(12) + main_pad(36) + scroll_pad(14) + folder/status/gaps(34 + status_w)
    // + card_pad(12) + side/num/thumb/gaps(102) = 212 + status_w.
    let base_avail = (state.window_width - rail_w - sections_w - 212.0 - status_w).max(80.0);
    let raw_title = display_track_title(pl, t);
    let title_natural = measure_text_px(raw_title, 13.0);
    let sub_natural = measure_text_px(&sub, 11.0);
    let sec_natural = measure_text_px(entry.sec_name, 11.0);
    let inline_gap = 18.0_f32;
    let title_need = title_natural.max(sub_natural);

    // Allocate space per row using exact shaped widths; keep both sides full until they would meet.
    let sec_budget_opt = if title_need + inline_gap + sec_natural <= base_avail {
        (!entry.sec_name.is_empty()).then_some(sec_natural + 1.0)
    } else {
        let with_sec_avail = (base_avail - inline_gap).max(80.0);
        if title_need + sec_natural.min(68.0) <= with_sec_avail {
            let sec_b = (with_sec_avail - title_need).min(sec_natural);
            (!entry.sec_name.is_empty() && (sec_b >= 68.0 || sec_b >= sec_natural))
                .then_some(sec_b + 1.0)
        } else {
            let min_title = (with_sec_avail * 0.65).max(240.0);
            let sec_b = (with_sec_avail - min_title).max(0.0).min(sec_natural);
            (!entry.sec_name.is_empty() && (sec_b >= 68.0 || sec_b >= sec_natural))
                .then_some(sec_b + 1.0)
        }
    };

    let m3u8_sec = if entry.section_idx.is_none() {
        "Root".to_string()
    } else {
        entry.sec_name.to_string()
    };
    let status_item = state
        .gui_cfg
        .show_status_circles
        .then(|| view_status_pill(state, p, pl, t));
    let sec_folder_btn = button(
        container(super::tint_svg(&state.icons.folder, 11.0, p.muted))
            .width(22)
            .height(22)
            .center_x(22)
            .center_y(22),
    )
    .width(22)
    .height(22)
    .padding(0)
    .on_press(Message::OpenSectionM3u8(m3u8_sec))
    .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered)));

    let is_retryable = !state.downloaded_ids.contains(&t.id);
    let is_hovered = state.hovered_grid_track.as_deref() == Some(t.id.as_str());
    let track_url = format!("https://youtu.be/{}", t.id);

    let sub_el: Element<'_, Message> = if uploader.is_empty() {
        ellipsis_text(sub, 11.0, p.muted)
    } else {
        let channel_url = track_channel_url(pl, &t.id, uploader);
        let up_btn = button(ellipsis_text_link(uploader, 11.0, p.muted, p.text))
            .padding(0)
            .on_press(Message::OpenUrl(channel_url))
            .style(move |_, s| style::link_text_button(p, matches!(s, button::Status::Hovered)));
        row![
            text(format!("{dur} · "))
                .size(11.0)
                .color(p.muted)
                .wrapping(text::Wrapping::None),
            container(up_btn).width(Length::Shrink).clip(true),
        ]
        .align_y(Vertical::Center)
        .into()
    };

    let mut card_row = row![
        side_line,
        text(format_track_num(entry.num))
            .size(11.5)
            .font(state.mono_font)
            .color(p.dim)
            .width(28)
            .align_x(Horizontal::Right),
        thumb,
        container(
            column![
                ellipsis_text(raw_title, 13.0, p.text),
                sub_el,
            ]
            .spacing(1),
        )
        .width(Length::Fill)
        .clip(true),
    ]
    .spacing(10)
    .align_y(Vertical::Center);
    if let Some(sec_budget) = sec_budget_opt {
        card_row = card_row.push(
            container(ellipsis_text_shrink(entry.sec_name, 11.0, p.dim))
                .max_width(sec_budget)
                .clip(true),
        );
    }

    let row_card = container(card_row)
        .width(Length::Fill)
        .padding([3, 6])
        .style(move |_| style::grid_card_container(p, is_selected, is_hovered));

    let show_reason = matches!(
        state.active_status,
        Some(StatusFilter::Pending) | Some(StatusFilter::Deleted) | Some(StatusFilter::Archived)
    );
    let is_moving = state.moving_track.is_some();
    let is_dragging = state.drag_track.as_ref().is_some_and(|d| d.active);
    let reason_el = show_reason.then(|| {
        let reason = track_failure_description(pl, t);
        let body: Element<'_, Message> =
            if state.selected_failure_id.as_deref() == Some(t.id.as_str()) {
                text_input("", &reason)
                    .id(state.failure_input_id.clone())
                    .on_input(|_| Message::Ignore)
                    .size(11.0)
                    .padding(0)
                    .width(Length::Fill)
                    .style(move |_, s| style::dim_selectable_text_input(p, s))
                    .into()
            } else {
                mouse_area(ellipsis_text(reason, 11.0, p.dim))
                    .on_press(Message::SelectFailureText(Some(t.id.clone())))
                    .interaction(iced::mouse::Interaction::Text)
                    .into()
            };
        container(body)
        .width(Length::Fill)
        .height(24)
        .padding(Padding {
            top: 2.0,
            right: 16.0,
            bottom: 4.0,
            // Align exactly with the song title: card_pad(6) + side(2) + gap(10) + num(28) + gap(10) + thumb(42) + gap(10).
            left: 108.0,
        })
    });

    if is_moving || is_dragging {
        let mut full_row = row![row_card, sec_folder_btn]
            .height(40)
            .spacing(6)
            .align_y(Vertical::Center);
        if let Some(el) = status_item {
            full_row = full_row.push(el);
        }
        let row_content: Element<'_, Message> = if let Some(el) = reason_el {
            column![full_row, el].spacing(2).into()
        } else {
            full_row.into()
        };
        let top_gap = (entry.section_idx, entry.item_idx);
        let bot_gap = (entry.section_idx, entry.item_idx + 1);
        let mut top_ma = mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
            .on_enter(Message::HoverGap(Some(top_gap)));
        let mut bot_ma = mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
            .on_enter(Message::HoverGap(Some(bot_gap)));
        if is_moving {
            top_ma = top_ma.on_press(Message::PlaceMovingTrack(top_gap.0, top_gap.1));
            bot_ma = bot_ma.on_press(Message::PlaceMovingTrack(bot_gap.0, bot_gap.1));
        }
        let hit_halves = column![top_ma, bot_ma]
            .width(Length::Fill)
            .height(if show_reason { 66 } else { 40 });
        return stack![row_content, hit_halves].width(Length::Fill).into();
    }

    // Wrap only `row_card` so hovering the outside `.m3u8` folder or status pill never highlights the card.
    let clickable_card = mouse_area(row_card)
        .on_press(Message::TrackPressDown(
            entry.section_idx,
            entry.item_idx,
            raw_title.to_string(),
            track_url,
        ))
        .on_right_press(Message::OpenTrackContextMenu(
            entry.section_idx,
            entry.item_idx,
            entry.raw_num,
            t.id.clone(),
            raw_title.to_string(),
            is_retryable,
        ))
        .on_enter(Message::GridCardEnter(t.id.clone()))
        .on_exit(Message::GridCardExit(t.id.clone()));

    let mut row_el = row![clickable_card, sec_folder_btn]
        .height(40)
        .spacing(6)
        .align_y(Vertical::Center);
    if let Some(el) = status_item {
        row_el = row_el.push(el);
    }

    if let Some(el) = reason_el {
        column![row_el, el].spacing(2).width(Length::Fill).into()
    } else {
        row_el.into()
    }
}

fn grid_layout_metrics(state: &AppState, show_reason: bool) -> (usize, f32, f32, f32) {
    let (rail_w, sections_w) = state.clamped_pane_widths();
    let avail_w = (state.window_width - rail_w - sections_w - 56.0).max(300.0);
    let cols: usize = if avail_w >= 620.0 {
        4
    } else if avail_w >= 440.0 {
        3
    } else {
        2
    };
    let slot_reserve = 14.0 * (cols.saturating_sub(1) as f32);
    let card_w = ((avail_w - slot_reserve) / cols as f32).max(110.0);
    let thumb_h = ((card_w - 12.0) * 9.0 / 16.0).max(84.0);
    let reason_h = if show_reason { 31.0 } else { 0.0 };
    let grid_row_stride = thumb_h + 84.0 + reason_h;
    (cols, card_w, thumb_h, grid_row_stride)
}

pub fn convert_tracks_scroll_y(
    state: &AppState,
    from: TrackLayout,
    to: TrackLayout,
    show_reason: bool,
) -> f32 {
    let y = state.tracks_scroll_y.max(0.0);
    if from == to || y <= 1.0 {
        return y;
    }
    let list_stride = if show_reason { 88.0 } else { 62.0 };
    let (cols, _, _, grid_row_stride) = grid_layout_metrics(state, show_reason);
    match (from, to) {
        (TrackLayout::List, TrackLayout::Grid) => {
            let item_idx = ((y - 22.0).max(0.0)) / list_stride;
            let grid_row = item_idx / cols as f32;
            2.0 + grid_row * grid_row_stride
        }
        (TrackLayout::Grid, TrackLayout::List) => {
            let grid_row = (y - 2.0).max(0.0) / grid_row_stride;
            let item_idx = grid_row * cols as f32;
            if item_idx <= 0.0 {
                0.0
            } else {
                22.0 + item_idx * list_stride
            }
        }
        _ => y,
    }
}

fn view_track_grid<'a>(
    state: &'a AppState,
    p: style::Palette,
    pl: &'a super::LoadedPlaylist,
    matching: &[TrackEntry<'a>],
) -> Element<'a, Message> {
    let show_reason = matches!(
        state.active_status,
        Some(StatusFilter::Pending) | Some(StatusFilter::Deleted)
    );
    let (cols, card_w, thumb_h, grid_row_stride) = grid_layout_metrics(state, show_reason);

    let mut rows = Column::new().spacing(0).padding(Padding {
        top: 12.0,
        right: 14.0,
        bottom: 14.0,
        left: 0.0,
    });

    // Virtualize Grid rows around the viewport so large playlists open and scroll smoothly.
    let total_rows = matching.len().div_ceil(cols);
    let mut vis_row = ((state.tracks_scroll_y - 12.0).max(0.0) / grid_row_stride).floor() as usize;
    if vis_row >= total_rows {
        vis_row = 0;
    }
    let vis_rows = (state.window_height.max(600.0) / grid_row_stride).ceil() as usize + 2;
    let lo_row = vis_row.saturating_sub(2).min(total_rows);
    let hi_row = (vis_row + vis_rows + 2).min(total_rows);

    if lo_row > 0 {
        rows = rows.push(space().height(lo_row as f32 * grid_row_stride));
    }
    for row_idx in lo_row..hi_row {
        let start = row_idx * cols;
        let end = (start + cols).min(matching.len());
        let chunk = &matching[start..end];
        let mut r = Row::new().spacing(14).align_y(Vertical::Top);
        for (col_idx, entry) in chunk.iter().enumerate() {
            let is_last_in_row = col_idx + 1 == chunk.len();
            r = r.push(view_grid_track_card(
                state,
                p,
                pl,
                entry,
                thumb_h,
                card_w,
                is_last_in_row,
            ));
        }
        for _ in chunk.len()..cols {
            r = r.push(space().width(Length::FillPortion(1)));
        }
        rows = rows.push(container(r).height(grid_row_stride));
    }
    let rem_rows = total_rows.saturating_sub(hi_row);
    if rem_rows > 0 {
        rows = rows.push(space().height(rem_rows as f32 * grid_row_stride));
    }

    scrollable(rows)
        .id(state.tracks_scroll_id.clone())
        .on_scroll(|vp| {
            Message::Scrolled(ScrollTarget::Tracks, vp.absolute_offset().y)
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new().width(6).scroller_width(6),
        ))
        .style(move |t, s| style::clean_scrollbar(p, t, s))
        .into()
}

fn view_grid_track_card<'a>(
    state: &'a AppState,
    p: style::Palette,
    pl: &'a super::LoadedPlaylist,
    entry: &TrackEntry<'a>,
    thumb_h: f32,
    _card_w: f32,
    is_last_in_row: bool,
) -> Element<'a, Message> {
    let t = entry.track;
    let is_selected = is_track_selected(state, entry);
    let is_hovered = state.hovered_grid_track.as_deref() == Some(t.id.as_str());

    let thumb: Element<'_, Message> = match state.track_thumbs.get(&t.id) {
        Some(handle) => container(
            image(handle.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .border_radius(7.0)
                .content_fit(ContentFit::Cover),
        )
        .width(Length::Fill)
        .height(thumb_h)
        .padding(1)
        .clip(true)
        .style(move |_| iced::widget::container::Style {
            border: iced::Border {
                color: p.border_strong,
                width: 1.0,
                radius: iced::border::Radius::from(8.0),
            },
            ..Default::default()
        })
        .into(),
        None => container(space())
            .width(Length::Fill)
            .height(thumb_h)
            .style(move |_| style::panel(p, p.tray_bg, 8.0))
            .into(),
    };

    let dur = pl
        .durations
        .get(&t.id)
        .and_then(|d| *d)
        .map(|sec| format!("{}:{:02}", sec / 60, sec % 60))
        .unwrap_or_else(|| "--:--".to_string());
    let uploader = track_uploader(pl, t);
    let num_str = format_track_num(entry.num);
    let sub = if uploader.is_empty() {
        format!("{num_str} · {dur}")
    } else {
        format!("{num_str} · {uploader} · {dur}")
    };

    let raw_title = display_track_title(pl, t);

    let sub_el: Element<'_, Message> = if uploader.is_empty() {
        ellipsis_text(sub, 11.0, p.muted)
    } else {
        let channel_url = track_channel_url(pl, &t.id, uploader);
        let up_btn = button(ellipsis_text_link(uploader, 11.0, p.muted, p.text))
            .padding(0)
            .on_press(Message::OpenUrl(channel_url))
            .style(move |_, s| style::link_text_button(p, matches!(s, button::Status::Hovered)));
        row![
            text(format!("{num_str} · {dur} · "))
                .size(11.0)
                .color(p.muted)
                .wrapping(text::Wrapping::None),
            container(up_btn).width(Length::Shrink).clip(true),
        ]
        .align_y(Vertical::Center)
        .into()
    };

    let mut card_col = Column::new().spacing(3);
    card_col = card_col
        .push(thumb)
        .push(
            container(ellipsis_text(raw_title, 12.5, p.text))
                .width(Length::Fill)
                .height(18)
                .clip(true),
        )
        .push(
            container(sub_el)
                .width(Length::Fill)
                .height(15)
                .clip(true),
        );

    let show_reason = matches!(
        state.active_status,
        Some(StatusFilter::Pending) | Some(StatusFilter::Deleted) | Some(StatusFilter::Archived)
    );
    let reason_el = show_reason.then(|| {
        let reason = track_failure_description(pl, t);
        let body: Element<'_, Message> =
            if state.selected_failure_id.as_deref() == Some(t.id.as_str()) {
                text_input("", &reason)
                    .id(state.failure_input_id.clone())
                    .on_input(|_| Message::Ignore)
                    .size(10.5)
                    .padding([2, 6])
                    .width(Length::Fill)
                    .style(move |_, s| style::dim_selectable_text_input(p, s))
                    .into()
            } else {
                container(
                    mouse_area(ellipsis_text(reason, 10.5, p.dim))
                        .on_press(Message::SelectFailureText(Some(t.id.clone())))
                        .interaction(iced::mouse::Interaction::Text),
                )
                .padding([2, 6])
                .width(Length::Fill)
                .into()
            };
        container(body)
        .width(Length::Fill)
        .height(28)
    });

    let card_body = container(card_col).width(Length::Fill);

    let m3u8_sec = if entry.section_idx.is_none() {
        "Root".to_string()
    } else {
        entry.sec_name.to_string()
    };
    let status_item = state
        .gui_cfg
        .show_status_circles
        .then(|| view_status_pill(state, p, pl, t));
    let sec_folder_btn = button(
        container(super::tint_svg(&state.icons.folder, 11.0, p.muted))
            .width(22)
            .height(22)
            .center_x(22)
            .center_y(22),
    )
    .width(22)
    .height(22)
    .padding(0)
    .on_press(Message::OpenSectionM3u8(m3u8_sec))
    .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered)));

    let sec_label_el = container(ellipsis_text(entry.sec_name, 10.5, p.dim))
        .width(Length::Fill)
        .clip(true);
    let left_footer = container(
        row![sec_folder_btn, sec_label_el]
            .spacing(5)
            .align_y(Vertical::Center),
    )
    .width(Length::Fill);

    let mut footer_row = row![left_footer]
        .height(22)
        .spacing(6)
        .align_y(Vertical::Center);
    if let Some(el) = status_item {
        footer_row = footer_row.push(el);
    }

    let full_card = container(column![card_body, footer_row].spacing(2))
        .width(Length::FillPortion(1))
        .padding(6)
        .style(move |_| style::grid_card_container(p, is_selected, is_hovered));

    let is_retryable = !state.downloaded_ids.contains(&t.id);
    let track_url = format!("https://youtu.be/{}", t.id);

    let is_moving = state.moving_track.is_some();
    let is_dragging = state.drag_track.as_ref().is_some_and(|d| d.active);
    if is_moving || is_dragging {
        let left_gap = (entry.section_idx, entry.item_idx);
        let right_gap = (entry.section_idx, entry.item_idx + 1);
        let active_gap = state.drag_target.or(state.hovered_gap);
        let show_left =
            active_gap == Some(left_gap) && !is_noop_track_gap(state, left_gap.0, left_gap.1);
        let show_right = is_last_in_row
            && active_gap == Some(right_gap)
            && !is_noop_track_gap(state, right_gap.0, right_gap.1);
        let vbar = |visible: bool| {
            container(space())
                .width(3)
                .height(thumb_h)
                .style(move |_| iced::widget::container::Style {
                    background: visible.then_some(iced::Background::Color(p.text)),
                    border: iced::Border {
                        radius: iced::border::Radius::from(1.5),
                        ..Default::default()
                    },
                    ..Default::default()
                })
        };
        let mut left_ma = mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
            .on_enter(Message::HoverGap(Some(left_gap)));
        let mut right_ma = mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
            .on_enter(Message::HoverGap(Some(right_gap)));
        if is_moving {
            left_ma = left_ma.on_press(Message::PlaceMovingTrack(left_gap.0, left_gap.1));
            right_ma = right_ma.on_press(Message::PlaceMovingTrack(right_gap.0, right_gap.1));
        }
        return container(
            stack![
                full_card,
                row![vbar(show_left), space::horizontal(), vbar(show_right)]
                    .width(Length::Fill)
                    .padding(Padding {
                        top: 6.0,
                        right: 0.0,
                        bottom: 0.0,
                        left: 0.0,
                    }),
                row![left_ma, right_ma]
                    .width(Length::Fill)
                    .height(thumb_h + 62.0),
            ]
            .width(Length::Fill),
        )
        .width(Length::FillPortion(1))
        .into();
    }

    let clickable_card = mouse_area(full_card)
        .on_press(Message::TrackPressDown(
            entry.section_idx,
            entry.item_idx,
            raw_title.to_string(),
            track_url,
        ))
        .on_right_press(Message::OpenTrackContextMenu(
            entry.section_idx,
            entry.item_idx,
            entry.raw_num,
            t.id.clone(),
            raw_title.to_string(),
            is_retryable,
        ))
        .on_enter(Message::GridCardEnter(t.id.clone()))
        .on_exit(Message::GridCardExit(t.id.clone()));

    if let Some(el) = reason_el {
        column![clickable_card, el]
            .spacing(2)
            .width(Length::FillPortion(1))
            .into()
    } else {
        clickable_card.into()
    }
}

fn counts_in_remote_order(
    pl: &super::LoadedPlaylist,
    t: &crate::markdown::Track,
    include_queued: bool,
) -> bool {
    if !pl.archived_ids.contains(&t.id) {
        return true;
    }
    include_queued
        && pl
            .cached_tracks
            .iter()
            .any(|c| c.id == t.id && c.queued_for_push)
}

fn format_track_num(num: Option<usize>) -> String {
    num.map_or_else(|| "—".to_string(), |n| n.to_string())
}

pub(super) fn track_status_for(
    state: &AppState,
    pl: &super::LoadedPlaylist,
    t: &crate::markdown::Track,
) -> StatusFilter {
    let downloaded = state.downloaded_ids.contains(&t.id);
    let archived = pl.archived_ids.contains(&t.id);
    let unavailable =
        pl.unavailable_ids.contains(&t.id) || crate::sync::is_unavailable_title(&t.title);
    match crate::sync::classify_track_status(downloaded, archived, unavailable) {
        crate::sync::TrackStatus::Archived => StatusFilter::Archived,
        crate::sync::TrackStatus::Downloaded => StatusFilter::Downloaded,
        crate::sync::TrackStatus::Unavailable => StatusFilter::Deleted,
        crate::sync::TrackStatus::Pending => StatusFilter::Pending,
    }
}

fn track_failure_description(pl: &super::LoadedPlaylist, t: &crate::markdown::Track) -> String {
    match pl.failed_reasons.get(&t.id) {
        Some(reason) if !reason.trim().is_empty() => format!("Download Failure: {reason}"),
        _ if pl.unavailable_ids.contains(&t.id)
            || crate::sync::is_unavailable_title(&t.title) =>
        {
            "Privated or unavailable on YouTube.".to_string()
        }
        _ if pl.archived_ids.contains(&t.id) => {
            let queued = pl
                .cached_tracks
                .iter()
                .any(|c| c.id == t.id && c.queued_for_push);
            if queued {
                "Is not in online playlist, or is privated/unavailable on YouTube. (Queued for push)".to_string()
            } else {
                "Is not in online playlist, or is privated/unavailable on YouTube.".to_string()
            }
        }
        _ => "A download hasn't been attempted yet.".to_string(),
    }
}

fn view_status_pill<'a>(
    state: &'a AppState,
    p: style::Palette,
    pl: &'a super::LoadedPlaylist,
    t: &'a crate::markdown::Track,
) -> Element<'a, Message> {
    let (st_icon, st_label, st_color) = match track_status_for(state, pl, t) {
        StatusFilter::Archived => (&state.icons.archive, "Archived", p.orange_text),
        StatusFilter::Downloaded => (&state.icons.checkmark, "Downloaded", p.green_text),
        StatusFilter::Deleted => (&state.icons.x, "Unavailable", p.red_text),
        StatusFilter::Pending => (&state.icons.reload, "Pending", p.yellow_text),
    };

    let expanded = state.hovered_status_track.as_deref() == Some(t.id.as_str());
    let bg = iced::Color::from_rgba(st_color.r, st_color.g, st_color.b, 0.16);

    let pill = if expanded {
        container(
            row![
                super::tint_svg(st_icon, 11.0, st_color),
                text(st_label)
                    .size(10.5)
                    .color(st_color)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(5)
            .align_y(Vertical::Center),
        )
        .width(Length::Shrink)
        .height(22)
        .padding([0, 9])
        .align_y(Vertical::Center)
        .style(move |_| iced::widget::container::Style {
            background: Some(iced::Background::Color(bg)),
            border: iced::Border {
                radius: iced::border::Radius::from(999.0),
                ..Default::default()
            },
            ..Default::default()
        })
    } else {
        container(super::tint_svg(st_icon, 11.0, st_color))
            .width(22)
            .height(22)
            .center_x(22)
            .center_y(22)
            .style(move |_| iced::widget::container::Style {
                background: Some(iced::Background::Color(bg)),
                border: iced::Border {
                    radius: iced::border::Radius::from(999.0),
                    ..Default::default()
                },
                ..Default::default()
            })
    };

    mouse_area(pill)
        .on_enter(Message::HoverTrackStatus(Some(t.id.clone())))
        .on_exit(Message::HoverTrackStatus(None))
        .into()
}

pub(super) const CODE_LINE_H: f32 = 20.0;
const CODE_VPAD: f32 = 8.0;

fn line_numbered_scroll<'a>(
    p: style::Palette,
    scroll_id: iced::widget::Id,
    gutter: Element<'a, Message>,
    code_layer: Element<'a, Message>,
    on_scroll: Option<ScrollTarget>,
    framed: bool,
) -> Element<'a, Message> {
    // Single `Direction::Both` scrollable keeps the horizontal scrollbar anchored to the pane bottom.
    let inner_card = if framed {
        container(
            row![gutter, code_layer]
                .width(Length::Shrink)
                .align_y(Vertical::Top),
        )
        .width(Length::Shrink)
        .clip(true)
        .style(move |_| style::panel(p, p.tray_bg, 8.0))
    } else {
        container(
            row![gutter, code_layer]
                .width(Length::Shrink)
                .align_y(Vertical::Top),
        )
        .width(Length::Shrink)
        .style(move |_| style::pane_bg(p.tray_bg))
    };

    // Put horizontal margin outside `sc` so the horizontal scrollbar ends flush with `inner_card`.
    let mut sc = scrollable(container(inner_card).width(Length::Shrink).padding(Padding {
        top: 0.0,
        right: 0.0,
        bottom: if framed { 10.0 } else { 0.0 },
        left: 0.0,
    }))
    .id(scroll_id)
    .width(Length::Fill)
    .height(Length::Fill)
    .direction(scrollable::Direction::Both {
        vertical: scrollable::Scrollbar::new().width(6).scroller_width(6),
        horizontal: scrollable::Scrollbar::new().width(6).scroller_width(6),
    })
    .style(move |t, s| style::clean_scrollbar(p, t, s));

    if let Some(target) = on_scroll {
        sc = sc.on_scroll(move |vp| Message::Scrolled(target, vp.absolute_offset().y));
    }
    container(sc)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: if framed { 14.0 } else { 0.0 },
            bottom: 0.0,
            left: 0.0,
        })
        .into()
}

fn view_raw_editor(state: &AppState, p: style::Palette) -> Element<'_, Message> {
    let mono = state.mono_font;
    let line_count = state.raw_editor.line_count().max(1);
    let active_match_line = state.raw_active_match_line;

    let mut num_col = Column::new().spacing(0).padding(Padding {
        top: CODE_VPAD,
        right: 8.0,
        bottom: CODE_VPAD,
        left: 6.0,
    });
    for i in 0..line_count {
        let is_hit = active_match_line == Some(i);
        num_col = num_col.push(
            container(
                text((i + 1).to_string())
                    .size(11.5)
                    .font(mono)
                    .color(if is_hit { p.text } else { p.dim }),
            )
            .width(38)
            .height(CODE_LINE_H)
            .align_x(Horizontal::Right)
            .align_y(Vertical::Center),
        );
    }

    let gutter = row![
        container(num_col).style(move |_| style::pane_bg(p.console_dark_bg)),
        rule::vertical(1).style(move |_| style::divider_rule(p)),
    ]
    .height(Length::Shrink);

    let (rail_w, sections_w) = state.clamped_pane_widths();
    let avail_w = (state.window_width - rail_w - sections_w - 150.0).max(400.0);
    let raw_w = (state.raw_max_units as f32 * 7.6 + 48.0).max(avail_w);
    let raw_pad = Padding {
        top: CODE_VPAD,
        right: 12.0,
        bottom: CODE_VPAD,
        left: 10.0,
    };

    let editor = text_editor(&state.raw_editor)
        .on_action(Message::RawAction)
        .key_binding(super::raw_editor::raw_key_binding)
        .highlight_with::<MarkdownHighlighter>(state.query.clone(), |tok, theme| {
            let light_mode = matches!(theme, iced::Theme::Light);
            tok.to_format(iced::Font::MONOSPACE, light_mode)
        })
        .font(mono)
        .size(12.5)
        .line_height(text::LineHeight::Absolute(Pixels(CODE_LINE_H)))
        .wrapping(text::Wrapping::None)
        .width(raw_w)
        .height(Length::Shrink)
        .padding(raw_pad)
        .style(move |_, _| style::transparent_code_editor(p));

    let match_overlay = super::search_overlay::SearchHighlightOverlay::new(
        &state.raw_editor,
        &state.query,
        state.raw_text_rev,
        mono,
        12.5,
        CODE_LINE_H,
        raw_pad,
        style::SELECTION_COLOR,
        state.raw_dragging,
        Some(Message::RawAction),
    );

    let code_layer: Element<'_, Message> = mouse_area(container(stack![match_overlay, editor]).width(raw_w))
        .on_right_press(Message::PasteInto(super::PasteTarget::RawEditor))
        .into();

    let scroll_box = line_numbered_scroll(
        p,
        state.raw_scroll_id.clone(),
        gutter.into(),
        code_layer,
        Some(ScrollTarget::Raw),
        true,
    );

    let raw_hint = container(
        row![
            container(
                text(if state.raw_dirty {
                    "Unsaved edits - Ctrl + S to save"
                } else {
                    "Editing raw Markdown - \"Ctrl\" + \"S\" to save"
                })
                .size(11)
                .color(p.dim)
                .wrapping(text::Wrapping::None),
            )
            .clip(true),
            space::horizontal(),
        ]
        .spacing(10)
        .align_y(Vertical::Center),
    )
    .padding(Padding {
        top: 10.0,
        right: 14.0,
        bottom: 0.0,
        left: 0.0,
    });

    column![raw_hint, scroll_box]
        .spacing(8)
        .height(Length::Fill)
        .into()
}

pub fn view_track_context_menu<'a>(
    state: &'a AppState,
    menu: &'a super::TrackContextMenu,
) -> Element<'a, Message> {
    let p = state.palette();
    let missing_file = state
        .playlists
        .get(menu.playlist_idx)
        .is_some_and(|pl| pl.file_missing || !pl.md_path.is_file());
    let can_queue_push = !missing_file
        && state.playlists.get(menu.playlist_idx).is_some_and(|pl| {
            pl.archived_ids.contains(&menu.id)
                && crate::config::find_playlist(&state.cfg, &pl.name)
                    .is_some_and(|c| c.source_of_truth != crate::config::SourceOfTruth::Remote)
        });
    let is_queued_for_push = state.playlists.get(menu.playlist_idx).is_some_and(|pl| {
        pl.cached_tracks
            .iter()
            .any(|c| c.id == menu.id && c.queued_for_push)
    });
    let item_count = 1
        + usize::from(!missing_file) * 2
        + usize::from(menu.is_pending && !missing_file)
        + usize::from(can_queue_push);
    let menu_w = 184.0;
    let menu_h = (item_count as f32) * 32.0 + 18.0;
    let x = menu.x.clamp(8.0, (state.window_width - menu_w - 12.0).max(8.0));
    let y = menu.y.clamp(8.0, (state.window_height - menu_h - 12.0).max(8.0));

    let mut items = column![
        button(text("Open on YouTube").size(12.5).color(p.text))
            .width(Length::Fill)
            .padding([6, 10])
            .on_press(Message::OpenUrl(format!("https://youtu.be/{}", menu.id)))
            .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
    ]
    .spacing(3);

    if !missing_file {
        items = items.push(
            button(text("Change Position").size(12.5).color(p.text))
                .width(Length::Fill)
                .padding([6, 10])
                .on_press(Message::StartChangePosition)
                .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
        );
    }

    if menu.is_pending && !missing_file {
        items = items.push(
            button(
                row![
                    super::tint_svg(&state.icons.reload, 13.0, p.yellow_text),
                    text("Retry Download").size(12.5).color(p.text),
                ]
                .spacing(8)
                .align_y(Vertical::Center),
            )
            .width(Length::Fill)
            .padding([6, 10])
            .on_press(Message::RetryDownloadFromMenu)
            .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
        );
    }

    if can_queue_push {
        let (icon, color, label) = if is_queued_for_push {
            (&state.icons.x, p.orange_text, "Unqueue for Push")
        } else {
            (&state.icons.plus, p.green_text, "Queue for Push")
        };
        items = items.push(
            button(
                row![
                    super::tint_svg(icon, 13.0, color),
                    text(label).size(12.5).color(p.text),
                ]
                .spacing(8)
                .align_y(Vertical::Center),
            )
            .width(Length::Fill)
            .padding([6, 10])
            .on_press(Message::QueueTrackForPushFromMenu)
            .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
        );
    }

    if !missing_file {
        items = items.push(
            button(
                row![
                    super::tint_svg(&state.icons.trash, 13.0, p.red_text),
                    text("Delete Song").size(12.5).color(p.red_text),
                ]
                .spacing(8)
                .align_y(Vertical::Center),
            )
            .width(Length::Fill)
            .padding([6, 10])
            .on_press(Message::DeleteTrackFromMenu)
            .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
        );
    }

    let card = opaque(
        container(items)
            .width(menu_w)
            .padding(6)
            .style(move |_| style::context_menu_card(p)),
    );

    let positioned = container(card).padding(Padding {
        top: y,
        left: x,
        right: 0.0,
        bottom: 0.0,
    });

    let backdrop = mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
        .on_press(Message::CloseTrackContextMenu)
        .on_right_press(Message::CloseTrackContextMenu);

    iced::widget::stack![backdrop, positioned].into()
}

pub fn view_drag_ghost<'a>(
    state: &'a AppState,
    drag: &'a super::DragTrack,
) -> Element<'a, Message> {
    let p = state.palette();
    let x = (state.cursor_pos.0 + 14.0).clamp(0.0, (state.window_width - 240.0).max(0.0));
    let y = (state.cursor_pos.1 + 10.0).clamp(0.0, (state.window_height - 40.0).max(0.0));
    let pill = container(text(truncate_title(&drag.title, 30)).size(12).color(p.text))
        .padding([4, 9])
        .style(move |_| style::context_menu_card(p));
    container(pill)
        .padding(Padding {
            top: y,
            left: x,
            right: 0.0,
            bottom: 0.0,
        })
        .into()
}

pub fn view_add_song_modal<'a>(
    state: &'a AppState,
    modal: &'a super::AddSongModal,
) -> Element<'a, Message> {
    let p = state.palette();
    let target_desc = format!(
        "Insert into \"{}\" at position #{}",
        modal.section_name,
        modal.item_idx + 1
    );

    let input = text_input("Paste video ID or URL (e.g. test_vid_001)", &modal.input)
        .on_input(Message::AddSongInputChanged)
        .on_submit(Message::SubmitAddSong)
        .padding([8, 11])
        .size(13)
        .style(move |_, s| style::search_input(p, s));

    let mut content = column![
        text("Add Song").size(18).color(p.text),
        text(target_desc).size(12).color(p.muted),
        mouse_area(input).on_right_press(Message::PasteInto(super::PasteTarget::AddSong)),
    ]
    .spacing(10);

    if let Some(err) = &modal.error {
        content = content.push(text(err).size(12).color(p.red_text));
    }

    content = content.push(
        row![
            space::horizontal(),
            button(text("Cancel").size(12).color(p.muted))
                .padding([7, 14])
                .on_press(Message::CloseAddSongModal)
                .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
            button(
                text(if modal.submitting { "Adding..." } else { "Add Song" })
                    .size(12)
                    .color(p.primary_text),
            )
            .padding([7, 16])
            .on_press_maybe(
                (!modal.submitting && !modal.input.trim().is_empty())
                    .then_some(Message::SubmitAddSong)
            )
            .style(move |_, s| style::primary_button(p, matches!(s, button::Status::Hovered))),
        ]
        .spacing(8),
    );

    opaque(
        container(content)
            .width(440)
            .padding(20)
            .style(move |_| style::modal_card(p)),
    )
    .into()
}

pub fn push_status_pill<'a>(state: &'a AppState, p: style::Palette) -> Element<'a, Message> {
    let Some(pl) = state.playlists.get(state.active_pl) else {
        return space().width(0).into();
    };
    let live_preview = state
        .push_preview
        .as_ref()
        .filter(|pr| pr.playlist == pl.name)
        .cloned();
    let is_read_only = state
        .cfg
        .playlists
        .get(state.active_pl)
        .is_some_and(|cfg_pl| cfg_pl.source_of_truth == crate::config::SourceOfTruth::Remote);
    let preview_opt = live_preview.or_else(|| {
        if pl.cached_tracks.iter().all(|t| t.archived) {
            None
        } else {
            Some(crate::push::preview_from_snapshot(
                &pl.name,
                &pl.cached_tracks,
                &pl.doc,
                !is_read_only,
            ))
        }
    });
    let (push_icon, dot_color) = if is_read_only {
        (&state.icons.git_pr_closed, p.text)
    } else if state.push_executing {
        (&state.icons.git_pr, p.yellow_text)
    } else if pl.file_missing || !pl.md_path.is_file() {
        (&state.icons.git_branch_x, p.dim)
    } else if let Some(pr) = &preview_opt {
        if !pr.to_add.is_empty() || !pr.to_delete.is_empty() {
            (&state.icons.git_pr, p.red_text)
        } else if pr.reorder_moves > 0 {
            (&state.icons.git_pr, p.yellow_text)
        } else {
            (&state.icons.git_branch_check, p.green_text)
        }
    } else {
        (&state.icons.git_compare, p.dim)
    };

    let push_icon_el = super::tint_svg(push_icon, 13.5, dot_color);

    let mut content_row = row![push_icon_el].spacing(6).align_y(Vertical::Center);
    if is_read_only {
        content_row = content_row.push(
            text("Read-only")
                .size(11.5)
                .color(p.text)
                .wrapping(text::Wrapping::None),
        );
    } else if state.push_executing {
        content_row = content_row.push(
            text("Pushing...")
                .size(11.5)
                .color(p.yellow_text)
                .wrapping(text::Wrapping::None),
        );
    } else if pl.file_missing || !pl.md_path.is_file() {
        content_row = content_row.push(
            text("Missing")
                .size(11.5)
                .color(p.dim)
                .wrapping(text::Wrapping::None),
        );
    } else if let Some(pr) = &preview_opt {
        let mut parts: Vec<(String, Color)> = Vec::new();
        if !pr.to_add.is_empty() {
            parts.push((format!("+{}", pr.to_add.len()), p.green_text));
        }
        if !pr.to_delete.is_empty() {
            parts.push((format!("-{}", pr.to_delete.len()), p.red_text));
        }
        if pr.reorder_moves > 0 {
            parts.push((format!("~{}", pr.reorder_moves), p.yellow_text));
        }
        if parts.is_empty() {
            content_row = content_row.push(
                text("Synced")
                    .size(11.5)
                    .color(p.text)
                    .wrapping(text::Wrapping::None),
            );
        } else {
            let mut sym_row = Row::new().spacing(0).align_y(Vertical::Center);
            for (idx, (tok, col)) in parts.into_iter().enumerate() {
                if idx > 0 {
                    sym_row = sym_row.push(
                        text(",")
                            .size(11.5)
                            .font(state.mono_font)
                            .color(p.dim)
                            .wrapping(text::Wrapping::None),
                    );
                }
                sym_row = sym_row.push(
                    text(tok)
                        .size(11.5)
                        .font(state.mono_font)
                        .color(col)
                        .wrapping(text::Wrapping::None),
                );
            }
            content_row = content_row.push(sym_row);
        }
    } else if state.push_warning.is_some() {
        content_row = content_row.push(
            text("Push issue")
                .size(11.5)
                .color(p.yellow_text)
                .wrapping(text::Wrapping::None),
        );
    } else {
        content_row = content_row.push(
            text("Push")
                .size(11.5)
                .color(p.text)
                .wrapping(text::Wrapping::None),
        );
    }

    let inner = button(
        container(content_row)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .clip(true),
    )
    .width(Length::Fill)
    .height(22)
    .padding([0, 8])
    .on_press_maybe(
        (!pl.file_missing && pl.md_path.is_file()).then_some(Message::OpenPushModal),
    )
    .style(move |_, s| {
        style::segment_button(
            p,
            false,
            !pl.file_missing && pl.md_path.is_file() && matches!(s, button::Status::Hovered),
        )
    });

    container(inner)
        .width(Length::Fill)
        .height(28)
        .padding(2)
        .center_y(28)
        .style(move |_| style::search_box(p))
        .into()
}

fn diffstat_squares<'a>(
    adds: usize,
    deletes: usize,
    moves: usize,
    p: style::Palette,
) -> Element<'a, Message> {
    let total = adds + deletes + moves;
    let slots = 5usize;
    let mut colors = Vec::with_capacity(slots);
    if total == 0 {
        colors.resize(slots, p.border_strong);
    } else {
        let g = ((adds * slots + total / 2) / total).min(slots);
        let r = ((deletes * slots + total / 2) / total).min(slots - g);
        let y = ((moves * slots + total / 2) / total).min(slots - g - r);
        for _ in 0..g {
            colors.push(p.green_text);
        }
        for _ in 0..r {
            colors.push(p.red_text);
        }
        for _ in 0..y {
            colors.push(p.yellow_text);
        }
        while colors.len() < slots {
            colors.push(p.border_strong);
        }
    }
    let mut sq_row = Row::new().spacing(2).align_y(Vertical::Center);
    for c in colors {
        sq_row = sq_row.push(container(space()).width(8).height(8).style(move |_| {
            iced::widget::container::Style {
                background: Some(iced::Background::Color(c)),
                border: iced::Border {
                    radius: iced::border::Radius::from(2.0),
                    ..Default::default()
                },
                ..Default::default()
            }
        }));
    }
    sq_row.into()
}

fn diff_row_colors(
    kind: DiffKind,
    light_mode: bool,
    p: style::Palette,
) -> (Color, Color, &'static str, Color) {
    match kind {
        DiffKind::Hunk => {
            let (gb, bb, tc) = if light_mode {
                (
                    Color::from_rgba(0.035, 0.412, 0.855, 0.14),
                    Color::from_rgba(0.035, 0.412, 0.855, 0.08),
                    Color::from_rgb8(9, 105, 218),
                )
            } else {
                (
                    Color::from_rgba(0.220, 0.545, 0.992, 0.18),
                    Color::from_rgba(0.220, 0.545, 0.992, 0.10),
                    Color::from_rgb8(121, 192, 255),
                )
            };
            (gb, bb, "··", tc)
        }
        DiffKind::Delete => {
            let (gb, bb) = if light_mode {
                (
                    Color::from_rgba(1.0, 0.506, 0.510, 0.34),
                    Color::from_rgba(1.0, 0.922, 0.914, 0.95),
                )
            } else {
                (
                    Color::from_rgba(0.973, 0.318, 0.286, 0.26),
                    Color::from_rgba(0.973, 0.318, 0.286, 0.14),
                )
            };
            (gb, bb, "-", p.red_text)
        }
        DiffKind::Add => {
            let (gb, bb) = if light_mode {
                (
                    Color::from_rgba(0.671, 0.949, 0.737, 0.48),
                    Color::from_rgba(0.902, 1.0, 0.925, 0.95),
                )
            } else {
                (
                    Color::from_rgba(0.180, 0.627, 0.263, 0.26),
                    Color::from_rgba(0.180, 0.627, 0.263, 0.14),
                )
            };
            (gb, bb, "+", p.green_text)
        }
        DiffKind::Move => {
            let (gb, bb) = if light_mode {
                (
                    Color::from_rgba(1.0, 0.878, 0.541, 0.50),
                    Color::from_rgba(1.0, 0.973, 0.773, 0.95),
                )
            } else {
                (
                    Color::from_rgba(0.824, 0.600, 0.133, 0.26),
                    Color::from_rgba(0.824, 0.600, 0.133, 0.14),
                )
            };
            (gb, bb, "~", p.yellow_text)
        }
        DiffKind::Context => (Color::TRANSPARENT, Color::TRANSPARENT, " ", p.dim),
    }
}

fn diff_gutter_row(
    row_data: &DiffLine,
    mono: iced::Font,
    light_mode: bool,
    p: style::Palette,
) -> Element<'static, Message> {
    let (gutter_bg, _, marker, marker_color) = diff_row_colors(row_data.kind, light_mode, p);
    let num_color = if row_data.kind == DiffKind::Context {
        p.dim
    } else {
        p.muted
    };

    if row_data.kind == DiffKind::Hunk {
        return container(
            row![
                container(text(marker).size(11.0).font(mono).color(marker_color))
                    .width(84)
                    .align_x(Horizontal::Center),
                space().width(20),
            ]
            .align_y(Vertical::Center),
        )
        .height(CODE_LINE_H)
        .align_y(Vertical::Center)
        .style(move |_| style::pane_bg(gutter_bg))
        .into();
    }

    let old_str = row_data
        .old_num
        .map(|n| n.to_string())
        .unwrap_or_default();
    let new_str = row_data
        .new_num
        .map(|n| n.to_string())
        .unwrap_or_default();

    let num_cell = |val: String| {
        container(text(val).size(11.0).font(mono).color(num_color))
            .width(42)
            .padding([0, 6])
            .align_x(Horizontal::Right)
            .align_y(Vertical::Center)
    };

    container(
        row![
            num_cell(old_str),
            num_cell(new_str),
            container(text(marker).size(12.0).font(mono).color(marker_color))
                .width(20)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center),
        ]
        .align_y(Vertical::Center),
    )
    .height(CODE_LINE_H)
    .align_y(Vertical::Center)
    .style(move |_| style::pane_bg(gutter_bg))
    .into()
}

pub fn view_push_diff_modal<'a>(
    state: &'a AppState,
    modal: &'a super::PushModal,
) -> Element<'a, Message> {
    let p = state.palette();
    let mono = state.mono_font;
    let light_mode = state.settings.light_mode;

    let (pl_name, file_label) = match state.playlists.get(state.active_pl) {
        Some(pl) => {
            let rel = pl
                .md_path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| format!("playlists/{n}"))
                .unwrap_or_else(|| pl.md_path.display().to_string());
            (pl.name.as_str(), rel)
        }
        None => ("Playlist", "playlist.md".to_string()),
    };

    let is_read_only = state
        .cfg
        .playlists
        .get(state.active_pl)
        .is_some_and(|c| c.source_of_truth == crate::config::SourceOfTruth::Remote);
    let display_preview = modal.preview.as_ref().map(|pr| {
        if is_read_only {
            crate::push::invert_for_pull(pr)
        } else {
            pr.clone()
        }
    });
    let adds = display_preview.as_ref().map_or(0, |pr| pr.to_add.len());
    let dels = display_preview.as_ref().map_or(0, |pr| pr.to_delete.len());
    let moves = display_preview.as_ref().map_or(0, |pr| pr.reorder_moves);
    let has_changes = adds > 0 || dels > 0 || moves > 0;

    let status_sub = if modal.loading && display_preview.is_none() {
        "Comparing local playlist with YouTube...".to_string()
    } else if let Some(pr) = &display_preview {
        let suffix = if modal.loading { " · refreshing..." } else { "" };
        format!(
            "{} local · {} remote{suffix}",
            pr.local_count, pr.remote_count
        )
    } else {
        "Refresh required".to_string()
    };

    let source_of_truth = state
        .playlists
        .get(state.active_pl)
        .and_then(|pl| crate::config::find_playlist(&state.cfg, &pl.name))
        .map(|c| c.source_of_truth)
        .unwrap_or(crate::config::SourceOfTruth::Remote);
    let top_bar = container(
        row![
            container(
                text(status_sub)
                    .size(11)
                    .color(p.dim)
                    .wrapping(text::Wrapping::None),
            )
            .clip(true),
            space::horizontal(),
        ]
        .spacing(10)
        .align_y(Vertical::Center),
    )
    .padding(Padding {
        top: 10.0,
        right: 14.0,
        bottom: 0.0,
        left: 0.0,
    });

    let can_push = has_changes && !modal.loading && !modal.executing && !is_read_only;
    let push_fg = if can_push { p.primary_text } else { p.dim };
    let modal_title = if is_read_only {
        format!("Pull Review · {pl_name}")
    } else {
        format!("Push Review · {pl_name}")
    };
    let mut action_bar = row![
        text(modal_title).size(12.5).font(mono).color(p.text),
        space::horizontal(),
        button(
            text(if modal.executing {
                "Hide"
            } else if modal.progress.is_some() {
                "Close"
            } else {
                "Cancel"
            })
            .size(11.5)
            .color(p.muted),
        )
        .padding([5, 10])
        .on_press(Message::ClosePushModal)
        .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
        button(
            text(if modal.loading { "Refreshing..." } else { "Refresh" })
                .size(11.5)
                .color(p.muted),
        )
        .padding([5, 10])
        .on_press_maybe((!modal.loading && !modal.executing).then_some(Message::PreviewPush))
        .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
    ]
    .spacing(8)
    .align_y(Vertical::Center);
    if !is_read_only {
        action_bar = action_bar.push(
            button(
                row![
                    super::tint_svg(&state.icons.git_pr, 13.0, push_fg),
                    text(if modal.executing { "Pushing..." } else { "Push Changes" })
                        .size(12)
                        .color(push_fg),
                ]
                .spacing(6)
                .align_y(Vertical::Center),
            )
            .padding([5, 12])
            .on_press_maybe(can_push.then_some(Message::ExecutePush))
            .style(move |_, s| {
                if can_push {
                    style::primary_button(p, matches!(s, button::Status::Hovered))
                } else {
                    style::soft_button(p, false)
                }
            }),
        );
    }

    let mut stat_row = row![
        text(format!("+{adds}"))
            .size(11.5)
            .font(mono)
            .color(p.green_text),
        text(format!("-{dels}"))
            .size(11.5)
            .font(mono)
            .color(p.red_text),
    ]
    .spacing(8)
    .align_y(Vertical::Center);
    if moves > 0 {
        stat_row = stat_row.push(
            text(format!("~{moves}"))
                .size(11.5)
                .font(mono)
                .color(p.yellow_text),
        );
    }
    stat_row = stat_row.push(diffstat_squares(adds, dels, moves, p));

    let mut file_header_row = row![text(file_label).size(12.5).font(mono).color(p.text)]
        .spacing(12)
        .align_y(Vertical::Center);
    let header_hint = match source_of_truth {
        crate::config::SourceOfTruth::Remote => super::copy::PULL_REVIEW_HINT,
        crate::config::SourceOfTruth::Both => super::copy::PUSH_BOTH_HINT,
        crate::config::SourceOfTruth::Local => super::copy::PUSH_ONLY_HINT,
    };
    file_header_row = file_header_row.push(
        container(
            text(header_hint)
                .size(11)
                .color(p.dim)
                .wrapping(text::Wrapping::None),
        )
        .clip(true),
    );
    file_header_row = file_header_row.push(space::horizontal());
    if display_preview.is_some() {
        file_header_row = file_header_row.push(stat_row);
    }

    let file_header = container(file_header_row)
        .width(Length::Fill)
        .padding([9, 14])
        .style(move |_| iced::widget::container::Style {
            background: Some(iced::Background::Color(p.tray_bg)),
            border: iced::Border {
                radius: iced::border::Radius {
                    top_left: 7.0,
                    top_right: 7.0,
                    bottom_left: 0.0,
                    bottom_right: 0.0,
                },
                ..Default::default()
            },
            ..Default::default()
        });

    let diff_body: Element<'_, Message> = if let Some(pr) = &display_preview {
        if pr.diff_lines.is_empty() {
            container(
                text("No diff - YouTube matches your local Markdown file.")
                    .size(12.5)
                    .font(mono)
                    .color(p.muted),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .padding([20, 16])
            .into()
        } else {
            let max_chars = pr
                .diff_lines
                .iter()
                .map(|l| l.text.chars().count())
                .max()
                .unwrap_or(0);
            let (rail_w, sections_w) = state.clamped_pane_widths();
            let avail_w = (state.window_width - rail_w - sections_w - 86.0).max(400.0);
            // Explicit width prevents Iced `stack!` inside horizontal scroll from collapsing `bg_stripes` + `diff_editor` to 0px.
            let diff_w = (max_chars as f32 * 7.6 + 40.0).max(avail_w);

            let mut gutter_col = Column::new().spacing(0).padding(Padding {
                top: CODE_VPAD,
                right: 0.0,
                bottom: CODE_VPAD,
                left: 0.0,
            });
            let mut bg_stripes = Column::new().spacing(0).width(diff_w).padding(Padding {
                top: CODE_VPAD,
                right: 0.0,
                bottom: CODE_VPAD,
                left: 0.0,
            });
            let mut kinds = Vec::with_capacity(pr.diff_lines.len());
            for line in &pr.diff_lines {
                kinds.push(line.kind);
                gutter_col = gutter_col.push(diff_gutter_row(line, mono, light_mode, p));
                let (_, body_bg, _, _) = diff_row_colors(line.kind, light_mode, p);
                bg_stripes = bg_stripes.push(
                    container(space())
                        .width(diff_w)
                        .height(CODE_LINE_H)
                        .style(move |_| style::pane_bg(body_bg)),
                );
            }

            let gutter = row![
                gutter_col,
                rule::vertical(1).style(move |_| style::divider_rule(p)),
            ]
            .height(Length::Shrink);

            let diff_pad = Padding {
                top: CODE_VPAD,
                right: 12.0,
                bottom: CODE_VPAD,
                left: 10.0,
            };
            let diff_editor = text_editor(&state.push_diff_editor)
                .on_action(Message::PushDiffAction)
                .highlight_with::<PushDiffHighlighter>(
                    PushDiffSettings {
                        kinds,
                        query: state.query.clone(),
                    },
                    |tok, theme| {
                        let light_mode = matches!(theme, iced::Theme::Light);
                        tok.to_format(iced::Font::MONOSPACE, light_mode)
                    },
                )
                .font(mono)
                .size(12.5)
                .line_height(text::LineHeight::Absolute(Pixels(CODE_LINE_H)))
                .wrapping(text::Wrapping::None)
                .width(diff_w)
                .height(Length::Shrink)
                .padding(diff_pad)
                .style(move |_, _| style::transparent_code_editor(p));

            let match_overlay = super::search_overlay::SearchHighlightOverlay::new(
                &state.push_diff_editor,
                &state.query,
                state.push_diff_rev,
                mono,
                12.5,
                CODE_LINE_H,
                diff_pad,
                style::SELECTION_COLOR,
                state.push_diff_dragging,
                Some(Message::PushDiffAction),
            );

            let code_layer: Element<'_, Message> =
                container(stack![bg_stripes, match_overlay, diff_editor])
                    .width(diff_w)
                    .into();
            line_numbered_scroll(
                p,
                state.push_diff_scroll_id.clone(),
                gutter.into(),
                code_layer,
                None,
                false,
            )
        }
    } else if modal.loading {
        container(
            text("Fetching live YouTube playlist state...")
                .size(12.5)
                .font(mono)
                .color(p.dim),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding([20, 16])
        .into()
    } else {
        container(
            text(super::copy::DIFF_NEEDS_REFRESH)
                .size(12.5)
                .font(mono)
                .color(p.dim),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding([20, 16])
        .into()
    };

    let file_card = container(
        column![
            file_header,
            rule::horizontal(1).style(move |_| style::divider_rule(p)),
            container(diff_body)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| iced::widget::container::Style {
                    background: Some(iced::Background::Color(p.tray_bg)),
                    border: iced::Border {
                        radius: iced::border::Radius {
                            top_left: 0.0,
                            top_right: 0.0,
                            bottom_left: 7.0,
                            bottom_right: 7.0,
                        },
                        ..Default::default()
                    },
                    ..Default::default()
                }),
        ]
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(1)
    .style(move |_| iced::widget::container::Style {
        background: Some(iced::Background::Color(p.tray_bg)),
        border: iced::Border {
            radius: iced::border::Radius::from(8.0),
            width: 1.0,
            color: p.border_strong,
        },
        ..Default::default()
    });

    let mut page = column![top_bar, action_bar]
        .spacing(8)
        .width(Length::Fill)
        .height(Length::Fill);

    if let Some(prog) = &modal.progress {
        let banner_color = if modal.executing {
            p.yellow_text
        } else {
            p.green_text
        };
        page = page.push(
            container(
                text(prog.trim())
                    .size(11.5)
                    .font(mono)
                    .color(banner_color)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .padding([6, 12])
            .clip(true)
            .style(move |_| style::panel(p, p.tray_bg, 6.0)),
        );
    }
    if let Some(err) = &modal.error {
        page = page.push(
            container(text(err).size(12).color(p.red_text))
                .width(Length::Fill)
                .padding([6, 12])
                .style(move |_| style::panel(p, p.tray_bg, 6.0)),
        );
    }
    page = page.push(file_card);

    container(page)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 12.0,
            left: 0.0,
        })
        .into()
}
