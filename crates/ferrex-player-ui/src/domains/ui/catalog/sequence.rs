//! A running order contains display hints only. The selected row always
//! passes through the ordinary detail, open, lease and position workflow.
use super::*;
use crate::domains::player::{messages::PlayerMessage, update::update_player};
use iced::{
    Element, Length,
    widget::{Space, Stack, button, column, container, row, scrollable, text},
};

#[derive(Clone)]
pub enum Transport {
    Step(bool),
    Choose(u64),
    Remove(u64),
    Earlier(u64, u64),
    Shuffle,
    Repeat,
    Panel,
    Minimize,
    Expand,
    Pause,
    Stop,
    Offset(i32),
    Line(u32),
    Index(u16),
    Skip,
    Alternative(String),
}

#[derive(Default)]
pub(super) struct Program {
    pub(super) lineup: CatalogLineup,
    pub(super) next: Option<CatalogTarget>,
    pub(super) probing: Option<(Uuid, u64)>,
    pub(super) prepared: Option<(u64, Arc<dock::Continuation>)>,
    pub(super) seek: Option<u64>,
    pub(super) adjustment: i32,
    expanded: bool,
    pub(super) spectrum: bool,
    pub(super) gain: ferrex_player_playback::contract::MusicGain,
}

impl Program {
    pub(super) fn reset_order(&mut self) {
        *self = Self {
            gain: self.gain,
            spectrum: self.spectrum,
            ..Self::default()
        };
    }

    pub(super) fn take_prepared(
        &mut self,
        target: &CatalogTarget,
    ) -> Option<Arc<dock::Continuation>> {
        let (slot, next) = self.prepared.take()?;
        let current = self.lineup.current()?;
        (slot == current.number
            && &current.title.target == target
            && &next.detail.summary.target == target
            && next.prepared.fresh())
        .then_some(next)
    }

    pub(super) fn take_position(&mut self) -> Option<u64> {
        self.seek.take()
    }

    pub(super) fn completed(&mut self) {
        if self.next.is_none() {
            self.next = self.lineup.advance(false, true);
        }
    }

    pub(super) fn start_at(
        &mut self,
        page: &CatalogPage,
        item: &str,
        route: &CatalogRoute,
    ) {
        if !matches!(route, CatalogRoute::Children { .. })
            && !page
                .titles
                .iter()
                .all(|title| title.kind == "music.recording")
        {
            return;
        }
        let Some(i) = page
            .titles
            .iter()
            .position(|title| title.target.item == item)
        else {
            return;
        };
        if self.lineup.insert(page.titles.clone(), false)
            && self.lineup.choose(i as u64 + 1).is_none()
        {
            self.lineup = Default::default();
        }
    }
}

pub(super) fn preferred(
    detail: &CatalogDetail,
) -> Option<(&'static str, &'static str)> {
    let code = ferrex_presentation::dialogue::primary_order(
        &detail.orderings,
        detail
            .media
            .as_ref()
            .and_then(|m| m.viewer.as_ref()?.watch_order.as_deref()),
    )?;
    [
        ("album", "Play album"),
        ("story", "Play in story order"),
        ("disc", "Play in disc order"),
        ("release", "Play in release order"),
        ("broadcast", "Play in broadcast order"),
        ("chronological", "Play in chronological order"),
        ("episode", "Play season"),
        ("absolute", "Play in absolute order"),
        ("songs", "Play songs"),
        ("videos", "Play videos"),
        ("music_videos", "Play videos"),
    ]
    .into_iter()
    .find(|(scheme, _)| *scheme == code)
}

pub(super) fn begin(
    s: &mut Surface,
    scheme: &'static str,
) -> Option<Task<DomainMessage>> {
    load_order(s, scheme, None)
}

