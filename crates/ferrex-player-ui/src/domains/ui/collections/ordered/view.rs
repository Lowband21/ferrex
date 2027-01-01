use super::*;
use ferrex_player_kit::{
    Icon, Ink, action, field, label, scroll, space, statement,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, column, row},
};

pub(crate) fn picker_view(state: &State) -> Option<Element<'_, UiMessage>> {
    let picker = collections_tab(state)?.async_state.picker.as_ref()?;
    if !picker
        .authority
        .as_ref()
        .is_some_and(|v| v.is_current(state))
    {
        return None;
    }
    let kit = &state.domains.ui.state.size_provider.kit();
    let gap = kit.px(space::SMALL);
    let browse = picker.targets.is_empty();
    let heading = if browse {
        "Playlists"
    } else if picker.append {
        "Add to collection"
    } else {
        "Save to collection"
    };
    let mut controls = column![
        statement(kit, heading)
            .trail(
                action(kit, "All collections")
                    .bare()
                    .on_press(message(Action::All))
            )
            .wide(),
        field::search(kit, &picker.query, "Find a collection")
            .on_input(|v| message(Action::Query(v))),
    ]
    .spacing(gap);
    if !picker.tracks.is_empty() {
        controls = controls.push(
            row![
                action(kit, if picker.season { "Season" } else { "Album" })
                    .on(!picker.use_tracks)
                    .on_press(message(Action::Tracks(false))),
                action(kit, picker.expansion_label())
                    .on(picker.use_tracks)
                    .on_press(message(Action::Tracks(true)))
            ]
            .spacing(gap),
        );
    }
    controls = controls.push(
        row![
            field::text(kit, &picker.name)
                .placeholder("New collection name")
                .locked(picker.creating.is_some())
                .on_input(|v| message(Action::Name(v)))
                .width(Length::Fill),
            action(
                kit,
                if picker.creating.is_some() {
                    "Retry creation"
                } else {
                    "New collection"
                }
            )
            .id("ordered-new")
            .on_press_maybe(
                (!picker.loading && !picker.name.trim().is_empty())
                    .then(|| message(Action::New))
            )
        ]
        .spacing(gap),
    );
    let query = picker.query.trim().to_lowercase();
    let mut choices = Column::new().spacing(gap);
    let mut count = 0;
    for one in picker.lists.iter().filter(|v| {
        picker.eligible(v) && v.title.to_lowercase().contains(&query)
    }) {
        let note = if one.imported {
            "Imported · read-only"
        } else if one.smart {
            "Smart"
        } else if one.playlist {
            "Playlist"
        } else {
            "Collection"
        };
        choices = choices.push(
            row![
                label(kit, one.title.as_str()).strong().fill(),
                label(kit, note).ink(Ink::Dim),
                action(kit, if browse { "Open" } else { "Review" })
                    .id(format!("ordered-destination-{}", one.collection_id))
                    .on_press_maybe((!picker.loading).then(|| message(
                        Action::Destination(one.collection_id)
                    )))
            ]
            .align_y(Alignment::Center)
            .spacing(gap),
        );
        count += 1;
    }
    if let Some(why) = &picker.error {
        controls = controls.push(label(kit, why.as_str()));
    } else if picker.loading {
        controls = controls.push(label(kit, "Loading…"));
    } else if count == 0 {
        controls = controls.push(label(
            kit,
            if browse {
                "No matching playlists"
            } else {
                "No matching editable collections"
            },
        ));
    }
    Some(
        controls
            .push(scroll(kit, choices).height(Length::Fill))
            .padding(kit.px(space::EDGE))
            .into(),
    )
}

