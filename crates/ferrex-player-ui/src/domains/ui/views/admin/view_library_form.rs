use crate::{
    common::focus::ids,
    domains::{
        library::{media_root_browser, types::LibraryFormData},
        ui::{
            catalog, messages::UiMessage, settings_ui::SettingsUiMessage, theme,
        },
    },
    infra::design_tokens::SizeProvider,
    state::State,
};
use ferrex_core::player_prelude::{MediaRootEntry, MediaRootEntryKind};
use iced::{
    Element, Length,
    widget::{
        Space, button, checkbox, column, container, radio, responsive, row,
        scrollable, text, text_input,
    },
};

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_library_form<'a>(
    state: &'a State,
    form_data: &'a LibraryFormData,
) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let mut content = column![]
        .spacing(sizes.scale(20.0))
        .padding(sizes.scale(20.0));
    let browser_state = &state.domains.library.state.media_root_browser;

    content = content.push(
        column![
            button(text("Back to Libraries").size(sizes.font.caption))
                .on_press_maybe(
                    (!catalog::registering(state))
                        .then(|| SettingsUiMessage::HideLibraryForm.into())
                )
                .style(theme::Button::Secondary.style()),
            text(if form_data.editing {
                "Edit library"
            } else {
                "Create library"
            })
            .size(sizes.font.title)
        ]
        .spacing(sizes.scale(12.0)),
    );

    // Keep a stable widget tree before the form fields to preserve focus when
    // validation errors appear/disappear.
    let error_box: Element<'a, UiMessage> =
        if state.domains.library.state.library_form_errors.is_empty() {
            Space::new().into()
        } else {
            container(
                column(
                    state
                        .domains
                        .library
                        .state
                        .library_form_errors
                        .iter()
                        .map(|error| {
                            text(error)
                                .size(sizes.font.caption)
                                .color(theme::MediaServerTheme::ERROR_COLOR)
                                .into()
                        })
                        .collect::<Vec<_>>(),
                )
                .spacing(sizes.scale(5.0)),
            )
            .padding(sizes.scale(10.0))
            .style(theme::Container::ErrorBox.style())
            .width(Length::Fill)
            .into()
        };
    content = content.push(error_box);

    // Form fields
    let mut form_content = column![].spacing(sizes.scale(15.0));

    // Library Name
    form_content = form_content.push(
        column![
            text("Library Name")
                .size(sizes.font.caption)
                .color(theme::MediaServerTheme::TEXT_SECONDARY),
            text_input("Enter library name", &form_data.name)
                .on_input_maybe((!catalog::registering(state)).then_some(|s| {
                    SettingsUiMessage::UpdateLibraryFormName(s).into()
                }))
                .id(ids::library_form_name())
                .padding(sizes.scale(10.0))
                .size(sizes.font.body),
        ]
        .spacing(sizes.scale(5.0)),
    );

    let personal = catalog::personal_form(state);
    let mut kinds = vec![("Movies", "Movies"), ("TV Shows", "TvShows")];
    if !form_data.editing && catalog::can_create(state) {
        kinds.push(("Personal Videos", catalog::PERSONAL));
    }
    form_content = form_content.push(
        column![
            text("Library Type")
                .size(sizes.font.caption)
                .color(theme::MediaServerTheme::TEXT_SECONDARY),
            row(kinds.into_iter().map(|(label, kind)| {
                container(
                    radio(
                        label,
                        kind,
                        Some(form_data.library_type.as_str()),
                        |value| {
                            SettingsUiMessage::UpdateLibraryFormType(
                                value.to_string(),
                            )
                            .into()
                        },
                    )
                    .text_size(sizes.font.body),
                )
                .id(format!("library-type-{kind}"))
                .into()
            }))
            .spacing(sizes.scale(24.0))
            .wrap()
        ]
        .spacing(sizes.scale(5.0)),
    );

    if personal {
        form_content = form_content.push(catalog::folders(state));
    } else {
        // Paths
        form_content = form_content.push(
            column![
                text("Media Paths")
                    .size(sizes.font.caption)
                    .color(theme::MediaServerTheme::TEXT_SECONDARY),
                text("Enter one or more paths separated by commas")
                    .size(sizes.font.small)
                    .color(theme::MediaServerTheme::TEXT_DIMMED),
                text_input(
                    "e.g., /media/movies, /mnt/storage/films",
                    &form_data.paths
                )
                .on_input(
                    |s| SettingsUiMessage::UpdateLibraryFormPaths(s).into()
                )
                .id(ids::library_form_paths())
                .padding(sizes.scale(10.0))
                .size(sizes.font.body),
            ]
            .spacing(sizes.scale(5.0)),
        );

        let root_hint = browser_state
            .media_root
            .as_ref()
            .map(|root| format!("Container root: {}", root))
            .unwrap_or_else(|| {
                "Container media root not yet reported by server".into()
            });
        let mut root_info = column![
            text(root_hint)
                .size(sizes.font.small)
                .color(theme::MediaServerTheme::TEXT_DIMMED),
        ]
        .spacing(sizes.scale(2.0));
        if browser_state.visible {
            root_info = root_info.push(
                text(format!("Browsing: {}", browser_state.display_path))
                    .size(sizes.font.small)
                    .color(theme::MediaServerTheme::TEXT_DIMMED),
            );
        }
        form_content = form_content.push(
            row![
                button(
                    text("Browse Server Media Root").size(sizes.font.caption)
                )
                .on_press(
                    SettingsUiMessage::LibraryMediaRoot(
                        media_root_browser::Message::Open
                    )
                    .into()
                )
                .style(theme::Button::Secondary.style()),
                Space::new().width(Length::Fixed(sizes.scale(12.0))),
                root_info.width(Length::Fill),
            ]
            .align_y(iced::Alignment::Center)
            .spacing(sizes.scale(10.0)),
        );

        // Scan Interval
        form_content = form_content.push(
        column![
            text("Automatic Scan Interval (minutes)")
                .size(sizes.font.caption)
                .color(theme::MediaServerTheme::TEXT_SECONDARY),
            text("Minimum 1 minute; disable automatic sweeps with the checkbox below")
                .size(sizes.font.small)
                .color(theme::MediaServerTheme::TEXT_DIMMED),
            text_input("15", &form_data.scan_interval_minutes)
                .on_input(|s| {
                    SettingsUiMessage::UpdateLibraryFormScanInterval(s).into()
                })
                .id(ids::library_form_scan_interval())
                .padding(sizes.scale(10.0))
                .size(sizes.font.body),
        ]
        .spacing(sizes.scale(5.0)),
    );

        // Enabled checkbox
        form_content = form_content.push(
            checkbox(form_data.enabled)
                .on_toggle(|_| {
                    SettingsUiMessage::ToggleLibraryFormEnabled.into()
                })
                .label("Enabled")
                .style(theme::Checkbox::style())
                .spacing(sizes.scale(8.0))
                .text_size(sizes.font.body),
        );

        form_content = form_content.push(
            checkbox(form_data.auto_scan)
                .on_toggle(|_| {
                    SettingsUiMessage::ToggleLibraryFormAutoScan.into()
                })
                .label("Run automatic maintenance scans")
                .style(theme::Checkbox::style())
                .spacing(sizes.scale(8.0))
                .text_size(sizes.font.body),
        );

        form_content = form_content.push(
            checkbox(form_data.watch_for_changes)
                .on_toggle(|_| {
                    SettingsUiMessage::ToggleLibraryFormWatchForChanges.into()
                })
                .label("Watch for filesystem changes")
                .style(theme::Checkbox::style())
                .spacing(sizes.scale(8.0))
                .text_size(sizes.font.body),
        );

        if !form_data.editing {
            form_content = form_content.push(
                checkbox(form_data.start_scan)
                    .on_toggle(|_| {
                        SettingsUiMessage::ToggleLibraryFormStartScan.into()
                    })
                    .label("Start scan immediately")
                    .style(theme::Checkbox::style())
                    .spacing(sizes.scale(8.0))
                    .text_size(sizes.font.body),
            );
        }
    }
    content = content.push(
        container(form_content.padding(sizes.scale(20.0)))
            .style(theme::Container::Card.style())
            .width(Length::Fill),
    );

    // Action buttons
    content = content.push(
        row![
            Space::new().width(Length::Fill),
            button(text("Cancel").size(sizes.font.caption))
                .on_press_maybe(
                    (!catalog::registering(state))
                        .then(|| SettingsUiMessage::HideLibraryForm.into())
                )
                .style(theme::Button::Secondary.style()),
            Space::new().width(Length::Fixed(sizes.scale(10.0))),
            button(
                text(if form_data.editing {
                    "Update Library"
                } else {
                    "Create Library"
                })
                .size(sizes.font.caption)
            )
            .on_press_maybe(
                (!personal || catalog::can_submit(state))
                    .then(|| SettingsUiMessage::SubmitLibraryForm.into())
            )
            .style(theme::Button::Primary.style()),
        ]
        .align_y(iced::Alignment::Center),
    );

    crate::domains::settings::workspace::track_viewport(
        state,
        crate::domains::settings::workspace::Location::LibraryForm(
            form_data.id,
        ),
        scrollable(
            container(content)
                .width(Length::Fill)
                .height(Length::Shrink),
        )
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::default(),
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::Scrollable::style()),
    )
    .into()
}

