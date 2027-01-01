//! The existing Review list and comparison panes, with album-specific evidence.
use super::*;
use ferrex_console::review::albums::{
    Editor, Input, compare, credit, guidance, status,
};
use iced::widget::column;

fn button<'a>(
    kit: &Kit,
    form: &Editor,
    word: &'static str,
    input: Input,
) -> ferrex_player_kit::action::Action<'a, Do> {
    action(kit, word)
        .disabled(form.busy())
        .on_press(Do::AlbumReview(input))
}

pub(super) fn view<'a>(desk: &'a Window, kit: &Kit) -> Parts<'a, Do> {
    let form = &desk.console.review.albums;
    let probe = desk.console.access.is_administrator()
        && form
            .library()
            .and_then(|id| desk.console.libraries.as_ref()?.library(id))
            .is_some_and(|library| {
                library.on && library.music_lookup == Some(true)
            });
    let name = form
        .library()
        .and_then(|id| desk.console.libraries.as_ref()?.library(id))
        .map_or("Music", |library| library.name.as_str());
    let back = action(kit, "All libraries")
        .quiet()
        .on_press(Do::ReviewLibrary(None));
    let files = action(kit, "Local files")
        .quiet()
        .on_press(Do::ReviewLibrary(form.library()));
    let toggle = button(
        kit,
        form,
        if form.decided() {
            "Awaiting review"
        } else {
            "Decided"
        },
        Input::Decided(!form.decided()),
    );
    let scope = if form.decided() {
        "Decided"
    } else {
        "Awaiting review"
    };
    let rows = form.rows().iter().map(|a| {
        let label = column![
            label(kit, a.title.as_str()).strong().fill(),
            label(kit, a.artist.as_str())
                .ink(Ink::Dim)
                .size(Type::Small)
                .fill(),
        ];
        ruled(kit, label)
            .height(60.0)
            .selected(
                form.album().is_some_and(|current| current.album == a.album),
            )
            .id(format!("review:album:{}", a.album))
            .on_press(Do::AlbumReview(Input::Album(a.album)))
            .into()
    });
    let pages = Row::new()
        .spacing(kit.px(6.0))
        .push(
            form.back()
                .then(|| button(kit, form, "Previous", Input::Previous)),
        )
        .push(
            form.more()
                .then(|| button(kit, form, "Next page", Input::Next)),
        )
        .wrap();
    let find = field::text(kit, form.query.as_str())
        .placeholder("Album or artist")
        .locked(form.busy())
        .id("review:album:query")
        .on_input(|v| Do::AlbumReview(Input::Query(v)))
        .on_submit(Do::AlbumReview(Input::Find));
    let search = row![
        find,
        button(kit, form, "Find", Input::Find).id("review:album:find")
    ]
    .push(form.filtered().then(|| {
        button(kit, form, "Clear search", Input::Clear)
            .quiet()
            .only_icon(Icon::X)
    }))
    .align_y(Alignment::Center)
    .spacing(kit.px(4.0));
    let choices = form.filters();
    let filters = (!choices.is_empty()).then(|| {
        choices
            .into_iter()
            .fold(
                Row::new().spacing(kit.px(4.0)),
                |row, (name, active, input)| {
                    // Match the selection stripe on review rows. Keep
                    // the primary action colour for confirming a decision.
                    let paint = if active {
                        Paint::fill(tone::selected())
                            .edge(Side::Bottom, kit.mark())
                    } else {
                        Paint::fill(tone::track())
                            .edge(Side::Bottom, tone::seam_strong())
                    };
                    let option =
                        button(kit, form, name, input).bare().on(active);
                    row.push(surface(paint, option))
                },
            )
            .wrap()
    });
    let list = column![
        row![back, files].spacing(kit.px(6.0)).wrap(),
        label(kit, name).strong().fill(),
        row![label(kit, scope).fill(), toggle]
            .align_y(Alignment::Center)
            .spacing(kit.px(6.0)),
        search,
        filters,
        scroll(kit, Column::new().extend(rows)),
        pages,
    ]
    .spacing(kit.px(7.0))
    .padding(kit.px(8.0));
    let header = row![
        label(kit, "Album matches").strong().fill(),
        button(kit, form, "Reload", Input::Reload).busy(form.busy())
    ]
    .align_y(Alignment::Center)
    .spacing(kit.px(8.0));
    let mut body = Column::new().spacing(kit.px(10.0)).padding(kit.px(16.0));
    if probe {
        let library = form.library().and_then(|id| {
            desk.console.libraries.as_ref()?.progress(id)?;
            desk.offer(
                action(kit, "Library status").quiet().disabled(form.busy()),
                Do::Look(ferrex_console::desk::Subject::Library(id)),
            )
        });
        body = body.push(
            row![
                button(kit, form, "Check MusicBrainz", Input::Probe),
                library,
                prose(
                    kit,
                    "Uses one public release. No library data is sent.",
                    Type::Small,
                    Ink::Dim
                ),
            ]
            .spacing(kit.px(8.0))
            .align_y(Alignment::Center)
            .wrap(),
        );
    }
    if let Some(message) = form.lookup_notice() {
        body = body.push(prose(kit, message, Type::Body, Ink::Text));
    }
    if let Some(notice) = &form.notice {
        body = body.push(prose(kit, notice.as_str(), Type::Body, Ink::Text));
    }
    if form.busy() {
        body = body.push(prose(
            kit,
            "Updating album matches…",
            Type::Body,
            Ink::Dim,
        ));
    } else if form.empty() {
        let empty = if form.back() {
            "No further albums. Return to the previous page."
        } else if form.restricted() {
            "No albums match these filters. Select an active filter to clear it."
        } else if form.filtered() {
            "No matching albums here. Check the spelling or clear the search."
        } else if form.decided() {
            "No album decisions yet."
        } else {
            "No albums waiting for review."
        };
        body = body.push(prose(kit, empty, Type::Body, Ink::Dim));
    } else if let Some(a) = form.album() {
        body = body
            .push(label(kit, a.title.as_str()).strong().fill())
            .push(prose(
                kit,
                credit(&a.artist, &a.edition, a.tracks.len()),
                Type::Body,
                Ink::Dim,
            ))
            .push(prose(kit, status(a), Type::Body, Ink::Text));
        if let Some((decision, prompt)) = form.confirmation() {
            body = body.push(prose(kit, prompt, Type::Body, Ink::Text)).push(
                row![
                    button(kit, form, "Cancel", Input::Cancel),
                    button(
                        kit,
                        form,
                        "Confirm",
                        Input::Confirm(decision.clone())
                    )
                    .id("review:album:confirm")
                    .lead(),
                ]
                .spacing(kit.px(8.0))
                .wrap(),
            );
        } else {
            body =
                body.push(label(kit, "MusicBrainz editions").strong().fill());
            let current = form.candidate();
            for c in &a.candidates {
                let picked = a.chosen == Some(c.id);
                let title = if picked {
                    format!("Applied · {}", c.title)
                } else {
                    c.title.clone()
                };
                let description = credit(&c.artist, &c.edition, c.tracks.len());
                let option = column![
                    label(kit, title).strong().fill(),
                    label(kit, description)
                        .ink(Ink::Dim)
                        .size(Type::Small)
                        .fill(),
                ];
                body = body.push(
                    ruled(kit, option)
                        .height(60.0)
                        .selected(current.is_some_and(|item| item.id == c.id))
                        .id(format!("review:edition:{}", c.id))
                        .on_press(Do::AlbumReview(Input::Edition(
                            a.album, c.id,
                        ))),
                );
            }
            if let Some(c) = current {
                body = body.push(prose(
                    kit,
                    format!(
                        "{} · {}",
                        credit(&c.artist, &c.edition, c.tracks.len()),
                        c.id
                    ),
                    Type::Small,
                    Ink::Dim,
                ));
                for difference in &c.differences {
                    body = body.push(prose(
                        kit,
                        difference.as_str(),
                        Type::Body,
                        Ink::Text,
                    ));
                }
            }
            if !form.lookup_disabled()
                && let Some(hint) = guidance(a, current)
            {
                body = body.push(prose(kit, hint, Type::Body, Ink::Attention));
            }
            let mut options = Row::new().spacing(kit.px(8.0));
            for (word, d) in form.actions() {
                options =
                    options.push(button(kit, form, word, Input::Propose(d)));
            }
            body = body.push(options.wrap());
        }
        let width = kit.px(68.0);
        let heading = Row::new()
            .push(Space::new().width(width))
            .push(label(kit, "Local tracks").strong().fill())
            .push(
                form.candidate()
                    .map(|_| label(kit, "MusicBrainz").strong().fill()),
            )
            .spacing(kit.px(10.0));
        body = body.push(heading);
        for pair in compare(a, form.candidate()) {
            let line = Row::new()
                .push(
                    prose(kit, pair.number, Type::Small, Ink::Dim).width(width),
                )
                .push(
                    prose(kit, pair.local, Type::Body, Ink::Text)
                        .width(Length::Fill),
                )
                .push(form.candidate().map(|_| {
                    prose(
                        kit,
                        pair.provider,
                        Type::Body,
                        if pair.differs {
                            Ink::Attention
                        } else {
                            Ink::Dim
                        },
                    )
                    .width(Length::Fill)
                }))
                .align_y(Alignment::Center)
                .spacing(kit.px(10.0));
            body = body.push(line);
        }
    }
    Parts::new(panel(column![
        ruled(kit, header).height(48.0),
        ferrex_player_kit::keyed(form.pane_key(), scroll(kit, body))
    ]))
    .list(LIST, panel(list))
}
