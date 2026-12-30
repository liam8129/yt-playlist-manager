//! Top-level GUI shell: left sidebar, resizable content panes, and docked bottom console.

use super::console_view::ConsoleView;
use super::style;
use super::{AppState, DragPane, Message, NavPage, ViewMode};
use super::{views_home, views_pages, views_tracks};
use iced::alignment::Vertical;
use iced::border::Radius;
use iced::mouse;
use iced::widget::{
    Column, button, column, container, image, mouse_area, opaque, row, rule, scrollable, space,
    stack, text, text_input, tooltip,
};
use iced::{Background, Border, Color, ContentFit, Element, Length, Padding, window};

pub fn view_window(state: &AppState, win_id: window::Id) -> Element<'_, Message> {
    let p = state.palette();
    if Some(win_id) == state.console_window {
        wrap_borderless_frame(
            p,
            win_id,
            state.console_maximized,
            view_console_window(state, win_id),
        )
    } else {
        let titlebar = view_titlebar(state, p, win_id);
        // Always render a 1px `Rule` (transparent when hidden) so toggling pane borders is purely visual with zero layout/tree shift.
        let show_borders = state.show_pane_borders;
        let top_sep: Element<'_, Message> = rule::horizontal(1)
            .style(move |_| {
                if show_borders {
                    style::divider_rule(p)
                } else {
                    rule::Style {
                        color: style::chrome_bg(p),
                        radius: Radius::from(0.0),
                        fill_mode: rule::FillMode::Full,
                        snap: true,
                    }
                }
            })
            .into();
        let rail = view_rail(state, p, win_id);
        let mut rail_ma = mouse_area(rail);
        if state.moving_track.is_some() {
            rail_ma = rail_ma.on_press(Message::CancelChangePosition);
        }
        let rail_el: Element<'_, Message> = rail_ma.into();
        let right_col = column![titlebar, top_sep, view(state)]
            .width(Length::Fill)
            .height(Length::Fill);
        let body: Element<'_, Message> = row![rail_el, right_col]
            .width(Length::Fill)
            .height(Length::Fill)
            .into();

        // Keep menus and drag ghosts at window root so cursor coordinates match 1:1.
        // Wrap empty slots in `container` so `Stack::push` never drops `is_void()` elements and shifts sibling indices.
        let no_slot = || -> Element<'_, Message> { container(space()).width(0).height(0).into() };
        let has_modal = state.add_song_modal.is_some()
            || state.delete_playlist_modal.is_some()
            || state.rebuild_playlist_modal.is_some()
            || state.migrate_paths_modal.is_some();

        let drag_slot: Element<'_, Message> = if !has_modal {
            if let Some(drag) = state.drag_track.as_ref().filter(|d| d.active) {
                views_tracks::view_drag_ghost(state, drag)
            } else if let Some(dp) = state.drag_playlist.as_ref().filter(|d| d.active) {
                view_playlist_drag_ghost(state, p, dp)
            } else {
                no_slot()
            }
        } else {
            no_slot()
        };

        let menu_slot: Element<'_, Message> = if !has_modal {
            if let Some(menu) = &state.context_menu {
                views_tracks::view_track_context_menu(state, menu)
            } else if let Some(menu) = &state.playlist_context_menu {
                view_playlist_context_menu(state, p, menu)
            } else if let Some(pos) = state.daemon_menu {
                view_daemon_menu(state, p, pos)
            } else {
                no_slot()
            }
        } else {
            no_slot()
        };

        wrap_borderless_frame(
            p,
            win_id,
            state.main_maximized,
            stack![body, drag_slot, menu_slot].into(),
        )
    }
}

