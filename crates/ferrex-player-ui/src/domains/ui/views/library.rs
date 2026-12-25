use super::components::primitives::{recovery_action, status_panel};
use super::library_filter_panel::library_filter_panel;
use crate::{
    domains::ui::{
        feedback_ui::FeedbackMessage,
        interaction_ui::InteractionMessage,
        messages::UiMessage,
        shell_ui::Scope,
        theme,
        views::{
            collections::view_collections,
            grid::{
                virtual_movie_references_grid, virtual_series_references_grid,
            },
            home::view_home_content,
        },
    },
    state::State,
};
use iced::{
    Element, Length,
    widget::{Space, button, column, container, row},
};

/// A verified empty response differs from a missing index or an account
/// that is still connecting. Keep any current, populated results on screen.
pub(super) fn no_libraries(state: &State) -> bool {
    use crate::domains::{
        library::LibrariesLoadState, ui::library_ui::all_libraries,
    };
    let libraries = &state.domains.library.state;
    if state.interface_mode.is_tenfoot()
        || state.loading
        || state.domains.ui.state.scope != Scope::BrowseAll
        || !libraries.libraries.is_empty()
    {
        return false;
    }
    let LibrariesLoadState::Succeeded {
        user_id: Some(user),
        server_url,
    } = &libraries.load_state
    else {
        return false;
    };
    server_url == &state.server_url
        && state
            .content_access
            .as_ref()
            .is_some_and(|grant| grant.account_id == *user)
        && all_libraries::applied(state).is_none_or(|applied| {
            applied.index.movies.is_empty() && applied.index.series.is_empty()
        })
        && all_libraries::retained(state).error.is_none()
}

fn empty_catalogue(state: &State) -> Element<'static, UiMessage> {
    use crate::domains::{
        auth::permissions::StatePermissionExt,
        ui::settings_ui::SettingsUiMessage,
    };
    use ferrex_core::domain::users::rbac::permissions;
    let sizes = &state.domains.ui.state.size_provider;
    if state
        .permission_checker()
        .has_permission(permissions::LIBRARIES_CREATE)
    {
        let manage = recovery_action(
            sizes,
            "Library management",
            UiMessage::from(SettingsUiMessage::ShowLibraryManagement),
            "library-management-empty",
        );
        status_panel(
            sizes,
            "No libraries yet",
            "Add a library to start browsing.",
            Some(manage),
        )
    } else {
        status_panel(
            sizes,
            "No libraries available",
            "Ask your server administrator for access to a library.",
            None,
        )
    }
}