pub(super) fn load_order(
    s: &mut Surface,
    scheme: &'static str,
    insert: Option<(Visit, bool)>,
) -> Option<Task<DomainMessage>> {
    let detail = s.detail.as_ref()?;
    let target = &detail.summary.target;
    let station =
        scheme == "radio" && detail.summary.kind.starts_with("music.");
    let first = if station {
        s.session()?
            .browse(&target.library, "radio", &target.item)
            .ok()?
    } else {
        if !detail.orderings.iter().any(|o| o == scheme) {
            return None;
        }
        s.session()?.children(target, scheme.to_owned()).ok()?
    };
    let connection = s.connection.clone();
    s.nav.refresh();
    s.reviewing = false;
    s.busy = true;
    s.notice = None;
    let token = s.token();
    Some(Task::perform(
        async move {
            let mut order = CatalogLineup::default();
            let mut cursor = Some(first);
            while let Some(call) = cursor.take() {
                let result = connection.exchange(&call).await.ok()?;
                let titles = match result.data {
                    CatalogData::Page(page) if station => page.titles,
                    CatalogData::Children(children) if !station => {
                        children.page?.titles
                    }
                    _ => return None,
                };
                if !order.insert(titles, false) {
                    return None;
                }
                cursor = result.next;
            }
            let first = order.current()?;
            if !first.title.available {
                order.advance(false, false)?;
            }
            Some(Arc::new(order))
        },
        move |result| {
            msg(match insert {
                Some((output, next)) => {
                    Message::Insert(token, output, next, result)
                }
                None => Message::Ordered(token, result),
            })
        },
    ))
}

pub(super) fn loaded(
    s: &mut Surface,
    rows: Option<Arc<CatalogLineup>>,
) -> Option<Task<DomainMessage>> {
    let Some(order) = rows else {
        s.notice = Some("This order could not be loaded. Check availability or choose a smaller selection.".into());
        return None;
    };
    let Some(target) = order.current().map(|v| v.title.target.clone()) else {
        return None;
    };
    s.sequence = Program {
        lineup: Arc::unwrap_or_clone(order),
        spectrum: s.sequence.spectrum,
        gain: s.sequence.gain,
        ..Default::default()
    };
    let task = s.visit(CatalogRoute::Detail {
        library: target.library,
        item: target.item,
    })?;
    s.play_on_open = true;
    Some(task)
}

/// Do not run a queued transition until the prior decoder is idle, its
/// position is acknowledged, and the same library is still on screen.
pub(super) fn resume(s: &mut Surface) -> Option<Task<DomainMessage>> {
    let target = s.sequence.next.take()?;
    if s.selected()?.id != target.library
        || !matches!(s.nav.visit().route, CatalogRoute::Detail { .. })
    {
        s.sequence = Default::default();
        return None;
    }
    s.nav.back(s.nav.visit().serial)?;
    let preloaded = s.sequence.take_prepared(&target);
    let task = s.visit(CatalogRoute::Detail {
        library: target.library,
        item: target.item,
    })?;
    s.sequence.adjustment = 0;
    if let Some(next) = preloaded {
        // The request created by visit has not run. Its validated result and
        // first range are already here for this exact occurrence.
        s.detail = Some(next.detail.clone());
        s.replay = true;
        s.busy = true;
        return Some(Task::batch([
            s.art(),
            Task::done(msg(Message::Ready(
                s.token(),
                Some(next.prepared.clone()),
            ))),
        ]));
    }
    s.play_on_open = true;
    Some(task)
}

pub(super) fn clock(state: &State) -> Option<u64> {
    let player = &state.domains.player.state;
    let sample = player.playback_snapshot()?;
    if sample.generation != player.playback_generation
        || sample.last_position_sequence.is_none()
        || player.dragging
        || player.seeking
    {
        return None;
    }
    u64::try_from(sample.position.as_millis()).ok()
}

