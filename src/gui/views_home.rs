//! Playlists homepage grid and Add Playlist screen.

use super::style;
use super::{AppState, Message, NavPage};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, button, column, container, image, mouse_area, row, rule, scrollable, space,
    stack, svg, text, text_input,
};
use iced::{ContentFit, Element, Length, Padding};

pub fn view_playlists_home(state: &AppState) -> Element<'_, Message> {
    let p = state.palette();
    let header = row![
        column![
            text("Playlists")
                .size(22)
                .font(style::bold_font())
                .color(p.text),
            text(format!("{} playlist(s)", state.playlists.len()))
                .size(12)
                .color(p.muted),
        ]
        .spacing(3),
        space::horizontal(),
    ]
    .spacing(8)
    .align_y(Vertical::Center);

    let q = state.query.trim().to_lowercase();
    let visible: Vec<(usize, &super::LoadedPlaylist)> = state
        .playlists
        .iter()
        .enumerate()
        .filter(|(_, pl)| {
            q.is_empty()
                || pl.title().to_lowercase().contains(&q)
                || pl.name.to_lowercase().contains(&q)
                || pl.owner_name.to_lowercase().contains(&q)
        })
        .collect();

    if state.playlists.is_empty() {
        let empty = container(
            column![
                svg(state.icons.error_icon.clone()).width(140).height(140),
                text("No playlists connected yet.").size(24).color(p.muted),
                button(text("+ Add Playlist").size(16).color(p.primary_text))
                    .padding([11, 24])
                    .on_press(Message::SelectPage(NavPage::AddPlaylist))
                    .style(move |_, s| style::primary_button(p, matches!(s, button::Status::Hovered))),
            ]
            .spacing(18)
            .align_x(Horizontal::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill);

        let top_header = container(header)
            .width(Length::Fill)
            .padding(Padding {
                top: 22.0,
                right: 26.0,
                bottom: 0.0,
                left: 26.0,
            });

        return container(stack![empty, top_header])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| style::pane_bg(p.main_bg))
            .into();
    }

    let body: Element<'_, Message> = {
        let mut section_cards: Vec<(usize, usize, &super::LoadedPlaylist, &crate::markdown::Section)> =
            Vec::new();
        for (pl_idx, pl) in state.playlists.iter().enumerate() {
            for (sec_idx, sec) in pl.doc.sections.iter().enumerate() {
                if sec.tracks.is_empty() {
                    continue;
                }
                if q.is_empty()
                    || sec.title.to_lowercase().contains(&q)
                    || pl.title().to_lowercase().contains(&q)
                    || pl.name.to_lowercase().contains(&q)
                {
                    section_cards.push((pl_idx, sec_idx, pl, sec));
                }
            }
        }

        let card_w = 236.0f32;
        let gap = 18.0f32;
        let avail_w = (state.window_width - state.rail_width - 60.0).max(card_w);
        let cols = (((avail_w + gap) / (card_w + gap)).floor() as usize).clamp(1, 4);

        let mut grid_rows = Column::new()
            .spacing(16)
            .width(Length::Fill)
            .padding(Padding {
                top: 4.0,
                right: 12.0,
                bottom: 14.0,
                left: 0.0,
            });

        if !visible.is_empty() {
            if !section_cards.is_empty() {
                grid_rows = grid_rows.push(text("Playlists").size(11.5).color(p.dim));
            }
            for slice in visible.chunks(cols) {
                let mut cards_row = Row::new().spacing(gap).align_y(Vertical::Top);
                for &(idx, pl) in slice {
                    cards_row = cards_row.push(view_home_playlist_card(state, p, idx, pl));
                }
                // Center each row so 1, 2, 3, or uneven counts stay visually balanced.
                grid_rows = grid_rows.push(
                    container(cards_row)
                        .width(Length::Fill)
                        .center_x(Length::Fill),
                );
            }
        }

        if !section_cards.is_empty() {
            if !visible.is_empty() {
                grid_rows = grid_rows.push(
                    container(rule::horizontal(1).style(move |_| style::divider_rule(p)))
                        .padding([6, 0]),
                );
            }
            grid_rows = grid_rows.push(text("Sections").size(11.5).color(p.dim));
            let sec_card_w = 172.0f32;
            let sec_gap = 14.0f32;
            let sec_cols = (((avail_w + sec_gap) / (sec_card_w + sec_gap)).floor() as usize).clamp(1, 6);
            for slice in section_cards.chunks(sec_cols) {
                let mut sec_row = Row::new().spacing(sec_gap).align_y(Vertical::Top);
                for &(pl_idx, sec_idx, pl, sec) in slice {
                    sec_row = sec_row.push(view_home_section_card(state, p, pl_idx, sec_idx, pl, sec));
                }
                grid_rows = grid_rows.push(
                    container(sec_row)
                        .width(Length::Fill)
                        .center_x(Length::Fill),
                );
            }
        }

        if visible.is_empty() && section_cards.is_empty() {
            grid_rows = grid_rows.push(
                container(text("No matching playlists or sections.").size(13).color(p.muted))
                    .width(Length::Fill)
                    .padding([28, 0])
                    .center_x(Length::Fill),
            );
        }

        scrollable(grid_rows)
            .id(state.home_scroll_id.clone())
            .on_scroll(|vp| {
                Message::Scrolled(super::ScrollTarget::Home, vp.absolute_offset().y)
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(6).scroller_width(6),
            ))
            .style(move |t, s| style::clean_scrollbar(p, t, s))
            .into()
    };

    container(column![header, body].spacing(18).height(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 22.0,
            right: 26.0,
            bottom: 0.0,
            left: 26.0,
        })
        .style(move |_| style::pane_bg(p.main_bg))
        .into()
}