pub fn view(state: &AppState) -> Element<'_, Message> {
    let p = state.palette();

    let has_existing_content = !state.playlists.is_empty() || !state.downloaded_ids.is_empty();
    let show_deps_gate = !state.boot_loading
        && state.page != NavPage::Settings
        && !has_existing_content
        && !state.deps_prompt_dismissed
        && (state.tool_report.ytdlp.is_none()
            || state.tool_report.ffmpeg.is_none()
            || state.tool_report.firefox.is_none()
            || state.tool_report.js_runtime.is_none());

    let content: Element<'_, Message> = if state.boot_loading {
        container(space())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| style::pane_bg(p.main_bg))
            .into()
    } else if show_deps_gate {
        views_pages::view_missing_dependencies_page(state)
    } else {
        match state.page {
            NavPage::PlaylistsHome => views_home::view_playlists_home(state),
            NavPage::PlaylistDetail => views_tracks::view_playlists_workspace(state),
            NavPage::AddPlaylist => views_home::view_add_playlist_page(state),
            NavPage::Push => views_pages::view_push_page(state),
            NavPage::Settings => views_pages::view_settings_page(state),
        }
    };

    let show_docked = state.gui_cfg.console_mode == "in_app"
        && state.console_open
        && state.console_window.is_none();
    let docked_h = if show_docked {
        state.console_height + 12.0
    } else {
        0.0
    };

    let base_work: Element<'_, Message> = column![
        content,
        container(space()).width(Length::Fill).height(docked_h),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into();

    // Wrap empty slots in `container` so `Stack::push` never drops `is_void()` elements and resets console scroll state.
    let no_slot = || -> Element<'_, Message> { container(space()).width(0).height(0).into() };

    let full_modal = state.add_song_modal.is_some()
        || state.delete_playlist_modal.is_some()
        || state.rebuild_playlist_modal.is_some()
        || state.migrate_paths_modal.is_some();
    let other_modal = state.add_song_modal.is_some()
        || state.delete_playlist_modal.is_some()
        || state.rebuild_playlist_modal.is_some();
    let pl_settings_pl = (state.page == NavPage::PlaylistDetail
        && state.is_active_pl_settings_open()
        && !other_modal)
        .then(|| state.playlists.get(state.active_pl))
        .flatten();
    let (_, sections_w) = state.clamped_pane_widths();
    let songs_left = sections_w + 6.0;

    let pl_settings_slot: Element<'_, Message> = if let Some(pl) = pl_settings_pl {
        let pl_bg = container(
            mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
                .on_press(Message::CancelInteractive),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: docked_h,
            left: songs_left,
        });
        let card = mouse_area(
            container(views_pages::view_playlist_settings_panel(state, p, pl))
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(Padding {
                    top: 16.0,
                    right: 18.0,
                    bottom: 10.0,
                    left: 18.0,
                })
                .style(move |_| iced::widget::container::Style {
                    background: Some(iced::Background::Color(p.main_bg)),
                    border: iced::Border {
                        color: p.border_strong,
                        width: 1.0,
                        radius: iced::border::Radius::from(10.0),
                    },
                    shadow: iced::Shadow {
                        color: iced::Color::from_rgba(0.0, 0.0, 0.0, 0.72),
                        offset: iced::Vector::new(0.0, 12.0),
                        blur_radius: 36.0,
                    },
                    ..Default::default()
                }),
        )
        .on_press(Message::Ignore)
        .on_right_press(Message::Ignore)
        .on_scroll(|_| Message::Ignore);
        let pl_card = container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 24.0,
                right: 28.0,
                bottom: docked_h + 24.0,
                left: songs_left + 28.0,
            });
        stack![pl_bg, pl_card].into()
    } else {
        no_slot()
    };

    let backdrop_slot: Element<'_, Message> = if full_modal {
        let on_dismiss = if state.migrate_paths_modal.is_some() {
            Message::CancelMigratePaths
        } else {
            Message::CancelInteractive
        };
        mouse_area(
            container(space())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| style::modal_backdrop(p)),
        )
        .on_press(on_dismiss)
        .into()
    } else {
        no_slot()
    };

    let modal_slot: Element<'_, Message> = if full_modal {
        let modal_card_el: Element<'_, Message> = if let Some(modal) = &state.add_song_modal {
            views_tracks::view_add_song_modal(state, modal)
        } else if let Some(modal) = &state.delete_playlist_modal {
            view_delete_playlist_modal(state, p, modal)
        } else if let Some(modal) = &state.rebuild_playlist_modal {
            view_rebuild_playlist_modal(p, modal)
        } else if let Some(modal) = &state.migrate_paths_modal {
            view_migrate_paths_modal(p, modal)
        } else {
            no_slot()
        };
        let modal_pad = if state.migrate_paths_modal.is_some() && pl_settings_pl.is_some() {
            Padding {
                top: 24.0,
                right: 28.0,
                bottom: docked_h + 24.0,
                left: songs_left + 28.0,
            }
        } else {
            Padding {
                top: 0.0,
                right: 0.0,
                bottom: docked_h,
                left: 0.0,
            }
        };
        container(modal_card_el)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(modal_pad)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
    } else {
        no_slot()
    };

    // Docked console stays above backdrop/modals so dim layer covers margins behind it while staying crisp & interactive.
    let console_slot: Element<'_, Message> = if show_docked {
        let console_raw = view_terminal_tray(state, p);
        let mut console_ma = mouse_area(console_raw);
        if state.moving_track.is_some() {
            console_ma = console_ma.on_press(Message::CancelChangePosition);
        }
        let console_el: Element<'_, Message> = console_ma.into();
        container(console_el)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(Vertical::Bottom)
            .into()
    } else {
        no_slot()
    };

    let snap_slot: Element<'_, Message> = if state.console_snap_hover {
        let dock_h = state.console_height;
        container(
            container(
                container(text("Release to snap Console back").size(13).color(p.text))
                    .width(Length::Fill)
                    .height(dock_h)
                    .center_x(Length::Fill)
                    .center_y(dock_h)
                    .style(move |_| style::console_snap_target(p)),
            )
            .width(Length::Fill)
            .padding(Padding {
                top: 0.0,
                right: 10.0,
                bottom: 10.0,
                left: 10.0,
            }),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Vertical::Bottom)
        .into()
    } else {
        no_slot()
    };

    let work_layers: Vec<Element<'_, Message>> = vec![
        base_work,
        pl_settings_slot,
        backdrop_slot,
        modal_slot,
        console_slot,
        snap_slot,
    ];

    let work_area = container(
        iced::widget::Stack::from_vec(work_layers)
            .width(Length::Fill)
            .height(Length::Fill),
    )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(p.main_bg)),
            text_color: Some(p.text),
            ..Default::default()
        });

    work_area.into()
}

pub fn resize_divider(
    pane: DragPane,
    p: style::Palette,
    show_line: bool,
) -> Element<'static, Message> {
    // Keep `Rule` in the widget tree even when hidden so toggling borders never resets sibling scroll positions.
    let line: Element<'static, Message> = rule::vertical(1)
        .style(move |_| {
            if show_line {
                style::divider_rule(p)
            } else {
                rule::Style {
                    color: iced::Color::TRANSPARENT,
                    radius: Radius::from(0.0),
                    fill_mode: rule::FillMode::Full,
                    snap: true,
                }
            }
        })
        .into();
    mouse_area(
        container(line)
            .width(6)
            .height(Length::Fill)
            .center_x(6),
    )
    .on_press(Message::StartDrag(pane))
    .interaction(mouse::Interaction::ResizingHorizontally)
    .into()
}

