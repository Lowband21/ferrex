//! Play and edit by saved occurrence. Filtering the list never changes
//! the scheduled order or the entry that a Play button starts.
use super::*;
use crate::domains::ui::playback_ui::orders::{self, Place};
use ferrex_core::player_prelude::MediaID;
use ferrex_player_kit::{Kit, Type, entry};

fn kind(row: &OrderedCollectionEntry) -> (&'static str, Icon) {
    if !row.available || row.target.is_none() {
        return ("Unavailable", Icon::Lock);
    }
    if let Some(CollectionTarget::Video { media_id, .. }) = row.target {
        return match media_id {
            MediaID::Movie(_) => ("Movie", Icon::Film),
            MediaID::Episode(_) => ("Episode", Icon::Tv),
            MediaID::Season(_) => ("Season", Icon::Layers),
            MediaID::Series(_) => ("Series", Icon::Tv),
        };
    }
    match row.catalog_kind.as_deref() {
        Some("music.recording") => ("Song", Icon::Music),
        Some("music.release") => ("Album", Icon::Disc3),
        Some("music.artist") => ("Artist", Icon::Users),
        Some("tv.episode") => ("Episode", Icon::Tv),
        Some("film.movie") => ("Film", Icon::Film),
        Some("tv.season") => ("Season", Icon::Layers),
        Some("tv.series") => ("Series", Icon::Tv),
        Some("personal.video" | "creator.video") => ("Video", Icon::Video),
        _ => ("Library item", Icon::ListVideo),
    }
}

pub(super) fn caption(
    rows: &[OrderedCollectionEntry],
    base: &OrderedCollectionPage,
) -> String {
    let music = rows.iter().any(|e| {
        e.catalog_kind
            .as_deref()
            .is_some_and(|kind| kind.starts_with("music."))
    });
    let title = if music || base.access.is_some() {
        "Playlist"
    } else {
        "Saved order"
    };
    let mut caption = format!(
        "{title}  ·  {} {}",
        rows.len(),
        if rows.len() == 1 { "entry" } else { "entries" }
    );
    if !rows.is_empty()
        && let Some(ms) = rows.iter().try_fold(0u64, |sum, item| {
            if !item.available
                || item.catalog_kind.as_deref() != Some("music.recording")
            {
                return None;
            }
            sum.checked_add(item.music.as_ref()?.duration_ms?)
        })
        && ms > 0
    {
        caption.push_str(&format!("  ·  {}", track_length(ms)));
    }
    if !base.record_listens {
        caption.push_str("  ·  Independent");
    }
    let missing = rows.iter().filter(|e| !e.available).count();
    if missing > 0 {
        caption.push_str(&format!("  ·  {missing} unavailable"));
    }
    caption
}