fn waiting_for_library(state: &State) -> bool {
    use crate::domains::ui::library_ui::{all_libraries, scoped_indices};
    // Home and Collections own their loading and retry controls. Library
    // metadata can still be in flight after the first usable page arrives.
    // Indexed views handle missing results, empty indices and query failures
    // themselves. In particular a failed query must keep its Retry control.
    if library_surface::card_summaries::indexed_browse(state) {
        return false;
    }
    let missing = match state.domains.ui.state.scope {
        Scope::Collections | Scope::Home => false,
        Scope::BrowseAll => all_libraries::applied(state).is_none(),
        Scope::Library(id) => scoped_indices::applied(state, id).is_none(),
    };
    missing
        && (state.loading
            || !state.domains.ui.state.repo_accessor.is_initialized())
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_library(state: &State) -> Element<'_, UiMessage> {
    if crate::domains::ui::catalog::visible(state) {
        return crate::domains::ui::catalog::library_content(state);
    }
    if super::super::shell_ui::destinations::awaiting_choice(state) {
        return status_panel(
            &state.domains.ui.state.size_provider,
            "Choose a library",
            "Select a library in the toolbar to see its videos.",
            None,
        );
    }
    let empty = no_libraries(state);
    if !empty && waiting_for_library(state) {
        library_surface::catalogue_bootstrap::loading(state)
    } else {
        // Keep the error dismissible by keyboard while browsing.
        let error_section: Element<UiMessage> = if let Some(error) =
            &state.domains.ui.state.error_message
        {
            if state.interface_mode.is_tenfoot() {
                container(
                    row![
                        text(error).color(theme::MediaServerTheme::ERROR),
                        Space::new().width(Length::Fill),
                        button("×")
                            .on_press(FeedbackMessage::ClearError.into())
                            .style(theme::Button::Text.style()),
                    ]
                    .align_y(iced::Alignment::Center),
                )
                .padding(10)
                .style(theme::Container::Card.style())
                .into()
            } else {
                use super::components::primitives::{ControlRole, text_action};
                let sizes = &state.domains.ui.state.size_provider;
                container(
                    row![
                        text(error)
                            .width(Length::Fill)
                            .size(sizes.font.body)
                            .color(theme::MediaServerTheme::TEXT_PRIMARY)
                            .shaping(iced::widget::text::Shaping::Advanced),
                        text_action(
                            sizes,
                            "Dismiss",
                            "library-dismiss-error",
                            Some(UiMessage::from(FeedbackMessage::ClearError)),
                            ControlRole::Quiet
                        ),
                    ]
                    .spacing(sizes.spacing.md)
                    .align_y(iced::Alignment::Center),
                )
                .padding(sizes.spacing.sm)
                .style(theme::Container::Card.style())
                .into()
            }
        } else {
            container(Space::new().height(0)).into()
        };

        let library_content = match state.domains.ui.state.scope {
            Scope::BrowseAll if empty => empty_catalogue(state),
            Scope::BrowseAll => browse_all(state),
            Scope::Home => view_home_content(state),
            Scope::Collections => view_collections(state),
            Scope::Library(_) => library_results(state),
        };

        let filter_panel: Option<Element<UiMessage>> =
            if state.domains.ui.state.show_filter_panel {
                Some(library_filter_panel(state))
            } else {
                None
            };

        // Only non-scrolling content is inset. Results own a full-width
        // viewport so its vertical scrollbar remains at the window edge.
        let inset = desktop_content_inset(state);
        let side_padding = iced::Padding::ZERO.left(inset).right(inset);
        let mut main_col = if super::browse_controls::active(state) {
            column![container(error_section).padding(side_padding)]
        } else {
            column![error_section]
        };
        if let Some(panel) = filter_panel {
            main_col = main_col.push(container(panel).padding(side_padding));
        }
        main_col
            .push(
                container(library_content)
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

use super::library_surface::{self, *};
use crate::common::messages::ContentTaskAuthority;
use ferrex_core::player_prelude::{Media, MediaID};
/// Read only the accepted, current-authority local projection. No inferred totals.
pub fn catalogue_cards(state: &State) -> Result<Vec<LibraryCard>, String> {
    let authority = ContentTaskAuthority::capture(state)
        .filter(|a| a.is_current(state))
        .ok_or("Library access unavailable")?;
    let grant = authority
        .snapshot
        .as_ref()
        .ok_or("Library access unavailable")?;
    let snapshot = state
        .domains
        .ui
        .state
        .repo_accessor
        .local_catalogue_snapshot(grant, None)
        .map_err(|_| "Library content is loading")?;
    let mut cards: Vec<_> = snapshot
        .records
        .into_iter()
        .filter_map(|record| {
            let media = MediaKey {
                library_id: record.key.library_id,
                media_id: record.key.media_id,
            };
            let key =
                ItemKey(format!("{}:{:?}", media.library_id, media.media_id));
            // Legacy shader/detail adapters resolve a typed ID. Never use a different
            // library's record when a duplicate ID cannot be represented by that API.
            let current = state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&media.media_id)
                .ok()?;
            let current_library = match current {
                Media::Movie(m) => m.library_id,
                Media::Series(m) => m.library_id,
                _ => return None,
            };
            if current_library != media.library_id {
                return None;
            }
            match record.media {
                Media::Movie(m) => Some(LibraryCard {
                    key,
                    media: Some(media),
                    title: m.title.to_string(),
                    metadata: m
                        .details
                        .release_date
                        .as_deref()
                        .and_then(|d| d.get(..4))
                        .map_or("Movie".into(), |y| format!("{y} · Movie")),
                    synopsis: m.details.overview.clone(),
                    backdrop: m.details.primary_backdrop_iid,
                }),
                Media::Series(m) => Some(LibraryCard {
                    key,
                    media: Some(media),
                    title: m.title.to_string(),
                    metadata: "Series".into(),
                    synopsis: m.details.overview.clone(),
                    backdrop: m.details.primary_backdrop_iid,
                }),
                _ => None,
            }
        })
        .collect();
    cards.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.key.0.cmp(&b.key.0))
    });
    Ok(cards)
}

