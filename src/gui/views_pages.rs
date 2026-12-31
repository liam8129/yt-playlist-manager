//! Push diff preview page and Settings page.

use super::style;
use super::{AppState, ColorTarget, GlobalPathTarget, Message, NavPage, SettingsTab};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, button, canvas, column, container, image, mouse_area, pick_list, row, rule,
    scrollable, slider, space, stack, svg, text, text_input, tooltip,
};
use iced::{ContentFit, Element, Length, Padding};

fn icon_tip<'a>(
    el: Element<'a, Message>,
    label: &'a str,
    p: style::Palette,
    anchor_right: bool,
) -> Element<'a, Message> {
    let tip_box = container(text(label).size(11.5).color(p.text))
        .padding([4, 8])
        .style(move |_| style::tooltip_box(p));
    let tip_el: Element<'a, Message> = if anchor_right {
        // Extra left padding shifts a centered `Position::Top` box so its left edge meets the icon's right edge.
        container(tip_box)
            .padding(Padding {
                left: 88.0,
                ..Padding::ZERO
            })
            .into()
    } else {
        tip_box.into()
    };
    tooltip(el, tip_el, tooltip::Position::Top)
        .gap(1.0)
        .padding(0.0)
        .delay(std::time::Duration::from_millis(250))
        .into()
}

pub fn view_push_page(state: &AppState) -> Element<'_, Message> {
    let p = state.palette();
    let Some(pl) = state.playlists.get(state.active_pl) else {
        return container(text("Select or connect a playlist first.").color(p.muted))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into();
    };

    let header = row![
        column![
            text(format!("Push: {}", pl.name)).size(22).color(p.text),
            text("Compare your local .md against the live remote playlist before applying edits.")
                .size(12)
                .color(p.muted),
        ]
        .spacing(3),
        space::horizontal(),
        button(text("Preview Diff").size(12).color(p.text))
            .padding([7, 13])
            .on_press_maybe((!state.busy).then_some(Message::PreviewPush))
            .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
        button(text("Push to Remote").size(12).color(p.primary_text))
            .padding([7, 14])
            .on_press_maybe((!state.busy && state.push_preview.is_some()).then_some(Message::ExecutePush))
            .style(move |_, s| style::primary_button(p, matches!(s, button::Status::Hovered))),
    ]
    .spacing(10)
    .align_y(Vertical::Center);

    let body: Element<'_, Message> = match &state.push_preview {
        None => container(
            text("Click \"Preview Diff\" to check additions, deletions, and reorder moves.")
                .size(13)
                .color(p.muted),
        )
        .padding(20)
        .width(Length::Fill)
        .style(move |_| style::panel(p, p.tray_bg, 10.0))
        .into(),
        Some(plan) => {
            let summary = row![
                stat_card(state, p, "Remote", plan.remote_count.to_string()),
                stat_card(state, p, "Local Active", plan.local_count.to_string()),
                stat_card(state, p, "Delete", plan.to_delete.len().to_string()),
                stat_card(state, p, "Add", plan.to_add.len().to_string()),
                stat_card(state, p, "Reorder Moves", plan.reorder_moves.to_string()),
            ]
            .spacing(10);

            let mut list = Column::new().spacing(6).padding(Padding {
                top: 0.0,
                right: 12.0,
                bottom: 14.0,
                left: 0.0,
            });
            for d in &plan.to_delete {
                list = list.push(
                    row![
                        container(space())
                            .width(2)
                            .height(18)
                            .style(move |_| style::pane_bg(p.maroon_border)),
                        text(format!("- {} ({})", d.title, d.id))
                            .size(12)
                            .color(p.red_text),
                    ]
                    .spacing(8)
                    .align_y(Vertical::Center)
                    .padding([4, 6]),
                );
            }
            for a in &plan.to_add {
                list = list.push(
                    row![
                        container(space())
                            .width(2)
                            .height(18)
                            .style(move |_| style::pane_bg(p.border_strong)),
                        text(format!("+ {} ({})", a.title, a.id))
                            .size(12)
                            .color(p.text),
                    ]
                    .spacing(8)
                    .align_y(Vertical::Center)
                    .padding([4, 6]),
                );
            }
            if plan.to_delete.is_empty() && plan.to_add.is_empty() && plan.reorder_moves == 0 {
                list = list.push(text("Already 100% in sync.").size(13).color(p.text));
            }

            column![
                summary,
                scrollable(list)
                    .height(Length::Fill)
                    .direction(scrollable::Direction::Vertical(
                        scrollable::Scrollbar::new().width(6).scroller_width(6),
                    ))
                    .style(move |t, s| style::clean_scrollbar(p, t, s)),
            ]
            .spacing(12)
            .height(Length::Fill)
            .into()
        }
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
        .into()
}

fn stat_card<'a>(
    state: &'a AppState,
    p: style::Palette,
    label: &'a str,
    value: String,
) -> Element<'a, Message> {
    container(
        column![
            text(label).size(11).color(p.muted),
            text(value).size(17).font(state.mono_font).color(p.text),
        ]
        .spacing(3),
    )
    .width(Length::FillPortion(1))
    .padding([10, 12])
    .style(move |_| style::panel(p, p.tray_bg, 9.0))
    .into()
}