fn view_rail(state: &AppState, p: style::Palette, win_id: window::Id) -> Element<'_, Message> {
    let brand_label = format!("• v{}", env!("CARGO_PKG_VERSION"));
    let brand = mouse_area(
        container(
            row![
                container(
                    image(state.logo_handle.clone())
                        .width(20)
                        .height(20)
                        .content_fit(ContentFit::Cover),
                )
                .style(|_| container::Style {
                    border: Border {
                        radius: Radius::from(5.0),
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .clip(true),
                row![
                    text("ypm")
                        .size(13.5)
                        .font(style::bold_font())
                        .color(p.text)
                        .wrapping(text::Wrapping::None),
                    text(brand_label)
                        .size(11.5)
                        .color(p.dim)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(5)
                .align_y(Vertical::Center),
            ]
            .spacing(8)
            .align_y(Vertical::Center),
        )
        .width(Length::Fill)
        .height(42)
        .padding([0, 6])
        .align_y(Vertical::Center),
    )
    .on_press(Message::DragWindow(win_id))
    .on_double_click(Message::MaximizeWindow(win_id));

    let pl_active = state.page == NavPage::PlaylistsHome;
    let st_active = state.page == NavPage::Settings;
    let nav_top = column![rail_icon_btn(
        &state.icons.playlists,
        if pl_active { p.accent_text } else { p.text },
        15.0,
        "Playlists",
        Message::SelectPage(NavPage::PlaylistsHome),
        pl_active,
        p,
    )]
    .spacing(3);
    let daemon_icon = if !state.daemon_alive {
        &state.icons.bolt
    } else if state.daemon_running {
        &state.icons.pause
    } else {
        &state.icons.play
    };
    let daemon_btn: Element<'_, Message> = mouse_area(rail_icon_btn(
        daemon_icon,
        p.text,
        if !state.daemon_alive { 14.0 } else { 12.0 },
        "Daemon",
        Message::OpenDaemonMenu,
        state.daemon_menu.is_some(),
        p,
    ))
    .on_right_press(Message::OpenDaemonMenu)
    .into();
    let nav_bottom = column![
        daemon_btn,
        rail_icon_btn(
            &state.icons.console,
            p.text,
            15.0,
            "Console",
            Message::OpenConsoleSidebar,
            false,
            p,
        ),
        rail_icon_btn(
            &state.icons.settings,
            if st_active { p.accent_text } else { p.text },
            15.0,
            "Settings",
            Message::SelectPage(NavPage::Settings),
            st_active,
            p,
        ),
    ]
    .spacing(3);

    let add_active = state.page == NavPage::AddPlaylist || state.file_drag_hovered;
    let pl_header = row![
        text("PLAYLISTS").size(10).color(p.dim),
        space::horizontal(),
        button(super::tint_svg(
            &state.icons.plus,
            11.0,
            if add_active { p.accent_text } else { p.text },
        ))
        .width(22)
        .height(22)
        .padding(5)
        .on_press(Message::SelectPage(NavPage::AddPlaylist))
        .style(move |_, s| style::nav_button(p, add_active, matches!(s, button::Status::Hovered))),
    ]
    .align_y(Vertical::Center)
    .padding([0, 6]);

    let (rail_w, _) = state.clamped_pane_widths();
    let mut pl_col = Column::new().spacing(3);
    let dragging_src = state
        .drag_playlist
        .as_ref()
        .filter(|d| d.active)
        .map(|d| d.playlist_idx);
    let pl_len = state.playlists.len();
    let valid_drop_target = dragging_src.and_then(|src| {
        state
            .drag_playlist_target
            .filter(|&t| t != src && t != src + 1)
    });
    for (idx, pl) in state.playlists.iter().enumerate() {
        let active = state.page == NavPage::PlaylistDetail && state.active_pl == idx;
        let is_drag_src = dragging_src == Some(idx);
        let is_hovered = dragging_src.is_none() && state.hovered_playlist == Some(idx);
        let is_menu_open = state
            .playlist_context_menu
            .as_ref()
            .is_some_and(|m| m.playlist_idx == idx);

        let cover_el: Element<'_, Message> = match &pl.cover_handle {
            Some(handle) => image(handle.clone())
                .width(20)
                .height(20)
                .border_radius(5.0)
                .content_fit(ContentFit::Cover)
                .into(),
            None => container(text(""))
                .width(20)
                .height(20)
                .style(move |_| container::Style {
                    background: Some(Background::Color(p.tray_bg)),
                    border: Border {
                        radius: Radius::from(5.0),
                        width: 0.0,
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .into(),
        };

        let count_text = pl.total_count().to_string();
        let row_card = container(
            row![
                cover_el,
                container(views_tracks::ellipsis_text(
                    &pl.name,
                    12.0,
                    if is_drag_src { p.dim } else { p.text },
                ))
                .width(Length::Fill)
                .clip(true),
                text(count_text)
                    .size(11)
                    .font(state.mono_font)
                    .color(if active { p.text } else { p.dim }),
            ]
            .spacing(8)
            .align_y(Vertical::Center),
        )
        .width(Length::Fill)
        .padding([7, 8])
        .clip(true)
        .style(move |_| container::Style {
            background: if active || is_menu_open {
                Some(Background::Color(p.maroon_highlight))
            } else if is_hovered {
                Some(Background::Color(p.maroon_hover))
            } else {
                None
            },
            border: Border {
                radius: Radius::from(6.0),
                width: 0.0,
                color: Color::TRANSPARENT,
            },
            ..Default::default()
        });

        let item: Element<'_, Message> = if dragging_src.is_some() {
            let show_top = valid_drop_target == Some(idx);
            let show_bot = idx + 1 == pl_len && valid_drop_target == Some(pl_len);
            let line = |visible: bool| {
                container(space())
                    .width(Length::Fill)
                    .height(2)
                    .style(move |_| container::Style {
                        background: visible.then_some(Background::Color(p.accent_text)),
                        border: Border {
                            radius: Radius::from(1.0),
                            ..Default::default()
                        },
                        ..Default::default()
                    })
            };
            let hit_halves = column![
                mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
                    .on_enter(Message::PlaylistGapHover(Some(idx))),
                mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
                    .on_enter(Message::PlaylistGapHover(Some(idx + 1))),
            ]
            .width(Length::Fill)
            .height(34);
            stack![
                row_card,
                column![line(show_top), space::vertical(), line(show_bot)]
                    .width(Length::Fill)
                    .height(34),
                hit_halves,
            ]
            .width(Length::Fill)
            .into()
        } else {
            mouse_area(row_card)
                .on_press(Message::PlaylistPressDown(idx, pl.name.clone()))
                .on_right_press(Message::OpenPlaylistContextMenu(idx))
                .on_enter(Message::SidebarPlaylistEnter(idx))
                .on_exit(Message::SidebarPlaylistExit(idx))
                .into()
        };

        pl_col = pl_col.push(item);
    }

    let pl_scroll = scrollable(
        pl_col.padding(Padding {
            top: 0.0,
            right: 4.0,
            bottom: 10.0,
            left: 0.0,
        }),
    )
    .height(Length::Fill)
    .direction(scrollable::Direction::Vertical(
        scrollable::Scrollbar::new().width(4).scroller_width(4),
    ))
    .style(move |t, s| style::clean_scrollbar(p, t, s));

    let top_section = container(
        column![
            brand,
            nav_top,
            column![pl_header, pl_scroll]
                .spacing(6)
                .height(Length::Fill),
        ]
        .spacing(12)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(Padding {
        top: 0.0,
        right: 10.0,
        bottom: 0.0,
        left: 10.0,
    });

    let bottom_section = container(nav_bottom)
        .width(Length::Fill)
        .padding(Padding {
            top: 8.0,
            right: 10.0,
            bottom: 10.0,
            left: 10.0,
        });

    let div_color = style::divider_rule(p).color;
    let body = column![
        top_section,
        container(space())
            .width(Length::Fill)
            .height(1)
            .style(move |_| style::pane_bg(div_color)),
        bottom_section,
    ]
    .height(Length::Fill);

    let bg = style::sidebar_bg(p);
    let show_rail_border = state.show_pane_borders;
    let edge_overlay = row![
        space::horizontal(),
        mouse_area(
            container(space())
                .width(4)
                .height(Length::Fill),
        )
        .on_press(Message::StartDrag(DragPane::Rail))
        .interaction(mouse::Interaction::ResizingHorizontally),
        container(space())
            .width(1)
            .height(Length::Fill)
            .style(move |_| {
                style::pane_bg(if show_rail_border {
                    div_color
                } else {
                    Color::TRANSPARENT
                })
            }),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    container(stack![body, edge_overlay])
        .width(rail_w)
        .height(Length::Fill)
        .style(move |_| style::pane_bg(bg))
        .into()
}

fn daemon_menu_item<'a>(
    icon: &'a iced::widget::svg::Handle,
    icon_size: f32,
    label: &'a str,
    enabled: bool,
    active_color: Color,
    msg: Message,
    p: style::Palette,
) -> Element<'a, Message> {
    let fg = if enabled { active_color } else { p.dim };
    button(
        row![
            container(super::tint_svg(icon, icon_size, fg))
                .center_x(14)
                .center_y(14),
            text(label).size(12.5).color(fg),
        ]
        .spacing(8)
        .align_y(Vertical::Center),
    )
    .width(Length::Fill)
    .padding([6, 10])
    .on_press_maybe(enabled.then_some(msg))
    .style(move |_, s| {
        if enabled {
            style::soft_button(p, matches!(s, button::Status::Hovered))
        } else {
            style::soft_button(p, false)
        }
    })
    .into()
}

fn view_daemon_menu<'a>(
    state: &'a AppState,
    p: style::Palette,
    (raw_x, raw_y): (f32, f32),
) -> Element<'a, Message> {
    let menu_w = 152.0;
    let menu_h = 148.0;
    let x = raw_x.clamp(8.0, (state.window_width - menu_w - 12.0).max(8.0));
    let y = raw_y.clamp(8.0, (state.window_height - menu_h - 12.0).max(8.0));

    let can_start = !state.daemon_alive && !state.daemon_starting;
    let can_pause = state.daemon_alive && state.daemon_running;
    let can_resume = state.daemon_alive && !state.daemon_running;
    let can_stop = state.daemon_alive;

    let items = column![
        daemon_menu_item(
            &state.icons.bolt,
            13.0,
            "Start",
            can_start,
            p.text,
            Message::DaemonAction(super::DaemonAction::Start),
            p,
        ),
        daemon_menu_item(
            &state.icons.pause,
            11.0,
            "Pause",
            can_pause,
            p.text,
            Message::DaemonAction(super::DaemonAction::Pause),
            p,
        ),
        daemon_menu_item(
            &state.icons.play,
            11.0,
            "Resume",
            can_resume,
            p.text,
            Message::DaemonAction(super::DaemonAction::Resume),
            p,
        ),
        daemon_menu_item(
            &state.icons.x,
            11.0,
            "Stop",
            can_stop,
            p.red_text,
            Message::DaemonAction(super::DaemonAction::Stop),
            p,
        ),
    ]
    .spacing(3);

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
        .on_press(Message::CloseDaemonMenu)
        .on_right_press(Message::CloseDaemonMenu);
    stack![backdrop, positioned].into()
}