pub fn card<'a>(
    state: &'a State,
    card: LibraryCard,
    geometry: SurfaceGeometry,
    mode: ViewMode,
) -> iced::Element<'a, crate::domains::ui::messages::UiMessage> {
    card_with_priority(
        state,
        card,
        geometry,
        mode,
        ferrex_core::player_prelude::Priority::Visible,
    )
}
pub(crate) fn card_with_priority<'a>(
    state: &'a State,
    card: LibraryCard,
    geometry: SurfaceGeometry,
    mode: ViewMode,
    priority: ferrex_core::player_prelude::Priority,
) -> iced::Element<'a, crate::domains::ui::messages::UiMessage> {
    use crate::domains::ui::{
        collection_save::CollectionSaveMessage, views::grid,
    };
    let Some(media) = card.media else {
        return iced::widget::text(card.title).into();
    };
    // The legacy cache is ID-keyed. Reject a cached cart from another library
    // before delegating to its production shader/flip renderer.
    match media.media_id {
        MediaID::Movie(id) => {
            if state
                .domains
                .ui
                .state
                .movie_yoke_cache
                .peek_ref(&id.0)
                .is_some_and(|cached| {
                    cached.get().library_id.as_uuid() != media.library_id.0
                })
            {
                state.domains.ui.state.movie_yoke_cache.remove(&id.0);
            }
        }
        MediaID::Series(id) => {
            if state
                .domains
                .ui
                .state
                .series_yoke_cache
                .peek_ref(&id.0)
                .is_some_and(|cached| {
                    cached.get().library_id.as_uuid() != media.library_id.0
                })
            {
                state.domains.ui.state.series_yoke_cache.remove(&id.0);
            }
        }
        _ => {}
    }
    let hovered = &state.domains.ui.state.hovered_media_id;
    if mode == ViewMode::Posters {
        return match media.media_id {
            MediaID::Movie(id) => {
                grid::create_movie_card(id.0, hovered, true, None, None, state)
            }
            MediaID::Series(id) => {
                grid::create_series_card(id.0, hovered, true, None, None, state)
            }
            _ => iced::widget::text("Unavailable").into(),
        };
    }
    use crate::domains::ui::library_ui::{
        LibraryUiMessage,
        browse_actions::{Action, Message},
    };
    let details =
        LibraryUiMessage::BrowseAction(Message::Start(media, Action::Details));
    let play =
        LibraryUiMessage::BrowseAction(Message::Start(media, Action::Play));
    let action = |name: &str, label: &'static str, primary, message| {
        view::wide_action(
            state,
            format!(
                "browse-action:{}:{:?}:{name}",
                media.library_id, media.media_id
            ),
            label,
            primary,
            message,
        )
    };
    let play_label = if matches!(media.media_id, MediaID::Series(_)) {
        "Play next"
    } else {
        "Play"
    };
    let actions = row![
        action("play", play_label, true, play.into()),
        action("details", "Details", false, details.into()),
        action(
            "save",
            "Save",
            false,
            CollectionSaveMessage::Open(media.media_id).into()
        )
    ]
    .spacing(state.domains.ui.state.size_provider.scale(8.))
    .wrap();
    // visible_card has already installed the current qualified yoke. Read only
    // the image IID; decoding a full model here would copy cast/details again.
    let poster = library_surface::card_summaries::lookup(
        state,
        media.media_id,
        Some(media.library_id),
    )
    .and_then(|c| c.summary)
    .and_then(|s| s.poster_iid)
    .or_else(|| match media.media_id {
        MediaID::Movie(id) => state
            .domains
            .ui
            .state
            .movie_yoke_cache
            .peek_ref(&id.0)
            .filter(|y| y.get().library_id.as_uuid() == media.library_id.0)
            .and_then(|y| y.get().details.primary_poster_iid.as_ref().copied()),
        MediaID::Series(id) => state
            .domains
            .ui
            .state
            .series_yoke_cache
            .peek_ref(&id.0)
            .filter(|y| y.get().library_id.as_uuid() == media.library_id.0)
            .and_then(|y| y.get().details.primary_poster_iid.as_ref().copied()),
        _ => None,
    });
    let content = view::wide_card_with_poster_priority(
        state,
        card,
        geometry,
        poster,
        priority,
        actions.into(),
    );
    let content = view::turnable_wide(
        state,
        content,
        crate::domains::ui::library_ui::browse_actions::wide_poster_key(media),
        poster,
        geometry,
    );
    crate::domains::ui::bulk_watch::selected_border(
        state,
        media.media_id,
        content,
    )
}

