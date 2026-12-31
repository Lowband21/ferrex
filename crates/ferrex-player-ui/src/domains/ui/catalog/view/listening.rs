//! Desktop Music subpages. The TV keeps its measured navigation targets.
use super::*;
use ListInput as Input;
use ferrex_player_kit::{
    Ink, Kit, Type, attention, empty, entry, field, keyed, label, loading,
    prose, rule, scroll, tone,
};
use iced::Alignment;
use iced::widget::column;

mod room;

pub(super) fn view<'a>(
    state: &'a State,
    s: &'a Surface,
    horizontal: iced::Padding,
) -> Element<'a, UiMessage> {
    let kit = &state.domains.ui.state.size_provider.kit();
    let panel = &s.lists;
    let list = panel.selected.as_ref();
    let title = if s.transfer.visible {
        "Listening data"
    } else if s.room_controls {
        "Music Assistant"
    } else if panel.form && list.is_none() {
        "New playlist"
    } else {
        list.map_or("Playlists", |l| l.name.as_str())
    };
    let header = row![
        action(kit, "Back")
            .bare()
            .only_icon(Icon::ArrowLeft)
            .disabled(s.occupied() || s.transfer.visible && s.busy)
            .on_press(s.click(Action::Back)),
        label(kit, title).size(Type::Statement).strong().fill(),
    ]
    .align_y(Alignment::Center)
    .spacing(kit.px(8.));
    let content = if s.transfer.visible {
        exchange::view(kit, s)
    } else if s.room_controls {
        room::view(state, kit, s)
    } else if s.busy && panel.page.is_none() {
        loading(kit, "Loading playlists…", "").into()
    } else {
        let content = if panel.form {
            editor(state, kit, s)
        } else if let Some(index) = panel.picked
            && let Some(track) =
                panel.page.as_ref().and_then(|p| p.entries.get(index))
        {
            choice(kit, s, &track.title)
        } else {
            directory(state, kit, s)
        };
        // A page change should never strand focus at the bottom of the next page.
        keyed(
            format!(
                "playlist-{}-{}-{}-{}",
                list.is_some(),
                panel.start(),
                panel.form,
                panel.picked.is_some()
            ),
            scroll(
                kit,
                container(content).padding(
                    iced::Padding::ZERO.right(kit.px(14.)).bottom(kit.px(24.)),
                ),
            ),
        )
    };
    let mut page = column![header].spacing(kit.px(14.));
    if let Some(note) = &s.notice {
        page = page.push(attention(kit, note.as_str(), ""));
    }
    container(page.push(content).height(Length::Fill))
        .padding(horizontal)
        .height(Length::Fill)
        .into()
}

fn choice<'a>(
    k: &Kit,
    s: &'a Surface,
    title: &'a CatalogTitle,
) -> Element<'a, UiMessage> {
    let send = |input| s.click(Action::Lists(input));
    let local = s
        .lists
        .selected
        .as_ref()
        .and_then(|l| l.access.as_ref())
        .is_some_and(|a| a.visibility == "private");
    let join = if local {
        "Join my devices"
    } else {
        "Join group"
    };
    let track = entry(k, title.title.as_str())
        .detail(
            title.byline.as_deref().unwrap_or("Selected track"),
            Ink::Soft,
        )
        .lead(s.art_view(title, Size::new(k.px(48.), k.px(48.))))
        .first();
    let hint = prose(
        k,
        "Join at the group’s current track or play this track on your own. \
         Joining leaves everyone else’s playback unchanged.",
        Type::Body,
        Ink::Soft,
    );
    let actions = row![
        action(k, "Play on my own")
            .icon(Icon::Play)
            .lead()
            .on_press(send(Input::Solo)),
        action(k, join)
            .icon(Icon::Users)
            .on_press(send(Input::Play(None))),
        action(k, "Cancel").bare().on_press(send(Input::Back))
    ]
    .spacing(k.px(8.))
    .wrap();
    container(column![track, hint, actions].spacing(k.px(18.)))
        .max_width(k.px(620.))
        .into()
}