fn view_playlist_context_menu<'a>(
    state: &'a AppState,
    p: style::Palette,
    menu: &'a super::PlaylistContextMenu,
) -> Element<'a, Message> {
    let menu_w = 184.0;
    let menu_h = 46.0;
    let x = menu.x.clamp(8.0, (state.window_width - menu_w - 12.0).max(8.0));
    let y = menu.y.clamp(8.0, (state.window_height - menu_h - 12.0).max(8.0));

    let items = column![
        button(
            row![
                super::tint_svg(&state.icons.trash, 13.0, p.red_text),
                text("Delete Playlist").size(12.5).color(p.red_text),
            ]
            .spacing(8)
            .align_y(Vertical::Center),
        )
        .width(Length::Fill)
        .padding([6, 10])
        .on_press(Message::OpenDeletePlaylistModal)
        .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
    ]
    .spacing(3);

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
        .on_press(Message::ClosePlaylistContextMenu)
        .on_right_press(Message::ClosePlaylistContextMenu);
    stack![backdrop, positioned].into()
}

fn view_migrate_paths_modal<'a>(
    p: style::Palette,
    modal: &'a super::MigratePathsModal,
) -> Element<'a, Message> {
    let (title, desc, note) = match modal.kind {
        crate::sync::MigrateKind::Downloads => (
            "Move Downloads?",
            format!(
                "Found {} existing playlist folder(s) using the previous global location. Move them to the new folder?",
                modal.item_count
            ),
            Some("Playlists with custom per-playlist paths are not moved."),
        ),
        crate::sync::MigrateKind::Playlists => (
            "Move Playlist Files?",
            format!(
                "Found {} existing .md file(s) using the previous global location. Move them to the new folder?",
                modal.item_count
            ),
            Some("Playlists with custom per-playlist paths are not moved."),
        ),
        crate::sync::MigrateKind::PlaylistDownloads(_) => (
            "Move Downloads?",
            "Move this playlist's existing downloads folder to the new location?".to_string(),
            None,
        ),
    };
    let mut content = column![
        text(title)
            .size(18)
            .font(style::bold_font())
            .color(p.text),
        text(desc).size(12.5).color(p.text),
        column![
            text(format!("• From: {}", modal.old_dir))
                .size(12)
                .color(p.muted),
            text(format!("• To: {}", modal.new_dir_display))
                .size(12)
                .color(p.muted),
        ]
        .spacing(4),
    ]
    .spacing(12);

    if let Some(note) = note {
        content = content.push(text(note).size(11.5).color(p.dim));
    }

    if let Some(err) = &modal.error {
        content = content.push(text(err).size(12).color(p.red_text));
    }

    content = content.push(
        row![
            space::horizontal(),
            button(text("Cancel").size(12).color(p.muted))
                .padding([7, 12])
                .on_press(Message::CancelMigratePaths)
                .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
            button(text("Move").size(12).color(p.primary_text))
                .padding([7, 16])
                .on_press(Message::ConfirmMigratePaths)
                .style(move |_, s| style::primary_button(p, matches!(s, button::Status::Hovered))),
        ]
        .spacing(8),
    );

    opaque(
        container(content)
            .width(480)
            .padding(20)
            .style(move |_| style::modal_card(p)),
    )
    .into()
}

