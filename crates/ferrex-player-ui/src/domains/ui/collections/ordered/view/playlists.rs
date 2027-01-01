//! Music's playlist view is a directory of ordered collections. It never
//! materializes its own list of tracks or changes the playback order.
use super::*;
use crate::domains::ui::{artwork::landscape::Cover, playback_ui::orders};
use ferrex_player_kit::{Kit, empty, entry, loading};
use iced::widget::column;
use iced::{Size, widget::container};

impl PlaylistFilter {
    fn word(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Editable => "Editable",
            Self::Smart => "Smart",
            Self::Imported => "Imported",
            Self::Shared => "Shared with me",
        }
    }
}

fn description(
    list: &OrderedCollectionSummary,
    summary: Option<&CollectionSummary>,
) -> String {
    let mut parts = vec![if list.imported {
        "Imported · Read only"
    } else if list.smart {
        "Smart playlist"
    } else if list.editable {
        "Manual playlist"
    } else {
        "Read only"
    }];
    if !list.imported && list.owned == Some(false) {
        parts.push(
            summary
                .and_then(|s| s.owner.display_name.as_deref())
                .filter(|v| !v.trim().is_empty())
                .unwrap_or("Shared with me"),
        );
    } else if let Some(s) = summary.filter(|_| list.owned == Some(true)) {
        match s.visibility {
            CollectionVisibility::Public => parts.push("Public"),
            CollectionVisibility::Shared => parts.push("Shared"),
            _ => (),
        }
    }
    parts.join("  ·  ")
}

fn line<'a>(
    state: &'a State,
    kit: &Kit,
    item: &'a OrderedCollectionSummary,
    first: bool,
    busy: bool,
) -> Element<'a, UiMessage> {
    let id = item.collection_id;
    let tab = collections_tab(state);
    let summary = tab
        .and_then(|t| t.summary(id))
        .filter(|s| s.version.revision == item.revision);
    let order = tab
        .and_then(|t| t.workspaces.get(&id))
        .map(|w| &w.ordered)
        .filter(|e| e.authority.as_ref().is_some_and(|a| a.is_current(state)))
        .and_then(|e| e.base.as_ref())
        .filter(|p| p.revision == item.revision);
    let total = item
        .card
        .as_ref()
        .map(|c| c.total)
        .or_else(|| order.map(|p| p.total));
    let mut open = entry(kit, item.title.as_str())
        .height(68.)
        .detail(description(item, summary), Ink::Dim)
        .id(format!("ordered-destination-{id}"));
    if first {
        open = open.first();
    }
    if !busy {
        open = open.on_press(message(Action::Destination(id)));
    }
    let side = kit.px(48.);
    let art = summary
        .map(|s| Cover::collection(state, s, false))
        .and_then(|c| c.wide.or(c.poster));
    open = if let Some(image) = art {
        open.lead(image.image(Size::new(side, side)))
    } else if let Some(lead) = item.card.as_ref().and_then(|c| c.lead.as_ref())
        && let Some(image) =
            crate::domains::ui::catalog::collection_covers::directory_tile(
                state, lead, side,
            )
    {
        open.lead(image)
    } else {
        open.icon(if item.smart {
            Icon::Repeat
        } else {
            Icon::ListMusic
        })
    };
    // Video summary counts omit songs. Use only the observed revision.
    if let Some(count) = total {
        let unit = if count == 1 { "entry" } else { "entries" };
        open = if let Some(time) =
            item.card.as_ref().and_then(|c| c.duration_ms)
        {
            open.aside(track_length(time), format!("{count} {unit}"))
        } else {
            open.aside(count.to_string(), unit)
        };
    }
    let mut controls = row![open]
        .align_y(Alignment::Center)
        .spacing(kit.px(space::SMALL));
    if orders::offered(state) && total != Some(0) {
        let shared = !item.imported && item.library_playlist.is_some();
        controls = controls.push(
            action(
                kit,
                if shared {
                    "Choose how to play"
                } else {
                    "Play playlist"
                },
            )
            .quiet()
            .only_icon(Icon::Play)
            .id(format!("playlist-play-{id}"))
            .on_press_maybe((!busy).then(|| {
                message(if shared {
                    Action::Destination(id)
                } else {
                    Action::Play {
                        collection_id: id,
                        revision: item.revision,
                    }
                })
            })),
        );
    }
    controls.into()
}