pub fn view_settings_page(state: &AppState) -> Element<'_, Message> {
    let p = state.palette();
    let s = &state.settings;

    let header = column![
        text("Settings")
            .size(18)
            .font(style::bold_font())
            .color(p.text),
        button(
            row![
                super::tint_svg(&state.icons.folder, 12.0, p.muted),
                text("Open .ypm folder").size(12).color(p.muted),
            ]
            .spacing(6)
            .align_y(Vertical::Center),
        )
        .padding([1, 0])
        .on_press(Message::OpenPath(state.home.clone()))
        .style(move |_, st| style::flat_link_button(p, matches!(st, button::Status::Hovered))),
    ]
    .spacing(3);

    let mono = state.mono_font;
    let general_shortcuts: &[(&str, &[&str])] = &[
        ("Focus search bar", &["Ctrl + F"]),
        ("Toggle or focus Console", &["Ctrl + `"]),
        ("Undo change", &["Ctrl + Z"]),
        ("Redo change", &["Ctrl + Y", "Ctrl + Shift + Z"]),
        ("Cancel active modal, menu, or reorder", &["Esc"]),
    ];
    let editor_shortcuts: &[(&str, &[&str])] = &[
        ("Save raw Markdown edits", &["Ctrl + S"]),
        ("Duplicate line (Raw view)", &["Ctrl + Shift + D"]),
        ("Delete line (Raw view)", &["Ctrl + Shift + K"]),
        ("Move line up or down (Raw view)", &["Alt + Up / Down"]),
        ("Indent / Outdent line (Raw view)", &["Tab", "Shift + Tab"]),
    ];
    let shortcuts_col = column![
        row![
            shortcut_group_col(p, mono, "GENERAL", general_shortcuts),
            shortcut_group_col(p, mono, "RAW EDITOR", editor_shortcuts),
        ]
        .spacing(32)
        .width(Length::Fill)
        .align_y(Vertical::Top),
    ]
    .spacing(12);

    let deps_card = view_settings_dependencies_card(state, p);

    let sync_card = settings_section_card(
        p,
        "Sync & Downloads",
        column![
            setting_dropdown_row(
                p,
                "Sync interval",
                "How often automatic background sync checks playlists for new tracks (10 min minimum protects against rate limits).",
                &[
                    "10 minutes (Minimum Safe)",
                    "15 minutes",
                    "30 minutes (Default)",
                    "60 minutes",
                    "120 minutes",
                ],
                Some(match s.sync_interval.trim().parse::<u64>().unwrap_or(30) {
                    ..=10 => "10 minutes (Minimum Safe)",
                    11..=20 => "15 minutes",
                    21..=45 => "30 minutes (Default)",
                    46..=90 => "60 minutes",
                    _ => "120 minutes",
                }),
                |chosen| {
                    let mins = match chosen {
                        "10 minutes (Minimum Safe)" => "10",
                        "15 minutes" => "15",
                        "60 minutes" => "60",
                        "120 minutes" => "120",
                        _ => "30",
                    };
                    Message::EditInterval(mins.to_string())
                },
            ),
            setting_threads_row(p, s.download_concurrency),
            setting_dropdown_row(
                p,
                "Archive tracks",
                super::copy::ARCHIVE_TRACKS_DESC,
                &["Disabled", "Enabled", "Enabled (Safe)"],
                Some(s.archive_mode.label()),
                |chosen| Message::ToggleArchiveMode(crate::config::ArchiveMode::from_label(chosen)),
            ),
            setting_dropdown_row(
                p,
                "Browser for YouTube login",
                super::copy::COOKIE_BROWSER_DESC,
                &["Automatic", "Firefox"],
                Some(match s.cookies_browser.trim().to_ascii_lowercase().as_str() {
                    "firefox" => "Firefox",
                    _ => "Automatic",
                }),
                |chosen| {
                    let mapped = if chosen == "Firefox" { "firefox" } else { "auto" };
                    Message::EditBrowser(mapped.to_string())
                },
            ),
        ]
        .spacing(8),
    );

    let dl_cur = crate::config::resolve_path(&state.home, &state.cfg.library_dir)
        .display()
        .to_string();
    let pl_cur = crate::config::resolve_path(&state.home, &state.cfg.playlists_dir)
        .display()
        .to_string();
    let dl_dirty = state.migrate_paths_modal.is_none()
        && !s.downloads_dir.trim().is_empty()
        && s.downloads_dir.trim() != dl_cur;
    let pl_dirty = state.migrate_paths_modal.is_none()
        && !s.playlists_dir.trim().is_empty()
        && s.playlists_dir.trim() != pl_cur;
    let dl_custom = state.cfg.library_dir != std::path::Path::new("library");
    let pl_custom = state.cfg.playlists_dir != std::path::Path::new("playlists");

    let paths_card = settings_section_card(
        p,
        "Paths & Tools",
        column![
            setting_dir_row(
                p,
                "Library folder",
                super::copy::DOWNLOADS_DIR_DESC,
                &s.downloads_dir,
                &state.icons.folder,
                Message::PickGlobalPath(GlobalPathTarget::Downloads),
                Message::EditDownloadsDir,
                dl_dirty.then_some(Message::ApplyDownloadsDir),
                dl_custom.then_some(Message::ResetGlobalDir(crate::sync::MigrateKind::Downloads)),
            ),
            setting_dir_row(
                p,
                "Playlists .md folder",
                super::copy::PLAYLISTS_DIR_DESC,
                &s.playlists_dir,
                &state.icons.folder,
                Message::PickGlobalPath(GlobalPathTarget::Playlists),
                Message::EditPlaylistsDir,
                pl_dirty.then_some(Message::ApplyPlaylistsDir),
                pl_custom.then_some(Message::ResetGlobalDir(crate::sync::MigrateKind::Playlists)),
            ),
            setting_row(
                p,
                "yt-dlp path",
                super::copy::YTDLP_PATH_DESC,
                "[Installed on System PATH]",
                &s.ytdlp_path,
                Some((
                    &state.icons.folder,
                    Message::PickGlobalPath(GlobalPathTarget::Ytdlp),
                )),
                Message::EditYtdlp,
            ),
            setting_row(
                p,
                "ffmpeg path",
                super::copy::FFMPEG_PATH_DESC,
                "[Installed on System PATH]",
                &s.ffmpeg_path,
                Some((
                    &state.icons.folder,
                    Message::PickGlobalPath(GlobalPathTarget::Ffmpeg),
                )),
                Message::EditFfmpeg,
            ),
            setting_row(
                p,
                "JS runtime path",
                super::copy::JS_RUNTIME_PATH_DESC,
                "[Auto-detect deno / node / bun / quickjs]",
                &s.js_runtime_path,
                Some((
                    &state.icons.folder,
                    Message::PickGlobalPath(GlobalPathTarget::JsRuntime),
                )),
                Message::EditJsRuntime,
            ),
        ]
        .spacing(8),
    );

    let has_custom_colors = !s.bg_color.trim().is_empty()
        || !s.surface_color.trim().is_empty()
        || !s.accent_color.trim().is_empty();
    let base_defaults = style::palette(s.light_mode);
    let color_picker_panel = |target: ColorTarget, title: &'static str, cur_color: iced::Color| {
        (state.color_picker_target == Some(target)).then(|| {
            let (hue, sat, val) = state
                .color_picker_hsv
                .unwrap_or_else(|| style::rgb_to_hsv(cur_color));
            let hex = style::format_hex_color(cur_color);
            let wheel_stack = stack![
                image(state.color_wheel_handle.clone())
                    .width(168)
                    .height(168),
                canvas(ColorWheelProgram {
                    target,
                    hue,
                    sat,
                    preview: cur_color,
                })
                .width(168)
                .height(168),
            ]
            .width(168)
            .height(168);

            let preview_swatch = container(space())
                .width(40)
                .height(40)
                .style(move |_| iced::widget::container::Style {
                    background: Some(iced::Background::Color(cur_color)),
                    border: iced::Border {
                        color: p.border_strong,
                        width: 1.0,
                        radius: iced::border::Radius::from(7.0),
                    },
                    ..Default::default()
                });

            let controls = column![
                row![
                    preview_swatch,
                    column![
                        text(title).size(12.5).color(p.text),
                        text(hex).size(12).font(state.mono_font).color(p.muted),
                    ]
                    .spacing(2),
                    space::horizontal(),
                    button(text("Done").size(11.5).color(p.text))
                        .padding([5, 11])
                        .on_press(Message::ToggleColorPicker(target))
                        .style(move |_, st| style::soft_button(p, matches!(st, button::Status::Hovered))),
                ]
                .spacing(10)
                .align_y(Vertical::Center),
                column![
                    row![
                        text("Brightness").size(11.5).color(p.muted),
                        space::horizontal(),
                        text(format!("{}%", (val * 100.0).round() as u32))
                            .size(11.5)
                            .font(state.mono_font)
                            .color(p.dim),
                    ],
                    slider(0.0_f32..=1.0_f32, val, move |v| {
                        Message::ColorBrightnessChanged(target, v)
                    })
                    .step(0.01_f32)
                    .style(move |_, _| style::accent_slider(p)),
                ]
                .spacing(5),
                text(super::copy::COLOR_WHEEL_HINT)
                    .size(11)
                    .color(p.dim),
            ]
            .spacing(12)
            .width(Length::Fill);

            container(
                row![wheel_stack, controls]
                    .spacing(18)
                    .align_y(Vertical::Center),
            )
            .width(Length::Fill)
            .padding(14)
            .style(move |_| style::panel(p, p.main_bg, 8.0))
        })
    };

    let bg_preview = style::parse_hex_color(&s.bg_color).unwrap_or(base_defaults.main_bg);
    let surface_preview =
        style::parse_hex_color(&s.surface_color).unwrap_or(base_defaults.tray_bg);
    let accent_preview = style::parse_hex_color(&s.accent_color).unwrap_or(base_defaults.maroon);

    let mut pers_items = column![
        setting_color_row(
            p,
            "Background color",
            super::copy::BG_COLOR_DESC,
            if s.light_mode { "#F4F5F7" } else { "#161719" },
            &s.bg_color,
            bg_preview,
            state.color_picker_target == Some(ColorTarget::Bg),
            Message::ToggleColorPicker(ColorTarget::Bg),
            Message::EditBgColor,
        ),
    ]
    .spacing(8);
    if let Some(picker) = color_picker_panel(ColorTarget::Bg, "Background color", bg_preview) {
        pers_items = pers_items.push(picker);
    }
    pers_items = pers_items.push(setting_color_row(
        p,
        "Surface / tray color",
        super::copy::SURFACE_COLOR_DESC,
        if s.light_mode { "#FFFFFF" } else { "#25262A" },
        &s.surface_color,
        surface_preview,
        state.color_picker_target == Some(ColorTarget::Surface),
        Message::ToggleColorPicker(ColorTarget::Surface),
        Message::EditSurfaceColor,
    ));
    if let Some(picker) =
        color_picker_panel(ColorTarget::Surface, "Surface / tray color", surface_preview)
    {
        pers_items = pers_items.push(picker);
    }
    pers_items = pers_items.push(setting_color_row(
        p,
        "Accent color",
        super::copy::ACCENT_COLOR_DESC,
        if s.light_mode { "#940A0F" } else { "#800000" },
        &s.accent_color,
        accent_preview,
        state.color_picker_target == Some(ColorTarget::Accent),
        Message::ToggleColorPicker(ColorTarget::Accent),
        Message::EditAccentColor,
    ));
    if let Some(picker) = color_picker_panel(ColorTarget::Accent, "Accent color", accent_preview) {
        pers_items = pers_items.push(picker);
    }
    let swatch_sq = |c: iced::Color| {
        container(space())
            .width(18)
            .height(18)
            .style(move |_| iced::widget::container::Style {
                background: Some(iced::Background::Color(c)),
                border: iced::Border {
                    color: p.border_strong,
                    width: 1.0,
                    radius: iced::border::Radius::from(4.0),
                },
                ..Default::default()
            })
    };
    let preset_swatches = |preset: &super::persist::ThemePreset| {
        let base = style::palette(preset.light_mode);
        let bg_c = style::parse_hex_color(&preset.bg_color).unwrap_or(base.main_bg);
        let surface_c = style::parse_hex_color(&preset.surface_color).unwrap_or(base.tray_bg);
        let accent_c = style::parse_hex_color(&preset.accent_color).unwrap_or(base.maroon);
        row![swatch_sq(bg_c), swatch_sq(surface_c), swatch_sq(accent_c)].spacing(4)
    };
    let has_presets = !state.gui_cfg.theme_presets.is_empty();
    let colors_match_any_preset = state.gui_cfg.theme_presets.iter().any(|pr| {
        super::update_settings::preset_colors_eq(
            pr,
            s.light_mode,
            &s.bg_color,
            &s.surface_color,
            &s.accent_color,
        )
    });
    let selected_preset = state
        .selected_preset
        .as_deref()
        .and_then(|n| state.gui_cfg.theme_presets.iter().find(|pr| pr.name == n));
    let can_update = has_presets
        && match selected_preset {
            Some(sel) => !super::update_settings::preset_colors_eq(
                sel,
                s.light_mode,
                &s.bg_color,
                &s.surface_color,
                &s.accent_color,
            ),
            None => !colors_match_any_preset,
        };
    let mut presets_inner = column![].spacing(6);
    if has_presets {
        let is_open = state.preset_dropdown_open;
        let mut trigger_row = row![
            text(
                selected_preset
                    .map(|pr| pr.name.as_str())
                    .unwrap_or("Choose saved preset..."),
            )
            .size(13)
            .color(if selected_preset.is_some() { p.text } else { p.dim })
            .width(Length::Fill),
        ]
        .spacing(8)
        .align_y(Vertical::Center);
        if let Some(sel) = selected_preset {
            trigger_row = trigger_row.push(preset_swatches(sel));
        }
        trigger_row = trigger_row.push(super::tint_svg(
            if is_open {
                &state.icons.chevron_up
            } else {
                &state.icons.chevron_down
            },
            12.0,
            p.muted,
        ));
        let trigger = button(trigger_row)
            .width(Length::Fill)
            .padding([6, 10])
            .on_press(Message::TogglePresetDropdown)
            .style(move |_, st| {
                let hovered = matches!(st, button::Status::Hovered);
                button::Style {
                    background: Some(iced::Background::Color(p.main_bg)),
                    border: iced::Border {
                        radius: iced::border::Radius::from(6.0),
                        width: 1.0,
                        color: if is_open || hovered {
                            p.border_strong
                        } else {
                            p.border
                        },
                    },
                    text_color: p.text,
                    ..Default::default()
                }
            });
        let update_open = state.preset_update_open && can_update;
        let update_btn = button(icon_tip(
            super::tint_svg(
                &state.icons.update,
                15.0,
                if can_update { p.text } else { p.dim },
            )
            .into(),
            "Update preset",
            p,
            true,
        ))
        .width(34)
        .padding([7, 9])
        .on_press_maybe(can_update.then_some(Message::TogglePresetUpdateMenu))
        .style(move |_, st| {
            let hovered = can_update && matches!(st, button::Status::Hovered);
            if update_open {
                button::Style {
                    background: Some(iced::Background::Color(style::neutral_hover(p))),
                    border: iced::Border {
                        color: p.border_strong,
                        width: 1.0,
                        radius: iced::border::Radius::from(6.0),
                    },
                    text_color: p.text,
                    ..Default::default()
                }
            } else {
                style::soft_button(p, hovered)
            }
        });
        let mut top_group = column![
            row![update_btn, trigger]
                .spacing(10)
                .align_y(Vertical::Center),
        ]
        .spacing(6)
        .width(Length::Fill);
        if is_open {
            let mut list_col = column![].spacing(2);
            for preset in &state.gui_cfg.theme_presets {
                let active = state.selected_preset.as_deref() == Some(preset.name.as_str());
                let is_editing = state.editing_preset.as_deref() == Some(preset.name.as_str());
                let name_for_delete = preset.name.clone();
                let main_part: Element<'_, Message> = if is_editing {
                    container(
                        row![
                            text_input("Preset name", &state.editing_preset_name)
                                .id(state.preset_rename_input_id.clone())
                                .on_input(Message::PresetRenameChanged)
                                .on_submit(Message::CommitRenamePreset)
                                .padding([2, 4])
                                .size(13)
                                .width(Length::Fill)
                                .style(move |_, _| text_input::Style {
                                    background: iced::Background::Color(iced::Color::TRANSPARENT),
                                    border: iced::Border::default(),
                                    icon: p.muted,
                                    placeholder: p.dim,
                                    value: p.text,
                                    selection: style::SELECTION_COLOR,
                                }),
                            preset_swatches(preset),
                        ]
                        .spacing(8)
                        .align_y(Vertical::Center),
                    )
                    .width(Length::Fill)
                    .padding([4, 6])
                    .style(move |_| iced::widget::container::Style {
                        background: Some(iced::Background::Color(p.tray_bg)),
                        border: iced::Border {
                            color: p.border_strong,
                            width: 1.0,
                            radius: iced::border::Radius::from(5.0),
                        },
                        ..Default::default()
                    })
                    .into()
                } else {
                    let name_for_apply = preset.name.clone();
                    button(
                        row![
                            text(preset.name.clone())
                                .size(13)
                                .color(p.text)
                                .width(Length::Fill),
                            preset_swatches(preset),
                        ]
                        .spacing(8)
                        .align_y(Vertical::Center),
                    )
                    .width(Length::Fill)
                    .padding([6, 8])
                    .on_press(Message::ApplyThemePreset(name_for_apply))
                    .style(move |_, st| {
                        let hovered = matches!(st, button::Status::Hovered);
                        button::Style {
                            background: (active || hovered).then_some(iced::Background::Color(
                                style::neutral_hover(p),
                            )),
                            border: iced::Border {
                                radius: iced::border::Radius::from(5.0),
                                ..Default::default()
                            },
                            text_color: p.text,
                            ..Default::default()
                        }
                    })
                    .into()
                };
                let edit_btn = if is_editing {
                    icon_tip(
                        button(super::tint_svg(&state.icons.checkmark, 13.0, p.green_text))
                            .padding([6, 7])
                            .on_press(Message::CommitRenamePreset)
                            .style(move |_, st| {
                                let hovered = matches!(st, button::Status::Hovered);
                                button::Style {
                                    background: hovered
                                        .then_some(iced::Background::Color(style::neutral_hover(p))),
                                    border: iced::Border {
                                        radius: iced::border::Radius::from(5.0),
                                        ..Default::default()
                                    },
                                    ..Default::default()
                                }
                            })
                            .into(),
                        "Save name",
                        p,
                        false,
                    )
                } else {
                    let name_for_edit = preset.name.clone();
                    icon_tip(
                        button(super::tint_svg(&state.icons.edit, 13.0, p.muted))
                            .padding([6, 7])
                            .on_press(Message::StartRenamePreset(name_for_edit))
                            .style(move |_, st| {
                                let hovered = matches!(st, button::Status::Hovered);
                                button::Style {
                                    background: hovered
                                        .then_some(iced::Background::Color(style::neutral_hover(p))),
                                    border: iced::Border {
                                        radius: iced::border::Radius::from(5.0),
                                        ..Default::default()
                                    },
                                    ..Default::default()
                                }
                            })
                            .into(),
                        "Rename preset",
                        p,
                        false,
                    )
                };
                let del_btn = icon_tip(
                    button(super::tint_svg(&state.icons.trash, 13.0, p.red_text))
                        .padding([6, 7])
                        .on_press(Message::DeleteThemePreset(name_for_delete))
                        .style(move |_, st| {
                            let hovered = matches!(st, button::Status::Hovered);
                            button::Style {
                                background: hovered
                                    .then_some(iced::Background::Color(style::neutral_hover(p))),
                                border: iced::Border {
                                    radius: iced::border::Radius::from(5.0),
                                    ..Default::default()
                                },
                                ..Default::default()
                            }
                        })
                        .into(),
                    "Delete preset",
                    p,
                    false,
                );
                list_col = list_col.push(
                    row![main_part, edit_btn, del_btn]
                        .spacing(2)
                        .align_y(Vertical::Center),
                );
            }
            let menu_box = container(list_col)
                .width(Length::Fill)
                .padding(4)
                .style(move |_| style::panel(p, p.main_bg, 6.0));
            top_group = top_group.push(
                row![space().width(34), menu_box]
                    .spacing(10)
                    .align_y(Vertical::Top),
            );
        }
        if update_open {
            let mut update_col = column![
                row![
                    text("Choose preset to update with current colors")
                        .size(11.5)
                        .color(p.muted)
                        .width(Length::Fill),
                    button(text("Cancel").size(11.5).color(p.muted))
                        .padding([2, 6])
                        .on_press(Message::TogglePresetUpdateMenu)
                        .style(move |_, st| {
                            let hovered = matches!(st, button::Status::Hovered);
                            button::Style {
                                background: hovered
                                    .then_some(iced::Background::Color(style::neutral_hover(p))),
                                border: iced::Border {
                                    radius: iced::border::Radius::from(4.0),
                                    ..Default::default()
                                },
                                text_color: p.text,
                                ..Default::default()
                            }
                        }),
                ]
                .spacing(8)
                .align_y(Vertical::Center),
            ]
            .spacing(4);
            for preset in &state.gui_cfg.theme_presets {
                let name_for_update = preset.name.clone();
                let row_btn = button(
                    row![
                        text(preset.name.clone())
                            .size(13)
                            .color(p.text)
                            .width(Length::Fill),
                        preset_swatches(preset),
                    ]
                    .spacing(8)
                    .align_y(Vertical::Center),
                )
                .width(Length::Fill)
                .padding([6, 8])
                .on_press(Message::UpdateThemePreset(name_for_update))
                .style(move |_, st| {
                    let hovered = matches!(st, button::Status::Hovered);
                    button::Style {
                        background: hovered
                            .then_some(iced::Background::Color(style::neutral_hover(p))),
                        border: iced::Border {
                            radius: iced::border::Radius::from(5.0),
                            ..Default::default()
                        },
                        text_color: p.text,
                        ..Default::default()
                    }
                });
                update_col = update_col.push(row_btn);
            }
            let update_box = container(update_col)
                .width(Length::Fill)
                .padding(6)
                .style(move |_| style::panel(p, p.main_bg, 6.0));
            top_group = top_group.push(
                row![space().width(34), update_box]
                    .spacing(10)
                    .align_y(Vertical::Top),
            );
        }
        let top_group = mouse_area(top_group)
            .on_enter(Message::PresetMenuHover(true))
            .on_exit(Message::PresetMenuHover(false));
        presets_inner = presets_inner.push(
            row![
                container(text("Color presets").size(13).color(p.text))
                    .width(190)
                    .height(30)
                    .align_y(Vertical::Center),
                top_group,
            ]
            .spacing(10)
            .align_y(Vertical::Top),
        );
    }
    let can_save = !state.preset_name_input.trim().is_empty();
    let save_btn = button(icon_tip(
        super::tint_svg(
            &state.icons.save,
            15.0,
            if can_save { p.text } else { p.dim },
        )
        .into(),
        "Save preset",
        p,
        true,
    ))
    .width(34)
    .padding([7, 9])
    .on_press_maybe(can_save.then_some(Message::SaveThemePreset))
    .style(move |_, st| style::soft_button(p, can_save && matches!(st, button::Status::Hovered)));
    let create_pill = container(
        row![
            text_input("Create new preset (Type Preset Name)", &state.preset_name_input)
                .on_input(Message::PresetNameChanged)
                .on_submit(Message::SaveThemePreset)
                .padding([6, 4])
                .size(13)
                .width(Length::Fill)
                .style(move |_, _| text_input::Style {
                    background: iced::Background::Color(iced::Color::TRANSPARENT),
                    border: iced::Border::default(),
                    icon: p.muted,
                    placeholder: p.dim,
                    value: p.text,
                    selection: style::SELECTION_COLOR,
                }),
            row![
                swatch_sq(bg_preview),
                swatch_sq(surface_preview),
                swatch_sq(accent_preview),
            ]
            .spacing(4),
            space().width(12),
        ]
        .spacing(8)
        .align_y(Vertical::Center),
    )
    .width(Length::Fill)
    .padding([0, 10])
    .style(move |_| iced::widget::container::Style {
        background: Some(iced::Background::Color(p.main_bg)),
        border: iced::Border {
            color: p.border,
            width: 1.0,
            radius: iced::border::Radius::from(6.0),
        },
        ..Default::default()
    });
    let name_row = row![
        if has_presets {
            Element::from(space().width(190))
        } else {
            Element::from(text("Color presets").size(13).color(p.text).width(190))
        },
        save_btn,
        create_pill,
    ]
    .spacing(10)
    .align_y(Vertical::Center);
    presets_inner = presets_inner.push(name_row);
    presets_inner = presets_inner.push(row![
        space().width(244),
        text(super::copy::THEME_PRESETS_DESC).size(11).color(p.dim),
    ]);
    pers_items = pers_items.push(
        container(presets_inner)
            .width(Length::Fill)
            .padding([12, 16])
            .style(move |_| style::panel(p, p.tray_bg, 9.0)),
    );
    pers_items = pers_items.push(setting_dropdown_row(
        p,
        "Appearance",
        super::copy::APPEARANCE_DESC,
        &["Dark", "Light"],
        Some(if s.light_mode { "Light" } else { "Dark" }),
        |chosen| Message::ToggleLightMode(chosen == "Light"),
    ));
    pers_items = pers_items.push(setting_dropdown_row(
        p,
        "Pane borders",
        super::copy::PANE_BORDERS_DESC,
        &["Enabled", "Disabled"],
        Some(if s.show_pane_borders {
            "Enabled"
        } else {
            "Disabled"
        }),
        |chosen| Message::TogglePaneBorders(chosen == "Enabled"),
    ));
    pers_items = pers_items.push(setting_dropdown_row(
        p,
        "Status circles",
        super::copy::STATUS_CIRCLES_DESC,
        &["Enabled", "Disabled"],
        Some(if s.show_status_circles {
            "Enabled"
        } else {
            "Disabled"
        }),
        |chosen| Message::ToggleStatusCircles(chosen == "Enabled"),
    ));
    pers_items = pers_items.push(setting_dropdown_row(
        p,
        "Playlist accounts",
        super::copy::PLAYLIST_OWNER_DESC,
        &["Enabled", "Disabled"],
        Some(if s.show_playlist_owner {
            "Enabled"
        } else {
            "Disabled"
        }),
        |chosen| Message::TogglePlaylistOwner(chosen == "Enabled"),
    ));
    pers_items = pers_items.push(setting_dropdown_row(
        p,
        "Thumbnail quality",
        super::copy::THUMB_QUALITY_DESC,
        &["Standard (240x135)", "High (480x270)", "Max (1280x720)"],
        Some(match s.thumb_quality.as_str() {
            "high" => "High (480x270)",
            "max" => "Max (1280x720)",
            _ => "Standard (240x135)",
        }),
        |chosen| {
            let key = match chosen {
                "High (480x270)" => "high",
                "Max (1280x720)" => "max",
                _ => "standard",
            };
            Message::EditThumbQuality(key.to_string())
        },
    ));
    pers_items = pers_items.push(setting_dropdown_row(
        p,
        "Close to tray",
        super::copy::CLOSE_TO_TRAY_DESC,
        &["Enabled", "Disabled"],
        Some(if s.close_to_tray {
            "Enabled"
        } else {
            "Disabled"
        }),
        |chosen| Message::ToggleCloseToTray(chosen == "Enabled"),
    ));
    pers_items = pers_items.push(setting_dropdown_row(
        p,
        "Console opens in",
        super::copy::CONSOLE_MODE_DESC,
        &["In-App Dock", "Separate Window", "System Terminal"],
        Some(match s.console_mode.as_str() {
            "window" => "Separate Window",
            "terminal" => "System Terminal",
            _ => "In-App Dock",
        }),
        |chosen| {
            let mapped = match chosen {
                "Separate Window" => "window",
                "System Terminal" => "terminal",
                _ => "in_app",
            };
            Message::EditConsoleMode(mapped.to_string())
        },
    ));

    let personalization_card = column![
        row![
            text("Personalization")
                .size(14.5)
                .font(style::bold_font())
                .color(p.text),
            space::horizontal(),
            button(text("Reset Colors").size(11.5).color(p.muted))
                .padding([4, 10])
                .on_press_maybe(has_custom_colors.then_some(Message::ResetGuiColors))
                .style(move |_, st| style::soft_button(p, matches!(st, button::Status::Hovered))),
        ]
        .align_y(Vertical::Center),
        pers_items,
    ]
    .spacing(8);

    let shortcuts_card = settings_section_card(
        p,
        "Keyboard Shortcuts",
        column![
            container(shortcuts_col)
                .width(Length::Fill)
                .padding(16)
                .style(move |_| style::panel(p, p.tray_bg, 9.0)),
        ],
    );

    let sq = state.settings_query.trim().to_ascii_lowercase();
    let tab_matches = |tab: SettingsTab, keywords: &str| -> bool {
        if sq.is_empty() {
            state.settings_tab == SettingsTab::All || state.settings_tab == tab
        } else {
            keywords.contains(&sq)
        }
    };

    let mut form = Column::new().spacing(16).padding(Padding {
        top: 10.0,
        right: 12.0,
        bottom: 14.0,
        left: 0.0,
    });
    if tab_matches(
        SettingsTab::Dependencies,
        "dependencies yt-dlp ffmpeg firefox javascript deno node bun quickjs runtime install update check",
    ) {
        form = form.push(deps_card);
    }
    if tab_matches(
        SettingsTab::Sync,
        "sync downloads interval threads concurrency archive missing tracks browser cookies firefox login",
    ) {
        form = form.push(sync_card);
    }
    if tab_matches(
        SettingsTab::Paths,
        "paths tools downloads folder playlists md yt-dlp ffmpeg js runtime javascript deno node path",
    ) {
        form = form.push(paths_card);
    }
    if tab_matches(
        SettingsTab::Appearance,
        "appearance personalization theme light dark background surface tray accent color wheel console window terminal dock",
    ) {
        form = form.push(personalization_card);
    }
    if tab_matches(
        SettingsTab::Shortcuts,
        "shortcuts keyboard keybinds ctrl search console undo redo save duplicate delete move indent",
    ) {
        form = form.push(shortcuts_card);
    }

    let (_, sections_w) = state.clamped_pane_widths();
    let cat_btn = |tab: SettingsTab, icon: &svg::Handle, label: &'static str| {
        let active = sq.is_empty() && state.settings_tab == tab;
        let bar = container(space())
            .width(2)
            .height(16)
            .style(move |_| {
                style::pane_bg(if active {
                    p.text
                } else {
                    iced::Color::TRANSPARENT
                })
            });
        button(
            row![
                bar,
                super::tint_svg(icon, 14.0, if active { p.text } else { p.muted }),
                text(label).size(12.5).color(if active { p.text } else { p.muted }),
            ]
            .spacing(8)
            .align_y(Vertical::Center),
        )
        .width(Length::Fill)
        .padding([7, 8])
        .on_press(Message::SelectSettingsTab(tab))
        .style(move |_, st| {
            let hov = matches!(st, button::Status::Hovered);
            iced::widget::button::Style {
                background: if active {
                    Some(iced::Background::Color(style::neutral_hover(p)))
                } else if hov {
                    Some(iced::Background::Color(style::neutral_hover(p)))
                } else {
                    None
                },
                border: iced::Border {
                    radius: iced::border::Radius::from(6.0),
                    ..Default::default()
                },
                text_color: p.text,
                ..Default::default()
            }
        })
    };

    let cat_pane = mouse_area(
        container(
            column![
                header,
                column![
                    cat_btn(SettingsTab::All, &state.icons.settings_home, "All"),
                    cat_btn(SettingsTab::Dependencies, &state.icons.dependencies, "Dependencies"),
                    cat_btn(SettingsTab::Sync, &state.icons.cloud_download, "Sync & Downloads"),
                    cat_btn(SettingsTab::Paths, &state.icons.folder, "Paths & Tools"),
                    cat_btn(SettingsTab::Appearance, &state.icons.customization, "Personalization"),
                    cat_btn(SettingsTab::Shortcuts, &state.icons.keybinds, "Shortcuts"),
                ]
                .spacing(3),
            ]
            .spacing(12)
            .height(Length::Fill),
        )
        .width(sections_w)
        .height(Length::Fill)
        .padding(Padding {
            top: 10.0,
            right: 12.0,
            bottom: 0.0,
            left: 12.0,
        })
        .style(move |_| style::pane_bg(p.main_bg)),
    )
    .on_scroll(|delta| {
        let dy = match delta {
            iced::mouse::ScrollDelta::Lines { y, .. } => -y * 48.0,
            iced::mouse::ScrollDelta::Pixels { y, .. } => -y,
        };
        Message::ScrollSettingsBy(dy)
    });

    let divider = super::views::resize_divider(super::DragPane::Sections, p, state.show_pane_borders);

    let right_body = scrollable(form)
        .id(state.settings_scroll_id.clone())
        .on_scroll(|vp| {
            Message::Scrolled(super::ScrollTarget::Settings, vp.absolute_offset().y)
        })
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new().width(6).scroller_width(6),
        ))
        .style(move |t, st| style::clean_scrollbar(p, t, st));

    let right_pane = container(right_body)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: 22.0,
            bottom: 0.0,
            left: 20.0,
        })
        .style(move |_| style::pane_bg(p.main_bg));

    row![cat_pane, divider, right_pane]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn setting_dir_row<'a>(
    p: style::Palette,
    label: &'a str,
    description: &'a str,
    val: &'a str,
    icon: &'a svg::Handle,
    open_msg: Message,
    on_change: impl Fn(String) -> Message + 'a,
    apply_msg: Option<Message>,
    reset_msg: Option<Message>,
) -> Element<'a, Message> {
    let icon_btn = button(super::tint_svg(icon, 15.0, p.text))
        .width(34)
        .padding([7, 9])
        .on_press(open_msg)
        .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered)));
    let mut input = text_input("", val)
        .on_input(on_change)
        .padding([6, 10])
        .size(13)
        .width(Length::Fill)
        .style(move |_, s| style::search_input(p, s));
    if let Some(msg) = &apply_msg {
        input = input.on_submit(msg.clone());
    }
    let mut input_row = row![
        text(label).size(13).color(p.text).width(190),
        icon_btn,
        input,
    ]
    .spacing(10)
    .align_y(Vertical::Center);
    if let Some(msg) = apply_msg {
        input_row = input_row.push(
            button(text("Apply").size(12).color(p.primary_text))
                .padding([6, 12])
                .on_press(msg)
                .style(move |_, s| style::primary_button(p, matches!(s, button::Status::Hovered))),
        );
    }
    if let Some(msg) = reset_msg {
        input_row = input_row.push(
            button(text("Reset").size(11.5).color(p.muted))
                .padding([5, 10])
                .on_press(msg)
                .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
        );
    }
    let desc_col = description
        .lines()
        .fold(column![].spacing(3), |col, line| {
            col.push(text(line).size(11).color(p.dim))
        });

    container(
        column![
            input_row,
            row![space().width(244), desc_col],
        ]
        .spacing(4),
    )
    .width(Length::Fill)
    .padding([12, 16])
    .style(move |_| style::panel(p, p.tray_bg, 9.0))
    .into()
}