fn view_delete_playlist_modal<'a>(
    _state: &'a AppState,
    p: style::Palette,
    modal: &'a super::DeletePlaylistModal,
) -> Element<'a, Message> {
    let bullet = |line: String| text(format!("• {line}")).size(12).color(p.muted);
    let mut items = column![].spacing(4);
    if modal.md_exists && (!modal.external_md || modal.delete_external_md) {
        items = items.push(bullet(format!("Markdown file: {}", modal.md_path)));
    }
    items = items
        .push(bullet(format!("Playlist .m3u8 folder: {}", modal.downloads_dir)))
        .push(bullet("Unshared downloaded media files in library/downloads".to_string()))
        .push(bullet(
            "Track metadata cache, cover art, and unshared thumbnails".to_string(),
        ))
        .push(bullet("Playlist entry in config.toml".to_string()));

    let mut content = column![
        text("Delete Playlist")
            .size(18)
            .font(style::bold_font())
            .color(p.text),
        text(format!(
            "Are you sure you want to delete '{}' and all of the following?",
            modal.name
        ))
        .size(12.5)
        .color(p.text),
        items,
    ]
    .spacing(12);

    if modal.external_md && modal.md_exists {
        content = content
            .push(
                text(format!(
                    "This .md file is outside your playlists folder ({}).",
                    modal.md_path
                ))
                .size(11.5)
                .color(p.yellow_text),
            )
            .push(
                iced::widget::checkbox(modal.delete_external_md)
                    .label("Also delete external .md file")
                    .on_toggle(Message::ToggleDeleteExternalMd)
                    .text_size(12.5),
            );
    }
    if let Some(err) = &modal.error {
        content = content.push(text(err).size(12).color(p.red_text));
    }

    content = content.push(
        row![
            space::horizontal(),
            button(text("Cancel").size(12).color(p.muted))
                .padding([7, 14])
                .on_press(Message::CloseDeletePlaylistModal)
                .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
            button(text("Delete Playlist").size(12).color(p.primary_text))
                .padding([7, 16])
                .on_press(Message::ConfirmDeletePlaylist)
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

fn view_rebuild_playlist_modal<'a>(
    p: style::Palette,
    modal: &'a super::RebuildPlaylistModal,
) -> Element<'a, Message> {
    let bullet = |line: String| text(format!("• {line}")).size(12).color(p.muted);
    let items = column![
        bullet(format!("Creates a new Markdown file: {}", modal.target_md_path)),
        bullet("Sections and organization of the playlist will be lost".to_string()),
        bullet("Local changes that were not pushed to YouTube will be excluded".to_string()),
        bullet("Existing downloads will be kept and synced with the rebuild automatically".to_string()),
    ]
    .spacing(4);

    let mut content = column![
        text("Rebuild Playlist")
            .size(18)
            .font(style::bold_font())
            .color(p.text),
        text(format!(
            "Rebuild '{}' from its YouTube playlist URL instead of a local file?",
            modal.name
        ))
        .size(12.5)
        .color(p.text),
        items,
    ]
    .spacing(12);

    if let Some(err) = &modal.error {
        content = content.push(text(err).size(12).color(p.red_text));
    }

    content = content.push(
        row![
            space::horizontal(),
            button(text("Cancel").size(12).color(p.muted))
                .padding([7, 14])
                .on_press_maybe((!modal.rebuilding).then_some(Message::CloseRebuildPlaylistModal))
                .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
            button(
                text(if modal.rebuilding {
                    "Rebuilding..."
                } else {
                    "Rebuild Playlist"
                })
                .size(12)
                .color(p.primary_text),
            )
            .padding([7, 16])
            .on_press_maybe((!modal.rebuilding).then_some(Message::ConfirmRebuildPlaylist))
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

fn view_playlist_drag_ghost<'a>(
    state: &'a AppState,
    p: style::Palette,
    drag: &'a super::DragPlaylist,
) -> Element<'a, Message> {
    let x = (state.cursor_pos.0 + 14.0).clamp(0.0, (state.window_width - 240.0).max(0.0));
    let y = (state.cursor_pos.1 + 10.0).clamp(0.0, (state.window_height - 40.0).max(0.0));
    let pill = container(text(&drag.name).size(12).color(p.text))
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

fn rail_icon_btn<'a>(
    icon: &'a iced::widget::svg::Handle,
    icon_color: Color,
    icon_size: f32,
    label: &'a str,
    msg: Message,
    active: bool,
    p: style::Palette,
) -> Element<'a, Message> {
    button(
        row![
            container(super::tint_svg(icon, icon_size, icon_color))
                .center_x(15)
                .center_y(15),
            text(label).size(13).color(p.text),
        ]
        .spacing(9)
        .align_y(Vertical::Center),
    )
    .width(Length::Fill)
    .padding([7, 8])
    .on_press(msg)
    .style(move |_, s| style::nav_button(p, active, matches!(s, button::Status::Hovered)))
    .into()
}

