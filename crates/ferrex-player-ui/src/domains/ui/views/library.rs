use super::library_filter_panel::library_filter_panel;
use super::library_surface::cursor::{Sweep, View as Cursor};
use crate::{
    domains::ui::{
        bulk_watch::is_selected,
        feedback_ui::FeedbackMessage,
        interaction_ui::InteractionMessage,
        messages::UiMessage,
        shell_ui::Scope,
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
use ferrex_player_kit::{Icon, action, attention, empty, failed, framed};
use iced::{
    Element, Length,
    widget::{Space, column, container, row},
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
    use ferrex_console::page::Page;
    use ferrex_core::domain::users::rbac::permissions;
    let kit = &state.domains.ui.state.size_provider.kit();
    if state
        .permission_checker()
        .has_permission(permissions::LIBRARIES_CREATE)
    {
        let page = Some(Page::Libraries);
        let open = SettingsUiMessage::OpenConsole(page).into();
        let words = "Tell Ferrex where your films and series are.";
        empty(kit, Icon::Library, "There is no library yet", words)
            .action(
                action(kit, "Add a library")
                    .lead()
                    .id("first-library")
                    .on_press(open),
            )
            .into()
    } else {
        let words = "Ask whoever looks after the server to give you access \
                     to one.";
        empty(kit, Icon::Library, "No library is open to you", words).into()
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
        return choose_a_library(state);
    }
    let empty = no_libraries(state);
    if !empty && waiting_for_library(state) {
        library_surface::catalogue_bootstrap::loading(state)
    } else {
        // Keep the error dismissible by keyboard while browsing.
        let error_section: Element<UiMessage> =
            if let Some(error) = &state.domains.ui.state.error_message {
                // Not all of these are failures: "Signed in, but …".
                let kit = &state.domains.ui.state.size_provider.kit();
                attention(kit, error.as_str(), "")
                    .action(
                        action(kit, "Dismiss")
                            .bare()
                            .id("library-dismiss-error")
                            .on_press(FeedbackMessage::ClearError.into()),
                    )
                    .into()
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

        let mut main_col = column![error_section];
        if let Some(panel) = filter_panel {
            // Results own a full-width viewport so its vertical scrollbar
            // remains at the window edge.
            let inset = desktop_content_inset(state);
            let sides = iced::Padding::ZERO.left(inset).right(inset);
            main_col = main_col.push(container(panel).padding(sides));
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
        None,
    )
}
pub(crate) fn card_with_priority<'a>(
    state: &'a State,
    card: LibraryCard,
    geometry: SurfaceGeometry,
    mode: ViewMode,
    priority: ferrex_core::player_prelude::Priority,
    sweep: Option<Sweep>,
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
        sweep,
    );
    let content = view::turnable_wide(
        state,
        content,
        crate::domains::ui::library_ui::browse_actions::wide_poster_key(media),
        poster,
        geometry,
    );
    let kit = &state.domains.ui.state.size_provider.kit();
    let chosen = is_selected(state, media.media_id);
    framed(kit, chosen, view::corner(state), content)
}

fn library_results(state: &State) -> Element<'_, UiMessage> {
    use crate::domains::ui::{library_ui::LibraryUiMessage, tabs::TabState};
    let TabState::Library(tab) = state.tab_manager.active_tab() else {
        return library_surface::catalogue_bootstrap::loading(state);
    };
    // A change of grant can retire a private choice while the previous
    // indexed tab is still resident. Never project that tab under another ID.
    if state.domains.ui.state.scope != Scope::Library(tab.library_id) {
        return choose_a_library(state);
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
        if tab.query.error.is_some() {
            let kit = &state.domains.ui.state.size_provider.kit();
            let again = LibraryUiMessage::RequestFilteredPositions.into();
            return failed(
                kit,
                "This library did not load",
                "Check the connection to the server and try again.",
            )
            .action(
                action(kit, "Try again")
                    .id("browse-retry-library")
                    .on_press(again),
            )
            .into();
        }
        return super::placeholders::library(state);
    }
    let count = scoped.map_or(tab.cached_index_ids.len(), <[_]>::len);
    if count == 0
        && let Some(applied) =
            crate::domains::ui::library_ui::scoped_indices::applied(
                state,
                tab.library_id,
            )
    {
        return empty_browse_results(state, &applied.filters);
    }
    if mode == ViewMode::Posters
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
            let cursor = Cursor::new(state, id, geometry, size.height, false);
            let grid = library_surface::view::surface_indexed_window(
                count,
                retained,
                geometry,
                desktop_content_inset(state),
                library_surface::view::GridWindow {
                    height: None,
                    grouped: cursor.is_some(),
                },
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
                        cursor.map(|c| (c, index)),
                    )
                },
                Cursor::listener(cursor, id),
            );
            Cursor::overlay(cursor, grid)
        })
        .into()
    }
}