fn setting_row<'a>(
    p: style::Palette,
    label: &'a str,
    description: &'a str,
    placeholder: &'a str,
    val: &'a str,
    folder_btn: Option<(&'a svg::Handle, Message)>,
    on_change: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    let icon_slot: Element<'a, Message> = match folder_btn {
        Some((icon, msg)) => button(super::tint_svg(icon, 15.0, p.text))
            .width(34)
            .padding([7, 9])
            .on_press(msg)
            .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered)))
            .into(),
        None => space().width(34).into(),
    };

    // Keep description aligned cleanly beneath the pill: 190 (label) + 10 (spacing) + 34 (icon) + 10 (spacing) = 244px.
    let input_row = row![
        text(label).size(13).color(p.text).width(190),
        icon_slot,
        text_input(placeholder, val)
            .on_input(on_change)
            .padding([6, 10])
            .size(13)
            .width(Length::Fill)
            .style(move |_, s| style::search_input(p, s)),
    ]
    .spacing(10)
    .align_y(Vertical::Center);

    let desc_col = description
        .lines()
        .fold(column![].spacing(3), |col, line| {
            col.push(text(line).size(11).color(p.dim))
        });

    container(
        column![
            input_row,
            row![space().width(244), desc_col],
        ]
        .spacing(4),
    )
    .width(Length::Fill)
    .padding([12, 16])
    .style(move |_| style::panel(p, p.tray_bg, 9.0))
    .into()
}