fn wrap_borderless_frame<'a>(
    _p: style::Palette,
    win_id: window::Id,
    is_maximized: bool,
    body: Element<'a, Message>,
) -> Element<'a, Message> {
    // Collapse hit strips to 0px while maximized so edges never show dead resize cursors (keeps widget tree stable).
    let e = if is_maximized { 0.0 } else { 3.0 };
    let corner = |dir, cur| {
        mouse_area(container(space()).width(e).height(e))
            .on_press(Message::StartWindowResize(win_id, dir))
            .interaction(cur)
    };
    let h_edge = |dir| {
        mouse_area(container(space()).width(Length::Fill).height(e))
            .on_press(Message::StartWindowResize(win_id, dir))
            .interaction(mouse::Interaction::ResizingVertically)
    };
    let v_edge = |dir| {
        mouse_area(container(space()).width(e).height(Length::Fill))
            .on_press(Message::StartWindowResize(win_id, dir))
            .interaction(mouse::Interaction::ResizingHorizontally)
    };

    let top_row = row![
        corner(
            window::Direction::NorthWest,
            mouse::Interaction::ResizingDiagonallyDown,
        ),
        h_edge(window::Direction::North),
        corner(
            window::Direction::NorthEast,
            mouse::Interaction::ResizingDiagonallyUp,
        ),
    ];
    let mid_row = row![
        v_edge(window::Direction::West),
        space().width(Length::Fill).height(Length::Fill),
        v_edge(window::Direction::East),
    ]
    .width(Length::Fill)
    .height(Length::Fill);
    let bot_row = row![
        corner(
            window::Direction::SouthWest,
            mouse::Interaction::ResizingDiagonallyUp,
        ),
        h_edge(window::Direction::South),
        corner(
            window::Direction::SouthEast,
            mouse::Interaction::ResizingDiagonallyDown,
        ),
    ];

    let resize_frame = column![top_row, mid_row, bot_row]
        .width(Length::Fill)
        .height(Length::Fill);

    stack![body, resize_frame]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn docked_console_buttons<'a>(state: &'a AppState, p: style::Palette) -> Element<'a, Message> {
    let max_icon = container(space()).width(9).height(9).style(move |_| container::Style {
        border: Border {
            color: p.muted,
            width: 1.0,
            radius: Radius::from(1.0),
        },
        ..Default::default()
    });
    let max_btn = button(
        container(max_icon)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(34)
    .height(30)
    .padding(0)
    .on_press(Message::MaximizeConsoleToWindow)
    .style(move |_, s| {
        let hovered = matches!(s, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if hovered {
                style::neutral_hover(p)
            } else {
                Color::TRANSPARENT
            })),
            ..Default::default()
        }
    });
    let close_btn = button(
        container(super::tint_svg(&state.icons.x, 9.0, p.muted))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(34)
    .height(30)
    .padding(0)
    .on_press(Message::CloseDockedConsole)
    .style(move |_, s| {
        let hovered = matches!(s, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if hovered {
                p.maroon_highlight
            } else {
                Color::TRANSPARENT
            })),
            ..Default::default()
        }
    });
    row![max_btn, close_btn].spacing(0).into()
}

fn window_caption_buttons<'a>(
    state: &'a AppState,
    p: style::Palette,
    win_id: window::Id,
    hover_bg: Color,
    height: f32,
) -> Element<'a, Message> {
    let min_icon = container(space())
        .width(10)
        .height(1)
        .style(move |_| style::pane_bg(p.muted));

    let max_icon = container(space()).width(9).height(9).style(move |_| container::Style {
        border: Border {
            color: p.muted,
            width: 1.0,
            radius: Radius::from(1.0),
        },
        ..Default::default()
    });

    let close_btn = button(
        container(super::tint_svg(&state.icons.x, 9.0, p.muted))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(36)
    .height(height)
    .padding(0)
    .on_press(Message::CloseWindow(win_id))
    .style(move |_, s| {
        let hovered = matches!(s, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if hovered {
                p.maroon_highlight
            } else {
                Color::TRANSPARENT
            })),
            ..Default::default()
        }
    });

    let cap_btn = |icon: Element<'a, Message>, msg: Message| {
        button(
            container(icon)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .width(36)
        .height(height)
        .padding(0)
        .on_press(msg)
        .style(move |_, s| {
            let hovered = matches!(s, button::Status::Hovered);
            button::Style {
                background: Some(Background::Color(if hovered {
                    hover_bg
                } else {
                    Color::TRANSPARENT
                })),
                ..Default::default()
            }
        })
    };

    row![
        cap_btn(min_icon.into(), Message::MinimizeWindow(win_id)),
        cap_btn(max_icon.into(), Message::MaximizeWindow(win_id)),
        close_btn,
    ]
    .align_y(Vertical::Center)
    .into()
}