fn empty_browse_results<'a>(
    state: &'a State,
    filters: &ferrex_core::api::types::FilterIndicesRequest,
) -> Element<'a, UiMessage> {
    use crate::domains::ui::library_ui::LibraryUiMessage;
    let kit = &state.domains.ui.state.size_provider.kit();
    let filtered = !filters.genres.is_empty()
        || !filters.content_ratings.is_empty()
        || filters.year_range.is_some()
        || filters.resolution_range.is_some()
        || filters.watch_status.is_some();
    if filtered {
        let words = "Fewer filters show more of your library.";
        return empty(kit, Icon::Funnel, "Nothing fits these filters", words)
            .action(
                action(kit, "Clear filters")
                    .id("browse-clear-empty")
                    .on_press(LibraryUiMessage::ClearFilters.into()),
            )
            .into();
    }
    let words = "Titles appear here as soon as the server has found them.";
    empty(kit, Icon::Library, "There is nothing in here yet", words).into()
}

/// What stands there as long as no library is chosen.
fn choose_a_library(state: &State) -> Element<'_, UiMessage> {
    let kit = &state.domains.ui.state.size_provider.kit();
    let words = "The first button above leads to your libraries.";
    empty(kit, Icon::Library, "Choose a library", words).into()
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
    iced::widget::responsive(move |size| {
        use crate::domains::ui::library_ui::all_libraries;
        let Some(applied) = all_libraries::applied(state) else {
            if all_libraries::retained(state).error.is_some() {
                let kit = &state.domains.ui.state.size_provider.kit();
                return failed(
                    kit,
                    "Your libraries did not load",
                    "Try again, or choose a single one above.",
                )
                .action(
                    action(kit, "Try again")
                        .id("browse-retry-all")
                        .on_press(LibraryUiMessage::RetryAllLibraries.into()),
                )
                .into();
            }
            return super::placeholders::library(state);
        };
        if applied.index.movies.is_empty() && applied.index.series.is_empty() {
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
        let geometry = geometry(state, mode, size.width);
        let cursor = Cursor::new(state, id, geometry, size.height, false);
        let heading = library_surface::view::SectionHeading {
            grouped: cursor.is_some(),
            art_inset: if mode == ViewMode::Posters {
                ((layout.container_width - layout.poster_width) * 0.5).max(0.)
            } else {
                0.
            },
            title_size: state.domains.ui.state.size_provider.font.title,
        };
        let grid = library_surface::view::aligned_sections(
            &[("Movies", groups[0].len()), ("Series", groups[1].len())],
            retained,
            geometry,
            desktop_content_inset(state),
            Some(heading),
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
                    cursor.map(|c| {
                        (
                            c,
                            index
                                + if group == 0 { 0 } else { groups[0].len() },
                        )
                    }),
                )
            },
            Cursor::listener(cursor, id),
        );
        let grid = Cursor::overlay(cursor, grid);
        // The grid keeps its place, and with it how far it is scrolled.
        let mut notice = column![];
        if all_libraries::retained(state).error.is_some() {
            let kit = &state.domains.ui.state.size_provider.kit();
            let again = LibraryUiMessage::RetryAllLibraries.into();
            notice = notice.push(
                attention(
                    kit,
                    "Your libraries were not refreshed",
                    "What you see may be out of date.",
                )
                .action(
                    action(kit, "Try again")
                        .bare()
                        .id("browse-retry-refresh")
                        .on_press(again),
                ),
            );
        }
        column![notice, grid].height(Length::Fill).into()
    })
    .into()
}

fn text<'a>(
    value: impl iced::widget::text::IntoFragment<'a>,
) -> iced::widget::Text<'a> {
    iced::widget::text(value).font(iced::Font::with_name("Inter"))
}