fn setting_threads_row<'a>(p: style::Palette, concurrency: usize) -> Element<'a, Message> {
    let mut options = vec![
        "1 (Low Usage)".to_string(),
        "2 (Balanced)".to_string(),
        "3 (Fast)".to_string(),
        "4 (Default)".to_string(),
    ];
    let selected = match concurrency {
        1 => "1 (Low Usage)".to_string(),
        2 => "2 (Balanced)".to_string(),
        3 => "3 (Fast)".to_string(),
        4 => "4 (Default)".to_string(),
        n => {
            let custom = format!("{n} (Custom)");
            options.push(custom.clone());
            custom
        }
    };
    let input_row = row![
        text("Download threads").size(13).color(p.text).width(190),
        space().width(34),
        pick_list(options, Some(selected), |chosen| {
            let n = chosen
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(4);
            Message::EditConcurrency(n)
        })
        .padding([6, 10])
        .text_size(13)
        .width(Length::Fill)
        .style(move |_, s| style::dropdown_style(p, s))
        .menu_style(move |_| style::dropdown_menu_style(p)),
    ]
    .spacing(10)
    .align_y(Vertical::Center);

    let mut desc_col = column![text(super::copy::DOWNLOAD_THREADS_DESC).size(11).color(p.dim)]
        .spacing(4);
    if concurrency > 4 {
        desc_col = desc_col.push(
            text(super::copy::DOWNLOAD_THREADS_HIGH_WARNING)
                .size(11.5)
                .color(p.red_text),
        );
    }

    container(
        column![input_row, row![space().width(244), desc_col]]
            .spacing(4),
    )
    .width(Length::Fill)
    .padding([12, 16])
    .style(move |_| style::panel(p, p.tray_bg, 9.0))
    .into()
}

