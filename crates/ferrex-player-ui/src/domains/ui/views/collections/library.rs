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
        artwork::{self, Entity, Variant},
        collections::{
            self, CollectionsMessage,
            commands::CollectionWorkspaceCommand as C,
            projection::CollectionRows,
            state::{CollectionWorkspace, EDIT_SOURCE_CHANGED},
        },
        interaction_ui::InteractionMessage,
        library_ui::LibraryUiMessage,
        menu::DesktopMenu,
        messages::UiMessage,
        sharing,
        tabs::{
            CollectionItemsLoadState, CollectionItemsState,
            CollectionRefreshState,
        },
        theme,
        views::library_surface::{
            self, ItemKey, LibraryCard, MediaKey, SurfaceGeometry, SurfaceId,
            SurfaceState, ViewMode, card_summaries, card_text::bounded_text,
            wide_images,
        },
        widgets::{
            image_for::image_for,
            keyboard_action::{keyboard_action_with_id, media_card},
        },
    },
    infra::shader_widgets::poster::{PosterFace, PosterInstanceKey},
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
    Icon, Ink, Kit, Type, action, attention, bar, empty, ends, failed, framed,
    height, icon, label, loading,
    paint::{Edges, Paint, Side},
    press, prose, scroll, space, surface, tone, word,
};
use iced::{
    Alignment, Element, Length, Padding, Size,
    widget::{Column, Id, Row, Space, button, column, container, row},
};
use uuid::Uuid;