fn editor<'a>(
    state: &State,
    k: &Kit,
    s: &'a Surface,
) -> Element<'a, UiMessage> {
    let send = |input| s.click(Action::Lists(input));
    let p = &s.lists;
    if p.confirming {
        return column![
            attention(
                k,
                "Delete this playlist?",
                "The tracks stay in your library."
            ),
            row![
                action(k, "Cancel").on_press(send(Input::Back)),
                action(k, "Delete playlist")
                    .danger()
                    .icon(Icon::Trash2)
                    .on_press(send(Input::Delete))
            ]
            .spacing(k.px(8.))
            .wrap()
        ]
        .spacing(k.px(16.))
        .into();
    }
    let rename = p.selected.is_some();
    let (title, submit) = if rename {
        ("Rename", Input::Rename)
    } else {
        ("Create playlist", Input::New)
    };
    let mut form = column![
        label(k, "Playlist name").strong(),
        field::text(k, p.name.as_str())
            .id("playlist-name")
            .placeholder("Playlist name")
            .on_input(move |value| s.click(Action::Lists(Input::Name(value))))
            .on_submit(send(submit.clone()))
            .locked(s.busy)
    ]
    .spacing(k.px(12.));
    let mut actions =
        row![action(k, title).lead().busy(s.busy).on_press(send(submit))]
            .spacing(k.px(8.));
    if rename {
        actions = actions.push(
            action(k, "Delete playlist…")
                .danger()
                .disabled(s.busy)
                .on_press(send(Input::Delete)),
        );
    } else {
        if let Some(d) = s.detail.as_ref().filter(|d| !d.choices.is_empty()) {
            form = form.push(prose(
                k,
                format!("Create a playlist with “{}”.", d.summary.title),
                Type::Body,
                Ink::Soft,
            ));
        }
        if let Some(input) = playlists::docked(state, s)
            .map(Input::SaveDocked)
            .or_else(|| s.sequence.lineup.current().map(|_| Input::SaveQueue))
        {
            actions = actions.push(
                action(k, "Save queue")
                    .icon(Icon::ListMusic)
                    .disabled(s.busy)
                    .on_press(send(input)),
            );
        }
    }
    form = form.push(
        actions
            .push(
                action(k, "Cancel")
                    .bare()
                    .disabled(s.busy)
                    .on_press(send(Input::Back)),
            )
            .wrap(),
    );
    if !rename {
        let view = match s.shelf {
            "library" | "albums" | "artists" | "folders" => "songs",
            other => other,
        };
        let query = s.search.trim();
        let suffix = if query.is_empty() {
            String::new()
        } else {
            format!(" matching “{query}”")
        };
        form = form
            .push(rule(tone::seam()))
            .push(label(k, "Smart playlist").strong())
            .push(prose(
                k,
                format!(
                    "Keep {view}{suffix} up to date as the library changes."
                ),
                Type::Body,
                Ink::Soft,
            ))
            .push(
                action(k, "Save smart playlist")
                    .icon(Icon::ListFilter)
                    .disabled(s.busy)
                    .on_press(send(Input::Smart)),
            );
    }
    container(form).max_width(k.px(640.)).into()
}

fn description(list: &CatalogPlaylist) -> String {
    let kind = if list.rule.is_some()
        || list.access.as_ref().is_some_and(|a| a.smart)
    {
        "Smart playlist"
    } else if list.imported {
        "Imported"
    } else {
        "Playlist"
    };
    let Some(access) = &list.access else {
        return kind.into();
    };
    let mode = match access.visibility.as_str() {
        "public" => "Public",
        "shared" => "Shared",
        _ => "Private",
    };
    let progress = if access.visibility == "private" {
        "My devices"
    } else if access.shared_progress {
        "Shared controls"
    } else {
        "First listener controls playback"
    };
    let history = if access.record_listens {
        "Library history"
    } else {
        "Independent · no library history"
    };
    format!("{kind} · {mode} · {progress} · {history}")
}

