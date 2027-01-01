//! Desktop playlist and listening pages. The TV keeps its measured navigation targets.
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
    let hero = list.is_some()
        && !panel.form
        && panel.picked.is_none()
        && panel.page.is_some();
    let header = (!hero).then(|| {
        label(kit, title)
            .size(Type::Statement)
            .strong()
            .lines(2)
            .fill()
    });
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
                "playlist-{}-{}-{}-{}-{}",
                list.is_some(),
                panel.start(),
                panel.form,
                panel.picked.is_some(),
                panel.moving.is_some()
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
    let cover = list
        .and_then(|_| panel.page.as_ref())
        .and_then(|p| p.entries.first())
        .and_then(|e| e.title.cover_path.as_ref())
        .and_then(|path| s.covers.get(path));
    let background = artwork::wash(cover);
    let panel = container(page.push(content).height(Length::Fill))
        .width(Length::Fill)
        .max_width(kit.px(1220.));
    container(panel)
        .padding(horizontal.top(kit.px(24.)).bottom(kit.px(12.)))
        .center_x(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style::default().background(background))
        .into()
}

/// The preview follows the current page of the published order. Keep its
/// bounds while the cover requests finish and on a page with no pictures.
fn preview(s: &Surface, side: f32) -> Option<Element<'static, UiMessage>> {
    let page = s.lists.page.as_ref()?;
    let mut paths = std::collections::HashSet::new();
    let titles = page
        .entries
        .iter()
        .map(|entry| &entry.title)
        .filter(|t| {
            t.cover_path.as_ref().is_some_and(|path| paths.insert(path))
        })
        .take(4)
        .collect::<Vec<_>>();
    let one = |title: &CatalogTitle, edge: f32| {
        s.art_view(title, Size::new(edge, edge))
    };
    if let [a, b, c, d] = titles.as_slice() {
        let edge = (side - 2.) / 2.;
        Some(
            column![
                row![one(a, edge), one(b, edge)].spacing(2.),
                row![one(c, edge), one(d, edge)].spacing(2.)
            ]
            .spacing(2.)
            .into(),
        )
    } else {
        let title = titles
            .first()
            .copied()
            .or_else(|| page.entries.first().map(|e| &e.title))?;
        Some(one(title, side))
    }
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
            .id("playlist-solo-choice")
            .on_press(send(Input::Solo)),
        action(k, join)
            .id("playlist-join")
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
                "The media stays in your library."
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
    } else if p.draft.is_some() {
        ("Save smart playlist", Input::Smart)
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
    if !rename && p.group.is_none() {
        let modes = ferrex_player_kit::segments(
            k,
            [(false, "Manual"), (true, "Smart playlist")],
            &p.draft.is_some(),
            move |on| s.click(Action::Lists(Input::Mode(on))),
        )
        .id("playlist-mode")
        .disabled(s.busy);
        form = form.push(modes);
    }
    if let Some(rule) = p.draft.as_ref() {
        if p.from_browse {
            let note = if s.local_video() {
                "Only the rules below apply. The playlist includes films or episodes, even when you start from a series."
            } else {
                "Only the rules below apply. The playlist includes songs or videos, even when you start from an album."
            };
            form = form.push(prose(k, note, Type::Small, Ink::Soft));
        }
        form = form.push(builder(k, s, rule));
    }
    let mut actions = row![
        action(k, title)
            .lead()
            .id("playlist-submit")
            .busy(s.busy)
            .on_press(send(submit))
    ]
    .spacing(k.px(8.));
    if rename {
        actions = actions.push(
            action(k, "Delete playlist…")
                .danger()
                .disabled(s.busy)
                .on_press(send(Input::Delete)),
        );
    } else if p.draft.is_none() {
        if let Some(summary) = playlists::group::summary(s) {
            form = form.push(prose(k, summary, Type::Body, Ink::Soft));
        }
        if p.group.is_none()
            && let Some(input) =
                playlists::docked(state, s).map(Input::SaveDocked).or_else(
                    || s.sequence.lineup.current().map(|_| Input::SaveQueue),
                )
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
    container(form).max_width(k.px(640.)).into()
}

fn builder<'a>(
    k: &Kit,
    s: &'a Surface,
    rule: &'a CatalogRule,
) -> Element<'a, UiMessage> {
    let token = s.token();
    let send = move |input| {
        UiMessage::Catalog(Message::Click(token, Action::Lists(input)))
    };
    playlist_fields(k, s.local_video(), rule, s.busy, send)
}

