use super::*;
mod destinations;
mod member;
mod playlists;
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
    Some(if picker.targets.is_empty() {
        playlists::directory(state, kit, picker)
    } else {
        destinations::view(state, kit, picker)
    })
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
    let mut extras = Row::new().spacing(gap);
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
    if let Some(form) = e.settings.as_ref() {
        return Some(settings::view(state, id, e, form));
    }
    // Keep a routine save in the header. Warnings still get their own line.
    let saved = e.note.as_deref() == Some("Saved");
    if let Some(why) = &e.note
        && !saved
    {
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
    } else if let Some(m) = &e.moving {
        let row = e.rows.get(m.index).filter(|r| r.id == m.entry)?;
        let ticket = m.ticket;
        controls = controls
            .push(
                label(kit, format!("Move {}  ·  {}", m.index + 1, row.title))
                    .fill(),
            )
            .push(
                action(kit, "Move to end")
                    .quiet()
                    .id("ordered-move-end")
                    .on_press_maybe(
                        (!e.busy && m.index + 1 < e.rows.len()).then(|| {
                            change(Change::PlaceBefore {
                                ticket,
                                before: None,
                            })
                        }),
                    ),
            )
            .push(control("Cancel move", Change::CancelMove(ticket)));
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
            .push(control("Undo", Change::Undo).only_icon(Icon::Undo2))
            .push(control("Cancel", Change::Cancel));
    } else {
        if !e.rows.is_empty() {
            controls = controls.push(
                action(
                    kit,
                    if base.access.is_some()
                        || base.shared_source
                        || e.tools == Some(Tools::Together)
                    {
                        "Play on my own"
                    } else {
                        "Play"
                    },
                )
                .icon(Icon::Play)
                .id("ordered-play")
                .lead()
                .on_press_maybe(
                    (!e.busy
                        && crate::domains::ui::playback_ui::orders::offered(
                            state,
                        ))
                    .then(|| {
                        message(Action::Play {
                            collection_id: id,
                            revision: base.revision,
                        })
                    }),
                ),
            );
        }
        if let Some(access) = base.access {
            let private = access.visibility
                == ferrex_core::api::types::sharing::SharingVisibility::Private;
            let group = if private {
                "Play on my devices"
            } else {
                "Join or start group"
            };
            controls = controls.push(
                action(kit, group).icon(if private {Icon::MonitorSpeaker} else {Icon::Users})
                    .quiet()
                    .id("ordered-together")
                    .on_press_maybe(
                    (!e.busy
                        && crate::domains::ui::playback_ui::orders::offered(
                            state,
                        )
                        && crate::domains::ui::catalog::playback::source_ready(
                            state, true,
                        ))
                    .then(|| message(Action::Together(e.visit, base.revision))),
                ),
            );
        }
        if base.shared_source
            && base.access.is_none()
            && (!e.rows.is_empty() || group_live(state, base))
            && crate::remote::party::collection_groups(state)
            && crate::domains::ui::playback_ui::orders::code_action(state)
                .is_some()
        {
            let live = group_live(state, base);
            let name = if live { "Join" } else { "Play together" };
            controls = controls.push(
                action(kit, name)
                    .icon(Icon::Users)
                    .quiet()
                    .id("ordered-listed-group")
                    .on_press_maybe((!e.busy).then(|| {
                        message(Action::Listed {
                            token: e.visit,
                            revision: base.revision,
                            choice: if live {
                                ListedChoice::Join
                            } else {
                                ListedChoice::First
                            },
                        })
                    })),
            );
        }
        if !base.shared_source
            && base.access.is_none()
            && !e.rows.is_empty()
            && crate::domains::ui::playback_ui::orders::offered(state)
        {
            controls = controls.push(
                action(kit, "Play together")
                    .only_icon(Icon::Users)
                    .quiet()
                    .id("ordered-open-group")
                    .on(e.tools == Some(Tools::Together))
                    .on_press_maybe((!e.busy).then(|| {
                        change(Change::Tools(e.visit, Tools::Together))
                    })),
            );
        }
        if let Some((word, resume)) =
            crate::domains::ui::playback_ui::orders::resume_source(state, id.0)
        {
            controls = controls.push(
                if word == "Playing queue" {
                    action(kit, word).only_icon(Icon::ListMusic)
                } else {
                    action(kit, "Resume").icon(Icon::History).explained(word)
                }
                .quiet()
                .id("ordered-resume")
                .disabled(e.busy)
                .on_press(resume),
            );
        }

        if base.editable {
            controls = controls.push(
                control("Edit order", Change::Edit)
                    .only_icon(Icon::Pencil)
                    .id("ordered-edit"),
            );
            if let Some(id) = e.existing {
                controls =
                    controls.push(control("Add again", Change::Again(id)));
            }
        }
        controls = controls.push(
            action(kit, "More options")
                .only_icon(Icon::Ellipsis)
                .quiet()
                .id("ordered-tools")
                .on(e.tools == Some(Tools::More))
                .on_press_maybe(
                    (!e.busy)
                        .then(|| change(Change::Tools(e.visit, Tools::More))),
                ),
        );
        if e.tools == Some(Tools::More) {
            if crate::domains::ui::playback_ui::orders::offered(state) {
                extras=extras.push(action(kit,"Program channel").bare()
                    .id("ordered-program-channel")
                    .on_press_maybe((!e.busy).then(||crate::domains::ui::playback_ui::orders::program_collection(
                        id, base.revision,&base.title
                    ))));
            }
            if base.shared_source
                && base.access.is_none()
                && !e.rows.is_empty()
                && crate::domains::ui::playback_ui::orders::code_action(state)
                    .is_some()
            {
                if group_live(state, base) {
                    extras = extras.push(
                        action(kit, "Start another group")
                            .quiet()
                            .id("ordered-another-group")
                            .on_press_maybe((!e.busy).then(|| {
                                message(Action::Listed {
                                    token: e.visit,
                                    revision: base.revision,
                                    choice: ListedChoice::Another,
                                })
                            })),
                    );
                }
                extras = extras.push(
                    action(kit, "My devices")
                        .icon(Icon::MonitorSpeaker)
                        .explained("Play on my devices")
                        .quiet()
                        .id("ordered-devices")
                        .on_press_maybe((!e.busy).then(|| {
                            message(Action::Group {
                                token: e.visit,
                                revision: base.revision,
                                devices: true,
                            })
                        })),
                );
            }
            if let Some(days) =
                crate::domains::ui::catalog::downloads::collection::days(
                    state, base,
                )
            {
                let words = if days == 1 {
                    "Pin for 1 day".to_owned()
                } else {
                    format!("Pin for {days} days")
                };
                extras = extras.push(
                    action(kit, words)
                        .quiet()
                        .id("ordered-download")
                        .on_press_maybe((!e.busy).then(|| {
                            message(Action::Download(e.visit, base.revision))
                        })),
                );
            }
            if !base.editable
                && !e.rows.is_empty()
                && e.rows.iter().all(|r| r.available)
            {
                extras =
                    extras.push(control("Make editable copy", Change::Copy));
            }
            if listening::eligible(base) {
                extras = extras.push(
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
            if settings::allowed(base) {
                extras = extras.push(
                    action(
                        kit,
                        if base.library_playlist.is_some_and(|p| p.smart) {
                            "Edit rules"
                        } else {
                            "Playlist settings"
                        },
                    )
                    .id("ordered-settings")
                    .bare()
                    .on_press_maybe((!e.busy).then(|| {
                        message(Action::Settings(
                            id,
                            e.visit,
                            Box::new(settings::Step::Open),
                        ))
                    })),
                );
            }
            if let Some(target) = legacy_sharing(state, id) {
                extras = extras.push(crate::domains::ui::sharing::entry(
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
                extras =
                    extras.push(crate::domains::ui::sharing::collection_entry(
                        state,
                        id.0,
                        &base.title,
                        summary.visibility,
                        !e.busy,
                    ));
            }
            if collections_tab(state)
                .is_some_and(|tab| tab.summary(id).is_some())
            {
                extras = extras.push(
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
                extras =
                    extras.push(control("Undo addition", Change::UndoAdded));
            }
            extras = extras.push(control("Reload", Change::Reload));
            if collections_tab(state).is_some_and(|t| t.summary(id).is_some()) {
                extras =
                    extras.push(control("Collection details", Change::Close))
            }
        }
        if e.tools == Some(Tools::Together)
            && !base.shared_source
            && base.access.is_none()
            && !e.rows.is_empty()
            && let Some(join) =
                crate::domains::ui::playback_ui::orders::code_action(state)
        {
            let group = |devices| {
                message(Action::Group {
                    token: e.visit,
                    revision: base.revision,
                    devices,
                })
            };
            extras = extras
                .push(
                    action(kit, "Join with code")
                        .icon(Icon::KeyRound)
                        .id("ordered-join-code")
                        .on_press(join),
                )
                .push(
                    action(kit, "Invite")
                        .icon(Icon::Users)
                        .explained("Start a group with an invitation code")
                        .id("ordered-invite")
                        .quiet()
                        .on_press_maybe((!e.busy).then(|| group(false))),
                )
                .push(
                    action(kit, "My devices")
                        .icon(Icon::MonitorSpeaker)
                        .explained("Play on my devices")
                        .id("ordered-devices")
                        .quiet()
                        .on_press_maybe((!e.busy).then(|| group(true))),
                );
        }
    }
    let query = e.query.trim().to_lowercase();
    let rows = e
        .rows
        .iter()
        .enumerate()
        .filter(|(_, v)| matches_filter(v, &query))
        .collect::<Vec<_>>();
    let last = rows.len().saturating_sub(1) / WINDOW;
    let page = e.page.min(last);
    // The collection owns its cover. A song is only the fallback, and
    // comes from the same access-checked revision as the list below.
    let side = kit.px(if state.window_size.width >= kit.px(760.) {
        96.
    } else {
        68.
    });
    let art = collections_tab(state)
        .and_then(|tab| tab.summary(id))
        .filter(|s| s.version.revision == base.revision)
        .map(|s| {
            crate::domains::ui::artwork::landscape::Cover::collection(
                state, s, true,
            )
        })
        .and_then(|cover| cover.wide.or(cover.poster))
        .map(|pic| pic.image(iced::Size::new(side, side)))
        .or_else(|| {
            e.rows.iter().filter(|row| row.available).find_map(|row| {
                crate::domains::ui::catalog::collection_covers::tile(
                    state, row, side,
                )
            })
        })
        .unwrap_or_else(|| {
            iced::widget::container(
                ferrex_player_kit::icon(kit, Icon::ListMusic)
                    .size(32.)
                    .ink(Ink::Dim),
            )
            .center_x(side)
            .center_y(side)
            .into()
        });
    let heading = column![
        label(kit, base.title.as_str())
            .size(ferrex_player_kit::Type::Title)
            .strong()
            .fill()
            .lines(2),
        label(kit, member::caption(&e.rows, base))
            .ink(Ink::Soft)
            .fill()
            .lines(2),
    ]
    .width(Length::Fill)
    .spacing(gap);
    let filter = field::text(kit, &e.query)
        .icon(Icon::Search)
        .placeholder("Filter entries")
        .id("ordered-filter")
        .on_input(move |v| change(Change::Filter(v)));
    let mut title = row![art, heading]
        .spacing(kit.px(space::EDGE))
        .align_y(Alignment::Center);
    if saved {
        title = title.push(ferrex_player_kit::tip(
            kit,
            ferrex_player_kit::icon(kit, Icon::Check).ink(Ink::Soft),
            "Saved",
        ));
    }
    // The filter stays beside the title when it fits, even when a tool opens.
    let space = state.window_size.width;
    if space >= kit.px(610.) {
        let width = if space >= kit.px(900.) { 272. } else { 182. };
        content = content
            .push(title.push(filter.width(kit.px(width))))
            .push(controls.wrap());
    } else {
        content = content.push(title).push(controls.wrap()).push(filter);
    }
    if e.tools.is_some() && !e.editing {
        content = content.push(extras.wrap());
    }
    if e.picked.is_some()
        && (base.access.is_some() || group_live(state, base))
        && !e.editing
        && !crate::remote::party::active(state)
    {
        content = content.push(
            label(
                kit,
                "Join at the group’s position or start here on your own.",
            )
            .lines(2),
        );
    }
    if base.access.is_some_and(|a| a.smart) && !e.editing {
        content = content.push(
            label(
                kit,
                "Groups use the owner’s current rules and listening history.",
            )
            .lines(2),
        );
    }
    content =
        content.push(ferrex_player_kit::rule(ferrex_player_kit::tone::seam()));
    if last > 0 {
        content = content.push(
            row![
                control("Previous page", Change::Page(page.saturating_sub(1)))
                    .only_icon(Icon::ChevronLeft)
                    .disabled(page == 0),
                label(kit, format!("{} / {}", page + 1, last + 1)),
                control("Next page", Change::Page((page + 1).min(last)))
                    .only_icon(Icon::ChevronRight)
                    .disabled(page == last)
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
        let mut line = member::line(kit, state, base, index, entry, e);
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
            if let Some(m) = &e.moving {
                let ticket = m.ticket;
                line = if key == m.entry {
                    line.push(label(kit, "Moving").ink(Ink::Soft))
                } else {
                    line.push(button(
                        "Place before",
                        Change::PlaceBefore {
                            ticket,
                            before: Some(key),
                        },
                        index != m.index + 1,
                    ))
                };
            } else {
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
                    .push(
                        button(
                            "Move to…",
                            Change::MoveTo {
                                visit: e.visit,
                                entry: key,
                            },
                            e.rows.len() > 1,
                        )
                        .only_icon(Icon::ArrowUpDown),
                    )
                    .push(
                        button(
                            "Add again",
                            Change::Again(key),
                            entry.available,
                        )
                        .only_icon(Icon::Plus),
                    )
                    .push(
                        button("Remove", Change::Remove(key), true)
                            .only_icon(Icon::X),
                    );
            }
        }
        list = list.push(line);
    }
    Some(content.push(scroll(kit, list).height(Length::Fill)).into())
}