fn view_home_playlist_card<'a>(
    state: &'a AppState,
    p: style::Palette,
    idx: usize,
    pl: &'a super::LoadedPlaylist,
) -> Element<'a, Message> {
    let total = pl.total_count();
    let downloaded = pl
        .doc
        .all_tracks()
        .iter()
        .filter(|t| {
            super::views_tracks::track_status_for(state, pl, t)
                == super::persist::StatusFilter::Downloaded
        })
        .count();

    let thumb: Element<'_, Message> = match &pl.cover_handle {
        Some(handle) => image(handle.clone())
            .width(224)
            .height(126)
            .border_radius(10.0)
            .content_fit(ContentFit::Cover)
            .into(),
        None => container(text("No Artwork").size(12).color(p.dim))
            .width(224)
            .height(126)
            .center_x(224)
            .center_y(126)
            .style(move |_| style::panel(p, p.tray_bg, 10.0))
            .into(),
    };

    let mut meta = Column::new()
        .push(thumb)
        .push(
            container(super::views_tracks::ellipsis_text(pl.title(), 13.5, p.text))
                .width(224)
                .clip(true),
        )
        .push(
            container(super::views_tracks::ellipsis_text(
                format!("{total} tracks · {downloaded} downloaded"),
                11.5,
                p.muted,
            ))
            .width(224)
            .clip(true),
        )
        .spacing(4);

    let editors_text = pl.editors_label();
    if state.gui_cfg.show_playlist_owner && !editors_text.is_empty() {
        let mut owner_row = Row::new().spacing(4).align_y(Vertical::Center);
        if !pl.editors.is_empty() {
            for ed in &pl.editors {
                if let Some(av) = &ed.avatar_handle {
                    owner_row = owner_row.push(
                        image(av.clone())
                            .width(14)
                            .height(14)
                            .content_fit(ContentFit::Contain),
                    );
                }
            }
        } else if let Some(av) = &pl.avatar_handle {
            owner_row = owner_row.push(
                image(av.clone())
                    .width(14)
                    .height(14)
                    .content_fit(ContentFit::Contain),
            );
        }
        owner_row = owner_row.push(
            container(super::views_tracks::ellipsis_text(editors_text, 11.0, p.dim))
                .width(Length::Fill)
                .clip(true),
        );
        meta = meta.push(container(owner_row).width(224));
    }

    button(meta)
        .width(236)
        .padding(6)
        .on_press(Message::SelectPlaylist(idx))
        .style(move |_, s| style::grid_card_button(p, false, matches!(s, button::Status::Hovered)))
        .into()
}

fn view_home_section_card<'a>(
    state: &'a AppState,
    p: style::Palette,
    pl_idx: usize,
    sec_idx: usize,
    pl: &'a super::LoadedPlaylist,
    sec: &'a crate::markdown::Section,
) -> Element<'a, Message> {
    let total = sec.tracks.len();
    let downloaded = sec
        .tracks
        .iter()
        .filter(|t| {
            super::views_tracks::track_status_for(state, pl, t)
                == super::persist::StatusFilter::Downloaded
        })
        .count();

    let thumb_handle = sec
        .tracks
        .iter()
        .find_map(|t| state.track_thumbs.get(&t.id))
        .or(pl.cover_handle.as_ref());

    let thumb: Element<'_, Message> = match thumb_handle {
        Some(handle) => image(handle.clone())
            .width(160)
            .height(90)
            .border_radius(8.0)
            .content_fit(ContentFit::Cover)
            .into(),
        None => container(text("Section").size(11).color(p.dim))
            .width(160)
            .height(90)
            .center_x(160)
            .center_y(90)
            .style(move |_| style::panel(p, p.tray_bg, 8.0))
            .into(),
    };

    let meta = Column::new()
        .push(thumb)
        .push(
            container(super::views_tracks::ellipsis_text(&sec.title, 12.5, p.text))
                .width(160)
                .clip(true),
        )
        .push(
            container(super::views_tracks::ellipsis_text(
                format!("{downloaded}/{total} · {}", pl.title()),
                11.0,
                p.muted,
            ))
            .width(160)
            .clip(true),
        )
        .spacing(4);

    button(meta)
        .width(172)
        .padding(6)
        .on_press(Message::SelectPlaylistSection(pl_idx, sec_idx))
        .style(move |_, s| style::grid_card_button(p, false, matches!(s, button::Status::Hovered)))
        .into()
}