fn setting_dropdown_row<'a, T: ToString + PartialEq + Clone + 'a>(
    p: style::Palette,
    label: &'a str,
    description: &'a str,
    options: &'a [T],
    selected: Option<T>,
    on_select: impl Fn(T) -> Message + 'a,
) -> Element<'a, Message> {
    let input_row = row![
        text(label).size(13).color(p.text).width(190),
        space().width(34),
        pick_list(options, selected, on_select)
            .padding([6, 10])
            .text_size(13)
            .width(Length::Fill)
            .style(move |_, s| style::dropdown_style(p, s))
            .menu_style(move |_| style::dropdown_menu_style(p)),
    ]
    .spacing(10)
    .align_y(Vertical::Center);

    let desc_col = description
        .lines()
        .fold(column![].spacing(3), |col, line| {
            col.push(text(line).size(11).color(p.dim))
        });

    container(
        column![
            input_row,
            row![space().width(244), desc_col],
        ]
        .spacing(4),
    )
    .width(Length::Fill)
    .padding([12, 16])
    .style(move |_| style::panel(p, p.tray_bg, 9.0))
    .into()
}

fn setting_color_row<'a>(
    p: style::Palette,
    label: &'a str,
    description: &'a str,
    placeholder: &'a str,
    val: &'a str,
    preview_color: iced::Color,
    picker_open: bool,
    on_toggle_picker: Message,
    on_change: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    let swatch = button(space())
        .width(34)
        .height(30)
        .padding(0)
        .on_press(on_toggle_picker)
        .style(move |_, st| {
            let hovered = matches!(st, button::Status::Hovered);
            button::Style {
                background: Some(iced::Background::Color(preview_color)),
                border: iced::Border {
                    color: if picker_open {
                        p.text
                    } else if hovered {
                        p.border_strong
                    } else {
                        p.border
                    },
                    width: if picker_open { 2.0 } else { 1.0 },
                    radius: iced::border::Radius::from(6.0),
                },
                ..Default::default()
            }
        });

    let input_row = row![
        text(label).size(13).color(p.text).width(190),
        swatch,
        text_input(placeholder, val)
            .on_input(on_change)
            .padding([6, 10])
            .size(13)
            .width(Length::Fill)
            .style(move |_, s| style::search_input(p, s)),
    ]
    .spacing(10)
    .align_y(Vertical::Center);

    let desc_col = description
        .lines()
        .fold(column![].spacing(3), |col, line| {
            col.push(text(line).size(11).color(p.dim))
        });

    container(
        column![
            input_row,
            row![space().width(244), desc_col],
        ]
        .spacing(4),
    )
    .width(Length::Fill)
    .padding([12, 16])
    .style(move |_| style::panel(p, p.tray_bg, 9.0))
    .into()
}