pub fn view_media_root_browser(state: &State) -> Element<'_, UiMessage> {
    responsive(move |bounds| media_root_browser_panel(state, bounds)).into()
}

fn media_root_browser_panel(
    state: &State,
    bounds: iced::Size,
) -> Element<'_, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    // Preserve the requested font scale, while leaving room for folder actions
    // in a short viewport instead of multiplying all surrounding whitespace.
    let compact =
        bounds.height < sizes.scale(420.0) || bounds.width < sizes.scale(720.0);
    let outer_padding = if compact {
        sizes.spacing.xs.min(8.0)
    } else {
        sizes.spacing.md.min(24.0)
    };
    let panel_padding = if compact {
        sizes.spacing.sm.min(12.0)
    } else {
        sizes.spacing.lg.min(32.0)
    };
    let gap = if compact {
        sizes.spacing.sm.min(12.0)
    } else {
        sizes.spacing.md.min(24.0)
    };
    let browser = &state.domains.library.state.media_root_browser;
    let entries = browser.entries.clone();
    let breadcrumbs = browser.breadcrumbs.clone();

    let header = row![
        text("Choose a folder")
            .size(sizes.font.subtitle)
            .width(Length::Fill)
            .color(theme::MediaServerTheme::TEXT_PRIMARY),
        button(text("Close").size(sizes.font.caption))
            .on_press(
                SettingsUiMessage::LibraryMediaRoot(
                    media_root_browser::Message::Close
                )
                .into()
            )
            .style(theme::Button::Secondary.style())
            .padding([sizes.scale(6.0), sizes.scale(14.0)]),
    ]
    .spacing(gap)
    .align_y(iced::Alignment::Center);

    let mut body = column![].spacing(gap);

    body = body.push(
        text(
            browser
                .media_root
                .as_ref()
                .map(|root| format!("Container root: {}", root))
                .unwrap_or_else(|| {
                    "Container media root not configured yet.".into()
                }),
        )
        .size(sizes.font.caption)
        .color(theme::MediaServerTheme::TEXT_SECONDARY),
    );

    if !breadcrumbs.is_empty() {
        let buttons = breadcrumbs
            .into_iter()
            .map(|crumb| {
                let target = if crumb.relative_path.is_empty() {
                    None
                } else {
                    Some(crumb.relative_path.clone())
                };
                button(text(crumb.label).size(sizes.font.caption))
                    .on_press(
                        SettingsUiMessage::LibraryMediaRoot(
                            media_root_browser::Message::Browse {
                                path: target,
                            },
                        )
                        .into(),
                    )
                    .style(theme::Button::Secondary.style())
                    .padding([sizes.scale(4.0), sizes.scale(10.0)])
                    .into()
            })
            .collect::<Vec<_>>();
        body = body.push(
            row(buttons)
                .spacing(sizes.scale(6.0))
                .align_y(iced::Alignment::Center)
                .wrap(),
        );
    }

    if let Some(error) = &browser.error {
        body = body.push(
            container(
                text(error)
                    .size(sizes.font.small)
                    .color(theme::MediaServerTheme::ERROR_COLOR),
            )
            .padding([sizes.scale(8.0), sizes.scale(12.0)])
            .style(theme::Container::ErrorBox.style()),
        );
    }

    let list: Element<'_, UiMessage> = if browser.is_loading {
        container(
            text("Loading…")
                .size(sizes.font.caption)
                .color(theme::MediaServerTheme::TEXT_SECONDARY),
        )
        .padding([sizes.scale(12.0), sizes.scale(0.0)])
        .into()
    } else if entries.is_empty() {
        container(
            text("This directory is empty.")
                .size(sizes.font.small)
                .color(theme::MediaServerTheme::TEXT_SECONDARY),
        )
        .padding([sizes.scale(12.0), sizes.scale(0.0)])
        .into()
    } else {
        let entry_elements = entries
            .into_iter()
            .map(|entry| render_media_root_entry(entry, sizes))
            .collect::<Vec<_>>();

        column(entry_elements).spacing(sizes.spacing.sm).into()
    };

    body = body.push(list);

    let panel = container(
        column![
            header,
            scrollable(body)
                .height(Length::Fill)
                .style(theme::Scrollable::style()),
        ]
        .spacing(gap),
    )
    .padding(panel_padding)
    .style(theme::Container::Modal.style())
    .width(Length::Fill)
    .max_width(sizes.scale(720.0))
    .height(Length::Fill)
    .max_height(sizes.scale(600.0));

    container(panel)
        .padding(outer_padding)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(theme::Container::ModalOverlay.style())
        .into()
}

