use super::{
    model::{
        CollectionLibraryInput, CollectionViewOrder,
        is_collection_member_visible,
    },
    state::CollectionWorkspace,
};

impl CollectionWorkspace {
    /// Local view changes perform no reads, inference or membership mutation.
    pub fn library_input(&self) -> Option<CollectionLibraryInput<'_>> {
        let published = self.published.as_ref()?;
        let (definition, members) = match &self.draft {
            Some(draft) => (&draft.definition, &draft.members),
            None => (&published.detail, &published.members),
        };
        let (members, query, order) = self.candidates.as_ref().map_or(
            (members, self.view.title_query.as_str(), self.view.order),
            |c| (&c.rows, c.query.as_str(), c.order),
        );
        let query = query.trim().to_lowercase();
        let mut rows: Vec<_> = members
            .iter()
            .filter(|member| is_collection_member_visible(member))
            .filter(|member| member.title.to_lowercase().contains(&query))
            .collect();
        match order {
            CollectionViewOrder::Saved => {}
            CollectionViewOrder::TitleAscending => {
                rows.sort_by_key(|member| member.title.to_lowercase())
            }
            CollectionViewOrder::TitleDescending => {
                rows.sort_by_key(|member| {
                    std::cmp::Reverse(member.title.to_lowercase())
                })
            }
        }
        Some(CollectionLibraryInput {
            definition,
            rows,
            total_members: members.len()
                + if self.candidates.is_some() {
                    0
                } else {
                    self.draft.as_ref().map_or_else(
                        || {
                            self.edit_source.as_ref().map_or(0, |s| {
                                s.items.len().saturating_sub(members.len())
                            })
                        },
                        |d| d.restricted_count,
                    )
                },
            complete: published.complete,
            editing: self.is_editing(),
            can_reorder: self.is_editing()
                && !self.draft_is_stale()
                && self.view.permits_reorder()
                && self.candidates.is_none(),
        })
    }
}

impl CollectionWorkspace {
    pub(crate) fn context_text(&self) -> Option<String> {
        if self.write.as_ref().is_some_and(|w| {
            matches!(w.phase, super::authoring::CollectionWritePhase::Unknown)
        }) {
            return Some(
                "Save result unknown · Check the original Save".into(),
            );
        }
        if let Some(c) = &self.candidates {
            return Some(format!(
                "{}Choose a title",
                if c.staged {
                    if self.draft.as_ref().is_some_and(|d| d.is_live()) {
                        "Pin staged · "
                    } else {
                        "Add staged · "
                    }
                } else {
                    ""
                }
            ));
        }
        if let Some(d) = &self.draft {
            return Some(if d.is_live() {
                if d.actions.is_empty() {
                    format!(
                        "Current titles · {} at edit start",
                        d.observation
                            .as_ref()
                            .map_or(d.base.members.len(), |o| o.member_count)
                    )
                } else {
                    "Current titles · Titles update after Save".into()
                }
            } else {
                "Changes not saved".into()
            });
        }
        self.saved_context.as_ref().map(|s| match s.status {
            super::readback::ReadbackStatus::Updating => {
                "Saved. Updating titles… · Current titles".into()
            }
            super::readback::ReadbackStatus::Matched => {
                format!("Saved · {} titles", s.receipt.member_count)
            }
            super::readback::ReadbackStatus::Later => {
                "Current titles · Updated since this Save".into()
            }
            super::readback::ReadbackStatus::Unavailable => {
                "Save completed. Collection unavailable.".into()
            }
        })
    }
}

pub use crate::domains::ui::widgets::keyboard_action::keyboard_action;