fn directory<'a>(
    state: &State,
    k: &Kit,
    s: &'a Surface,
) -> Element<'a, UiMessage> {
    let send = |input| s.click(Action::Lists(input));
    let p = &s.lists;
    let add = s.detail.as_ref().filter(|d| !d.choices.is_empty());
    let mut body = column![].spacing(k.px(12.));
    let mut actions = row![].spacing(k.px(6.)).align_y(Alignment::Center);
    let can_play = playback::supported(state)
        && (playback::can_start(state)
            || minimized(state)
                && p.selected
                    .as_ref()
                    .is_some_and(CatalogPlaylist::supports_group));
    if let Some(list) = &p.selected {
        use ferrex_player_api::sharing::SharingVisibility;
        body = body.push(prose(k, description(list), Type::Body, Ink::Soft));
        let group = list.supports_group();
        let tracks = p.page.as_ref().is_some_and(|v| !v.entries.is_empty());
        let play = match list.access.as_ref() {
            Some(a) if a.visibility == "private" => "Play on my devices",
            Some(_) => "Play together",
            None => "Play all",
        };
        actions = actions.push(
            action(k, play)
                .icon(if group { Icon::Users } else { Icon::Play })
                .lead()
                .disabled(s.busy || !can_play || !group && !tracks)
                .on_press(send(Input::Play(None))),
        );
        if let Some(access) = &list.access {
            let visibility = match access.visibility.as_str() {
                "public" => SharingVisibility::Public,
                "shared" => SharingVisibility::Shared,
                _ => SharingVisibility::Private,
            };
            if let Some(target) = sharing_playlist(state) {
                actions = actions.push(crate::domains::ui::sharing::entry(
                    state,
                    target,
                    &list.name,
                    Some(visibility),
                    !s.busy,
                ));
            }
            if access.smart {
                let note = if access.owner {
                    "Your filters set the order at each group start. \
                     Sharing this list can reveal what you listen to."
                } else {
                    "The owner’s filters set the order when the group starts."
                };
                body = body.push(prose(k, note, Type::Small, Ink::Soft));
            }
        }
        if s.controls.offline_days > 0 && tracks {
            actions = actions.push(
                action(k, "Download playlist")
                    .only_icon(Icon::Download)
                    .quiet()
                    .disabled(s.busy)
                    .on_press(s.click(Action::Download)),
            );
        }
        if list.editable() {
            actions = actions.push(
                action(k, "Edit playlist")
                    .only_icon(Icon::Pencil)
                    .quiet()
                    .disabled(s.busy)
                    .on_press(send(Input::Edit)),
            );
        }
    } else {
        if let Some(d) = add {
            body = body.push(prose(
                k,
                format!("Add “{}” to a playlist", d.summary.title),
                Type::Heading,
                Ink::Soft,
            ));
        }
        actions = actions
            .push(
                action(k, "New playlist")
                    .icon(Icon::Plus)
                    .lead()
                    .disabled(s.busy)
                    .on_press(send(Input::Edit)),
            )
            .push(
                action(k, "Refresh playlists")
                    .only_icon(Icon::RefreshCw)
                    .quiet()
                    .disabled(s.busy)
                    .on_press(send(Input::Index)),
            );
    }
    body = body.push(actions.wrap());
    if !can_play && !s.busy && p.selected.is_some() {
        body = body.push(prose(
            k,
            if playback::supported(state) {
                "Finish current playback to start this playlist."
            } else {
                "Playback is unavailable on this device."
            },
            Type::Small,
            Ink::Soft,
        ));
    }
    if s.busy {
        return body
            .push(
                container(loading(k, "Loading playlists…", ""))
                    .height(k.px(146.)),
            )
            .into();
    }
    let Some(page) = &p.page else {
        return body
            .push(action(k, "All playlists").on_press(send(Input::Index)))
            .into();
    };
    let count = if p.selected.is_some() {
        page.entries.len()
    } else {
        page.lists.len()
    };
    if count == 0 {
        let (title, detail) = match &p.selected {
            Some(l) if l.supports_group() => {
                ("No saved tracks", "You can still join a group in progress.")
            }
            Some(_) => {
                ("This playlist is empty", "Add a track from its details.")
            }
            None => (
                "No playlists yet",
                "Create a playlist or save your current queue.",
            ),
        };
        return body
            .push(
                container(empty(k, Icon::ListMusic, title, detail))
                    .height(k.px(180.)),
            )
            .into();
    }
    let page_actions = || {
        row![
            action(k, "Previous page")
                .only_icon(Icon::ChevronLeft)
                .on_press_maybe((p.start() > 0).then(|| send(Input::Previous))),
            label(k, format!("{}–{}", p.start() + 1, p.start() + count))
                .ink(Ink::Soft),
            action(k, "Next page")
                .only_icon(Icon::ChevronRight)
                .on_press_maybe(p.next.as_ref().map(|_| send(Input::More)))
        ]
        .spacing(k.px(8.))
        .align_y(Alignment::Center)
    };
    let paged = p.next.is_some() || p.start() > 0;
    if paged {
        body = body.push(page_actions());
    }
    body.push(rows(k, s, page, can_play, add.is_some()))
        .push(paged.then(page_actions))
        .into()
}