pub(crate) fn playlist_fields<'a>(
    k: &Kit,
    video: bool,
    rule: &'a CatalogRule,
    busy: bool,
    send: impl Fn(Input) -> UiMessage + Copy + 'static,
) -> Element<'a, UiMessage> {
    use ferrex_player_kit::{choice, toggle};
    use playlists::rule_sources as sources;
    let selected = sources(video)
        .find(|(key, _)| *key == rule.view)
        .map(|(key, _)| key);
    let source = choice(k, sources(video), selected.as_ref(), move |key| {
        send(Input::Source(key))
    })
    .id("playlist-source")
    .width(Length::Fill)
    .disabled(busy);
    let tag = playlists::playlist_field(video, &rule.view);
    let prompt = if tag {
        "Filter value"
    } else {
        "Title, alias or credit (optional)"
    };
    let search = field::text(k, rule.query.as_str())
        .id("playlist-term")
        .placeholder(if tag {
            "Enter a tag or year"
        } else {
            "Any title"
        })
        .on_input(move |v| send(Input::Match(v)))
        .on_submit(send(Input::Smart))
        .locked(busy);
    let stars = choice(
        k,
        [
            (0u8, "Any rating"),
            (1, "1 star or more"),
            (2, "2 stars or more"),
            (3, "3 stars or more"),
            (4, "4 stars or more"),
            (5, "5 stars"),
        ],
        Some(&rule.minimum_rating),
        move |n| send(Input::Minimum(n)),
    )
    .id("playlist-stars")
    .disabled(busy);
    let filters = row![
        stars,
        toggle(
            k,
            "Favorites only",
            rule.favorites_only,
            send(Input::Favorites)
        )
        .id("playlist-favorites")
        .on_press_maybe((!busy).then(|| send(Input::Favorites))),
        toggle(
            k,
            "Unplayed only",
            rule.unplayed_only,
            send(Input::Unplayed)
        )
        .id("playlist-unplayed")
        .on_press_maybe(
            (!busy
                && !matches!(rule.view.as_str(), "recent" | "resume" | "top"))
            .then(|| send(Input::Unplayed))
        )
    ]
    .spacing(k.px(8.))
    .align_y(Alignment::Center)
    .wrap();
    let note = if video {
        "These rules update the playlist as the library changes."
    } else {
        "Each group session uses your current matches. Sharing can reveal changes in what you listen to."
    };
    column![
        ferrex_player_kit::rule(tone::seam()),
        label(k, "Source").strong(),
        source,
        label(k, prompt).strong(),
        search,
        filters,
        prose(k, note, Type::Small, Ink::Soft)
    ]
    .spacing(k.px(10.))
    .into()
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
    let add = playlists::group::summary(s);
    let mut body = column![].spacing(k.px(12.));
    let mut actions = row![].spacing(k.px(6.)).align_y(Alignment::Center);
    let can_play = playback::source_ready(state, !s.local_video())
        && (playback::can_select(state)
            || minimized(state)
                && p.selected
                    .as_ref()
                    .is_some_and(CatalogPlaylist::supports_group));
    if let Some(row) = &p.moving {
        let noun = if s.local_video() { "title" } else { "track" };
        body=body.push(label(k,format!("Move {noun} {} · {}",row.number,row.title))
            .size(Type::Statement).strong().lines(2).fill())
            .push(prose(k,"Choose the entry to place it before. Only the saved order changes.",Type::Body,Ink::Soft));
        if !row.last {
            actions = actions.push(
                action(k, "Move to end")
                    .id("playlist-to-end")
                    .icon(Icon::ArrowDown)
                    .disabled(s.busy)
                    .on_press(send(Input::PlaceBefore(None))),
            );
        }
        body = body.push(
            actions
                .push(
                    action(k, "Cancel")
                        .id("playlist-cancel-move")
                        .quiet()
                        .on_press(send(Input::Back)),
                )
                .wrap(),
        );
    } else if let Some(list) = &p.selected {
        use ferrex_player_api::sharing::SharingVisibility;
        let subtitle = description(list);
        let mut intro = column![
            label(k, list.name.as_str())
                .size(Type::Statement)
                .strong()
                .lines(2)
                .fill(),
            prose(k, subtitle, Type::Body, Ink::Soft),
        ]
        .spacing(k.px(10.))
        .width(Length::Fill);
        let group = list.supports_group();
        let tracks = p.page.as_ref().is_some_and(|v| !v.entries.is_empty());
        let play = match list.access.as_ref() {
            Some(a) if a.visibility == "private" => "Play on my devices",
            Some(_) => "Play together",
            None => "Play all",
        };
        actions = actions.push(
            action(k, play)
                .id("playlist-start")
                .icon(if group { Icon::Users } else { Icon::Play })
                .lead()
                .disabled(s.busy || !can_play || !group && !tracks)
                .on_press(send(Input::Play(None))),
        );
        if p.can_play_alone() {
            actions = actions.push(
                action(k, "Play on my own")
                    .icon(Icon::Play)
                    .id("playlist-solo-start")
                    .disabled(s.busy || !can_play)
                    .on_press(send(Input::SoloFromStart)),
            );
        }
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
                intro = intro.push(prose(k, note, Type::Small, Ink::Soft));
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
        let wide = state.window_size.width >= k.px(740.);
        let art = wide.then(|| preview(s, k.px(144.))).flatten();
        let heading = row![]
            .push(art)
            .push(intro.push(actions.wrap()))
            .align_y(Alignment::Center)
            .spacing(k.px(26.));
        body = body.push(heading);
        if let Some(page) = p.page.as_ref().filter(|p| !p.entries.is_empty()) {
            let plural = if s.local_video() { "Titles" } else { "Tracks" };
            let heading = if p.next.is_none() && p.start() == 0 {
                format!("{plural} · {}", page.entries.len())
            } else {
                plural.into()
            };
            body = body.push(
                container(label(k, heading).size(Type::Heading).medium())
                    .padding(iced::Padding::ZERO.top(k.px(14.))),
            );
        }
    } else {
        if let Some(summary) = &add {
            body = body
                .push(label(k, "Add to playlist").size(Type::Heading).medium())
                .push(prose(k, summary.clone(), Type::Body, Ink::Soft));
        }
        actions = actions
            .push(
                action(k, "New playlist")
                    .id("playlist-new")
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
        body = body.push(actions.wrap());
    }
    if !can_play && !s.busy && p.selected.is_some() && p.moving.is_none() {
        body = body.push(prose(
            k,
            if playback::source_ready(state, !s.local_video()) {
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
            Some(_) => (
                "This playlist is empty",
                if s.local_video() {
                    "Add a film or episode from its details."
                } else {
                    "Add a track from its details."
                },
            ),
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
    let lines = container(rows(k, s, page, can_play, add.is_some()))
        .width(Length::Fill)
        .padding(k.pad(4., 10.))
        .style(|_| {
            container::Style::default()
                .background(tone::panel().scale_alpha(0.89))
        });
    body.push(lines).push(paged.then(page_actions)).into()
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
                t.byline.as_deref().unwrap_or_else(|| kind(&t.kind))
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
            if can_play && t.available && p.moving.is_none() {
                cell = cell.on_press(send(Input::Play(Some(i))));
            }
            let mut line = row![cell].align_y(Alignment::Center);
            let noun = if s.local_video() { "title" } else { "track" };
            if let Some(source) = &p.moving {
                if number == source.number {
                    line = line.push(label(k, "Moving").ink(Ink::Soft));
                } else {
                    line =
                        line.push(
                            action(k, "Place before")
                                .id(format!("playlist-before-{number}"))
                                .named(format!("Place before {noun} {number}"))
                                .on_press_maybe(source.changes(number).then(
                                    || send(Input::PlaceBefore(Some(i))),
                                )),
                        );
                }
            } else if list.editable() && list.rule.is_none() {
                if page.entries.len() > 1 || p.next.is_some() || p.start() > 0 {
                    line = line.push(
                        action(k, "Move to…")
                            .only_icon(Icon::ArrowUpDown)
                            .quiet()
                            .id(format!("playlist-move-{number}"))
                            .named(format!("Move {noun} {number} to…"))
                            .on_press(send(Input::Arrange(i))),
                    );
                }
                line = line
                    .push(
                        action(k, "Move up")
                            .only_icon(Icon::ArrowUp)
                            .quiet()
                            .named(format!("Move {noun} {number} up"))
                            .on_press_maybe(
                                (number > 1).then(|| send(Input::Earlier(i))),
                            ),
                    )
                    .push(
                        action(k, "Remove")
                            .only_icon(Icon::Minus)
                            .quiet()
                            .named(format!("Remove {noun} {number}"))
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
                        .id(format!("playlist-add-{i}"))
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