struct ColorWheelProgram {
    target: ColorTarget,
    hue: f32,
    sat: f32,
    preview: iced::Color,
}

#[derive(Default)]
struct ColorWheelState {
    dragging: bool,
}

impl ColorWheelProgram {
    fn hsv_at(bounds: iced::Rectangle, pos: iced::Point, clamp_radius: bool) -> Option<(f32, f32)> {
        let radius = bounds.width.min(bounds.height) * 0.5 - 1.5;
        let dx = pos.x - (bounds.x + bounds.width * 0.5);
        let dy = pos.y - (bounds.y + bounds.height * 0.5);
        let dist = (dx * dx + dy * dy).sqrt();
        if !clamp_radius && dist > radius + 2.0 {
            return None;
        }
        let sat = (dist / radius).clamp(0.0, 1.0);
        let hue = dy.atan2(dx).to_degrees().rem_euclid(360.0);
        Some((hue, sat))
    }
}

impl canvas::Program<Message> for ColorWheelProgram {
    type State = ColorWheelState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &iced::Event,
        bounds: iced::Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        match event {
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)) => {
                let pos = cursor.position()?;
                let (h, s) = Self::hsv_at(bounds, pos, false)?;
                state.dragging = true;
                Some(canvas::Action::publish(Message::ColorWheelChanged(self.target, h, s)).and_capture())
            }
            iced::Event::Mouse(iced::mouse::Event::CursorMoved { .. }) if state.dragging => {
                let pos = cursor.position()?;
                let (h, s) = Self::hsv_at(bounds, pos, true)?;
                Some(canvas::Action::publish(Message::ColorWheelChanged(self.target, h, s)).and_capture())
            }
            iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left))
                if state.dragging =>
            {
                state.dragging = false;
                Some(canvas::Action::capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: iced::Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry<iced::Renderer>> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let cx = bounds.width * 0.5;
        let cy = bounds.height * 0.5;
        let radius = cx.min(cy) - 1.5;
        let angle = self.hue.to_radians();
        let r = self.sat.clamp(0.0, 1.0) * radius;
        let pt = iced::Point::new(cx + r * angle.cos(), cy + r * angle.sin());

        frame.fill(&canvas::Path::circle(pt, 6.5), self.preview);
        frame.stroke(
            &canvas::Path::circle(pt, 7.5),
            canvas::Stroke::default()
                .with_width(1.5)
                .with_color(iced::Color::from_rgba(0.0, 0.0, 0.0, 0.75)),
        );
        frame.stroke(
            &canvas::Path::circle(pt, 6.0),
            canvas::Stroke::default()
                .with_width(1.5)
                .with_color(iced::Color::WHITE),
        );
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: iced::Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> iced::mouse::Interaction {
        if state.dragging {
            return iced::mouse::Interaction::Grabbing;
        }
        if let Some(pos) = cursor.position() {
            if Self::hsv_at(bounds, pos, false).is_some() {
                return iced::mouse::Interaction::Crosshair;
            }
        }
        iced::mouse::Interaction::default()
    }
}

fn shortcut_group_col<'a>(
    p: style::Palette,
    mono: iced::Font,
    title: &'a str,
    items: &[(&'a str, &[&'a str])],
) -> Element<'a, Message> {
    let mut col = column![text(title).size(10.5).color(p.dim)].spacing(6);
    for (idx, (desc, keys)) in items.iter().enumerate() {
        if idx > 0 {
            col = col.push(rule::horizontal(1).style(move |_| style::divider_rule(p)));
        }
        let mut key_row = Row::new().spacing(5).align_y(Vertical::Center);
        for (k_idx, key_label) in keys.iter().enumerate() {
            if k_idx > 0 {
                key_row = key_row.push(text("/").size(11).color(p.dim));
            }
            key_row = key_row.push(
                container(
                    text(*key_label)
                        .size(11)
                        .font(mono)
                        .color(p.text)
                        .wrapping(text::Wrapping::None),
                )
                .padding([2, 7])
                .style(move |_| style::panel(p, p.console_dark_bg, 4.0)),
            );
        }
        col = col.push(
            row![
                text(*desc).size(12).color(p.muted).width(Length::Fill),
                key_row,
            ]
            .spacing(10)
            .padding([3, 0])
            .align_y(Vertical::Center),
        );
    }
    col.width(Length::FillPortion(1)).into()
}