pub(super) fn line<'a>(
    kit: &Kit,
    state: &State,
    base: &OrderedCollectionPage,
    index: usize,
    item: &'a OrderedCollectionEntry,
    editor: &Editor,
) -> Row<'a, UiMessage> {
    let playing = state.orders.playing_member(base.collection_id.0, item.id);
    let (description, glyph) = kind(item);
    let detail = music_detail(item).unwrap_or_else(|| description.to_owned());
    let number: Element<'a, UiMessage> = if playing {
        iced::widget::container(ferrex_player_kit::tip(
            kit,
            ferrex_player_kit::icon(kit, Icon::AudioLines).ink(Ink::Soft),
            format!("Playing · Item {}", index + 1),
        ))
        .align_right(kit.px(38.))
        .into()
    } else {
        label(kit, (index + 1).to_string())
            .size(Type::Small)
            .mono()
            .ink(Ink::Dim)
            .right()
            .width(kit.px(38.))
            .into()
    };
    let label_line = entry(kit, item.title.as_str())
        .first()
        .selected(playing)
        .detail(detail, if playing { Ink::Soft } else { Ink::Dim });
    let label_line = if let Some(length) = music_length(item) {
        label_line.aside(length, "")
    } else {
        label_line
    };
    let mut line = row![number]
        .align_y(Alignment::Center)
        .spacing(kit.px(space::SMALL));
    // Keep every title in a mixed order on the same baseline and column,
    // including when the playing row loses its artwork or library grant.
    let side = kit.px(44.);
    let tile =
        crate::domains::ui::catalog::collection_covers::tile(state, item, side)
            .unwrap_or_else(|| {
                iced::widget::container(
                    ferrex_player_kit::icon(kit, glyph).size(20.).ink(Ink::Dim),
                )
                .center_x(side)
                .center_y(side)
                .into()
            });

    let seat = base.access.and_then(|access| {
        crate::domains::ui::catalog::order_bridge::seat(state, access.station)
    });
    if seat.is_none()
        && !editor.editing
        && orders::direct_member(item).is_some()
        && let Some(scope) = crate::remote::party::order_scope(state)
    {
        let open = message(Action::GroupMember {
            token: editor.visit,
            revision: base.revision,
            entry: item.id,
            scope,
        });
        let selectable = !editor.busy && editor.retry.is_none();
        let title = if selectable {
            label_line.on_press(open.clone())
        } else {
            label_line
        };
        return line.push(tile).push(title).push(
            action(kit, "Play options…")
                .quiet()
                .only_icon(Icon::ListStart)
                .id(format!("ordered-group-options-{}", item.id))
                .on_press_maybe(selectable.then_some(open)),
        );
    }
    if editor.editing
        || !item.available
        || item.target.is_none()
        || (!orders::offered(state) && seat.is_none())
    {
        return line.push(tile).push(label_line);
    }
    let press = |place| {
        orders::play_member(base.collection_id, base.revision, item.id, place)
    };
    let id = item.id;
    let busy = editor.busy;
    let listed = group_live(state, base);
    let shared = listed
        || seat.is_some()
        || base.access.is_some_and(|a| {
            a.visibility
                != ferrex_core::api::types::sharing::SharingVisibility::Private
        });
    let pick = message(Action::Change(
        base.collection_id,
        Change::Pick(editor.visit, id),
    ));
    if shared && editor.picked == Some(id) {
        // Keep the title readable while choosing which players to affect.
        // The extra actions wrap below it, including at large type.
        let options = Row::new().spacing(kit.px(space::SMALL));
        let options = if let Some(output) = seat {
            options.push(
                action(kit, "Leave and play on my own")
                    .id("ordered-leave-solo")
                    .on_press_maybe((!busy).then(|| {
                        message(Action::Solo {
                            token: editor.visit,
                            revision: base.revision,
                            output,
                            entry: id,
                        })
                    })),
            )
        } else {
            options
            .push(
                action(kit, "Join").id("ordered-join").on_press_maybe(
                    (!busy
                        && crate::domains::ui::catalog::playback::source_ready(
                            state, true,
                        ))
                    .then(|| {
                        message(if listed {
                            Action::Listed {
                                token: editor.visit,
                                revision: base.revision,
                                choice: ListedChoice::Join,
                            }
                        } else {
                            Action::Together(editor.visit, base.revision)
                        })
                    }),
                ),
            )
            .push(
                action(kit, "Play on my own")
                    .quiet()
                    .id("ordered-solo")
                    .on_press_maybe((!busy).then(|| press(Place::Entire))),
            )
        };
        let options = options.push(
            action(kit, "Cancel")
                .quiet()
                .only_icon(Icon::X)
                .on_press(pick),
        );
        return line.push(tile).push(
            iced::widget::column![label_line, options.wrap()]
                .width(Length::Fill),
        );
    }

    let start = if shared { pick } else { press(Place::Entire) };
    // Put Play on the cover, leaving the end of the row for queue edits.
    // The title remains a full-size tap and keyboard target.
    let hint = if shared {
        "Join or play on my own"
    } else {
        "Play from here"
    };
    let play = action(kit, hint)
        .only_icon(Icon::Play)
        .id(format!("ordered-play-{id}"))
        .on_press_maybe((!busy).then_some(start.clone()));
    line = line.push(iced::widget::hover(
        tile,
        iced::widget::container(play).center(side),
    ));
    if busy {
        line = line.push(label_line);
    } else {
        line = line.push(ferrex_player_kit::tip(
            kit,
            label_line
                .id(format!("ordered-member-{id}"))
                .on_press(start),
            hint,
        ));
    }
    if seat.is_some() {
        return line;
    }
    if state.orders.has_items() {
        line = line.push(
            action(kit, "Play next")
                .quiet()
                .only_icon(Icon::ListStart)
                .id(format!("ordered-next-{id}"))
                .on_press_maybe((!busy).then(|| press(Place::Next))),
        );
    }
    line.push(
        action(kit, "Add to queue")
            .quiet()
            .only_icon(Icon::Plus)
            .id(format!("ordered-add-{id}"))
            .on_press_maybe((!busy).then(|| press(Place::Append))),
    )
}