pub(crate) fn detail_view(
    state: &State,
    id: CollectionId,
) -> Option<Element<'_, UiMessage>> {
    let e = &collections_tab(state)?.workspaces.get(&id)?.ordered;
    if !e.active {
        return None;
    }
    let kit = &state.domains.ui.state.size_provider.kit();
    let gap = kit.px(space::SMALL);
    let change = move |c| message(Action::Change(id, c));
    let control = |words: &'static str, c: Change| {
        action(kit, words)
            .bare()
            .on_press_maybe((!e.busy).then(|| change(c)))
    };
    let mut controls = Row::new().spacing(gap);
    let mut content = Column::new().padding(kit.px(space::EDGE)).spacing(gap);
    if !e.authority.as_ref().is_some_and(|v| v.is_current(state)) {
        return Some(
            column![
                label(kit, "Reopen this collection to refresh access."),
                action(kit, "Refresh").on_press(message(Action::Open(id)))
            ]
            .into(),
        );
    }
    if let Some(options) = e.options.as_ref() {
        return Some(listening::view(state, id, e, options));
    }
    if let Some(why) = &e.note {
        content = content.push(label(kit, why.as_str()).lines(2));
    }
    if e.busy {
        content = content.push(label(
            kit,
            if e.retry.is_some() {
                "Saving…"
            } else {
                "Loading saved order…"
            },
        ));
    }
    let Some(base) = &e.base else {
        if !e.busy {
            content = content.push(row![
                control("Reload", Change::Reload),
                control("Close", Change::Close)
            ])
        }
        return Some(content.into());
    };
    if e.retry.is_some() {
        controls = controls.push(control("Retry original Save", Change::Retry));
    } else if e.editing {
        controls = controls
            .push(
                action(kit, "Save changes")
                    .id("ordered-save")
                    .lead()
                    .on_press_maybe(
                        (!e.busy && !e.edits.is_empty())
                            .then(|| change(Change::Save)),
                    ),
            )
            .push(control("Undo", Change::Undo))
            .push(control("Cancel", Change::Cancel));
    } else {
        if !e.rows.is_empty() {
            controls =
                controls.push(action(kit, "Play").lead().on_press_maybe(
                    (!e.busy).then(|| {
                        message(Action::Play {
                            collection_id: id,
                            revision: base.revision,
                        })
                    }),
                ));
        }
        if base.editable {
            controls = controls.push(control("Edit", Change::Edit));
            if let Some(id) = e.existing {
                controls =
                    controls.push(control("Add again", Change::Again(id)));
            }
        } else if !e.rows.is_empty() && e.rows.iter().all(|r| r.available) {
            controls =
                controls.push(control("Make editable copy", Change::Copy));
        }
        if listening::eligible(base) {
            controls = controls.push(
                action(
                    kit,
                    if base.record_listens {
                        "Listening options"
                    } else {
                        "Independent"
                    },
                )
                .bare()
                .on_press_maybe((!e.busy).then(|| {
                    message(Action::Listening(id, listening::Step::Open))
                })),
            );
        }
        if let Some(target) = legacy_sharing(state, id) {
            controls = controls.push(crate::domains::ui::sharing::entry(
                state,
                target,
                &base.title,
                base.access.map(|a| a.visibility),
                !e.busy,
            ));
        } else if base.editable
            && let Some(summary) =
                collections_tab(state).and_then(|t| t.summary(id))
        {
            controls =
                controls.push(crate::domains::ui::sharing::collection_entry(
                    state,
                    id.0,
                    &base.title,
                    summary.visibility,
                    !e.busy,
                ));
        }
        if collections_tab(state).is_some_and(|tab| tab.summary(id).is_some()) {
            controls = controls.push(
                action(kit, "Home row")
                    .id("ordered-place-home")
                    .bare()
                    .on_press_maybe((!e.busy).then(|| {
                        crate::domains::ui::home_rows::placement::collection(
                            id,
                            &base.title,
                        )
                    })),
            );
        }
        if e.undo_added.is_some() {
            controls =
                controls.push(control("Undo addition", Change::UndoAdded));
        }
        controls = controls.push(control("Reload", Change::Reload));
        if collections_tab(state).is_some_and(|t| t.summary(id).is_some()) {
            controls =
                controls.push(control("Collection details", Change::Close))
        }
    }
    let query = e.query.trim().to_lowercase();
    let rows = e
        .rows
        .iter()
        .enumerate()
        .filter(|(_, v)| matches_filter(v, &query))
        .collect::<Vec<_>>();
    let music = e.rows.iter().any(|entry| entry.music.is_some());
    let last = rows.len().saturating_sub(1) / WINDOW;
    let page = e.page.min(last);
    content = content
        .push(
            statement(kit, base.title.as_str())
                .note(
                    format!(
                        "{}  ·  {} {}{}",
                        if music || base.access.is_some() {
                            "Playlist"
                        } else {
                            "Saved order"
                        },
                        e.rows.len(),
                        if e.rows.len() == 1 {
                            "entry"
                        } else {
                            "entries"
                        },
                        if base.record_listens {
                            ""
                        } else {
                            "  ·  Independent"
                        }
                    ),
                    Ink::Dim,
                )
                .wide(),
        )
        .push(controls.wrap())
        .push(
            field::search(kit, &e.query, "Filter entries")
                .on_input(move |v| change(Change::Filter(v))),
        );
    if last > 0 {
        content = content.push(
            row![
                control("Previous", Change::Page(page.saturating_sub(1))),
                label(kit, format!("{} / {}", page + 1, last + 1)),
                control("Next", Change::Page((page + 1).min(last)))
            ]
            .spacing(gap)
            .align_y(Alignment::Center),
        );
    }
    let mut list = Column::new().spacing(gap);
    if rows.is_empty() {
        list = list.push(label(
            kit,
            if query.is_empty() {
                "No entries yet"
            } else {
                "No matching entries"
            },
        ));
    }
    for (index, entry) in rows.into_iter().skip(page * WINDOW).take(WINDOW) {
        let mut line =
            row![label(kit, format!("{}", index + 1)).ink(Ink::Dim), {
                let mut words =
                    Column::new().push(label(kit, entry.title.as_str()).fill());
                if let Some(detail) = music_detail(entry) {
                    words = words.push(
                        label(kit, detail)
                            .ink(Ink::Dim)
                            .size(ferrex_player_kit::Type::Small)
                            .fill(),
                    );
                }
                words.width(Length::Fill)
            }]
            .align_y(Alignment::Center)
            .spacing(gap);
        if !entry.available {
            line = line.push(label(kit, "Unavailable").ink(Ink::Dim));
        }
        if e.editing
            && e.retry.is_none()
            && !matches!(
                e.edits.first(),
                Some(OrderedCollectionEdit::Copy { .. })
            )
        {
            let key = entry.id;
            let button = |words: &'static str, c, enabled| {
                action(kit, words)
                    .bare()
                    .id(format!("ordered-{words}-{key}"))
                    .on_press_maybe((enabled && !e.busy).then(|| change(c)))
            };
            line = line
                .push(
                    button(
                        "Move up",
                        Change::Move(key, true),
                        query.is_empty() && index > 0,
                    )
                    .only_icon(Icon::ArrowUp),
                )
                .push(
                    button(
                        "Move down",
                        Change::Move(key, false),
                        query.is_empty() && index + 1 < e.rows.len(),
                    )
                    .only_icon(Icon::ArrowDown),
                )
                .push(button("Add again", Change::Again(key), entry.available))
                .push(
                    button("Remove", Change::Remove(key), true)
                        .only_icon(Icon::X),
                );
        }
        if music {
            let side = kit.px(44.);
            let tile = crate::domains::ui::catalog::collection_covers::tile(
                state, entry, side,
            )
            .unwrap_or_else(|| {
                iced::widget::Space::new().width(side).height(side).into()
            });
            list = list
                .push(row![tile, line].align_y(Alignment::Center).spacing(gap));
        } else {
            list = list.push(line);
        }
    }
    Some(content.push(scroll(kit, list).height(Length::Fill)).into())
}