fn settings_section_card<'a>(
    p: style::Palette,
    title: &'a str,
    body: Column<'a, Message>,
) -> Element<'a, Message> {
    column![
        text(title)
            .size(14.5)
            .font(style::bold_font())
            .color(p.text),
        body,
    ]
    .spacing(8)
    .into()
}

fn view_settings_dependencies_card<'a>(
    state: &'a AppState,
    p: style::Palette,
) -> Element<'a, Message> {
    let r = &state.tool_report;
    let subtitle = if r.ytdlp.is_none() || r.ffmpeg.is_none() || r.js_runtime.is_none() {
        super::copy::DEPS_MISSING_REQUIRED
    } else if r.firefox.is_none() {
        super::copy::DEPS_MISSING_OPTIONAL
    } else {
        super::copy::DEPS_ALL_READY
    };

    let mut card_content = column![
        text(subtitle).size(11.5).color(p.dim),
        rule::horizontal(1).style(move |_| style::divider_rule(p)),
        view_deps_list(state, p, true),
        view_deps_actions(state, p, false),
    ]
    .spacing(10);

    if let Some(status) = &state.deps_status {
        card_content = card_content.push(text(status).size(12).color(p.muted));
    }
    if let Some(err) = &state.deps_error {
        card_content = card_content.push(text(err).size(12).color(p.red_text));
    }

    column![
        text("Dependencies")
            .size(14.5)
            .font(style::bold_font())
            .color(p.text),
        container(card_content)
            .width(Length::Fill)
            .padding(16)
            .style(move |_| style::panel(p, p.tray_bg, 10.0)),
    ]
    .spacing(8)
    .into()
}

pub fn view_missing_dependencies_page<'a>(state: &'a AppState) -> Element<'a, Message> {
    let p = state.palette();
    let r = &state.tool_report;
    let missing_required = r.ytdlp.is_none() || r.ffmpeg.is_none() || r.js_runtime.is_none();

    let subtitle = if missing_required {
        "yt-dlp, ffmpeg, and a JavaScript runtime are required to fetch playlists and convert audio. Firefox is recommended for YouTube cookie authentication."
    } else {
        "Required tools are ready. Firefox is recommended so yt-dlp can read signed-in YouTube cookies reliably."
    };

    let deps_list = container(view_deps_list(state, p, false))
        .width(440)
        .padding([12, 14])
        .style(move |_| style::panel(p, p.tray_bg, 10.0));

    let mut card = column![
        text("Missing dependencies").size(20).color(p.text),
        container(text(subtitle).size(12).color(p.muted).align_x(Horizontal::Center))
            .max_width(440),
        deps_list,
        view_deps_actions(state, p, true),
    ]
    .spacing(12)
    .align_x(Horizontal::Center);

    if let Some(status) = &state.deps_status {
        card = card.push(text(status).size(12).color(p.muted));
    }
    if let Some(err) = &state.deps_error {
        card = card.push(
            container(text(err).size(12).color(p.red_text).align_x(Horizontal::Center))
                .max_width(460),
        );
    }

    container(card)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .padding(24)
        .style(move |_| style::pane_bg(p.main_bg))
        .into()
}

fn view_deps_list<'a>(
    state: &'a AppState,
    p: style::Palette,
    show_tip: bool,
) -> Element<'a, Message> {
    let r = &state.tool_report;
    let (js_badge, js_icon, js_url) = match &r.js_runtime {
        Some((rt, _)) => {
            let (icon, url) = match *rt {
                "deno" => (&state.icons.deno, "https://deno.com/"),
                "node" => (&state.icons.nodejs, "https://nodejs.org/"),
                "bun" => (&state.icons.bun, "https://bun.sh/"),
                "quickjs" => (&state.icons.quickjs, "https://bellard.org/quickjs/"),
                _ => (&state.icons.javascript, "https://deno.com/"),
            };
            (format!("({rt}) Installed"), icon, url)
        }
        None => ("Missing".to_string(), &state.icons.javascript, "https://deno.com/"),
    };
    let mut list = column![
        dep_status_row(
            p,
            "yt-dlp",
            super::copy::DEP_YTDLP_DESC,
            &state.icons.ytdlp,
            "https://github.com/yt-dlp/yt-dlp/releases",
            r.ytdlp.is_some(),
            true,
            None,
        ),
        rule::horizontal(1).style(move |_| style::divider_rule(p)),
        dep_status_row(
            p,
            "ffmpeg",
            super::copy::DEP_FFMPEG_DESC,
            &state.icons.ffmpeg,
            "https://ffmpeg.org/download.html",
            r.ffmpeg.is_some(),
            true,
            None,
        ),
        rule::horizontal(1).style(move |_| style::divider_rule(p)),
        dep_status_row(
            p,
            "JavaScript Runtime",
            super::copy::DEP_JS_DESC,
            js_icon,
            js_url,
            r.js_runtime.is_some(),
            true,
            Some(js_badge),
        ),
        rule::horizontal(1).style(move |_| style::divider_rule(p)),
        dep_status_row(
            p,
            "Firefox",
            super::copy::DEP_FIREFOX_DESC,
            &state.icons.firefox,
            "https://www.mozilla.org/firefox/new/",
            r.firefox.is_some(),
            false,
            None,
        ),
    ]
    .spacing(8);
    if show_tip {
        list = list.push(
            container(
                text(super::copy::PLAYLIST_VISIBILITY_TIP)
                    .size(11)
                    .color(p.dim),
            )
            .padding(iced::Padding {
                top: 4.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }),
        );
    }
    list.into()
}