pub(super) fn browse_selector(state: &State) -> Element<'_, UiMessage> {
    use crate::domains::ui::{
        shell_ui::{Destination, UiShellMessage},
        views::components::primitives::{
            ControlRole, ControlState, ControlStyle,
        },
    };
    let sizes = &state.domains.ui.state.size_provider;
    let make = |label: String, destination: Destination, selected: bool| {
        let id = format!("browse-library-{label}");
        let action =
            UiMessage::from(UiShellMessage::SelectDestination(destination));
        let choice = button(text(label).size(sizes.font.body))
            .padding([sizes.scale(12.0), sizes.scale(16.0)])
            .on_press(action.clone())
            .style(ControlStyle::couch(sizes).button(
                ControlRole::Quiet,
                ControlState {
                    selected,
                    ..Default::default()
                },
            ));
        if super::browse_controls::active(state) {
            crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
                choice, action, sizes.scale, id,
            )
        } else {
            choice.into()
        }
    };
    let mut choices = row![].spacing(8);
    for library in
        crate::domains::ui::shell_ui::destinations::browse_libraries(state)
    {
        choices = choices.push(make(
            library.name.clone(),
            Destination::Browse(library.id),
            state.domains.ui.state.scope == Scope::Library(library.id),
        ));
    }
    iced::widget::scrollable(choices)
        .id("browse-library-choices")
        .direction(iced::widget::scrollable::Direction::Horizontal(
            iced::widget::scrollable::Scrollbar::default()
                .width(0)
                .scroller_width(0),
        ))
        .into()
}

fn library_results(state: &State) -> Element<'_, UiMessage> {
    use crate::domains::ui::{library_ui::LibraryUiMessage, tabs::TabState};
    let TabState::Library(tab) = state.tab_manager.active_tab() else {
        return library_surface::catalogue_bootstrap::loading(state);
    };
    // A change of grant can retire a private choice while the previous
    // indexed tab is still resident. Never project that tab under another ID.
    if state.domains.ui.state.scope != Scope::Library(tab.library_id) {
        return status_panel(
            &state.domains.ui.state.size_provider,
            "Choose a library",
            "Select a library in the toolbar to see its titles.",
            None,
        );
    }
    let id = SurfaceId::Library(tab.library_id);
    let mode = library_surface::retained(state).preferences.mode(id);
    let scoped = crate::domains::ui::library_ui::scoped_indices::keys(
        state,
        tab.library_id,
    );
    let indexed = library_surface::card_summaries::indexed_browse(state);
    if indexed && scoped.is_none() {
        // A previous query's cached UUIDs have no current server stamp.
        if !state.interface_mode.is_tenfoot() && tab.query.error.is_some() {
            let sizes = &state.domains.ui.state.size_provider;
            return status_panel(
                sizes,
                "Couldn’t load this library",
                "Check the connection to your server and try again.",
                Some(recovery_action(
                    sizes,
                    "Retry",
                    UiMessage::from(LibraryUiMessage::RequestFilteredPositions),
                    "browse-retry-library",
                )),
            );
        }
        return if let Some(error) = &tab.query.error {
            container(
                column![
                    text(error.as_str()),
                    button("Retry").on_press(
                        LibraryUiMessage::RequestFilteredPositions.into()
                    )
                ]
                .spacing(8),
            )
            .center(Length::Fill)
            .into()
        } else {
            super::placeholders::library(state)
        };
    }
    let count = scoped.map_or(tab.cached_index_ids.len(), <[_]>::len);
    if !state.interface_mode.is_tenfoot() && count == 0 {
        if let Some(applied) =
            crate::domains::ui::library_ui::scoped_indices::applied(
                state,
                tab.library_id,
            )
        {
            return empty_browse_results(state, &applied.filters);
        }
    }
    let content = if mode == ViewMode::Posters
        && !indexed
        && !library_surface::catalogue_bootstrap::poster_ready(state)
    {
        library_surface::catalogue_bootstrap::loading(state)
    } else if mode == ViewMode::Posters && !indexed {
        match tab.library_type {
            ferrex_model::LibraryType::Movies => virtual_movie_references_grid(
                &tab.cached_index_ids,
                &tab.grid_state,
                &state.domains.ui.state.hovered_media_id,
                |vp| InteractionMessage::TabGridScrolled(vp).into(),
                state,
            ),
            ferrex_model::LibraryType::Series => {
                virtual_series_references_grid(
                    &tab.cached_index_ids,
                    &tab.grid_state,
                    &state.domains.ui.state.hovered_media_id,
                    |vp| InteractionMessage::TabGridScrolled(vp).into(),
                    state,
                )
            }
        }
    } else {
        iced::widget::responsive(move |size| {
            let Some(authority) = ContentTaskAuthority::capture(state)
                .filter(|a| a.is_current(state))
            else {
                return container(text("Library access unavailable")).into();
            };
            let Some(grant) = authority.snapshot.as_ref() else {
                return container(text("Library access unavailable")).into();
            };
            let default = SurfaceState::default();
            let retained = library_surface::retained(state)
                .surfaces
                .get(&id)
                .unwrap_or(&default);
            let geometry = geometry(state, mode, size.width);
            library_surface::view::surface_indexed_inset(
                count,
                retained,
                geometry,
                desktop_content_inset(state),
                |index, g| {
                    let media =
                        scoped.map(|keys| keys[index]).unwrap_or_else(|| {
                            let uuid = tab.cached_index_ids[index];
                            let media_id = match tab.library_type {
                                ferrex_model::LibraryType::Movies => {
                                    MediaID::Movie(
                                        ferrex_core::player_prelude::MovieID(
                                            uuid,
                                        ),
                                    )
                                }
                                ferrex_model::LibraryType::Series => {
                                    MediaID::Series(
                                        ferrex_core::player_prelude::SeriesID(
                                            uuid,
                                        ),
                                    )
                                }
                            };
                            MediaKey {
                                library_id: tab.library_id,
                                media_id,
                            }
                        });
                    library_surface::catalogue::visible_card(
                        state,
                        grant,
                        media,
                        g,
                        mode,
                        library_surface::wide_images::row_priority(
                            retained,
                            g,
                            index / g.columns,
                            0.0,
                        ),
                    )
                },
                move |vp| LibraryUiMessage::SurfaceScrolled(id, vp).into(),
            )
        })
        .into()
    };
    if !state.interface_mode.is_tenfoot() {
        return content.into();
    }
    column![
        browse_selector(state),
        library_surface::view::mode_control(mode, move |mode| {
            LibraryUiMessage::SetViewMode(id, mode).into()
        }),
        content
    ]
    .spacing(8)
    .height(Length::Fill)
    .into()
}
fn empty_browse_results<'a>(
    state: &'a State,
    filters: &ferrex_core::api::types::FilterIndicesRequest,
) -> Element<'a, UiMessage> {
    use crate::domains::ui::library_ui::LibraryUiMessage;
    let sizes = &state.domains.ui.state.size_provider;
    let filtered = !filters.genres.is_empty()
        || !filters.content_ratings.is_empty()
        || filters.year_range.is_some()
        || filters.resolution_range.is_some()
        || filters.watch_status.is_some();
    if filtered {
        return status_panel(
            sizes,
            "No matching titles",
            "Try fewer filters to see more of your library.",
            Some(recovery_action(
                sizes,
                "Clear filters",
                UiMessage::from(LibraryUiMessage::ClearFilters),
                "browse-clear-empty",
            )),
        );
    }
    status_panel(
        sizes,
        "No titles available",
        "Titles will appear here when they’re added to your library.",
        None,
    )
}