fn view_titlebar<'a>(
    state: &'a AppState,
    p: style::Palette,
    win_id: window::Id,
) -> Element<'a, Message> {
    let bar_h = 42.0_f32;
    let (rail_w, _) = state.clamped_pane_widths();
    let bar_w = (state.window_width - rail_w).max(360.0);

    let history_btn = |icon: &'a iced::widget::svg::Handle, enabled: bool, msg: Message| {
        button(
            container(super::tint_svg(
                icon,
                14.0,
                if enabled { p.text } else { p.dim },
            ))
            .center_x(20)
            .center_y(20),
        )
        .width(22)
        .height(22)
        .padding(0)
        .on_press_maybe(enabled.then_some(msg))
        .style(move |_, s| {
            style::soft_button(p, enabled && matches!(s, button::Status::Hovered))
        })
    };

    let left_group = row![
        history_btn(&state.icons.chevron_left, !state.nav_back.is_empty(), Message::NavBack),
        history_btn(&state.icons.chevron_right, !state.nav_forward.is_empty(), Message::NavForward),
    ]
    .spacing(2)
    .padding(Padding {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 10.0,
    })
    .align_y(Vertical::Center);

    let compact_search = bar_w < 720.0;
    let on_settings = state.page == NavPage::Settings;
    let placeholder = match state.page {
        NavPage::Settings => "Search settings...",
        NavPage::PlaylistDetail if state.mode == ViewMode::Raw => {
            if compact_search {
                "Search..."
            } else {
                "Search text..."
            }
        }
        NavPage::PlaylistDetail => {
            if compact_search {
                "Search..."
            } else {
                "Search playlists, tracks, uploaders, or IDs..."
            }
        }
        _ => "Search playlists or sections...",
    };
    let (search_val, on_search) = if on_settings {
        (&state.settings_query, Message::SettingsSearchChanged as fn(String) -> Message)
    } else {
        (&state.query, Message::SearchChanged as fn(String) -> Message)
    };
    let mut search_input = text_input(placeholder, search_val)
        .id(state.search_id.clone())
        .on_input(on_search)
        .padding(0)
        .size(12)
        .width(Length::Fill)
        .style(move |_, s| style::transparent_input(p, s));
    if state.page == NavPage::PlaylistDetail && state.mode == ViewMode::Raw {
        search_input = search_input.on_submit(Message::RawSearchStep(1));
    }

    let left_est: f32 = 68.0;
    let right_est: f32 = 114.0;
    let max_side = left_est.max(right_est);
    let can_anchor_center = bar_w >= (max_side * 2.0) + 180.0;
    let max_search_w = if can_anchor_center {
        (bar_w - (max_side * 2.0) - 28.0).max(120.0)
    } else {
        (bar_w - left_est - right_est - 24.0).max(120.0)
    };
    let search_w = (bar_w * 0.44).clamp(120.0, 480.0).min(max_search_w);

    let mut search_row = row![
        super::tint_svg(&state.icons.search, 12.5, p.muted),
        search_input,
    ]
    .spacing(7)
    .align_y(Vertical::Center);

    let show_raw_search_nav = state.page == NavPage::PlaylistDetail
        && state.mode == ViewMode::Raw
        && !state.query.trim().is_empty();
    let show_visual_counts = state.page == NavPage::PlaylistDetail
        && state.mode == ViewMode::Visual
        && !state.query.trim().is_empty();

    if show_raw_search_nav {
        let count = state.raw_match_count;
        let label = if count == 0 {
            "0/0".to_string()
        } else {
            format!("{}/{}", (state.raw_match_idx % count) + 1, count)
        };
        let has_matches = count > 0;
        let step_btn = |icon: &'a iced::widget::svg::Handle, step: isize| {
            button(
                container(super::tint_svg(
                    icon,
                    13.0,
                    if has_matches { p.text } else { p.dim },
                ))
                .center_x(18)
                .center_y(18),
            )
            .width(18)
            .height(18)
            .padding(0)
            .on_press_maybe(has_matches.then_some(Message::RawSearchStep(step)))
            .style(move |_, s| {
                style::soft_button(p, has_matches && matches!(s, button::Status::Hovered))
            })
        };
        search_row = search_row.push(
            row![
                container(text(label).size(10.5).font(state.mono_font).color(p.muted))
                    .height(Length::Fill)
                    .center_y(Length::Fill),
                row![
                    step_btn(&state.icons.chevron_up, -1),
                    step_btn(&state.icons.chevron_down, 1),
                ]
                .spacing(1)
                .align_y(Vertical::Center),
            ]
            .spacing(4)
            .align_y(Vertical::Center),
        );
    } else if show_visual_counts {
        let (shown, total) = views_tracks::active_track_counts(state);
        search_row = search_row.push(
            container(
                text(format!("{shown}/{total}"))
                    .size(10.5)
                    .font(state.mono_font)
                    .color(p.muted),
            )
            .height(Length::Fill)
            .center_y(Length::Fill),
        );
    }

    let search_pad_right = if show_raw_search_nav { 5.0 } else { 11.0 };
    let center_search = container(search_row)
        .width(search_w)
        .height(28)
        .padding(Padding {
            top: 0.0,
            right: search_pad_right,
            bottom: 0.0,
            left: 11.0,
        })
        .center_y(28)
        .style(move |_| style::search_box(p));

    let captions = window_caption_buttons(state, p, win_id, p.tray_bg, bar_h);

    let bar_content: Element<'_, Message> = if can_anchor_center {
        let drag_bg = mouse_area(container(space()).width(Length::Fill).height(bar_h))
            .on_press(Message::DragWindow(win_id))
            .on_double_click(Message::MaximizeWindow(win_id));
        stack![
            drag_bg,
            row![left_group, space::horizontal(), captions]
                .width(Length::Fill)
                .height(bar_h)
                .align_y(Vertical::Center),
            container(center_search)
                .width(Length::Fill)
                .height(bar_h)
                .center_x(Length::Fill)
                .center_y(bar_h),
        ]
        .width(Length::Fill)
        .height(bar_h)
        .into()
    } else {
        let drag_l = mouse_area(container(space()).width(Length::Fill).height(bar_h))
            .on_press(Message::DragWindow(win_id))
            .on_double_click(Message::MaximizeWindow(win_id));
        let drag_r = mouse_area(container(space()).width(Length::Fill).height(bar_h))
            .on_press(Message::DragWindow(win_id))
            .on_double_click(Message::MaximizeWindow(win_id));
        row![left_group, drag_l, center_search, drag_r, captions]
            .width(Length::Fill)
            .height(bar_h)
            .spacing(6)
            .align_y(Vertical::Center)
            .into()
    };

    container(bar_content)
        .width(Length::Fill)
        .height(bar_h)
        .style(move |_| style::pane_bg(style::chrome_bg(p)))
        .into()
}

fn view_terminal_tray(state: &AppState, p: style::Palette) -> Element<'_, Message> {
    let inner = console_inner(state, p, None);

    container(
        container(inner)
            .width(Length::Fill)
            .padding(1)
            .style(move |_| style::console_card(p)),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 0.0,
        right: 10.0,
        bottom: 10.0,
        left: 10.0,
    })
    .into()
}

fn view_console_window(state: &AppState, win_id: window::Id) -> Element<'_, Message> {
    let p = state.palette();
    console_inner(state, p, Some(win_id))
}