pub(super) fn transport(
    state: &mut State,
    control: Transport,
) -> DomainUpdateResult {
    let at = clock(state);
    let Some(s) = state.catalog.output_mut().filter(|s| s.is_collection())
    else {
        return none();
    };
    let Some(detail) = s.detail.as_ref() else {
        return none();
    };
    let notes = detail.media.as_ref();
    let program = &mut s.sequence;
    let list = &mut program.lineup;
    let seek = |state: &mut State, ms: Option<u64>| {
        let Some(ms) = ms else { return none() };
        update_player(state, PlayerMessage::SeekTo(Duration::from_millis(ms)))
    };
    let target = match control {
        Transport::Minimize => return dock::minimize(state),
        Transport::Expand => return dock::expand(state),
        Transport::Pause => {
            return update_player(state, PlayerMessage::PlayPause);
        }
        Transport::Stop => {
            return update_player(state, PlayerMessage::NavigateBack);
        }
        Transport::Panel => {
            program.expanded = !program.expanded;
            return none();
        }
        Transport::Offset(step) => {
            program.adjustment = if step == 0 {
                0
            } else {
                (program.adjustment + step).clamp(-30000, 30000)
            };
            return none();
        }
        Transport::Index(number) => {
            let to = notes
                .and_then(|m| m.cue_tracks.iter().find(|t| t.number == number))
                .map(|t| t.start_ms);
            return seek(state, to);
        }
        Transport::Line(line) => {
            let to = notes
                .and_then(|m| m.lyrics.as_ref())
                .and_then(|l| l.seek_to(line as usize, program.adjustment));
            return seek(state, to);
        }
        Transport::Skip => {
            let to = notes
                .zip(at)
                .and_then(|(n, at)| n.cue(at, program.adjustment).skip)
                .map(|m| m.end_ms);
            return seek(state, to);
        }
        Transport::Step(previous) => list.advance(previous, false),
        Transport::Choose(slot) => list.choose(slot),
        Transport::Remove(slot) => {
            list.remove(slot);
            return none();
        }
        Transport::Earlier(slot, before) => {
            list.move_before(slot, before);
            return none();
        }
        Transport::Shuffle => {
            list.shuffle(Uuid::new_v4().as_u128() as u64);
            return none();
        }
        Transport::Repeat => {
            list.cycle();
            return none();
        }
        Transport::Alternative(item) => {
            let Some(alternate) =
                notes.and_then(|m| m.related.iter().find(|r| r.item == item))
            else {
                return none();
            };
            program.seek = Some(list.switch_time(
                &detail.summary.target,
                alternate,
                at.unwrap_or_default(),
            ));
            Some(CatalogTarget {
                library: detail.summary.target.library.clone(),
                item,
            })
        }
    };
    let Some(target) = target else { return none() };
    program.next = Some(target);
    update_player(state, PlayerMessage::NavigateBack)
}