fn rows<'a>(
    k: &Kit,
    s: &'a Surface,
    page: &'a CatalogPlaylists,
    can_play: bool,
    add: bool,
) -> Element<'a, UiMessage> {
    let p = &s.lists;
    let send = |input| s.click(Action::Lists(input));
    let mut rows = column![];
    if let Some(list) = &p.selected {
        for (i, item) in page.entries.iter().enumerate() {
            let t = &item.title;
            let number = p.start() + i + 1;
            let detail = if !t.available {
                "Unavailable"
            } else {
                t.byline.as_deref().unwrap_or("Recording")
            };
            let mut cell = entry(k, t.title.as_str())
                .lead(
                    row![
                        label(k, number.to_string())
                            .size(Type::Small)
                            .ink(Ink::Dim)
                            .width(k.px(32.))
                            .right(),
                        s.art_view(t, Size::new(k.px(42.), k.px(42.)))
                    ]
                    .spacing(k.px(12.))
                    .align_y(Alignment::Center),
                )
                .detail(
                    detail,
                    if t.available {
                        Ink::Soft
                    } else {
                        Ink::Attention
                    },
                )
                .id(format!("playlist-track-{number}"));
            if can_play && t.available {
                cell = cell.on_press(send(Input::Play(Some(i))));
            }
            let mut line = row![cell].align_y(Alignment::Center);
            if list.editable() && list.rule.is_none() {
                line = line
                    .push(
                        action(k, "Move up")
                            .only_icon(Icon::ArrowUp)
                            .quiet()
                            .named(format!("Move track {number} up"))
                            .on_press_maybe(
                                (number > 1).then(|| send(Input::Earlier(i))),
                            ),
                    )
                    .push(
                        action(k, "Remove")
                            .only_icon(Icon::Minus)
                            .quiet()
                            .named(format!("Remove track {number}"))
                            .on_press(send(Input::Remove(i))),
                    );
            }
            rows = rows.push(line);
        }
    } else {
        for (i, list) in page.lists.iter().enumerate() {
            let mut line = row![
                entry(k, list.name.as_str())
                    .icon(Icon::ListMusic)
                    .detail(description(list), Ink::Soft)
                    .id(format!("playlist-open-{i}"))
                    .on_press(send(Input::Open(i)))
            ]
            .align_y(Alignment::Center);
            if add && list.editable() && list.rule.is_none() {
                line = line.push(
                    action(k, "Add")
                        .icon(Icon::Plus)
                        .bare()
                        .named(format!("Add to {}", list.name))
                        .on_press(send(Input::Add(i))),
                );
            }
            rows = rows.push(line);
        }
    }
    rows.into()
}
