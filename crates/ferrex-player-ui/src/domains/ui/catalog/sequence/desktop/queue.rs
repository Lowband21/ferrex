//! A bounded page in audible order. Every edit addresses the occurrence,
//! including the first row on the second or later page.
use super::*;
use iced::widget::column;

const LIST: &str = "music-queue-rows";

/// Follow the playing occurrence even when it is near the end of a page.
pub(in super::super) fn reveal(state: &State) -> Task<DomainMessage> {
    use iced::widget::{operation::scroll_to, scrollable::AbsoluteOffset};
    let Some(window) = state
        .catalog
        .output()
        .and_then(|s| s.sequence.lineup.queue_page())
    else {
        return Task::none();
    };
    let k = state.domains.ui.state.size_provider.kit();
    let row = window.index.saturating_sub(window.start);
    let y = k.px(ferrex_player_kit::height::ENTRY) * row as f32;
    scroll_to(LIST, AbsoluteOffset { x: 0., y })
}

impl Player<'_> {
    pub(super) fn queue(
        &self,
        mut window: CatalogWindow,
        size: Size,
        video: bool,
    ) -> View<'static> {
        let k = &self.k;
        let p = &self.s.sequence;
        let mixed = play_order_ui::owns(self.state);
        play_order_ui::project(self.state, &mut window);
        let start = window.start;
        let end = start + window.rows.len() as u32;
        let mut tools = row![].spacing(k.px(4.)).align_y(Alignment::Center);
        if !mixed
            && play_order_ui::offered(self.state)
            && self.state.orders.has_items()
        {
            tools = tools.push(
                action(k, "Edit queue")
                    .only_icon(Icon::Pencil)
                    .quiet()
                    .id("music-edit-queue")
                    .on_press(self.send(Transport::OpenQueue)),
            );
        }
        if !mixed && (start > 0 || end < window.total) {
            let page = |offset| self.send(Transport::QueuePage(offset));
            tools = tools
                .push(
                    action(k, "Earlier tracks")
                        .only_icon(Icon::ChevronLeft)
                        .on_press_maybe(
                            start.checked_sub(1).map(|v| page(Some(v))),
                        ),
                )
                .push(
                    label(
                        k,
                        format!("{}–{} of {}", start + 1, end, window.total),
                    )
                    .ink(Ink::Soft),
                )
                .push(
                    action(k, "Later tracks")
                        .only_icon(Icon::ChevronRight)
                        .on_press_maybe(
                            (end < window.total).then(|| page(Some(end))),
                        ),
                );
        }
        if !mixed && window.total > 5 {
            tools = tools.push(
                action(k, "Now playing")
                    .bare()
                    .on_press(self.send(Transport::QueuePage(None))),
            );
        }
        if window.can_undo {
            tools = tools.push(
                action(k, "Undo queue edit")
                    .quiet()
                    .only_icon(Icon::Undo2)
                    .on_press(self.send(Transport::Undo)),
            );
        }
        if let Some(minutes) = window.sleep_minutes {
            let title = if minutes == 0 {
                "End of item".to_owned()
            } else {
                format!("{minutes} min")
            };
            tools = tools.push(
                action(k, title)
                    .icon(Icon::Moon)
                    .on(true)
                    .quiet()
                    .explained("Cancel sleep timer")
                    .named("Cancel sleep timer")
                    .on_press(self.send(Transport::Sleep(None))),
            );
        } else if !video {
            tools = tools.push(
                action(k, "Sleep timer")
                    .only_icon(Icon::Moon)
                    .quiet()
                    .on(p.timer)
                    .on_press(self.send(Transport::Timer)),
            );
        }
        if mixed {
            tools = play_order_ui::up_next_actions(
                self.state,
                tools,
                size.width < k.px(1120.),
            );
        }
        let mut body = if mixed {
            column![tools]
        } else {
            column![tools.wrap()]
        }
        .spacing(k.px(6.));
        if p.timer && !video && window.sleep_minutes.is_none() {
            let choices = [
                (0, "Finish this item"),
                (15, "15 min"),
                (30, "30 min"),
                (60, "60 min"),
            ];
            body = body.push(
                row(choices.into_iter().map(|(minutes, title)| {
                    action(k, title)
                        .on_press(self.send(Transport::Sleep(Some(minutes))))
                        .into()
                }))
                .spacing(k.px(6.))
                .wrap(),
            );
        }
        if let Some(queue) = play_order_ui::up_next(
            self.state,
            (size.height - k.px(if p.timer { 424. } else { 364. }))
                .max(k.px(110.)),
        ) {
            return body.push(queue).into();
        }
        if video {
            body = body.push(
                row![
                    action(
                        k,
                        if window.shuffled {
                            "Restore order"
                        } else {
                            "Shuffle"
                        }
                    )
                    .only_icon(Icon::Shuffle)
                    .on(window.shuffled)
                    .on_press(self.send(Transport::Shuffle)),
                    action(
                        k,
                        match window.repeat {
                            CatalogRepeat::Off => "Repeat off",
                            CatalogRepeat::One => "Repeat one",
                            CatalogRepeat::All => "Repeat all",
                        }
                    )
                    .only_icon(if window.repeat == CatalogRepeat::One {
                        Icon::Repeat1
                    } else {
                        Icon::Repeat
                    })
                    .on(window.repeat != CatalogRepeat::Off)
                    .on_press(self.send(Transport::Repeat))
                ]
                .spacing(k.px(6.))
                .wrap(),
            );
        }
        let mut before = start.checked_sub(1).and_then(|i| {
            p.lineup.window(i, 1).rows.first().map(|slot| slot.number)
        });
        let mut rows = column![];
        for (i, slot) in window.rows.into_iter().enumerate() {
            let id = slot.number;
            let index = start + i as u32 + 1;
            let current = Some(id) == window.current;
            let t = self
                .s
                .detail
                .as_ref()
                .map(|d| &d.summary)
                .filter(|t| t.target == slot.title.target)
                .cloned()
                .unwrap_or(slot.title);
            let album = self
                .s
                .detail
                .as_ref()
                .filter(|detail| detail.summary.target == t.target)
                .and_then(|detail| detail.album.as_deref());
            let side = k.px(38.);
            let art = self
                .s
                .album_view(&t, Size::new(side, side), album)
                .map(DomainMessage::Ui);
            let mut track = entry(k, t.title)
                .lead(art)
                .selected(current)
                .id(format!("queue-track-{id}"));
            track = if current {
                track.detail("Now playing", Ink::Live)
            } else if !t.available {
                track.detail("Unavailable", Ink::Attention)
            } else {
                track
                    .detail(
                        t.byline.unwrap_or_else(|| format!("Track {index}")),
                        Ink::Soft,
                    )
                    .on_press(self.send(Transport::Choose(id)))
            };
            let mut line = row![track].align_y(Alignment::Center);
            if !current {
                let edit = |word: &'static str, icon, change| {
                    action(k, word)
                        .only_icon(icon)
                        .quiet()
                        .named(format!("{word} · track {index}"))
                        .on_press(self.send(change))
                };
                if t.available {
                    line = line.push(edit(
                        "Play next",
                        Icon::ListStart,
                        Transport::PlayNext(id),
                    ));
                }
                if let Some(prev) = before {
                    line = line.push(edit(
                        "Move up",
                        Icon::ArrowUp,
                        Transport::Earlier(id, prev),
                    ));
                }
                line = line.push(edit(
                    "Remove",
                    Icon::Minus,
                    Transport::Remove(id),
                ));
            }
            before = Some(id);
            rows = rows.push(line);
        }
        let max_height = (size.height - k.px(if video { 355. } else { 318. }))
            .max(k.px(110.));
        let list = scroll(
            k,
            container(rows).padding(iced::Padding::ZERO.right(k.px(12.))),
        )
        .id(LIST)
        .height(Length::Shrink);
        body.push(keyed(
            format!("queue-{start}"),
            container(list).max_height(max_height),
        ))
        .into()
    }
}