/// How the titles of a collection lie in the window. The reducer asks for the
/// pictures of the same rows.
pub fn geometry(state: &State, mode: ViewMode) -> SurfaceGeometry {
    let layout = &state.domains.ui.state.scaled_layout;
    let edge = state.domains.ui.state.size_provider.scale(space::EDGE);
    SurfaceGeometry::new(
        mode,
        state.window_size.width - 2.0 * edge,
        layout.scale,
        layout.container_width,
        layout.poster_total_height + 2.0 * layout.v_animation_padding,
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
        page.head(bounds.width, compact, details),
        page.problems(),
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

    /// The cover, the name with its actions, and below them how things are.
    fn head(
        self,
        width: f32,
        compact: bool,
        details: bool,
    ) -> Element<'a, UiMessage> {
        let kit = &self.kit();
        let (edge, gap) = (kit.px(space::EDGE), kit.px(space::GAP));
        // As high as the two rows beside it.
        let tall = kit.px(2.0 * height::CONTROL + space::SMALL);
        let size = Size::new((tall * 2.0 / 3.0).round(), tall);
        let cover = if compact { None } else { self.cover(size) };
        let beside = cover.as_ref().map_or(0.0, |_| size.width + gap);
        let cover: Element<'a, UiMessage> = match cover {
            Some(cover) => {
                container(cover).padding(Padding::ZERO.right(gap)).into()
            }
            None => Space::new().into(),
        };
        let room = width - 2.0 * edge - beside;
        let name = toolbar::view(self.state, self.detail, self.workspace, room);
        let below: Option<Element<'a, UiMessage>> = if !compact {
            Some(self.about())
        } else if details {
            None
        } else {
            self.context().map(|words| words.into())
        };
        let words = Column::new()
            .push(name)
            .push(below)
            .spacing(kit.px(space::SMALL))
            .width(Length::Fill);
        let above = if compact { space::SMALL } else { 20.0 };
        container(row![cover, words])
            .padding(Padding {
                top: kit.px(above),
                right: edge,
                bottom: gap,
                left: edge,
            })
            .into()
    }

    /// Its picture, if it has one.
    fn cover(self, size: Size) -> Option<Element<'a, UiMessage>> {
        let entity = Entity::Collection(self.id().0);
        let poster = self.detail.summary.artwork.poster_iid;
        // A picture that was just taken away is still in the collection.
        let art = &self.state.domains.ui.state.artwork;
        art.presentations
            .get(&entity)
            .map_or(poster.is_some(), |art| art.poster.is_some())
            .then(|| {
                artwork::entity_image(
                    self.state,
                    entity,
                    Variant::Poster,
                    poster,
                    size.width,
                    size.height,
                )
            })
    }

    /// What is going on with the collection, if there is anything.
    fn context(self) -> Option<ferrex_player_kit::label::Label<'a>> {
        let unknown = toolbar::unknown(self.workspace);
        let ink = if unknown { Ink::Attention } else { Ink::Soft };
        let words = self.workspace?.context_text()?;
        Some(label(&self.kit(), words).ink(ink).fill())
    }

    /// How things are, and who can see the collection or change its picture.
    fn about(self) -> Element<'a, UiMessage> {
        let kit = &self.kit();
        let summary = &self.detail.summary;
        let id = summary.identity.id.0;
        let mine = self.is_mine();
        let page = self.items.and_then(|items| items.page.as_ref());
        let count = page.map_or(summary.item_count.into(), |page| page.total);
        let words = self.context().unwrap_or_else(|| {
            label(kit, title_count(count)).ink(Ink::Soft).fill()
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
        let trail = Row::new()
            .push(theirs)
            .push(sharing)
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

    /// What did not work, and what to do about it. The titles stay in view.
    fn problems(self) -> Element<'a, UiMessage> {
        let kit = &self.kit();
        let pictures = card_summaries::capability_error(self.state)
            .or_else(|| card_summaries::error(self.state))
            .map(|error| {
                let again = LibraryUiMessage::CardSummaries(
                    card_summaries::Message::Retry,
                );
                let words = "Some titles have no picture or details";
                attention(kit, words, error).action(
                    action(kit, "Try again")
                        .bare()
                        .id("collection-retry-pictures")
                        .on_press(again.into()),
                )
            });
        // Without any title the page says it instead of them.
        let listed = || {
            let input = self.workspace.and_then(|w| w.library_input());
            input.is_some_and(|input| !input.rows.is_empty())
        };
        let titles = self.failure().filter(|_| listed());
        let titles = titles.map(|(words, why, again)| {
            attention(kit, words, why).action(again.bare())
        });
        Column::new()
            .push(pictures)
            .push(self.trouble())
            .push(titles)
            .into()
    }

    /// Why the collection could not be changed, or its saved titles not be
    /// shown, and what does exactly that again.
    fn trouble(self) -> Option<Element<'a, UiMessage>> {
        use CollectionsMessage as M;
        let kit = &self.kit();
        let id = self.id();
        let workspace = self.workspace?;
        let why = workspace.error.as_deref()?;
        let (words, why, name, again) = if self.is_editing() {
            ("Nothing was changed", why, "Reload", M::Retry)
        } else if workspace.lacks_saved_titles() {
            let words = "The changes are saved, but not shown yet";
            let why = why.strip_prefix("Saved. ").unwrap_or(why);
            (words, why, "Try again", M::ReadSavedTitles(id))
        } else {
            let words = "The collection cannot be edited right now";
            if why == EDIT_SOURCE_CHANGED {
                (words, why, "Reload", M::Retry)
            } else {
                (words, why, "Try again", M::LoadEditSnapshot(id))
            }
        };
        let again = action(kit, name)
            .bare()
            .id("collection-reload")
            .on_press(again.into());
        Some(attention(kit, words, why).action(again).into())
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
        let more =
            partly && self.items.is_some_and(CollectionItemsState::has_more);
        let hidden = if partly { hidden } else { 0 };
        column![titles, self.rest(hidden, more)]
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
            )
        });
        if waiting || !known {
            let words = "They appear here as soon as the server has them.";
            return loading(kit, "Getting the titles", words).into();
        }
        let filtered = self
            .workspace
            .is_some_and(|w| !w.view.title_query.trim().is_empty());
        if filtered {
            let words = "Reset the view to see all titles that are loaded.";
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
    fn rest(self, hidden: usize, more: bool) -> Element<'a, UiMessage> {
        if hidden == 0 && !more {
            return Space::new().into();
        }
        let kit = &self.kit();
        let words = match hidden {
            0 => "There are more titles in this collection".to_owned(),
            1 => "1 title is missing or not available".to_owned(),
            _ => format!("{hidden} titles are missing or not available"),
        };
        let busy = self.items.is_some_and(|items| {
            matches!(items.load_state, CollectionItemsLoadState::LoadingMore)
        });
        let load = CollectionsMessage::LoadMoreItems(self.id());
        let load = more.then(|| {
            action(kit, "Load more titles")
                .bare()
                .icon(Icon::ArrowDown)
                .id("collection-load-more")
                .busy(busy)
                .on_press_maybe((!busy).then(|| load.into()))
        });
        let line = ends(
            label(kit, words).size(Type::Small).ink(Ink::Soft).fill(),
            Row::new().push(load),
        );
        surface(Paint::fill(tone::track()), line.gap(kit.px(space::GAP)))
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
        let failed = status.refresh_error.map(|error| {
            attention(kit, "The collection was not updated", error)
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
                .push(failed)
                .push(facts),
        )
        .padding(1.0)
        .width(Length::Fill);
        let page = Column::new()
            .push(compact.then(|| self.about()))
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
        let grid = library_surface::view::surface_indexed_inset(
            rows.len(),
            retained,
            geometry(self.state, mode),
            0.0,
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
        );
        // The scroll bar lies at the edge of the window.
        let edge = self.kit().px(space::EDGE);
        container(grid)
            .padding(Padding::ZERO.left(edge))
            .height(Length::Fill)
            .into()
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
        let library =
            collections::member_media::expected_library(self.state, id);
        let record =
            card_summaries::lookup(self.state, member.media_id, library);
        let without = record.as_ref().is_some_and(|r| r.summary.is_none());
        let mut card = LibraryCard {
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
            card.synopsis = summary.synopsis;
            card.backdrop = summary.backdrop_iid;
            poster = summary.poster_iid;
        }
        let known = card.media.is_some();
        let preview =
            presentation_label(self.state, id, member.media_id, without);
        if !known {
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
                let card =
                    library_surface::view::wide_card_with_poster_priority(
                        self.state,
                        card,
                        geometry,
                        poster,
                        priority,
                        actions.into(),
                        None,
                    );
                let corner = library_surface::view::corner(self.state);
                let chosen = chosen == Some(true);
                container(framed(&self.kit(), chosen, corner, card))
                    .id(collections::collection_occurrence_focus_id(
                        id,
                        &member.item_key,
                    ))
                    .into()
            }
            ViewMode::Posters if known => {
                self.poster(&member, poster, priority, chosen)
            }
            ViewMode::Posters => {
                let card = self.without_poster(&member, preview, chosen);
                container(card).width(geometry.card_width).clip(true).into()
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
            let opens = self.opening(member);
            return Row::new()
                .push(plays.then(|| self.opens(member, "Play", true)))
                .push(self.opens(member, opens, false))
                .spacing(kit.px(space::SMALL))
                .into();
        }
        if adding && known {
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

    /// An action on a title of the collection.
    fn opens(
        self,
        member: &CollectionItemRow,
        words: &'static str,
        play: bool,
    ) -> Element<'a, UiMessage> {
        let id = self.id();
        let message: UiMessage = CollectionsMessage::MemberAction {
            collection_id: id,
            item_key: member.item_key.clone(),
            play,
        }
        .into();
        let target =
            collections::collection_action_focus_id(id, &member.item_key, play);
        let look = library_surface::view::wide_button(self.state, words, play)
            .on_press(message.clone());
        let scale = self.state.domains.ui.state.size_provider.scale;
        let control =
            keyboard_action_with_id(look, message, scale, target.clone());
        container(control).id(target).into()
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
            framed(kit, chosen == Some(true), corner, cover),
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

    /// A title with its poster, which turns over for more actions. The shared
    /// component draws it, and the name below it stays readable whatever the
    /// shader's atlas has room for.
    fn poster(
        self,
        member: &CollectionItemRow,
        iid: Option<Uuid>,
        priority: Priority,
        chosen: Option<bool>,
    ) -> Element<'a, UiMessage> {
        let kit = &self.kit();
        let id = self.id();
        let state = self.state;
        let ui = &state.domains.ui.state;
        let layout = &ui.scaled_layout;
        let display = &state.domains.settings.display;
        let uuid = *member.media_id.as_uuid();
        let identity = format!("collection:{id}:{}", member.item_key);
        let instance = PosterInstanceKey::standalone(uuid)
            .with_item_identity(Some(identity.clone()));
        let plays = member.action.is_some()
            && matches!(
                member.media_id,
                MediaID::Movie(_) | MediaID::Series(_)
            );
        let opens = |play| -> UiMessage {
            CollectionsMessage::MemberAction {
                collection_id: id,
                item_key: member.item_key.clone(),
                play,
            }
            .into()
        };
        // Only what can be played has a menu on its back. Both sides keep the
        // same identity, also when a title is here twice.
        let menu = plays.then(|| DesktopMenu::new(state, instance.clone()));
        let mut poster = image_for(uuid)
            .placeholder(member_icon(member.media_id))
            .iid(iid)
            .context_menu(menu.is_some())
            .desktop_menu(menu.as_ref().and_then(|menu| menu.selected))
            .skip_request(iid.is_none())
            .request_size(ImageSize::Poster(display.library_poster_quality))
            .display_size(layout.poster_width, layout.poster_height)
            .radius(layout.corner_radius)
            .item_identity(identity)
            .tight_bounds()
            .priority(priority)
            .hover_scale_enabled(false)
            .with_animation_config(&state.runtime_config.animation_config())
            .reduce_motion(display.reduce_poster_motion)
            .is_hovered(ui.hovered_media_id.as_ref() == Some(&instance));
        let mut front = true;
        if let Some(menu) = ui.poster_menu_states.get(&instance) {
            let face = menu.face_from_angle();
            front = face == PosterFace::Front;
            poster = poster.face(face).rotation_y(menu.angle);
        } else if ui.poster_menu_open.as_ref() == Some(&instance) {
            front = false;
            poster = poster
                .face(PosterFace::Back)
                .rotation_y(std::f32::consts::PI);
        }
        if plays {
            poster = poster.on_play(opens(true));
        }
        let artwork = poster.artwork(!state.interface_mode.is_tenfoot());
        // While titles are chosen, the control for it takes this line's place.
        let words = chosen.is_none().then(|| {
            label(kit, remark(member))
                .size(Type::Small)
                .ink(Ink::Dim)
                .width(layout.poster_width)
        });
        let corner = layout.corner_radius;
        let body = Column::new()
            .push(framed(kit, chosen == Some(true), corner, artwork))
            .push(self.name(member))
            .push(words)
            .spacing(kit.px(space::SMALL))
            .width(layout.poster_width);
        let card: Element<'a, UiMessage> = if member.action.is_some() {
            // The keyboard stays on the card when it turns over. On its back
            // only the commands there take a press.
            let card = button(body)
                .padding(0)
                .on_press_maybe(front.then(|| opens(false)))
                .style(theme::Button::MediaCard.style());
            let key = &member.item_key;
            let target = collections::collection_occurrence_focus_id(id, key);
            let scale = ui.size_provider.scale;
            let message = opens(false);
            let card = media_card(card, message, scale, target, menu, corner);
            container(card)
                .id(collections::collection_action_focus_id(id, key, false))
                .into()
        } else {
            body.into()
        };
        let card = iced::widget::mouse_area(card)
            .on_enter(InteractionMessage::MediaHovered(instance.clone()).into())
            .on_exit(InteractionMessage::MediaUnhovered(instance).into());
        match chosen {
            Some(on) => column![card, self.select(member, on)]
                .spacing(kit.px(space::SMALL))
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