pub fn view_add_playlist_page(state: &AppState) -> Element<'_, Message> {
    let p = state.palette();
    let browse_btn = button(
        container(super::tint_svg(&state.icons.folder, 15.0, p.text))
            .width(20)
            .height(20)
            .center_x(20)
            .center_y(20),
    )
    .padding([8, 9])
    .on_press_maybe((!state.busy && !state.picking_file).then_some(Message::PickConnectMdFile))
    .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered)));

    let drag_active = state.file_drag_hovered;
    let input = text_input(
        if drag_active {
            super::copy::ADD_PLAYLIST_DROP_ACTIVE
        } else {
            "Enter YouTube Playlist URL or .md file (path or drag & drop)"
        },
        &state.connect_url,
    )
    .on_input(Message::ConnectUrlChanged)
    .on_submit(Message::SubmitConnect)
    .padding([9, 12])
    .size(13)
    .style(move |_, s| {
        if drag_active {
            text_input::Style {
                background: iced::Background::Color(style::neutral_hover(p)),
                border: iced::Border {
                    color: p.border_strong,
                    width: 1.5,
                    radius: iced::border::Radius::from(7.0),
                },
                icon: p.text,
                placeholder: p.text,
                value: p.text,
                selection: style::SELECTION_COLOR,
            }
        } else {
            style::search_input(p, s)
        }
    });

    let is_local_md = crate::sync::looks_like_local_md_input(&state.connect_url);
    let btn_label = if state.busy {
        "Connecting..."
    } else if !state.daemon_alive || !state.daemon_running {
        "Connect"
    } else if is_local_md && state.connect_source_of_truth == crate::config::SourceOfTruth::Local {
        "Connect & Keep Local"
    } else {
        "Connect & Sync"
    };
    let btn = button(text(btn_label).size(12.5).color(p.primary_text))
        .padding([9, 16])
        .on_press_maybe(
            (!state.busy && !state.connect_url.trim().is_empty()).then_some(Message::SubmitConnect),
        )
        .style(move |_, s| style::primary_button(p, matches!(s, button::Status::Hovered)));

    let mut card_col = column![
        text("Add Playlist").size(20).color(p.text),
        text(super::copy::ADD_PLAYLIST_SUBTITLE)
            .size(12.5)
            .color(p.muted),
        row![
            browse_btn,
            mouse_area(input).on_right_press(Message::PasteInto(super::PasteTarget::ConnectUrl)),
            btn,
        ]
        .spacing(8)
        .align_y(Vertical::Center),
    ]
    .spacing(14);

    if is_local_md {
        let cur = state.connect_source_of_truth;
        let seg = |mode: crate::config::SourceOfTruth, label: &'static str| {
            let active = cur == mode;
            button(
                container(text(label).size(11.5))
                    .width(Length::Fill)
                    .center_x(Length::Fill),
            )
            .width(Length::Fill)
            .padding([6, 8])
            .on_press(Message::SetConnectSourceOfTruth(mode))
            .style(move |_, s| style::segment_button(p, active, matches!(s, button::Status::Hovered)))
        };
        let hint = match cur {
            crate::config::SourceOfTruth::Both => super::copy::ADD_MD_SOURCE_BOTH,
            crate::config::SourceOfTruth::Remote => super::copy::ADD_MD_SOURCE_REMOTE,
            crate::config::SourceOfTruth::Local => super::copy::ADD_MD_SOURCE_LOCAL,
        };
        card_col = card_col.push(
            column![
                text("Source of truth").size(12).color(p.text),
                container(
                    row![
                        seg(crate::config::SourceOfTruth::Both, "Both (Pull & Push)"),
                        seg(crate::config::SourceOfTruth::Remote, "Remote (Read-only)"),
                        seg(crate::config::SourceOfTruth::Local, "Local (Push-only)"),
                    ]
                    .spacing(3),
                )
                .width(Length::Fill)
                .padding(3)
                .style(move |_| style::search_box(p)),
                text(hint).size(11).color(p.dim),
            ]
            .spacing(6),
        );
    }

    card_col = card_col.push(
        text(super::copy::ADD_PLAYLIST_VISIBILITY_TIP)
            .size(11)
            .color(p.dim),
    );

    if let Some(err) = &state.connect_error {
        card_col = card_col.push(text(err).size(12).color(p.red_text));
    }

    let card = container(card_col)
        .padding(24)
        .max_width(620)
        .style(move |_| style::panel(p, p.tray_bg, 10.0));

    container(card)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
}
