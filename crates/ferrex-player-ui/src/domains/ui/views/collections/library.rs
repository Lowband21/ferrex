//! The page of one collection: its name and what can be done with it on top,
//! its titles or its details below. The reducer loads and saves, and the grid,
//! its cards and their pictures are the ones Browse has.
mod toolbar;

use super::{
    CollectionItemRow, collection_member_row, collection_status_summary,
    shelf_placements_summary, title_count, visibility_label,
};
use crate::{
    domains::ui::{
        artwork::{self, Entity, landscape::Cover},
        bulk_watch::member_selected,
        collections::{
            self, CollectionsMessage,
            commands::CollectionWorkspaceCommand as C,
            projection::CollectionRows, state::CollectionWorkspace,
        },
        messages::UiMessage,
        sharing,
        tabs::{
            CollectionItemsLoadState, CollectionItemsState,
            CollectionRefreshState,
        },
        views::grid,
        views::library_surface::{
            self, ItemKey, LibraryCard, MediaKey, SurfaceGeometry, SurfaceId,
            SurfaceState, ViewMode, card_summaries, card_text::bounded_text,
            wide_images,
        },
        widgets::image_for::image_for,
    },
    infra::shader_widgets::poster::{PosterInstanceKey, PosterOwner},
    state::State,
};
use ferrex_core::{
    api::types::collections::{
        CollectionDetail, CollectionId, CollectionMemberKey,
        CollectionOwnerType, CollectionVisibility,
    },
    player_prelude::Priority,
};
use ferrex_model::{ImageSize, MediaID};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, bar, empty, ends, failed, framed, height,
    icon, label, loading,
    paint::{Edges, Paint, Side},
    press, prose, scroll, space, surface, tone, word,
};
use iced::{
    Alignment, Element, Length, Padding, Size,
    widget::{Column, Id, Row, Space, column, container, row},
};
use uuid::Uuid;

/// How the titles of a collection lie in the window. The reducer asks for the
/// pictures of the same rows.
pub fn geometry(state: &State, mode: ViewMode) -> SurfaceGeometry {
    let layout = &state.domains.ui.state.scaled_layout;
    let edge = grid_inset(state);
    let mut geometry = SurfaceGeometry::new(
        mode,
        state.window_size.width - 2.0 * edge,
        layout.scale,
        layout.container_width,
        layout.poster_total_height + 2.0 * layout.v_animation_padding,
    );
    // Editing adds a real keyboard control below the full library caption.
    // Grow the virtual stride as well, so the last row stays clickable.
    if mode == ViewMode::Posters
        && let crate::domains::ui::types::ViewState::CollectionDetail {
            collection_id,
        } = state.domains.ui.state.view
        && collections::collections_tab(state)
            .and_then(|tab| tab.workspaces.get(&collection_id))
            .is_some_and(CollectionWorkspace::is_editing)
    {
        let extra = state
            .domains
            .ui
            .state
            .size_provider
            .scale(height::CONTROL + space::SMALL);
        geometry.row_height += extra;
        geometry.card_height += extra;
    }
    geometry
}

fn grid_inset(state: &State) -> f32 {
    library_surface::view::content_inset(
        state.window_size.width,
        state.domains.ui.state.size_provider.scale,
    )
}

pub(super) fn collection_detail_content<'a>(
    state: &'a State,
    detail: &'a CollectionDetail,
    item_state: Option<&'a CollectionItemsState>,
    refresh_state: Option<&'a CollectionRefreshState>,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    iced::widget::responsive(move |bounds| {
        // Rows of titles come before the cover and the line below the name.
        let compact = bounds.height < 360.0 * scale
            || (bounds.width < 600.0 * scale && bounds.height < 480.0 * scale);
        collection_content_at(
            state,
            detail,
            item_state,
            refresh_state,
            bounds,
            compact,
        )
    })
    .height(Length::Fill)
    .into()
}

fn collection_content_at<'a>(
    state: &'a State,
    detail: &'a CollectionDetail,
    item_state: Option<&'a CollectionItemsState>,
    refresh_state: Option<&'a CollectionRefreshState>,
    bounds: Size,
    compact: bool,
) -> Element<'a, UiMessage> {
    let id = detail.summary.identity.id;
    let tab = collections::collections_tab(state);
    let page = Page {
        state,
        detail,
        workspace: tab.and_then(|tab| tab.workspaces.get(&id)),
        items: item_state,
    };
    let details = tab.is_some_and(|tab| tab.details_are_open(id));
    column![
        page.head(bounds, compact, details),
        if details {
            page.details(refresh_state, compact)
        } else {
            page.titles()
        }
    ]
    .height(Length::Fill)
    .into()
}

/// What the parts of the page show.
#[derive(Clone, Copy)]
struct Page<'a> {
    state: &'a State,
    detail: &'a CollectionDetail,
    workspace: Option<&'a CollectionWorkspace>,
    items: Option<&'a CollectionItemsState>,
}

impl<'a> Page<'a> {
    fn kit(self) -> Kit {
        self.state.domains.ui.state.size_provider.kit()
    }

    fn id(self) -> CollectionId {
        self.detail.summary.identity.id
    }