/// Root supplies the modal backdrop and traps pointer input; this is its content.
pub fn browse_save_view(
    state: &crate::state::State,
) -> Option<iced::Element<'_, crate::domains::ui::messages::UiMessage>> {
    use super::{CollectionsMessage as M, state::BrowseSavePhase as P};
    use iced::widget::{
        button, column, container, row, scrollable, text, text_input,
    };
    if !super::authoring::browse_save_visible(state) {
        return None;
    }
    let draft = super::collections_tab(state)?.browse_save.as_ref()?;
    let scale = state.domains.ui.state.size_provider.scale;
    let paint = source_control_paint(state);
    let close = keyboard_action(
        button(if matches!(draft.phase, P::Ready { .. }) {
            "Cancel"
        } else {
            "Close"
        })
        .style(paint.dialog_action(false))
        .padding([9.0 * scale, 14.0 * scale])
        .on_press(M::CancelBrowseSave.into()),
        M::CancelBrowseSave.into(),
        state.domains.ui.state.size_provider.scale,
    );
    let mut content =
        column![text("Save as collection").size(22.0 * scale)].spacing(16);
    if let Some(error) = &draft.error {
        content = content.push(text(error));
    }
    match &draft.phase {
        P::Loading => {
            content =
                content.push(text("Checking this collection…")).push(close)
        }
        P::Ready { .. } => {
            let mut save = button("Save collection")
                .style(paint.dialog_action(true))
                .padding([9.0 * scale, 14.0 * scale]);
            if !draft.title.trim().is_empty() {
                save = save.on_press(M::SubmitBrowseSave.into());
            }
            let save: iced::Element<'_, _> = if draft.title.trim().is_empty() {
                save.into()
            } else {
                keyboard_action(
                    save,
                    M::SubmitBrowseSave.into(),
                    state.domains.ui.state.size_provider.scale,
                )
            };
            content = content
                .push(
                    text(format!(
                        "{}\nUpdates as library matches change.",
                        browse_scope_summary(&draft.input)
                    ))
                    .size(14.0 * scale)
                    .color(iced::Color::from_rgb8(179, 192, 194))
                    .line_height(1.45),
                )
                .push(
                    column![
                        text("Name").size(16.0 * scale),
                        text_input("Name", &draft.title)
                            .id("collection-browse-name")
                            .style(paint.dialog_input())
                            .padding(11.0 * scale)
                            .size(16.0 * scale)
                            .on_input(
                                |value| M::BrowseSaveTitleChanged(value).into()
                            )
                            .on_submit(M::SubmitBrowseSave.into())
                    ]
                    .spacing(8.0 * scale),
                )
                .push(
                    row![
                        iced::widget::Space::new().width(iced::Length::Fill),
                        close,
                        save
                    ]
                    .spacing(12),
                );
        }
        P::Submitting { .. } => {
            content = content
                .push(text(draft.title.clone()).size(19))
                .push(
                    text(format!(
                        "{}\nUpdates as library matches change.",
                        browse_scope_summary(&draft.input)
                    ))
                    .size(14.0 * scale)
                    .color(iced::Color::from_rgb8(179, 192, 194))
                    .line_height(1.45),
                )
                .push(text(if draft.checking_result {
                    "Checking result…"
                } else {
                    "Saving…"
                }))
                .push(
                    text(
                        "You can close this window and check the result later.",
                    )
                    .size(14.0 * scale)
                    .color(iced::Color::from_rgb8(179, 192, 194)),
                )
                .push(row![
                    iced::widget::Space::new().width(iced::Length::Fill),
                    close
                ])
        }
        P::Unknown { .. } => {
            content = content
                .push(text(draft.title.clone()).size(19))
                .push(
                    text(format!(
                        "{}\nUpdates as library matches change.",
                        browse_scope_summary(&draft.input)
                    ))
                    .size(14.0 * scale)
                    .color(iced::Color::from_rgb8(179, 192, 194))
                    .line_height(1.45),
                )
                .push(text("Save still isn’t confirmed."));
            let mut actions = row![
                iced::widget::Space::new().width(iced::Length::Fill),
                close,
                keyboard_action(
                    button("Check result")
                        .style(paint.dialog_action(false))
                        .padding([9.0 * scale, 14.0 * scale])
                        .on_press(M::CheckBrowseSaveResult.into()),
                    M::CheckBrowseSaveResult.into(),
                    state.domains.ui.state.size_provider.scale
                )
            ]
            .spacing(12);
            if draft.result_checked {
                content = content.push(
                    text("Retry the original Save, or check its result again.")
                        .size(14.0 * scale)
                        .color(iced::Color::from_rgb8(179, 192, 194)),
                );
                actions = actions.push(keyboard_action(
                    button("Retry original Save")
                        .style(paint.dialog_action(true))
                        .padding([9.0 * scale, 14.0 * scale])
                        .on_press(M::RetryBrowseSaveOriginal.into()),
                    M::RetryBrowseSaveOriginal.into(),
                    state.domains.ui.state.size_provider.scale,
                ));
            }
            content = content.push(actions);
        }
        P::Saved(receipt) => {
            content = content.push(text(if receipt.available {
                "Collection saved."
            } else {
                "Save confirmed. This collection is no longer available."
            }));
            if receipt.available {
                content = content.push(
                    row![
                        close,
                        keyboard_action(
                            button("View collection")
                                .style(paint.dialog_action(true))
                                .padding([9.0 * scale, 14.0 * scale])
                                .on_press(M::OpenBrowseSaved.into()),
                            M::OpenBrowseSaved.into(),
                            state.domains.ui.state.size_provider.scale
                        )
                    ]
                    .spacing(12),
                );
            } else {
                content = content.push(close);
            }
        }
        P::Failed(error) => content = content.push(text(error)).push(close),
    }
    Some(
        container(
            scrollable(content)
                .spacing(8.0 * scale)
                .height(iced::Length::Shrink),
        )
        .id("collection-browse-modal-content")
        .padding(24)
        .width(510)
        .max_height((state.window_size.height - 48.0).max(160.0))
        .into(),
    )
}
/// Root routes only modal navigation keys here. Text/IME and focused action
/// activation stay with their native widget; Enter never activates two controls.
pub fn browse_save_key(
    state: &crate::state::State,
    key: &iced::keyboard::Key,
    modifiers: iced::keyboard::Modifiers,
    repeat: bool,
    composing: bool,
) -> Option<super::CollectionsMessage> {
    use iced::keyboard::{Key, key::Named};
    if !super::authoring::browse_save_visible(state)
        || repeat
        || composing
        || modifiers.control()
        || modifiers.alt()
        || modifiers.logo()
    {
        return None;
    }
    match key {
        Key::Named(Named::Escape) => {
            Some(super::CollectionsMessage::CancelBrowseSave)
        }
        Key::Named(Named::Tab) => Some(
            super::CollectionsMessage::BrowseSaveFocusNext(modifiers.shift()),
        ),
        _ => None,
    }
}