pub(super) fn directory<'a>(
    state: &'a State,
    kit: &Kit,
    picker: &'a Picker,
) -> Element<'a, UiMessage> {
    let gap = kit.px(space::SMALL);
    let query = picker.query.trim().to_lowercase();
    let total = picker.window.total;
    let last = total.saturating_sub(1) / PLAYLIST_PAGE;
    let page = picker.directory_page.min(last);
    let busy = picker.loading;
    let mut header = statement(kit, "Playlists").trail(
        action(kit, "All collections")
            .only_icon(Icon::Layers)
            .bare()
            .id("playlist-all-collections")
            .on_press_maybe((!busy).then(|| message(Action::All))),
    );
    if !busy && total > 0 {
        header = header.note(
            format!(
                "{} {}",
                total,
                if total == 1 { "playlist" } else { "playlists" }
            ),
            Ink::Dim,
        );
    }
    let mut controls = column![header.wide()]
        .spacing(gap)
        .padding(kit.px(space::EDGE));
    if picker.show_create || picker.creating.is_some() {
        let retry = picker.creating.is_some();
        let mut creation = row![
            field::text(kit, &picker.name)
                .id("playlist-name")
                .placeholder("Name your playlist")
                .locked(retry || busy)
                .on_input(|v| message(Action::Name(v)))
                .width(Length::Fill),
            action(
                kit,
                if retry {
                    "Retry creation"
                } else {
                    "Create playlist"
                }
            )
            .id("ordered-new")
            .lead()
            .on_press_maybe(
                (!busy && !picker.name.trim().is_empty())
                    .then(|| message(Action::New))
            )
        ]
        .spacing(gap);
        if !retry {
            creation = creation.push(
                action(kit, "Cancel")
                    .bare()
                    .on_press(message(Action::NewForm(false))),
            );
        }
        controls = controls.push(creation);
    } else {
        controls = controls.push(
            row![
                field::text(kit, &picker.query)
                    .icon(Icon::Search)
                    .placeholder("Search playlists")
                    .id("playlists-search")
                    .on_input(|v| message(Action::Query(v)))
                    .width(Length::Fill),
                action(kit, "New playlist")
                    .icon(Icon::Plus)
                    .lead()
                    .id("playlist-create")
                    .on_press_maybe(
                        (!busy).then(|| message(Action::NewForm(true)))
                    )
            ]
            .align_y(Alignment::Center)
            .spacing(gap),
        );
    }
    let mut categories = Row::new().spacing(gap);
    use PlaylistFilter::*;
    for category in [All, Editable, Smart, Imported, Shared] {
        categories = categories.push(
            action(kit, category.word())
                .bare()
                .on(picker.category == category)
                .on_press_maybe(
                    (!busy).then(|| message(Action::Category(category))),
                ),
        );
    }
    if let Some(recent) = orders::recent_action(state) {
        categories = categories.push(
            action(kit, "Recent queues")
                .only_icon(Icon::History)
                .bare()
                .id("playlist-recent")
                .on_press_maybe((!busy).then_some(recent)),
        );
    }
    if let Some(join) = orders::code_action(state) {
        categories = categories.push(
            action(kit, "Join with code")
                .only_icon(Icon::KeyRound)
                .bare()
                .id("playlist-join")
                .on_press_maybe((!busy).then_some(join)),
        );
    }
    if last > 0 {
        categories = categories
            .push(
                action(kit, "Previous")
                    .quiet()
                    .only_icon(Icon::ArrowLeft)
                    .on_press_maybe((page > 0).then(|| {
                        message(Action::DirectoryPage(page.saturating_sub(1)))
                    })),
            )
            .push(label(kit, format!("{} / {}", page + 1, last + 1)))
            .push(
                action(kit, "Next")
                    .quiet()
                    .only_icon(Icon::ArrowRight)
                    .on_press_maybe(
                        (page < last)
                            .then(|| message(Action::DirectoryPage(page + 1))),
                    ),
            );
    }
    controls = controls.push(categories.align_y(Alignment::Center).wrap());
    let mut content = Column::new();
    if busy {
        content = content.push(loading(
            kit,
            if picker.creating.is_some() {
                "Creating playlist"
            } else {
                "Loading playlists"
            },
            "",
        ));
    } else if let Some(why) = &picker.error {
        content = content.push(label(kit, why.as_str()).lines(3));
        if picker.creating.is_none() {
            content = content.push(
                action(kit, "Try again").on_press(message(Action::Playlists)),
            );
        }
    } else if total == 0 {
        let (headline, note) = if picker.category == All && query.is_empty() {
            (
                "No playlists yet",
                "Create a playlist here, or add tracks and episodes from a library.",
            )
        } else {
            (
                "No matching playlists",
                "Try a different name or choose another filter.",
            )
        };
        content = content.push(
            container(empty(kit, Icon::ListMusic, headline, note))
                .width(Length::Fill),
        );
    } else {
        for (index, item) in picker.shown().enumerate() {
            content = content.push(line(state, kit, item, index == 0, busy));
        }
    }
    controls
        .push(scroll(kit, content).height(Length::Fill))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_is_an_access_relationship_and_imported_is_a_source() {
        let mut list = OrderedCollectionSummary {
            collection_id: CollectionId(Uuid::new_v4()),
            title: "Night".into(),
            revision: 2,
            library_playlist: None,
            owned: Some(true),
            card: None,
            editable: false,
            playlist: true,
            smart: true,
            imported: false,
            scope: Default::default(),
        };
        assert!(PlaylistFilter::Smart.includes(&list));
        assert!(!PlaylistFilter::Shared.includes(&list));
        list.owned = Some(false);
        assert!(PlaylistFilter::Shared.includes(&list));
        assert!(!PlaylistFilter::Editable.includes(&list));
        list.imported = true;
        list.smart = false;
        assert!(PlaylistFilter::Imported.includes(&list));
        assert!(!PlaylistFilter::Shared.includes(&list));
        let mut picker = Picker {
            lists: vec![list.clone(); PLAYLIST_PAGE + 1],
            directory_page: usize::MAX,
            ..Default::default()
        };
        picker.refresh_window();
        assert_eq!((picker.directory_page, picker.shown().count()), (1, 1));
        let revision = picker.window.visit;
        picker.category = PlaylistFilter::Editable;
        picker.refresh_window();
        assert_ne!(revision, picker.window.visit);
        assert_eq!((picker.directory_page, picker.shown().count()), (0, 0));
        list.playlist = false;
        assert!(!PlaylistFilter::All.includes(&list));
    }
}