pub(crate) fn overlay<'a>(
    state: &'a State,
    base: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    if state.catalog.downloads.reader.is_some() {
        return downloads::overlay(state, base);
    }
    let Some(s) = state
        .catalog
        .output()
        .filter(|s| s.current(state) && s.is_collection() && plays(state))
    else {
        return base;
    };
    let Some(detail) = &s.detail else { return base };
    let program = &s.sequence;
    let at = clock(state);
    let now = detail
        .media
        .as_ref()
        .zip(at)
        .map(|(n, t)| n.cue(t, program.adjustment))
        .unwrap_or_default();
    let send = |action| msg(Message::Transport(s.token(), action));
    let mut section = column![].spacing(10);
    let audio = detail.summary.kind == "music.recording"
        && detail.media.as_ref().is_some_and(|n| !n.video);
    if audio {
        section = section.push(text(&detail.summary.title).size(27));
        if let Some(media) = detail.media.as_ref() {
            let quality = s.audio_kbps.map_or_else(
                || media.quality.clone(),
                |rate| format!("AAC · stereo · {rate} kbps"),
            );
            section = section.push(
                text(
                    [media.artists.join(" · "), quality]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join("   "),
                )
                .size(17),
            );
        }
    }
    let cursor = program.lineup.window(0, 0);
    let mut buttons = row![].spacing(6);
    let mut shown = audio;
    if audio {
        buttons = buttons
            .push(button("Keep listening").on_press(send(Transport::Minimize)));
    }
    if cursor.total > 0 {
        shown = true;
        buttons = buttons
            .push(button("Previous").on_press(send(Transport::Step(true))))
            .push(
                button(text(format!(
                    "{} / {}",
                    cursor.index + 1,
                    cursor.total
                )))
                .on_press(send(Transport::Panel)),
            )
            .push(button("Next").on_press(send(Transport::Step(false))))
            .push(
                button(if cursor.shuffled {
                    "Restore order"
                } else {
                    "Shuffle"
                })
                .on_press(send(Transport::Shuffle)),
            )
            .push(
                button(match cursor.repeat {
                    CatalogRepeat::Off => "Repeat off",
                    CatalogRepeat::All => "Repeat all",
                    CatalogRepeat::One => "Repeat one",
                })
                .on_press(send(Transport::Repeat)),
            );
    }
    if let Some(skip) = &now.skip {
        shown = true;
        let label = match skip.kind {
            MarkerKind::Opening => "Skip opening",
            MarkerKind::Ending => "Skip ending",
            _ => "Skip recap",
        };
        buttons = buttons.push(button(label).on_press(send(Transport::Skip)));
    }
    if let Some(link) = detail.media.as_ref().and_then(|n| n.related.first()) {
        shown = true;
        let label = match (link.video, link.same_timeline) {
            (_, true) if detail.summary.kind == "tv.episode" => {
                "Switch version here"
            }
            (_, false) if detail.summary.kind == "tv.episode" => {
                "Start other version"
            }
            (true, true) => "Watch here",
            (false, true) => "Listen here",
            (true, false) => "Start video cut",
            (false, false) => "Start recording",
        };
        buttons = buttons.push(
            button(label)
                .on_press(send(Transport::Alternative(link.item.clone()))),
        );
    }
    if !shown {
        return base;
    }
    section = section.push(buttons.wrap());
    if let Some(tracks) = detail
        .media
        .as_ref()
        .map(|m| &m.cue_tracks)
        .filter(|v| !v.is_empty())
    {
        let mut indexes = row![].spacing(6);
        for (i, track) in tracks.iter().enumerate() {
            let active = if now.track == Some(i as u32) {
                "▶ "
            } else {
                ""
            };
            let label = format!("{active}{} · {}", track.number, track.title);
            indexes = indexes.push(
                button(text(label))
                    .on_press(send(Transport::Index(track.number))),
            );
        }
        section = section.push(iced::widget::scrollable(indexes).direction(
            iced::widget::scrollable::Direction::Horizontal(Default::default()),
        ));
    }
    if program.expanded {
        let mut list = column![].spacing(4);
        let mut before = None;
        for item in program
            .lineup
            .window(cursor.index.saturating_sub(15), 60)
            .rows
        {
            let n = item.number;
            let mut line = row![].spacing(6);
            if Some(n) == cursor.current {
                line = line.push(
                    text(format!("Playing · {}", item.title.title))
                        .width(Length::Fill),
                );
            } else {
                line = line.push(
                    button(text(item.title.title))
                        .width(Length::Fill)
                        .on_press_maybe(
                            item.title
                                .available
                                .then(|| send(Transport::Choose(n))),
                        ),
                );
                if let Some(prev) = before {
                    line = line.push(
                        button("Up")
                            .on_press(send(Transport::Earlier(n, prev))),
                    );
                }
                line = line.push(
                    button("Remove").on_press(send(Transport::Remove(n))),
                );
            }
            before = Some(n);
            list = list.push(line);
        }
        section = section.push(scrollable(list).height(210));
    } else if audio
        && !program.spectrum
        && let Some(lyrics) =
            detail.media.as_ref().and_then(|n| n.lyrics.as_ref())
    {
        if lyrics.lines.first().is_some_and(|l| l.at_ms.is_some()) {
            let focus = now.line.unwrap_or_default() as usize;
            for (i, line) in lyrics
                .lines
                .iter()
                .enumerate()
                .skip(focus.saturating_sub(2))
                .take(5)
            {
                let active = now.line == Some(i as u32);
                let words: Element<'_, DomainMessage> = if active
                    && !now.word.is_empty()
                {
                    let spans: Vec<
                        iced::widget::text::Span<'_, (), iced::Font>,
                    > = vec![
                        iced::widget::span(now.prior.clone()),
                        iced::widget::span(now.word.clone())
                            .color(crate::domains::ui::theme::design_accent()),
                        iced::widget::span(now.rest.clone()),
                    ];
                    iced::widget::rich_text(spans).size(23).into()
                } else {
                    text(&line.text).size(if active { 23 } else { 17 }).into()
                };
                section = section.push(
                    button(words)
                        .on_press(send(Transport::Line(i as u32)))
                        .style(crate::domains::ui::theme::Button::Text.style()),
                );
            }
            section = section.push(
                row![
                    button("Later").on_press(send(Transport::Offset(-100))),
                    button(text(format!("{} ms", program.adjustment)))
                        .on_press(send(Transport::Offset(0))),
                    button("Earlier").on_press(send(Transport::Offset(100))),
                ]
                .spacing(6),
            );
        } else {
            let words = lyrics
                .lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            section = section.push(scrollable(text(words)).height(210));
        }
    }
    let inset = if audio { 66.0 } else { 18.0 };
    if audio
        && !program.expanded
        && !program.spectrum
        && detail.media.as_ref().is_none_or(|m| m.lyrics.is_none())
        && let Some(cover) = detail
            .summary
            .cover_path
            .as_ref()
            .and_then(|path| s.covers.get(path))
    {
        section = section.push(
            image(cover.clone())
                .width(280)
                .height(280)
                .content_fit(iced::ContentFit::Contain),
        );
    }
    let layer = column![
        Space::new().height(inset),
        container(section)
            .padding(16)
            .max_width(760)
            .style(iced::widget::container::dark)
    ];
    Stack::new()
        .push(base)
        .push(container(layer).padding(16).center_x(Length::Fill))
        .into()
}