fn render_media_root_entry(
    entry: MediaRootEntry,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let MediaRootEntry {
        name,
        relative_path,
        kind,
        is_symlink,
    } = entry;

    let descriptor = match kind {
        MediaRootEntryKind::Directory => "Directory",
        MediaRootEntryKind::File => "File",
        MediaRootEntryKind::Other => "Entry",
    };

    let display_path = if relative_path.is_empty() {
        "/".to_string()
    } else {
        relative_path.clone()
    };

    let mut info = column![
        text(name.clone())
            .size(sizes.font.caption)
            .color(theme::MediaServerTheme::TEXT_PRIMARY),
        text(format!("{descriptor} • {}", display_path))
            .size(sizes.font.small)
            .color(theme::MediaServerTheme::TEXT_SECONDARY),
    ]
    .spacing(sizes.scale(4.0));

    if is_symlink {
        info = info.push(
            text("Symbolic link")
                .size(sizes.font.small)
                .color(theme::MediaServerTheme::TEXT_DIMMED),
        );
    }

    let mut actions = iced::widget::Row::new().spacing(sizes.scale(6.0));
    if kind == MediaRootEntryKind::Directory {
        let target = if relative_path.is_empty() {
            None
        } else {
            Some(relative_path.clone())
        };
        actions = actions.push(
            button(text("Open").size(sizes.font.caption))
                .on_press(
                    SettingsUiMessage::LibraryMediaRoot(
                        media_root_browser::Message::Browse { path: target },
                    )
                    .into(),
                )
                .style(theme::Button::Secondary.style())
                .padding([sizes.scale(6.0), sizes.scale(12.0)]),
        );

        if name != ".." {
            actions = actions.push(
                button(text("Select").size(sizes.font.caption))
                    .on_press(
                        SettingsUiMessage::LibraryMediaRoot(
                            media_root_browser::Message::PathSelected(
                                relative_path.clone(),
                            ),
                        )
                        .into(),
                    )
                    .style(theme::Button::Primary.style())
                    .padding([sizes.scale(6.0), sizes.scale(12.0)]),
            );
        }
    }

    let icon = match kind {
        MediaRootEntryKind::Directory => "📁",
        MediaRootEntryKind::File => "📄",
        MediaRootEntryKind::Other => "❓",
    };

    container(
        row![
            text(icon).size(sizes.font.body_lg),
            info.width(Length::Fill),
            actions,
        ]
        .spacing(sizes.scale(12.0))
        .align_y(iced::Alignment::Center),
    )
    .padding([sizes.scale(6.0), sizes.scale(8.0)])
    .style(theme::Container::Default.style())
    .into()
}
