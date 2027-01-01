//! Keep the Play column in place when a queue starts. A secondary action
//! never replaces a play button, even when the current output is a movie.
use super::*;
use ferrex_core::api::types::catalog::ItemRef;
use ferrex_player_kit::{Icon, action, item, menu, popup};
use iced::Element;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Anchor {
    visit: Visit,
    slot: usize,
    subject: ItemRef,
    queue: Option<Uuid>,
    room: Option<(Uuid, u64)>,
}

#[derive(Clone, Copy)]
pub struct Event(Anchor, Command);
#[derive(Clone, Copy)]
enum Command {
    Open,
    Close,
    Next,
    Append,
    Playlist,
    Group,
}

fn anchor(
    state: &State,
    s: &Surface,
    title: &CatalogTitle,
    slot: usize,
) -> Option<Anchor> {
    let room = crate::remote::party::order_scope(state);
    if room.is_none() && !play_order_ui::offered(state)
        || !title.available
        || title.kind != "music.recording"
    {
        return None;
    }
    let subject = order_bridge::reference(&title.target)?;
    Some(Anchor {
        visit: s.token(),
        slot,
        subject,
        room,
        queue: state.orders.queue_id(),
    })
}

pub(super) fn button(
    state: &State,
    s: &Surface,
    title: &CatalogTitle,
    slot: usize,
) -> Option<Element<'static, UiMessage>> {
    let key = anchor(state, s, title, slot)?;
    let kit = state.domains.ui.state.size_provider.kit();
    let click = |intent| UiMessage::Catalog(Message::Track(Event(key, intent)));
    let trigger = action(&kit, format!("More actions for {}", title.title))
        .id(format!("track-menu-{slot}"))
        .quiet()
        .only_icon(Icon::Ellipsis)
        .on_press_maybe((!s.busy).then(|| click(Command::Open)));
    if key.room.is_some() {
        return Some(
            action(&kit, "Play options…")
                .only_icon(Icon::Ellipsis)
                .id(format!("track-group-{slot}"))
                .quiet()
                .on_press_maybe((!s.busy).then(|| click(Command::Group)))
                .into(),
        );
    }
    let list = (s.track_menu == Some(key)).then(|| {
        let mut lines = Vec::new();
        if state.orders.has_items() {
            lines.push(
                item(&kit, "Play next")
                    .icon(Icon::ListStart)
                    .id("track-play-next")
                    .on_press(click(Command::Next)),
            );
        }
        lines.push(
            item(&kit, "Add to queue")
                .icon(Icon::ListEnd)
                .id("track-append")
                .on_press(click(Command::Append)),
        );
        lines.push(
            item(&kit, "Add to playlist…")
                .icon(Icon::ListPlus)
                .id("track-playlist")
                .on_press(click(Command::Playlist)),
        );
        menu(&kit, lines).width(232.).into()
    });
    Some(popup(&kit, trigger, list, click(Command::Close)).into())
}

pub(super) fn input(
    state: &mut State,
    Event(key, command): Event,
) -> DomainUpdateResult {
    let Some(s) = active(state) else {
        return none();
    };
    if !matches!(command, Command::Open | Command::Group)
        && s.track_menu != Some(key)
    {
        return none();
    }
    if !visible(state)
        || s.token() != key.visit
        || s.busy
        || s.lists.visible
        || s.room_controls
        || s.transfer.visible
        || s.editor.visible
        || s.watch.visible()
    {
        return none();
    }
    let row = if view::detail::shows(state, s) {
        s.inline.track(key.slot)
    } else {
        s.at(key.slot).map(|(row, _)| row)
    };
    let current = row.and_then(|title| anchor(state, s, title, key.slot));
    let Some(s) = state.catalog.surface.as_mut() else {
        return none();
    };
    s.track_menu = None;
    if current != Some(key) {
        return none();
    }
    if let Some(scope) = key.room {
        if !matches!(command, Command::Group) {
            return none();
        }
        let target =
            ferrex_core::api::types::catalog::PlayTarget::catalog(key.subject);
        return done(play_order_ui::offer_item(state, target, scope));
    }
    match command {
        Command::Group => none(),
        Command::Open => {
            s.track_menu = Some(key);
            none()
        }
        Command::Close => none(),
        Command::Playlist => done(play_order_ui::add_to_playlist(
            None,
            vec![key.subject],
            false,
        )),
        Command::Next | Command::Append => {
            let place = if matches!(command, Command::Next) {
                if !state.orders.has_items() {
                    return none();
                }
                play_order_ui::Place::Next
            } else {
                play_order_ui::Place::Append
            };
            play_order_ui::apply(
                state,
                play_order_ui::Action::AddCatalog(key.subject, place),
            )
        }
    }
}