fn console_inner(
    state: &AppState,
    p: style::Palette,
    win_id: Option<window::Id>,
) -> Element<'_, Message> {
    let dot_color = if !state.missing_tools.is_empty() || !state.online {
        p.red_text
    } else if !state.daemon_alive {
        if state.daemon_starting {
            p.yellow_text
        } else {
            p.dim
        }
    } else if state.daemon_running {
        p.green_text
    } else {
        p.yellow_text
    };

    let dot = container(text(""))
        .width(8)
        .height(8)
        .style(move |_| container::Style {
            background: Some(Background::Color(dot_color)),
            border: Border {
                radius: Radius::from(4.0),
                ..Default::default()
            },
            ..Default::default()
        });

    let dot_tip = if !state.missing_tools.is_empty() {
        format!("Missing {}", state.missing_tools.join(", "))
    } else if !state.online {
        "Offline (waiting for internet)".to_string()
    } else if !state.daemon_alive {
        if state.daemon_starting {
            "Daemon Starting...".to_string()
        } else {
            "Daemon Stopped".to_string()
        }
    } else if !state.daemon_running {
        "Daemon Paused".to_string()
    } else if state.updating_ytdlp {
        "Updating yt-dlp".to_string()
    } else {
        "Daemon Running".to_string()
    };
    let dot_with_tip = tooltip(
        container(dot).padding(2),
        container(text(dot_tip.clone()).size(11.5).color(p.text))
            .padding([4, 8])
            .style(move |_| style::tooltip_box(p)),
        tooltip::Position::Top,
    )
    .gap(2.0)
    .padding(0.0)
    .delay(std::time::Duration::from_millis(150));

    let primary_sub = if !state.missing_tools.is_empty() || !state.online {
        dot_tip
    } else if !state.daemon_alive {
        if state.daemon_starting {
            "Starting...".to_string()
        } else {
            "Daemon stopped".to_string()
        }
    } else if !state.daemon_running {
        "Daemon paused".to_string()
    } else if let Some(epoch) = state.daemon_next_sync_epoch {
        format!(
            "Next scheduled pull at {}",
            crate::cache::format_local_time(epoch)
        )
    } else {
        "Pulling...".to_string()
    };

    let title_area = row![
        dot_with_tip,
        column![
            text("Console").size(12.5).color(p.text),
            text(primary_sub)
                .size(11)
                .color(p.muted)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(1),
        space::horizontal(),
    ]
    .spacing(8)
    .align_y(Vertical::Center);

    let drag_title: Element<'_, Message> = if let Some(id) = win_id {
        mouse_area(title_area)
            .on_press(Message::DragWindow(id))
            .on_double_click(Message::MaximizeWindow(id))
            .into()
    } else {
        mouse_area(title_area)
            .on_press(Message::StartDrag(DragPane::ConsoleDockDrag))
            .interaction(mouse::Interaction::Grab)
            .into()
    };

    let mut header_row = row![drag_title]
        .spacing(8)
        .align_y(Vertical::Center);

    if let Some(id) = win_id {
        header_row = header_row
            .push(
                button(text("Dock").size(11).color(p.muted))
                    .padding([4, 10])
                    .on_press(Message::DockConsoleWindow)
                    .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
            )
            .push(window_caption_buttons(state, p, id, p.main_bg, 32.0));
    } else {
        header_row = header_row.push(docked_console_buttons(state, p));
    }

    let is_window = win_id.is_some();
    let header_pad = Padding {
        top: 4.0,
        right: 4.0,
        bottom: 4.0,
        left: 14.0,
    };
    let header = container(header_row)
        .width(Length::Fill)
        .padding(header_pad)
        .style(move |_| {
            if is_window {
                style::pane_bg(p.tray_bg)
            } else {
                style::console_header(p, false)
            }
        });

    let log_view = ConsoleView::new(
        &state.logs,
        state.console_rev,
        state.console_font,
        13.0,
        18.0,
        Padding {
            top: 8.0,
            right: 14.0,
            bottom: 0.0,
            left: 14.0,
        },
        p,
        Message::FocusConsoleInput,
        Message::CopyText,
    );

    let prompt_row = container(
        row![
            text(">").size(13.0).font(state.console_font).color(p.text),
            text_input(
                "Type a command ('help' to print list of commands)",
                &state.console_input,
            )
            .id(state.console_input_id.clone())
            .on_input(Message::ConsoleInputChanged)
            .on_submit(Message::SubmitConsoleCommand)
            .font(state.console_font)
            .size(13.0)
            .padding(0)
            .width(Length::Fill)
            .style(move |_, s| style::console_prompt_input(p, s)),
        ]
        .spacing(6)
        .align_y(Vertical::Center),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 0.0,
        right: 14.0,
        bottom: 8.0,
        left: 14.0,
    });

    // Keep output and prompt in one unified scrollable surface so `>` always sits right under the last line.
    let console_content = column![
        log_view,
        mouse_area(prompt_row).on_press(Message::FocusConsoleInput),
    ]
    .width(Length::Fill);

    let log_box = mouse_area(
        container(
            scrollable(console_content)
                .id(state.console_id.clone())
                .on_scroll(|vp| {
                    let remaining = (vp.content_bounds().height - vp.bounds().height)
                        - vp.absolute_offset().y;
                    Message::ConsoleScrolled(remaining <= 24.0)
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new().width(6).scroller_width(6),
                ))
                .style(move |t, s| style::clean_scrollbar(p, t, s)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 2.0,
            left: 0.0,
        })
        .style(move |_| {
            if is_window {
                style::pane_bg(p.console_dark_bg)
            } else {
                style::console_log_box(p)
            }
        }),
    )
    .on_press(Message::FocusConsoleInput)
    .on_right_press(Message::PasteConsoleClipboard);

    let mut body = Column::new().width(Length::Fill);
    if !is_window {
        let resize_top = mouse_area(container(space()).width(Length::Fill).height(4))
            .on_press(Message::StartDrag(DragPane::Console))
            .interaction(mouse::Interaction::ResizingVertically);
        body = body.push(resize_top);
    }

    body = body
        .push(header)
        .push(rule::horizontal(1).style(move |_| style::divider_rule(p)))
        .push(log_box);

    if is_window {
        body.height(Length::Fill).into()
    } else {
        body.height(state.console_height).into()
    }
}