    fn is_editing(self) -> bool {
        self.workspace.is_some_and(|w| w.is_editing())
    }

    /// Whether it shows titles of the library to add.
    fn is_adding(self) -> bool {
        self.workspace.is_some_and(|w| w.candidates.is_some())
    }

    fn is_mine(self) -> bool {
        artwork::can_edit_collection(self.state, &self.detail.summary)
    }

    /// Which titles did not load, why, and what loads them.
    fn failure(
        self,
    ) -> Option<(&'static str, &'a str, action::Action<'a, UiMessage>)> {
        let items = self.items?;
        let CollectionItemsLoadState::Error(error) = &items.load_state else {
            return None;
        };
        let words = if items.has_more() {
            "The next titles did not load"
        } else {
            "The titles did not load"
        };
        let again = action(&self.kit(), "Try again")
            .id("collection-retry-titles")
            .on_press(collections::retry_items(self.id(), items));
        Some((words, error, again))
    }

    /// Roomy windows keep the title and its artwork above the library tools.
    /// Editing and shorter windows keep the two-row header and all its actions.
    fn head(
        self,
        bounds: Size,
        compact: bool,
        details: bool,
    ) -> Element<'a, UiMessage> {
        let kit = &self.kit();
        let (edge, gap) = (kit.px(space::EDGE), kit.px(space::GAP));
        let room = (bounds.width - 2. * edge).max(0.);
        let summary = &self.detail.summary;
        let cover = Cover::collection(self.state, summary, true);
        let spacious = !compact
            && !self.is_editing()
            && !self.is_adding()
            && room >= kit.px(660.)
            && bounds.height >= kit.px(520.);
        let corner = kit.px(8.);
        let background = if let Some(picture) = &cover.wide {
            picture.backdrop(
                self.id(),
                if spacious { 0.54 } else { 1. },
                kit.scale(),
                corner,
            )
        } else if let Some(picture) = &cover.poster {
            picture.backdrop(self.id(), 1., kit.scale(), corner)
        } else {
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(iced::Background::Gradient(
                        iced::gradient::Linear::new(iced::Radians(2.2))
                            .add_stop(0., tone::panel())
                            .add_stop(1., tone::selected())
                            .into(),
                    )),
                    border: iced::border::rounded(corner),
                    ..Default::default()
                })
                .into()
        };
        let tall = kit.px(if spacious {
            102.
        } else {
            2. * height::CONTROL + space::SMALL
        });
        let size = Size::new((tall * 2. / 3.).round(), tall);
        let mut poster = cover
            .poster
            .as_ref()
            .filter(|_| !compact && room >= kit.px(430.))
            .map(|p| p.image(size));
        let beside = poster.as_ref().map_or(0., |_| size.width + gap);
        let inset = if compact { kit.px(space::SMALL) } else { gap };
        let width = (room - beside - 2. * inset).max(0.);
        let small = kit.px(space::SMALL);
        let tools = toolbar::view(
            self.state,
            self.detail,
            self.workspace,
            if spacious { room } else { width },
            spacious,
        );
        // Keep the keyed toolbar in the same place in the widget tree. This
        // preserves keyboard focus when a resize moves the name into the row,
        // or when the poster finishes loading after the rest of the page.
        let intro: Element<'a, UiMessage> = if spacious {
            let description = summary
                .description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| label(kit, s).ink(Ink::Soft).fill());
            let title = Column::new()
                .push(
                    label(kit, summary.title.as_str())
                        .strong()
                        .size(Type::Statement)
                        .fill(),
                )
                .push(description)
                .push(self.about(true))
                .width(
                    (room * 0.54 - beside - inset).max(kit.px(310.)).min(width),
                )
                .spacing(kit.px(space::TINY));
            let heading = Row::new()
                .push(poster.take())
                .push(title)
                .spacing(gap)
                .align_y(Alignment::Center);
            container(heading)
                .width(Length::Fill)
                .padding(Padding {
                    top: inset,
                    bottom: inset + small,
                    left: inset,
                    right: inset,
                })
                .into()
        } else {
            Space::new().width(Length::Fill).height(0.).into()
        };
        let below = if spacious {
            None
        } else if !compact {
            Some(self.about(false))
        } else if details {
            None
        } else {
            self.context().map(Into::into)
        };
        let words =
            Column::from_vec(vec![intro, tools])
                .push(below.map(|line| {
                    container(line).padding(Padding::ZERO.top(small))
                }))
                .width(Length::Fill);
        let cover: Element<'a, UiMessage> = match poster {
            Some(image) => {
                container(image).padding(Padding::ZERO.right(gap)).into()
            }
            None => Space::new().into(),
        };
        let content = container(
            Row::from_vec(vec![cover, words.into()])
                .width(Length::Fill)
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(if spacious { 0. } else { inset });
        // In a tall window the controls sit below the artwork.
        let clear = if spacious {
            kit.px(height::CONTROL) + small
        } else {
            0.
        };
        let background = container(background)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding::ZERO.bottom(clear));
        container(
            iced::widget::Stack::new()
                .push(content)
                .push_under(background),
        )
        .padding([small, edge])
        .width(Length::Fill)
        .into()
    }

    /// What is going on with the collection, if there is anything.
    fn context(self) -> Option<ferrex_player_kit::label::Label<'a>> {
        let unknown = toolbar::unknown(self.workspace);
        let ink = if unknown { Ink::Attention } else { Ink::Soft };
        let words = self.workspace?.context_text()?;
        Some(label(&self.kit(), words).ink(ink).fill())
    }

    /// How things are, and who can see the collection or change its picture.
    fn about(self, inline: bool) -> Element<'a, UiMessage> {
        let kit = &self.kit();
        let summary = &self.detail.summary;
        let id = summary.identity.id.0;
        let mine = self.is_mine();
        let page = self.items.and_then(|items| items.page.as_ref());
        let count = page.map_or(summary.item_count.into(), |page| page.total);
        let context = self.context();
        let together = inline && context.is_none();
        let words = context.unwrap_or_else(|| {
            let mut words = title_count(count);
            if let Some(w) = self.workspace.filter(|w| w.view.filtered())
                && let Some(input) = w.library_input()
            {
                words = format!("{} of {words}", input.rows.len());
            }
            if self.items.is_some_and(|items| {
                matches!(
                    items.load_state,
                    CollectionItemsLoadState::LoadingMore
                )
            }) {
                words.push_str(" · Loading more…");
            }
            label(kit, words).ink(Ink::Soft).fill()
        });
        let theirs = !mine
            && summary.owner.owner_type == CollectionOwnerType::User
            && matches!(
                summary.visibility,
                CollectionVisibility::Shared | CollectionVisibility::Public
            );
        let theirs = theirs.then(|| {
            let shown = visibility_label(summary.visibility);
            label(kit, format!("{shown} · View only")).ink(Ink::Dim)
        });
        let idle = !self.is_editing();
        let sharing = (mine
            && summary.visibility != CollectionVisibility::System)
            .then(|| {
                sharing::collection_entry(
                    self.state,
                    id,
                    &summary.title,
                    summary.visibility,
                    idle,
                )
            });
        let art = artwork::offered(self.state, mine && idle).then(|| {
            let entity = Entity::Collection(id);
            artwork::entry(self.state, entity, &summary.title, true)
        });
        let home = (idle
            && summary.owner.owner_type == CollectionOwnerType::User
            && summary.visibility != CollectionVisibility::System
            && self.state.connection.network_actions())
        .then(|| {
            action(kit, "Home row…")
                .id("collection-home-placement")
                .on_press(crate::domains::ui::home_rows::placement::collection(
                    summary.identity.id,
                    &summary.title,
                ))
        });
        if together {
            return Row::new()
                .push(words.width(Length::Shrink))
                .push(theirs)
                .push(sharing)
                .push(home)
                .push(art)
                .spacing(kit.px(space::GAP))
                .align_y(Alignment::Center)
                .wrap()
                .into();
        }
        let trail = Row::new()
            .push(theirs)
            .push(sharing)
            .push(home)
            .push(art)
            .spacing(kit.px(space::SMALL))
            .align_y(Alignment::Center)
            .wrap();
        ends(words, trail)
            .gap(kit.px(space::SMALL))
            .keep(kit.px(200.0))
            .wraps()
            .into()
    }

    /// The titles as they are now, or why there are none.
    fn titles(self) -> Element<'a, UiMessage> {
        let input = self.workspace.and_then(|w| w.library_input());
        // The server knows more of them.
        let partly = !self.is_adding()
            && input.as_ref().is_some_and(|input| !input.complete);
        let hidden =
            input.as_ref().map_or(0, |input| input.rows.hidden_count());
        let titles = match input {
            Some(input) if !input.rows.is_empty() => self.grid(input.rows),
            input => self.nothing(input.is_some(), hidden > 0),
        };
        let hidden = if partly { hidden } else { 0 };
        column![titles, self.rest(hidden)]
            .height(Length::Fill)
            .into()
    }

    /// Why there is no title, and what brings some.
    fn nothing(self, known: bool, hidden: bool) -> Element<'a, UiMessage> {
        let kit = &self.kit();
        let id = self.id();
        let adding = self.workspace.and_then(|w| w.candidates.as_ref());
        if let Some(candidates) = adding {
            if candidates.searching {
                let words = "Titles you can add appear here.";
                return loading(kit, "Searching your library", words).into();
            }
            if let Some(error) = &candidates.error {
                let again = C::Query(candidates.query.clone());
                let again = toolbar::intent(id, again);
                return failed(kit, "The search did not work", error.as_str())
                    .action(
                        action(kit, "Try again")
                            .id("collection-search-again")
                            .on_press(again),
                    )
                    .into();
            }
            let words = "Try other words, or go back to the collection.";
            return empty(kit, Icon::Search, "No title matches", words).into();
        }
        if let Some((words, why, again)) = self.failure() {
            return failed(kit, words, why).action(again).into();
        }
        let waiting = self.items.is_none_or(|items| {
            matches!(
                items.load_state,
                CollectionItemsLoadState::NotLoaded
                    | CollectionItemsLoadState::Loading
                    | CollectionItemsLoadState::LoadingMore
            )
        });
        if waiting || !known {
            let words = "They appear here as soon as the server has them.";
            return loading(kit, "Getting the titles", words).into();
        }
        let filtered = self.workspace.is_some_and(|w| w.view.filtered());
        if filtered {
            let words = "Reset the view to see all titles in this collection.";
            return empty(kit, Icon::Search, "No title matches", words)
                .action(
                    action(kit, "Reset view")
                        .id("collection-reset-empty")
                        .on_press(toolbar::intent(id, C::ResetView)),
                )
                .into();
        }
        if hidden {
            let words = "Its titles are missing or not available right now.";
            return empty(kit, Icon::EyeOff, "Nothing to show", words).into();
        }
        let words = if self.is_editing() {
            "Open Actions and choose Add titles."
        } else if collections::can_edit_collection(
            self.state,
            &self.detail.summary,
        ) {
            "Choose Edit to add some, or save a title from its own page."
        } else {
            "Titles appear here as soon as the collection has some."
        };
        empty(kit, Icon::Library, "No titles yet", words).into()
    }

    /// What is not in the list, in a line below it.
    fn rest(self, hidden: usize) -> Element<'a, UiMessage> {
        let kit = &self.kit();
        let words = match hidden {
            0 => return Space::new().into(),
            1 => "1 title is missing or not available".to_owned(),
            _ => format!("{hidden} titles are missing or not available"),
        };
        let line = label(kit, words).size(Type::Small).ink(Ink::Soft).fill();
        surface(Paint::fill(tone::track()), line)
            .measured(kit)
            .padding(kit.pad(space::SMALL, space::EDGE))
            .width(Length::Fill)
            .edge(Side::Top, tone::seam_strong())
            .into()
    }

    /// Where the collection comes from, and what keeps it up to date.
    fn details(
        self,
        refresh: Option<&'a CollectionRefreshState>,
        compact: bool,
    ) -> Element<'a, UiMessage> {
        let kit = &self.kit();
        let id = self.id();
        let status =
            collection_status_summary(self.detail, self.items, refresh);
        let back = CollectionsMessage::ToggleDetails(id);
        let back = action(kit, "Back to titles")
            .icon(Icon::ChevronLeft)
            .id("collection-details-back")
            .on_press(back.into());
        let busy = matches!(refresh, Some(CollectionRefreshState::Refreshing));
        let update = CollectionsMessage::RefreshMaterialization(id);
        let update = status.refresh_label.map(|words| {
            action(kit, words)
                .id("collection-details-refresh")
                .busy(busy)
                .on_press_maybe((!busy).then(|| update.into()))
        });
        let updates = (!status.refresh_available)
            .then(|| "Refresh unavailable for this source".to_owned());
        let placed = shelf_placements_summary(&self.detail.shelf_placements);
        let facts = [
            ("Kind", Some(status.source_summary)),
            ("Origin", Some(status.provenance_summary)),
            ("Rule", Some(status.rule_summary)),
            ("Titles", Some(status.materialization_summary)),
            ("Updates", updates),
            ("Shelves", Some(placed)),
        ];
        let facts = facts.into_iter().filter_map(|(name, value)| {
            let name = label(kit, name).ink(Ink::Dim).width(kit.px(84.0));
            let value = prose(kit, value?, Type::Body, Ink::Text);
            let fact = row![name, value.width(Length::Fill)];
            Some(Element::from(fact.spacing(kit.px(space::GAP))))
        });
        let facts = Column::with_children(facts).spacing(kit.px(space::GAP));
        let facts = container(facts).padding(kit.pad(16.0, space::EDGE));
        let paint = Paint::fill(tone::panel()).edges(Edges::all(tone::seam()));
        let panel = surface(
            paint,
            Column::new()
                .push(bar(kit, "Details").back(back).action(update))
                .push(facts),
        )
        .padding(1.0)
        .width(Length::Fill);
        let page = Column::new()
            .push(compact.then(|| self.about(false)))
            .push(panel)
            .spacing(kit.px(space::GAP));
        let edges = Padding {
            top: 0.0,
            right: kit.px(space::EDGE),
            bottom: kit.px(space::EDGE),
            left: kit.px(space::EDGE),
        };
        scroll(kit, container(page).padding(edges))
            .id("collection-workspace-details")
            .into()
    }

    fn grid(self, rows: CollectionRows<'a>) -> Element<'a, UiMessage> {
        let id = SurfaceId::Collection(self.id());
        let library = library_surface::retained(self.state);
        let mode = library.preferences.mode(id);
        let fallback = SurfaceState::default();
        let retained = library.surfaces.get(&id).unwrap_or(&fallback);
        library_surface::view::surface_indexed_inset(
            rows.len(),
            retained,
            geometry(self.state, mode),
            grid_inset(self.state),
            move |index, geometry| {
                let member = rows.get(index);
                let member = member.expect("rendered collection position");
                let row = index / geometry.columns;
                let priority =
                    wide_images::row_priority(retained, geometry, row, 0.0);
                self.card(
                    collection_member_row(member),
                    mode,
                    geometry,
                    priority,
                )
            },
            move |viewport| {
                CollectionsMessage::MemberMediaScrolled(self.id(), viewport)
                    .into()
            },
        )
    }

    fn card(
        self,
        member: CollectionItemRow,
        mode: ViewMode,
        geometry: SurfaceGeometry,
        priority: Priority,
    ) -> Element<'a, UiMessage> {
        let id = self.id();
        let adding = self.is_adding();
        let available = member.availability == "Available";
        let part =
            matches!(member.media_id, MediaID::Episode(_) | MediaID::Season(_));
        let record = (!part && (adding || available))
            .then(|| {
                let library =
                    collections::member_media::expected_library(self.state, id);
                card_summaries::lookup(self.state, member.media_id, library)
            })
            .flatten();
        let without = record.as_ref().is_some_and(|r| r.summary.is_none());
        let mut card = LibraryCard {
            technical: None,
            key: ItemKey(format!("collection:{id}:{}", member.item_key)),
            media: None,
            title: member.title.clone(),
            // The search does not say whether a title can be played.
            metadata: if adding {
                kind_of(member.media_id).to_owned()
            } else {
                remark(&member)
            },
            synopsis: None,
            backdrop: None,
        };
        let mut poster = None;
        let mut still = None;
        if part && available && !adding {
            if let Some(local) =
                collections::member_media::part(self.state, id, member.media_id)
            {
                card.media = Some(MediaKey {
                    library_id: local.library,
                    media_id: member.media_id,
                });
                card.synopsis = local.synopsis;
                card.backdrop = local.backdrop;
                poster = local.poster;
                still = local.still;
            }
            if mode == ViewMode::Posters {
                return self.part_poster(&member, poster, still);
            }
        }
        if let Some((library_id, summary)) =
            record.and_then(|record| record.library_id.zip(record.summary))
        {
            // Nothing opens from a title without an action.
            if adding || member.action.is_some() {
                card.media = Some(MediaKey {
                    library_id,
                    media_id: member.media_id,
                });
            }
            if mode == ViewMode::Posters
                && !adding
                && member.availability == "Available"
                && matches!(
                    member.media_id,
                    MediaID::Movie(_) | MediaID::Series(_)
                )
            {
                return self.poster(&member, summary, priority);
            }
            if !adding
                && member.subtitle == member.media_kind
                && let Some(year) = summary.year
            {
                card.metadata =
                    format!("{year} · {}", kind_of(member.media_id));
            }
            card.synopsis = summary.synopsis;
            card.backdrop = summary.backdrop_iid;
            poster = summary.poster_iid;
        }
        let known = card.media.is_some();
        let preview =
            presentation_label(self.state, id, member.media_id, without);
        if !known && !part {
            card.metadata = format!("{} · {preview}", kind_of(member.media_id));
        }
        let chosen = self
            .workspace
            .filter(|w| w.is_editing())
            .map(|w| w.is_selected(&member.item_key));
        match mode {
            ViewMode::Wide => {
                let select = chosen.map(|on| self.select(&member, on));
                let actions = Row::new()
                    .push(self.actions(&member, known, preview))
                    .push(Space::new().width(Length::Fill))
                    .push(select);
                let actions = actions.align_y(Alignment::Center);
                let card = library_surface::view::wide_card_with_art(
                    self.state,
                    card,
                    geometry,
                    library_surface::view::WideArt { poster, still },
                    priority,
                    actions.into(),
                    None,
                );
                let corner = library_surface::view::corner(self.state);
                let chosen = chosen.unwrap_or_else(|| {
                    member_selected(self.state, &member.item_key)
                });
                container(framed(&self.kit(), chosen, corner, card))
                    .id(collections::collection_occurrence_focus_id(
                        id,
                        &member.item_key,
                    ))
                    .into()
            }
            ViewMode::Posters => {
                let content = if known
                    && adding
                    && let Some(iid) = poster
                {
                    let layout = &self.state.domains.ui.state.scaled_layout;
                    let cover = image_for(*member.media_id.as_uuid())
                        .iid(Some(iid))
                        .item_identity(format!(
                            "candidate:{id}:{}",
                            member.item_key
                        ))
                        .hover_scale_enabled(false)
                        .request_size(ImageSize::Poster(
                            self.state
                                .domains
                                .settings
                                .display
                                .library_poster_quality,
                        ))
                        .display_size(layout.poster_width, layout.poster_height)
                        .tight_bounds()
                        .priority(priority)
                        .artwork(true);
                    let on = chosen == Some(true);
                    column![
                        framed(&self.kit(), on, layout.corner_radius, cover),
                        self.name(&member),
                        self.select(&member, on),
                    ]
                    .spacing(self.kit().px(space::SMALL))
                    .into()
                } else {
                    self.without_poster(&member, preview, chosen)
                };
                container(content)
                    .center_x(geometry.card_width)
                    .clip(true)
                    .into()
            }
        }
    }

    /// What the title offers while nobody adds titles, or why it offers
    /// nothing. Its place in the collection and whether it is there decide
    /// that. The reducer looks for the title itself when it is pressed.
    fn actions(
        self,
        member: &CollectionItemRow,
        known: bool,
        preview: &'static str,
    ) -> Element<'a, UiMessage> {
        let kit = &self.kit();
        let adding = self.is_adding();
        let available = member.availability == "Available";
        if !adding && available && member.action.is_some() {
            let plays = matches!(
                member.media_id,
                MediaID::Movie(_) | MediaID::Series(_)
            );
            let play = if matches!(member.media_id, MediaID::Series(_)) {
                "Play next"
            } else {
                "Play"
            };
            let id = self.id();
            let key = &member.item_key;
            return library_surface::view::wide_actions_with_details(
                self.state,
                play,
                self.opening(member),
                |command| {
                    use crate::domains::ui::collection_save::CollectionSaveMessage;
                    use library_surface::WideAction;
                    match command {
                        WideAction::Save => (plays
                            && known
                            && !self.is_editing())
                        .then(|| {
                            (
                                Id::from(format!("collection-save:{id}:{key}")),
                                CollectionSaveMessage::Open(member.media_id)
                                    .into(),
                            )
                        }),
                        WideAction::Play if !plays => None,
                        WideAction::Play | WideAction::Details => {
                            let play = command == WideAction::Play;
                            Some((
                                collections::collection_action_focus_id(
                                    id, key, play,
                                ),
                                CollectionsMessage::MemberAction {
                                    collection_id: id,
                                    item_key: key.clone(),
                                    play,
                                }
                                .into(),
                            ))
                        }
                    }
                },
            );
        }
        if adding && known || !adding && available && member.action.is_none() {
            return Space::new().into();
        }
        let words = if adding || available {
            preview
        } else {
            "Media unavailable"
        };
        label(kit, words).size(Type::Small).ink(Ink::Dim).into()
    }

    /// Whether the details of a title did not load.
    fn did_not_load(self, member: &CollectionItemRow) -> bool {
        self.workspace.is_some_and(|w| {
            w.media_hydration.failures.contains_key(&member.media_id)
        })
    }

    /// What the action that leads to a title is called.
    fn opening(self, member: &CollectionItemRow) -> &'static str {
        if self.did_not_load(member) {
            "Retry"
        } else {
            "Details"
        }
    }

    /// Chooses a title for the next step of the edit.
    fn select(
        self,
        member: &CollectionItemRow,
        on: bool,
    ) -> Element<'a, UiMessage> {
        let kit = &self.kit();
        let command = C::Select {
            key: member.item_key.clone(),
            selected: !on,
        };
        let command = toolbar::intent(self.id(), command);
        let (sign, words) = if on {
            (Icon::CircleCheck, "Selected")
        } else {
            (Icon::Circle, "Select")
        };
        // Its word changes with every press, and another title takes its
        // place when the list scrolls.
        action(kit, words)
            .bare()
            .icon(sign)
            .on(on)
            .id(select_id(self.id(), &member.item_key))
            .on_press(command)
            .into()
    }

    /// A title whose picture is not here yet. Its cover and its name lie where
    /// those of its neighbours do. While titles are chosen, the control for it
    /// takes the place of the actions, and a press on the cover leads to the
    /// title, as it does with a picture.
    fn without_poster(
        self,
        member: &CollectionItemRow,
        preview: &'static str,
        chosen: Option<bool>,
    ) -> Element<'a, UiMessage> {
        let kit = &self.kit();
        let layout = &self.state.domains.ui.state.scaled_layout;
        let there = !self.is_adding()
            && member.action.is_some()
            && member.availability == "Available";
        let words = there.then(|| {
            let words = if self.did_not_load(member) {
                "Couldn’t load details"
            } else {
                preview
            };
            prose(kit, words, Type::Small, Ink::Soft).center()
        });
        let opens = (there && chosen.is_some()).then(|| self.opening(member));
        let cover = Column::new()
            .push(
                icon(kit, member_icon(member.media_id))
                    .size(32.0)
                    .ink(Ink::Dim),
            )
            .push(words)
            .push(opens.map(|word| label(kit, word).size(Type::Small).medium()))
            .spacing(kit.px(space::SMALL))
            .align_x(Alignment::Center);
        let corner = layout.corner_radius;
        let paint = move |fill| {
            Paint::fill(fill)
                .edges(Edges::all(tone::seam()))
                .round(corner)
        };
        let around = kit.px(space::SMALL);
        let (width, height) = (layout.poster_width, layout.poster_height);
        let cover: Element<'a, UiMessage> = if let Some(word) = opens {
            let (id, key) = (self.id(), &member.item_key);
            let target =
                collections::collection_action_focus_id(id, key, false);
            let message: UiMessage = CollectionsMessage::MemberAction {
                collection_id: id,
                item_key: key.clone(),
                play: false,
            }
            .into();
            let cover = press(kit, cover, move |status| {
                paint(match (status.pressed, status.hovered) {
                    (true, _) => tone::pressed(),
                    (_, true) => tone::hover(),
                    _ => tone::panel(),
                })
            })
            .named(word)
            .id(target.clone())
            .padding(around)
            .width(width)
            .height(height)
            .align_x(Alignment::Center)
            .on_press(message);
            // The way back from the title looks for what is inside of this.
            container(cover).id(target).into()
        } else {
            surface(paint(tone::panel()), cover)
                .padding(around)
                .width(width)
                .height(height)
                .center()
                .into()
        };
        let below = match chosen {
            Some(on) => self.select(member, on),
            None => self.actions(member, false, preview),
        };
        column![
            framed(
                kit,
                chosen.unwrap_or_else(|| member_selected(
                    self.state,
                    &member.item_key
                )),
                corner,
                cover
            ),
            self.name(member),
            below,
        ]
        .spacing(kit.px(space::SMALL))
        .width(layout.poster_width)
        .into()
    }

    /// The name below a poster, always as high as two lines of it.
    fn name(self, member: &CollectionItemRow) -> Element<'a, UiMessage> {
        let scale = self.state.domains.ui.state.size_provider.scale;
        container(bounded_text(
            None,
            member.title.clone(),
            15.0 * scale,
            2,
            word::text(),
        ))
        .width(self.state.domains.ui.state.scaled_layout.poster_width)
        .height(36.0 * scale)
        .clip(true)
        .into()
    }

    /// Keep the normal caption and stride for TV parts. An episode can open its
    /// details. A season has no independent playback or details action.
    fn part_poster(
        self,
        member: &CollectionItemRow,
        poster: Option<Uuid>,
        still: Option<Uuid>,
    ) -> Element<'a, UiMessage> {
        use crate::domains::ui::{
            artwork::landscape::Picture, views::library_surface::card_text,
        };
        let kit = &self.kit();
        let grid = self.state.domains.ui.state.scaled_layout;
        let size = Size::new(grid.poster_width, grid.poster_height);
        let key = &member.item_key;
        let chosen = self
            .workspace
            .filter(|w| w.is_editing())
            .map(|w| w.is_selected(key));
        let poster = poster.and_then(|iid| {
            Picture::load(
                self.state,
                iid,
                ImageSize::Poster(
                    self.state.domains.settings.display.library_poster_quality,
                ),
            )
        });
        let art: Element<'a, UiMessage> = if let Some(photo) = poster {
            photo.image(size)
        } else if let Some(photo) = still.and_then(|iid| {
            Picture::load(self.state, iid, ImageSize::thumbnail())
        }) {
            let foreground = container(
                photo.image(Size::new(size.width, size.width * 9. / 16.)),
            )
            .center_y(size.height);
            iced::widget::Stack::new()
                .push(foreground)
                .push_under(photo.backdrop(
                    (self.id(), key),
                    1.,
                    grid.scale,
                    grid.corner_radius,
                ))
                .into()
        } else {
            surface(
                Paint::fill(tone::panel()).round(grid.corner_radius),
                icon(kit, Icon::Tv).size(32.).ink(Ink::Dim),
            )
            .width(size.width)
            .height(size.height)
            .center()
            .into()
        };
        let caption = card_text::caption(
            Some(card_text::cache(self.state)),
            member.title.clone(),
            if self.did_not_load(member) {
                "Retry details".into()
            } else {
                remark(member)
            },
            grid.scale,
            card_text::Treatment::Label,
        );
        let content = card_text::poster(
            framed(
                kit,
                chosen.unwrap_or_else(|| member_selected(self.state, key)),
                grid.corner_radius,
                art,
            ),
            caption,
            size.width,
            grid.scale,
            None,
        );
        let content: Element<'a, UiMessage> = if member.action.is_some() {
            let action_id =
                collections::collection_action_focus_id(self.id(), key, false);
            let open = press(kit, content, move |status| {
                let fill = if status.hovered || status.pressed {
                    tone::hover()
                } else {
                    iced::Color::TRANSPARENT
                };
                Paint::fill(fill).round(grid.corner_radius)
            })
            .named("Details")
            .id(action_id.clone())
            .on_press(
                CollectionsMessage::MemberAction {
                    collection_id: self.id(),
                    item_key: key.clone(),
                    play: false,
                }
                .into(),
            );
            container(open).id(action_id).into()
        } else {
            content
        };
        let content = container(content)
            .padding(Padding::ZERO.top(grid.v_animation_padding))
            .id(collections::collection_occurrence_focus_id(self.id(), key))
            .center_x(grid.container_width)
            .height(grid.row_height);
        match chosen {
            Some(on) => column![content, self.select(member, on)]
                .spacing(kit.px(space::SMALL))
                .align_x(Alignment::Center)
                .into(),
            None => content.into(),
        }
    }

    fn instance(self, member: &CollectionItemRow) -> PosterInstanceKey {
        PosterInstanceKey::standalone(*member.media_id.as_uuid())
            .with_owner(PosterOwner::Collection)
            .with_item_identity(Some(format!(
                "collection:{}:{}",
                self.id(),
                member.item_key
            )))
    }

    fn poster(
        self,
        member: &CollectionItemRow,
        mut summary: ferrex_core::api::types::media_cards::MediaCardSummary,
        priority: Priority,
    ) -> Element<'a, UiMessage> {
        let id = self.id();
        let key = &member.item_key;
        let chosen = self
            .workspace
            .filter(|w| w.is_editing())
            .map(|w| w.is_selected(key));
        let opens = |play| {
            CollectionsMessage::MemberAction {
                collection_id: id,
                item_key: key.clone(),
                play,
            }
            .into()
        };
        // Keep the name and any custom caption saved with this occurrence.
        summary.title.clone_from(&member.title);
        let card = grid::bound_summary_poster(
            self.state,
            member.media_id,
            summary,
            priority,
            None,
            grid::SummaryActions {
                instance: self.instance(member),
                play: opens(true),
                details: opens(false),
                selected: chosen.unwrap_or_else(|| {
                    member_selected(self.state, &member.item_key)
                }),
                subtitle: (member.subtitle != member.media_kind
                    && !member.subtitle.trim().is_empty())
                .then(|| member.subtitle.clone()),
            },
        );
        // The poster is a single keyboard stop for both mouse targets.
        let card = container(
            container(card)
                .id(collections::collection_action_focus_id(id, key, true)),
        )
        .id(collections::collection_action_focus_id(id, key, false));
        match chosen {
            Some(on) => column![card, self.select(member, on)]
                .align_x(Alignment::Center)
                .spacing(self.kit().px(space::SMALL))
                .into(),
            None => card.into(),
        }
    }
}