fn desktop_content_inset(state: &State) -> f32 {
    if super::browse_controls::active(state) {
        library_surface::view::content_inset(
            state.window_size.width,
            state.domains.ui.state.size_provider.scale,
        )
    } else {
        0.0
    }
}
/// Native result geometry shared with presentation consumers and renderer profiles.
pub fn geometry(state: &State, mode: ViewMode, width: f32) -> SurfaceGeometry {
    let layout = &state.domains.ui.state.scaled_layout;
    SurfaceGeometry::new(
        mode,
        width - 2.0 * desktop_content_inset(state),
        layout.scale,
        layout.container_width,
        layout.poster_total_height + 2.0 * layout.v_animation_padding,
    )
}
fn browse_all(state: &State) -> Element<'_, UiMessage> {
    use crate::domains::ui::library_ui::LibraryUiMessage;
    let id = SurfaceId::BrowseAll;
    let mode = library_surface::retained(state).preferences.mode(id);
    if mode == ViewMode::Posters
        && !library_surface::card_summaries::indexed_browse(state)
        && !library_surface::catalogue_bootstrap::poster_ready(state)
    {
        return library_surface::catalogue_bootstrap::loading(state);
    }
    let content = iced::widget::responsive(move |size| {
        use crate::domains::ui::library_ui::all_libraries;
        let Some(applied) = all_libraries::applied(state) else {
            let all = all_libraries::retained(state);
            if !state.interface_mode.is_tenfoot() && all.error.is_some() {
                let sizes = &state.domains.ui.state.size_provider;
                return status_panel(
                    sizes,
                    "Couldn’t load all libraries",
                    "Try again, or choose a single library from the menu.",
                    Some(recovery_action(
                        sizes,
                        "Retry",
                        UiMessage::from(LibraryUiMessage::RetryAllLibraries),
                        "browse-retry-all",
                    )),
                );
            }
            return if let Some(error) = &all.error {
                container(
                    column![
                        text(error),
                        button("Retry").on_press(
                            LibraryUiMessage::RetryAllLibraries.into()
                        )
                    ]
                    .spacing(12),
                )
                .padding(24)
                .into()
            } else {
                super::placeholders::library(state)
            };
        };
        if !state.interface_mode.is_tenfoot()
            && applied.index.movies.is_empty()
            && applied.index.series.is_empty()
        {
            return empty_browse_results(state, &applied.filters);
        }
        let default = SurfaceState::default();
        let retained = library_surface::retained(state)
            .surfaces
            .get(&id)
            .unwrap_or(&default);
        let groups = applied.index.groups();
        let grant = applied
            .authority
            .snapshot
            .as_ref()
            .expect("applied index has verified authority");
        let layout = &state.domains.ui.state.scaled_layout;
        let heading = (!state.interface_mode.is_tenfoot()).then(|| {
            library_surface::view::SectionHeading {
                art_inset: if mode == ViewMode::Posters {
                    ((layout.container_width - layout.poster_width) * 0.5)
                        .max(0.)
                } else {
                    0.
                },
                title_size: state.domains.ui.state.size_provider.font.title,
            }
        });
        let grid = library_surface::view::aligned_sections(
            &[("Movies", groups[0].len()), ("Series", groups[1].len())],
            retained,
            geometry(state, mode, size.width),
            desktop_content_inset(state),
            heading,
            |group, index, g| {
                library_surface::catalogue::visible_card(
                    state,
                    grant,
                    groups[group][index],
                    g,
                    mode,
                    library_surface::wide_images::row_priority(
                        retained,
                        g,
                        index / g.columns,
                        if group == 0 {
                            SurfaceGeometry::SECTION_HEIGHT
                        } else {
                            2. * SurfaceGeometry::SECTION_HEIGHT
                                + if groups[0].is_empty() {
                                    SurfaceGeometry::SECTION_HEIGHT
                                } else {
                                    groups[0].len().div_ceil(g.columns) as f32
                                        * g.row_height
                                }
                        },
                    ),
                )
            },
            move |vp| LibraryUiMessage::SurfaceScrolled(id, vp).into(),
        );
        if let Some(error) = &all_libraries::retained(state).error {
            if !state.interface_mode.is_tenfoot() {
                let sizes = &state.domains.ui.state.size_provider;
                let retry = recovery_action(
                    sizes,
                    "Retry",
                    UiMessage::from(LibraryUiMessage::RetryAllLibraries),
                    "browse-retry-refresh",
                );
                let notice = container(
                    row![
                        text("Couldn’t refresh all libraries.")
                            .size(sizes.font.body)
                            .width(Length::Fill),
                        retry,
                    ]
                    .align_y(iced::Alignment::Center)
                    .spacing(sizes.spacing.md),
                )
                .padding(sizes.spacing.sm)
                .style(theme::Container::Card.style());
                return column![notice, grid].height(Length::Fill).into();
            }
            column![
                row![
                    text(error),
                    button("Retry")
                        .on_press(LibraryUiMessage::RetryAllLibraries.into())
                ]
                .spacing(12),
                grid
            ]
            .height(Length::Fill)
            .into()
        } else {
            grid
        }
    });
    if !state.interface_mode.is_tenfoot() {
        return content.into();
    }
    column![
        browse_selector(state),
        row![
            text("Browse")
                .size(state.domains.ui.state.size_provider.font.body_lg),
            Space::new().width(Length::Fill),
            library_surface::view::mode_control(mode, move |mode| {
                LibraryUiMessage::SetViewMode(id, mode).into()
            })
        ]
        .align_y(iced::Alignment::Center),
        content
    ]
    .spacing(8)
    .height(Length::Fill)
    .into()
}

fn text<'a>(
    value: impl iced::widget::text::IntoFragment<'a>,
) -> iced::widget::Text<'a> {
    iced::widget::text(value).font(iced::Font::with_name("Inter"))
}