/// Summary of the immutable applied input, never the current Browse controls.
fn browse_scope_summary(
    input: &ferrex_player_api::collection_authoring::BrowseCollectionInput,
) -> String {
    use ferrex_core::query::types::{MediaTypeFilter, SortBy, SortOrder};
    use ferrex_player_api::collection_authoring::BrowseCollectionInput;
    let (
        media,
        genres,
        years,
        ratings,
        resolution,
        watch,
        search,
        sort,
        order,
        advanced,
    ) = match input {
        BrowseCollectionInput::LibraryControls { filters, .. } => (
            filters.media_type,
            &filters.genres,
            filters.year_range,
            filters.rating_range,
            filters.resolution_range,
            filters.watch_status.clone(),
            filters.search.clone(),
            filters.sort.unwrap_or(SortBy::Title),
            filters.order.unwrap_or(SortOrder::Ascending),
            false,
        ),
        BrowseCollectionInput::Expression { query } => (
            query.filters.media_type,
            &query.filters.genres,
            query.filters.year_range,
            query.filters.rating_range,
            query.filters.resolution_range,
            query.filters.watch_status.clone(),
            query.search.as_ref().map(|s| s.text.clone()),
            query.sort.primary,
            query.sort.order,
            query.expression.is_some(),
        ),
    };
    let mut parts = vec![
        match media {
            Some(MediaTypeFilter::Movie) => "Movies",
            Some(MediaTypeFilter::Series) => "Series",
            Some(MediaTypeFilter::Season) => "Seasons",
            Some(MediaTypeFilter::Episode) => "Episodes",
            None => "All media",
        }
        .to_owned(),
    ];
    parts.extend(genres.iter().cloned());
    if let Some(v) = years {
        parts.push(format!("{}–{}", v.min, v.max));
    }
    if let Some(v) = ratings {
        parts.push(format!(
            "Rating {:.1}–{:.1}",
            v.min as f32 / 10.0,
            v.max as f32 / 10.0
        ));
    }
    if let Some(v) = resolution {
        parts.push(format!("{}–{}p", v.min, v.max));
    }
    if let Some(v) = watch {
        parts.push(match v {
            ferrex_core::domain::watch::WatchStatusFilter::Unwatched => "Unwatched".into(),
            ferrex_core::domain::watch::WatchStatusFilter::InProgress => "In progress".into(),
            ferrex_core::domain::watch::WatchStatusFilter::Completed => "Watched".into(),
            ferrex_core::domain::watch::WatchStatusFilter::RecentlyWatched {days} => format!("Watched in the last {days} days"),
        });
    }
    if let Some(v) = search.filter(|v| !v.is_empty()) {
        parts.push(format!("Search: {v}"));
    }
    if advanced {
        parts.push("Applied advanced filters".into());
    }
    let field = match sort {
        SortBy::Title => "Title",
        SortBy::DateAdded => "Date added",
        SortBy::CreatedAt => "Created",
        SortBy::ReleaseDate => "Release date",
        SortBy::LastWatched => "Last watched",
        SortBy::WatchProgress => "Watch progress",
        SortBy::Rating => "Rating",
        SortBy::Runtime => "Runtime",
        SortBy::Popularity => "Popularity",
        SortBy::Bitrate => "Bitrate",
        SortBy::FileSize => "File size",
        SortBy::ContentRating => "Content rating",
        SortBy::Resolution => "Resolution",
    };
    parts.push(format!(
        "{field} {}",
        match (sort, order) {
            (SortBy::Title, SortOrder::Ascending) => "A–Z",
            (SortBy::Title, SortOrder::Descending) => "Z–A",
            (_, SortOrder::Ascending) => "↑",
            (_, SortOrder::Descending) => "↓",
        }
    ));
    parts.join(" · ")
}

/// Resolve the feature's effective control accent; shared primitives own paint.
pub(crate) fn source_control_paint(
    state: &crate::state::State,
) -> crate::domains::ui::views::components::primitives::SourceControlPaint {
    use crate::domains::ui::views::components::primitives::SourceControlPaint;
    let accent = state.domains.settings.theme.effective_accent();
    let custom = accent
        != ferrex_player_settings::AccentColorConfig::default().primary_color();
    SourceControlPaint {
        scale: state.domains.ui.state.size_provider.scale,
        focus_accent: crate::infra::theme::accent(),
        card_primary_fill: if custom {
            accent
        } else {
            iced::Color::from_rgb8(183, 122, 83)
        },
    }
}