/// Names the control that chooses a title.
fn select_id(id: CollectionId, key: &CollectionMemberKey) -> Id {
    Id::from(format!("collection-select-{id}:{key}"))
}

fn presentation_label(
    state: &State,
    id: CollectionId,
    media: MediaID,
    negative: bool,
) -> &'static str {
    if negative
        || card_summaries::capability_error(state).is_some()
        || card_summaries::error(state).is_some()
    {
        return "Preview unavailable";
    }
    match card_summaries::support(state) {
        Some(false) => collections::hydration::label(state, id, media),
        Some(true) => "Waiting for details",
        None => "Details not loaded",
    }
}

fn member_icon(id: MediaID) -> Icon {
    if matches!(id, MediaID::Movie(_)) {
        Icon::Film
    } else {
        Icon::Tv
    }
}

fn kind_of(id: MediaID) -> &'static str {
    match id {
        MediaID::Movie(_) => "Movie",
        MediaID::Series(_) => "Series",
        MediaID::Season(_) => "Season",
        MediaID::Episode(_) => "Episode",
    }
}

/// What a title is, and what is wrong with it.
fn remark(member: &CollectionItemRow) -> String {
    let kind = kind_of(member.media_id);
    // A title without a line of its own has the name of its kind there, and
    // a season starts with it.
    let own = member.subtitle.trim();
    let own = (!own.is_empty() && own != member.media_kind).then_some(own);
    let kind = own.is_none_or(|own| !own.starts_with(kind)).then_some(kind);
    let fault = member.availability.as_str();
    let fault = (fault != "Available").then_some(fault);
    let parts: Vec<_> = kind.into_iter().chain(own).chain(fault).collect();
    parts.join(" · ")
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod projection_tests {
    use super::*;
    use ferrex_core::player_prelude::MovieID;

    #[tokio::test]
    async fn production_composition_renders_only_far_window_of_fifty_thousand_members()
     {
        let (mut state, id, _) =
            collections::hydration::tests::fixture(1).await;
        let crate::domains::ui::tabs::TabState::Collections(tab) = state
            .tab_manager
            .get_or_create_tab(crate::domains::ui::tabs::TabId::Collections)
        else {
            panic!("collection tab");
        };
        let w = tab.workspaces.get_mut(&id).unwrap();
        let mut published = w.published().unwrap().clone();
        let seed = published.members[0].clone();
        published.members = (0..50_000)
            .map(|i| {
                let mut member = seed.clone();
                member.item_key = format!("occurrence:{i}").into();
                member.media_id =
                    MediaID::Movie(MovieID(Uuid::from_u128(10_000 + i)));
                member.position = i as u32;
                member
            })
            .collect();
        let detail = published.detail.clone();
        w.observe(published).unwrap();
        assert_eq!(w.library_input().unwrap().rows.len(), 50_000);
        let initial = w.projection_work();
        let surface = crate::domains::ui::views::library_surface::retained_mut(
            &mut state,
        )
        .surface_mut(
            crate::domains::ui::views::library_surface::SurfaceId::Collection(
                id,
            ),
        );
        surface.scroll_y = 5_000_000.0;
        surface.viewport_height = 900.0;
        for _ in 0..10 {
            drop(collection_content_at(
                &state,
                &detail,
                None,
                None,
                iced::Size::new(1280.0, 900.0),
                false,
            ));
        }
        let work = collections::collections_tab(&state).unwrap().workspaces
            [&id]
            .projection_work();
        eprintln!(
            "collection production composition: 50_000 unique members, 10 far-window redraws, counters={work:?}, initial={initial:?}"
        );
        assert_eq!(work.0, initial.0);
        assert_eq!(work.1, initial.1);
        assert!(
            work.2 > initial.2 && work.2 - initial.2 <= 500,
            "bounded rendered card reads: {work:?}"
        );
    }
}
