//! Saving still needs the editor's review. This view only offers current,
//! compatible collections, including a previously used one if still eligible.
use super::*;
use crate::domains::ui::artwork::landscape::Cover;
use ferrex_player_kit::{Kit, entry};
use iced::Size;
use iced::widget::column;

const PAGE: usize = 32;

fn line<'a>(
    state: &'a State,
    kit: &Kit,
    picker: &'a Picker,
    item: &'a OrderedCollectionSummary,
    first: bool,
    recent: bool,
) -> Element<'a, UiMessage> {
    let id = item.collection_id;
    let tab = collections_tab(state);
    let summary = tab
        .and_then(|t| t.summary(id))
        .filter(|s| s.version.revision == item.revision);
    let mut note = vec![if item.playlist {
        "Playlist"
    } else {
        "Collection"
    }];
    if recent {
        note.push("Last used");
    }
    // Use the page already held by this same authorized account. An unseen
    // list requires a fresh read in the editor, never an inferred absence.
    if let [target] = picker.selected()
        && let Some(order) = tab
            .and_then(|t| t.workspaces.get(&id))
            .map(|w| &w.ordered)
            .filter(|e| {
                e.authority.as_ref().is_some_and(|a| a.is_current(state))
            })
            .and_then(|e| e.base.as_ref())
            .filter(|p| p.revision == item.revision)
        && order
            .entries
            .iter()
            .any(|e| e.available && e.target == Some(*target))
    {
        note.push(if picker.append || picker.use_tracks {
            "Add another copy"
        } else {
            "Already saved"
        });
    }
    let mut open = entry(kit, item.title.as_str())
        .height(64.)
        .detail(note.join("  ·  "), Ink::Dim)
        .id(format!("ordered-destination-{id}"));
    if first {
        open = open.first();
    }
    let side = kit.px(44.);
    open = if let Some(art) = summary
        .map(|s| Cover::collection(state, s, false))
        .and_then(|c| c.wide.or(c.poster))
    {
        open.lead(art.image(Size::new(side, side)))
    } else {
        open.icon(if item.playlist {
            Icon::ListMusic
        } else {
            Icon::Bookmark
        })
    };
    open.aside("Review", "")
        .on_press(message(Action::Destination(id)))
        .into()
}

pub(super) fn view<'a>(
    state: &'a State,
    kit: &Kit,
    picker: &'a Picker,
) -> Element<'a, UiMessage> {
    let gap = kit.px(space::SMALL);
    let last = collections_tab(state).and_then(|t| t.async_state.last_addition);
    let retry = picker.creating.is_some();
    let busy = picker.loading;
    let adding = picker.append || picker.use_tracks;
    let heading = if adding {
        "Add to collection"
    } else {
        "Save to collection"
    };
    let size = picker.selected().len();
    let subtitle = if size > 1 {
        format!("{size} entries in order")
    } else if adding {
        "Add one entry".into()
    } else {
        "Save once".into()
    };
    let subtitle = match &picker.subject {
        Some(title) => format!("{title}  ·  {subtitle}"),
        None => subtitle,
    };
    let mut header = statement(kit, heading).note(subtitle, Ink::Dim);
    if !retry {
        header = header.trail(
            action(kit, "All collections")
                .bare()
                .on_press(message(Action::All)),
        );
    }
    let mut controls = column![header.wide()]
        .spacing(gap)
        .padding(kit.px(space::EDGE));
    if !picker.tracks.is_empty() {
        controls = controls.push(
            row![
                action(kit, picker.whole_label())
                    .on(!picker.use_tracks)
                    .on_press_maybe(
                        (!retry).then(|| message(Action::Tracks(false)))
                    ),
                action(kit, format!("Add {}", picker.expansion_label()))
                    .on(picker.use_tracks)
                    .on_press_maybe(
                        (!retry).then(|| message(Action::Tracks(true)))
                    ),
            ]
            .spacing(gap)
            .wrap(),
        );
    }
    let playlist = picker.new_as_playlist();
    let label_hint = if playlist {
        "New playlist name"
    } else {
        "New collection name"
    };
    let creation = action(
        kit,
        if retry {
            "Retry creation"
        } else if playlist {
            "New playlist"
        } else {
            "New collection"
        },
    )
    .id("ordered-new")
    .icon(Icon::Plus)
    .on_press_maybe(
        (!busy && !picker.name.trim().is_empty()).then(|| message(Action::New)),
    );
    controls = controls.push(
        row![
            field::text(kit, &picker.name)
                .placeholder(label_hint)
                .locked(retry)
                .on_input(|v| message(Action::Name(v)))
                .width(Length::Fill),
            creation
        ]
        .align_y(Alignment::Center)
        .spacing(gap),
    );
    if !retry {
        controls = controls.push(
            row![
                label(kit, "New collection layout").ink(Ink::Dim),
                action(kit, "Shelf")
                    .on(!playlist)
                    .on_press(message(Action::NewAsPlaylist(false))),
                action(kit, "Playlist")
                    .on(playlist)
                    .on_press(message(Action::NewAsPlaylist(true)))
            ]
            .spacing(gap)
            .align_y(Alignment::Center)
            .wrap(),
        );
    }
    if let Some(why) = &picker.error {
        controls = controls.push(label(kit, why.as_str()).lines(3));
        if !retry && !busy {
            controls = controls.push(
                action(kit, "Retry destinations")
                    .on_press(message(Action::RefreshDestinations)),
            );
        }
    } else if busy {
        controls = controls.push(label(
            kit,
            if retry {
                "Creating…"
            } else {
                "Loading destinations…"
            },
        ));
    }
    if retry || busy || picker.error.is_some() {
        return controls.into();
    }
    let eligible = picker.destinations(last);
    let end = eligible.len().saturating_sub(1) / PAGE;
    let page = picker.directory_page.min(end);
    let mut search = row![
        field::text(kit, &picker.query)
            .icon(Icon::Search)
            .placeholder("Find an existing collection")
            .id("ordered-find-existing")
            .on_input(|v| message(Action::Query(v)))
            .width(Length::Fill)
    ]
    .spacing(gap)
    .align_y(Alignment::Center);
    if end > 0 {
        search = search
            .push(
                action(kit, "Previous")
                    .quiet()
                    .only_icon(Icon::ArrowLeft)
                    .on_press_maybe((page > 0).then(|| {
                        message(Action::DirectoryPage(page.saturating_sub(1)))
                    })),
            )
            .push(label(kit, format!("{} / {}", page + 1, end + 1)))
            .push(
                action(kit, "Next")
                    .quiet()
                    .only_icon(Icon::ArrowRight)
                    .on_press_maybe(
                        (page < end)
                            .then(|| message(Action::DirectoryPage(page + 1))),
                    ),
            );
    }
    controls = controls.push(search);
    if eligible.is_empty() {
        controls = controls
            .push(label(kit, "No matching editable collections").ink(Ink::Dim));
    } else {
        let choices = eligible
            .into_iter()
            .skip(page * PAGE)
            .take(PAGE)
            .enumerate()
            .fold(Column::new(), |column, (i, one)| {
                column.push(line(
                    state,
                    kit,
                    picker,
                    one,
                    i == 0,
                    last == Some(one.collection_id),
                ))
            });
        controls = controls.push(scroll(kit, choices).height(Length::Fill));
    }
    controls.into()
}
