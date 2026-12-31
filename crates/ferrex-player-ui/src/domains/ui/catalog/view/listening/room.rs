use super::*;
use iced::widget::column;

pub(super) fn view<'a>(
    state: &State,
    k: &Kit,
    s: &'a Surface,
) -> Element<'a, UiMessage> {
    let Some(room) = s.selected_room() else {
        return empty(
            k,
            Icon::Speaker,
            "Room unavailable",
            "Check your Music Assistant connection.",
        )
        .into();
    };
    let mut body = column![].spacing(k.px(18.));
    if let Some((from, to)) = &s.room_replacement {
        let warning = if let Some(dest) = to {
            format!(
                "Move playback from {} to {}? This will replace the queue in {}.",
                from.name, dest.name, dest.name
            )
        } else {
            format!(
                "Play this selection in {}? This will replace the room’s queue.",
                from.name
            )
        };
        body = body.push(attention(k, "Replace room queue?", warning));
    } else {
        body = body.push(
            row![
                ferrex_player_kit::icon(k, Icon::Speaker).ink(Ink::Live),
                label(k, room.name.as_str())
                    .strong()
                    .size(Type::Title)
                    .fill()
            ]
            .align_y(Alignment::Center)
            .spacing(k.px(12.)),
        );
    }
    if let Some(d) = &s.detail {
        body = body.push(
            entry(k, d.summary.title.as_str())
                .lead(s.album_view(
                    &d.summary,
                    Size::new(k.px(58.), k.px(58.)),
                    d.album.as_deref(),
                ))
                .height(76.)
                .detail("Selected in your library", Ink::Soft),
        );
    }
    let mut queue = row![].spacing(k.px(8.));
    let mut transport = row![].spacing(k.px(4.));
    let mut volume = row![].spacing(k.px(4.));
    let mut order = column![].spacing(k.px(12.));
    let mut has_volume = false;
    for c in controls(state, s) {
        let a = action(k, c.label)
            .disabled(s.busy)
            .on_press(s.click(c.action.clone()));
        match c.action {
            Action::Back if s.room_replacement.is_none() => {}
            Action::ConfirmRoom => queue = queue.push(a.lead()),
            Action::Room(_, RoomAction::Append) => {
                queue = queue.push(a.icon(Icon::Plus).lead())
            }
            Action::Room(_, RoomAction::Replace) => {
                queue = queue.push(a.icon(Icon::Play))
            }
            Action::Room(_, cmd) => {
                let sign = match cmd {
                    RoomAction::Quieter => Icon::Volume1,
                    RoomAction::Louder => Icon::Volume2,
                    RoomAction::Previous => Icon::SkipBack,
                    RoomAction::Next => Icon::SkipForward,
                    RoomAction::Pause => Icon::Pause,
                    RoomAction::Resume => Icon::Play,
                    RoomAction::Stop => Icon::Square,
                    RoomAction::BackTen => Icon::Rewind,
                    RoomAction::ForwardTen => Icon::FastForward,
                    _ => continue,
                };
                if matches!(cmd, RoomAction::Quieter | RoomAction::Louder) {
                    has_volume = true;
                    volume = volume.push(a.only_icon(sign));
                } else {
                    transport = transport.push(a.only_icon(sign));
                }
            }
            Action::SelectRoom => {
                order = order.push(a.icon(Icon::Speaker).bare())
            }
            Action::ChooseDestination => {
                queue = queue.push(a.icon(Icon::ArrowRightLeft).bare())
            }
            _ => queue = queue.push(a.bare()),
        }
    }
    body = body.push(order).push(queue.wrap());
    if s.room_replacement.is_none() {
        body = body
            .push(rule(tone::seam()))
            .push(label(k, "Room playback").strong())
            .push(transport.wrap());
        if has_volume {
            body = body.push(
                row![label(k, "Volume").ink(Ink::Soft), volume]
                    .align_y(Alignment::Center)
                    .spacing(k.px(12.)),
            );
        }
    }
    if s.busy {
        body = body.push(ferrex_player_kit::notice::working(k));
    }
    scroll(
        k,
        container(body)
            .max_width(k.px(820.))
            .padding(k.pad(12., 10.)),
    )
    .into()
}