fn view_deps_actions<'a>(
    state: &'a AppState,
    p: style::Palette,
    onboarding: bool,
) -> Element<'a, Message> {
    let r = &state.tool_report;
    let missing_required = r.ytdlp.is_none() || r.ffmpeg.is_none() || r.js_runtime.is_none();
    let missing_firefox = r.firefox.is_none();
    let busy = state.installing_deps || state.installing_firefox || state.installing_js_runtime;
    let mut actions = Row::new().spacing(10).align_y(Vertical::Center);

    if missing_required {
        let label = if state.installing_deps {
            "Downloading..."
        } else {
            "Download Dependencies"
        };
        actions = actions.push(
            button(
                row![
                    super::tint_svg(&state.icons.download, 14.0, p.primary_text),
                    text(label).size(12.5).color(p.primary_text),
                ]
                .spacing(7)
                .align_y(Vertical::Center),
            )
            .padding([8, 16])
            .on_press_maybe((!busy).then_some(Message::InstallRequiredDeps))
            .style(move |_, s| style::primary_button(p, matches!(s, button::Status::Hovered))),
        );
    }

    if missing_firefox {
        let label = if state.installing_firefox {
            "Downloading Firefox..."
        } else {
            "Install Firefox"
        };
        actions = actions.push(
            button(text(label).size(12.5).color(if missing_required {
                p.text
            } else {
                p.primary_text
            }))
            .padding([8, 16])
            .on_press_maybe((!busy).then_some(Message::InstallFirefox))
            .style(move |_, s| {
                let hov = matches!(s, button::Status::Hovered);
                if missing_required {
                    style::soft_button(p, hov)
                } else {
                    style::primary_button(p, hov)
                }
            }),
        );
    }

    actions = actions.push(
        button(text("Refresh").size(12).color(p.muted))
            .padding([8, 12])
            .on_press_maybe((!busy).then_some(Message::RecheckDeps))
            .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
    );

    if onboarding {
        if missing_required {
            actions = actions.push(
                button(text("Open Settings").size(12).color(p.muted))
                    .padding([8, 12])
                    .on_press(Message::SelectPage(NavPage::Settings))
                    .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
            );
        } else {
            actions = actions.push(
                button(text("Continue without Firefox").size(12).color(p.muted))
                    .padding([8, 12])
                    .on_press(Message::DismissDepsPrompt)
                    .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
            );
        }
    }

    actions.into()
}

fn dep_status_row<'a>(
    p: style::Palette,
    name: &'a str,
    desc: &'a str,
    logo: &'a svg::Handle,
    download_url: &'a str,
    ready: bool,
    required: bool,
    custom_badge: Option<String>,
) -> Element<'a, Message> {
    let (badge_text, badge_color) = if ready {
        (custom_badge.unwrap_or_else(|| "Installed".to_string()), p.green_text)
    } else if required {
        (custom_badge.unwrap_or_else(|| "Missing".to_string()), p.red_text)
    } else {
        (custom_badge.unwrap_or_else(|| "Missing".to_string()), p.yellow_text)
    };

    let lead_icon: Element<'a, Message> = button(
        container(
            svg(logo.clone())
                .width(18)
                .height(18)
                .content_fit(ContentFit::Contain),
        )
        .width(22)
        .center_x(22),
    )
    .padding(2)
    .on_press(Message::OpenUrl(download_url.to_string()))
    .style(move |_, s| style::flat_link_button(p, matches!(s, button::Status::Hovered)))
    .into();

    row![
        lead_icon,
        column![
            text(name).size(13).color(p.text),
            text(desc).size(11).color(p.dim),
        ]
        .spacing(1)
        .width(Length::Fill),
        text(badge_text).size(12).color(badge_color),
    ]
    .spacing(10)
    .align_y(Vertical::Center)
    .into()
}

pub(super) fn view_playlist_settings_panel<'a>(
    state: &'a AppState,
    p: style::Palette,
    pl: &'a super::LoadedPlaylist,
) -> Element<'a, Message> {
    let cfg_pl = state.cfg.playlists.get(state.active_pl);
    let source_of_truth = cfg_pl
        .map(|c| c.source_of_truth)
        .unwrap_or(crate::config::SourceOfTruth::Remote);
    let follow_remote_order = cfg_pl.is_some_and(|c| c.follow_remote_order);
    let is_read_only = source_of_truth == crate::config::SourceOfTruth::Remote;
    let has_custom_md = cfg_pl.is_some_and(|c| !c.md_file.trim().is_empty());
    let md_display = pl.md_path.display().to_string();

    let mut form = Column::new().spacing(16).padding(Padding {
        top: 6.0,
        right: 12.0,
        bottom: 14.0,
        left: 0.0,
    });

    let follow_order_row: Element<'_, Message> = if is_read_only {
        setting_dropdown_row(
            p,
            "Apply online order",
            super::copy::PL_FOLLOW_REMOTE_ORDER_DESC,
            &["Disabled", "Enabled"],
            Some(if follow_remote_order {
                "Enabled"
            } else {
                "Disabled"
            }),
            |chosen| Message::SetPlaylistFollowRemoteOrder(chosen == "Enabled"),
        )
    } else {
        container(
            column![
                row![
                    text("Apply online order").size(13).color(p.dim).width(190),
                    space().width(34),
                    container(
                        text(if follow_remote_order {
                            "Enabled"
                        } else {
                            "Disabled"
                        })
                        .size(13)
                        .color(p.dim),
                    )
                    .width(Length::Fill)
                    .padding([6, 10])
                    .style(move |_| iced::widget::container::Style {
                        background: Some(iced::Background::Color(p.tray_bg)),
                        border: iced::Border {
                            radius: iced::border::Radius::from(6.0),
                            width: 1.0,
                            color: p.border,
                        },
                        ..Default::default()
                    }),
                ]
                .spacing(10)
                .align_y(Vertical::Center),
                row![
                    space().width(244),
                    text(super::copy::PL_FOLLOW_REMOTE_ORDER_DESC)
                        .size(11)
                        .color(p.dim),
                ],
            ]
            .spacing(4),
        )
        .width(Length::Fill)
        .padding([12, 16])
        .style(move |_| style::panel(p, p.tray_bg, 9.0))
        .into()
    };

    form = form.push(settings_section_card(
        p,
        "Sync & Push",
        column![
            setting_dropdown_row(
                p,
                "Source of truth",
                super::copy::PL_SOURCE_OF_TRUTH_DESC,
                &[
                    "Both (Pull & Push)",
                    "Remote (Read-only)",
                    "Local (Push-only)",
                ],
                Some(source_of_truth.label()),
                |chosen| {
                    Message::SetPlaylistSourceOfTruth(crate::config::SourceOfTruth::from_label(
                        chosen,
                    ))
                },
            ),
            follow_order_row,
        ]
        .spacing(8),
    ));

    let path_card = |label: &'static str,
                     desc: &'static str,
                     val: String,
                     pick_msg: Message,
                     reset_msg: Option<Message>,
                     on_edit: fn(String) -> Message| {
        let icon_btn = button(super::tint_svg(&state.icons.folder, 15.0, p.text))
            .width(34)
            .padding([7, 9])
            .on_press(pick_msg)
            .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered)));
        let mut input_row = row![
            text(label).size(13).color(p.text).width(190),
            icon_btn,
            text_input("", &val)
                .on_input(on_edit)
                .padding([6, 10])
                .size(13)
                .width(Length::Fill)
                .style(move |_, s| style::search_input(p, s)),
        ]
        .spacing(10)
        .align_y(Vertical::Center);
        if let Some(rm) = reset_msg {
            input_row = input_row.push(
                button(text("Reset").size(11.5).color(p.muted))
                    .padding([5, 10])
                    .on_press(rm)
                    .style(move |_, s| style::soft_button(p, matches!(s, button::Status::Hovered))),
            );
        }
        container(
            column![
                input_row,
                row![space().width(244), text(desc).size(11).color(p.dim)],
            ]
            .spacing(4),
        )
        .width(Length::Fill)
        .padding([12, 16])
        .style(move |_| style::panel(p, p.tray_bg, 9.0))
    };
    form = form.push(settings_section_card(
        p,
        "Files",
        column![
            path_card(
                "Markdown file",
                super::copy::PL_MD_FILE_DESC,
                md_display,
                Message::PickPlaylistFile,
                has_custom_md.then_some(Message::ResetPlaylistMdFile),
                Message::EditPlaylistMdFile,
            ),
        ]
        .spacing(8),
    ));

    let open_cfg_btn = button(
        row![
            super::tint_svg(&state.icons.folder, 13.0, p.muted),
            text("Open config.toml").size(12).color(p.muted),
        ]
        .spacing(6)
        .align_y(Vertical::Center),
    )
    .padding([2, 0])
    .on_press(Message::OpenConfigFile)
    .style(move |_, s| style::flat_link_button(p, matches!(s, button::Status::Hovered)));

    column![
        column![
            text("Playlist Settings")
                .size(20)
                .font(style::bold_font())
                .color(p.text),
            open_cfg_btn,
        ]
        .spacing(2),
        scrollable(form)
            .id(state.pl_settings_scroll_id.clone())
            .height(Length::Fill)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(6).scroller_width(6),
            ))
            .style(move |t, s| style::clean_scrollbar(p, t, s)),
    ]
    .spacing(10)
    .height(Length::Fill)
    .into()
}
