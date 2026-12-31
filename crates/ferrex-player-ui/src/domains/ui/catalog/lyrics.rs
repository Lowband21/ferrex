//! Same lyric navigation and source-clock highlighting on streams and
//! downloads. Manual reading never moves the decoder until a line is chosen.
use super::*;
use iced::{
    Element,
    widget::{button, column, row, scrollable, text},
};

const PAGE: usize = 24;

#[derive(Clone, Copy)]
pub enum LyricAction {
    Language,
    Follow,
    Browse(usize),
    Seek(u32),
}

#[derive(Default)]
pub(super) struct Reader {
    pub(super) sheet: u32,
    page: Option<usize>,
    saving: Option<Uuid>,
    failed: bool,
}

impl Reader {
    pub(super) fn timed(&self, notes: &CatalogNotes) -> bool {
        notes
            .lyric_sheet(self.sheet)
            .and_then(|s| s.lines.first())
            .is_some_and(|l| l.at_ms.is_some())
    }

    pub(super) fn save_label(&self) -> &'static str {
        if self.saving.is_some() {
            "Saving…"
        } else if self.failed {
            "Retry saving timing"
        } else {
            "Save timing"
        }
    }

    pub(super) fn can_save(&self) -> bool {
        self.saving.is_none()
    }

    pub(super) fn act(
        &mut self,
        notes: &CatalogNotes,
        sheet: u32,
        action: LyricAction,
        offset: i32,
    ) -> Option<u64> {
        if self.sheet != sheet {
            return None;
        }
        let lines = notes.lyric_sheet(sheet)?;
        match action {
            LyricAction::Language => {
                self.sheet =
                    (sheet + 1) % (notes.lyric_tracks.len() as u32 + 1);
                self.page = None;
            }
            LyricAction::Follow => self.page = None,
            LyricAction::Browse(page) => {
                if page < lines.lines.len().div_ceil(PAGE) {
                    self.page = Some(page);
                }
            }
            LyricAction::Seek(index) => {
                let position = lines.seek_to(index as usize, offset)?;
                self.page = None;
                return Some(position);
            }
        }
        None
    }

    /// The player scrolls the page. Keep line seeking and word highlights
    /// on the same source clock as the other readers.
    pub(super) fn desktop<'a>(
        &self,
        k: &ferrex_player_kit::Kit,
        notes: &'a CatalogNotes,
        cue: &CatalogCue,
        send: impl Fn(LyricAction) -> DomainMessage,
    ) -> Option<Element<'a, DomainMessage>> {
        use ferrex_player_kit::{
            Icon, Ink, Type, action, label, paint::Paint, press, prose, tone,
        };
        let lines = &notes.lyric_sheet(self.sheet)?.lines;
        let timed = lines.first()?.at_ms.is_some();
        let focus = cue.line.unwrap_or_default() as usize;
        let mut header =
            row![].spacing(k.px(6.)).align_y(iced::Alignment::Center);
        if !notes.lyric_tracks.is_empty() {
            header = header.push(
                action(k, notes.lyric_label(self.sheet))
                    .icon(Icon::Languages)
                    .quiet()
                    .on_press(send(LyricAction::Language)),
            );
        }
        let page = self.page.or((!timed).then_some(0));
        let (first, count) = if let Some(i) = page {
            let pages = lines.len().div_ceil(PAGE);
            if timed {
                header = header.push(
                    action(k, "Follow along")
                        .bare()
                        .on_press(send(LyricAction::Follow)),
                );
            }
            if pages > 1 {
                header = header
                    .push(
                        action(k, "Earlier lines")
                            .only_icon(Icon::ChevronLeft)
                            .on_press_maybe(
                                i.checked_sub(1)
                                    .map(|i| send(LyricAction::Browse(i))),
                            ),
                    )
                    .push(
                        label(k, format!("{} / {pages}", i + 1)).ink(Ink::Soft),
                    )
                    .push(
                        action(k, "Later lines")
                            .only_icon(Icon::ChevronRight)
                            .on_press_maybe(
                                (i + 1 < pages)
                                    .then(|| send(LyricAction::Browse(i + 1))),
                            ),
                    );
            }
            (i * PAGE, PAGE)
        } else {
            if lines.len() > 5 {
                header = header.push(
                    action(k, "Browse lyrics")
                        .bare()
                        .icon(Icon::Mic)
                        .on_press(send(LyricAction::Browse(focus / PAGE))),
                );
            }
            (
                focus.saturating_sub(2).min(lines.len().saturating_sub(5)),
                5,
            )
        };
        let mut body = column![header.wrap()].spacing(k.px(4.));
        for (index, line) in lines.iter().enumerate().skip(first).take(count) {
            if !timed {
                body = body.push(prose(
                    k,
                    line.text.as_str(),
                    Type::Heading,
                    Ink::Soft,
                ));
                continue;
            }
            let active = cue.line == Some(index as u32);
            let content: Element<'a, DomainMessage> = if active
                && !cue.word.is_empty()
            {
                let spans: Vec<iced::widget::text::Span<'a, (), iced::Font>> = vec![
                    iced::widget::span(cue.prior.clone()),
                    iced::widget::span(cue.word.clone()).color(k.mark()),
                    iced::widget::span(cue.rest.clone()),
                ];
                iced::widget::rich_text(spans)
                    .size(k.px(22.))
                    .color(k.ink(Ink::Text))
                    .into()
            } else {
                prose(
                    k,
                    line.text.as_str(),
                    if active { Type::Title } else { Type::Heading },
                    if active { Ink::Live } else { Ink::Soft },
                )
                .into()
            };
            body = body.push(
                press(k, content, |status| {
                    if status.hovered {
                        Paint::fill(tone::hover())
                    } else {
                        Paint::none()
                    }
                })
                .padding(k.pad(5., 8.))
                .width(iced::Length::Fill)
                .named(format!("Seek to line {}", index + 1))
                .on_press(send(LyricAction::Seek(index as u32))),
            );
        }
        Some(body.into())
    }

    pub(super) fn view<'a>(
        &self,
        notes: &'a CatalogNotes,
        cue: &CatalogCue,
        send: impl Fn(LyricAction) -> DomainMessage,
    ) -> Option<Element<'a, DomainMessage>> {
        let lyrics = notes.lyric_sheet(self.sheet)?;
        let timed = lyrics.lines.first()?.at_ms.is_some();
        let focus = cue.line.unwrap_or(0) as usize;
        let mut header = row![].spacing(6);
        if !notes.lyric_tracks.is_empty() {
            header = header.push(
                button(text(format!(
                    "Language · {}",
                    notes.lyric_label(self.sheet)
                )))
                .on_press(send(LyricAction::Language)),
            );
        }
        if !timed {
            let words = lyrics
                .lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            return Some(
                column![header, scrollable(text(words).size(18)).height(210)]
                    .spacing(6)
                    .into(),
            );
        }
        let (first, count) = if let Some(page) = self.page {
            let pages = lyrics.lines.len().div_ceil(PAGE);
            header = header
                .push(
                    button("Follow along").on_press(send(LyricAction::Follow)),
                )
                .push(button("Earlier lines").on_press_maybe(
                    page.checked_sub(1).map(|p| send(LyricAction::Browse(p))),
                ))
                .push(text(format!("{} / {}", page + 1, pages)))
                .push(
                    button("Later lines").on_press_maybe(
                        (page + 1 < pages)
                            .then(|| send(LyricAction::Browse(page + 1))),
                    ),
                );
            (page * PAGE, PAGE)
        } else {
            if lyrics.lines.len() > 5 {
                header = header.push(
                    button("Browse lyrics")
                        .on_press(send(LyricAction::Browse(focus / PAGE))),
                );
            }
            (
                focus
                    .saturating_sub(2)
                    .min(lyrics.lines.len().saturating_sub(5)),
                5,
            )
        };
        let mut words = column![].spacing(3);
        for (index, line) in
            lyrics.lines.iter().enumerate().skip(first).take(count)
        {
            let active = cue.line == Some(index as u32);
            let label: Element<'a, DomainMessage> = if active
                && !cue.word.is_empty()
            {
                let spans: Vec<iced::widget::text::Span<'a, (), iced::Font>> = vec![
                    iced::widget::span(cue.prior.clone()),
                    iced::widget::span(cue.word.clone())
                        .color(crate::domains::ui::theme::design_accent()),
                    iced::widget::span(cue.rest.clone()),
                ];
                iced::widget::rich_text(spans).size(23).into()
            } else {
                text(&line.text).size(if active { 23 } else { 17 }).into()
            };
            words = words.push(
                button(label)
                    .on_press(send(LyricAction::Seek(index as u32)))
                    .style(crate::domains::ui::theme::Button::Text.style()),
            );
        }
        let body: Element<'a, DomainMessage> = if self.page.is_some() {
            scrollable(words).height(210).into()
        } else {
            words.into()
        };
        Some(column![header, body].spacing(6).into())
    }
}

/// This request changes only the current viewer. The ordinary detail
/// request would rebuild navigation and could detach the playing queue.
pub(super) fn save(surface: &mut Surface) -> DomainUpdateResult {
    let Some(detail) = surface
        .detail
        .as_ref()
        .filter(|d| d.summary.kind == "music.recording")
    else {
        return none();
    };
    let Some(viewer) = detail
        .media
        .as_ref()
        .filter(|n| n.lyrics.is_some() && !n.video)
        .and_then(|n| n.viewer.as_ref())
    else {
        return none();
    };
    let reader = &surface.sequence.lyrics;
    let value = surface.sequence.adjustment;
    if !reader.can_save() || value == viewer.lyric_offset_ms {
        return none();
    }
    let Some(call) = surface.session().and_then(|s| {
        s.edit_viewer(
            &detail.summary.target,
            viewer.revision,
            viewer.favorite,
            viewer.rating,
            value,
            viewer.dialogue.clone(),
        )
        .ok()
    }) else {
        return none();
    };
    let id = Uuid::new_v4();
    let visit = surface.token();
    let connection = surface.connection.clone();
    surface.sequence.lyrics.saving = Some(id);
    done(Task::perform(
        async move { connection.exchange(&call).await },
        move |reply| msg(Message::TimingSaved(visit, id, Box::new(reply))),
    ))
}

pub(super) fn saved(
    state: &mut State,
    visit: Visit,
    id: Uuid,
    answer: Result<CatalogAnswer, HistoryError>,
) -> DomainUpdateResult {
    if !state.catalog.output().is_some_and(|s| {
        s.current(state)
            && s.token() == visit
            && s.sequence.lyrics.saving == Some(id)
    }) {
        return none();
    }
    if answer.as_ref().is_err_and(|e| {
        matches!(
            e.failure,
            HistoryFailure::AccessDenied
                | HistoryFailure::Reauthentication
                | HistoryFailure::IdentityChanged
                | HistoryFailure::Gone
                | HistoryFailure::Missing
        )
    }) {
        return done(playback::revoke(state));
    }
    let Some(output) = state.catalog.output_mut() else {
        return none();
    };
    let reader = &mut output.sequence.lyrics;
    reader.saving = None;
    reader.failed = true;
    if let Ok(CatalogAnswer {
        data: CatalogData::Detail(saved),
        ..
    }) = answer
        && let Some(detail) = output.detail.as_mut()
        && saved.summary.target == detail.summary.target
        && let Some(new) = saved.media.and_then(|notes| notes.viewer)
        && let Some(current) = detail
            .media
            .as_mut()
            .and_then(|notes| notes.viewer.as_mut())
        && new.revision >= current.revision
    {
        *current = new;
        reader.failed = false;
    }
    none()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_lyric_follow_changes_only_on_valid_actions() {
        let sheet = Lyrics {
            offset_ms: 100,
            lines: (0..40)
                .map(|i| LyricLine {
                    at_ms: Some(1000 * i),
                    text: format!("Test {i}"),
                    words: vec![],
                })
                .collect(),
        };
        let mut reader = Reader::default();
        let mut notes = CatalogNotes {
            lyrics: Some(sheet.clone()),
            ..Default::default()
        };
        notes.lyric_tracks.push(LyricTrack {
            language: "en".into(),
            sheet,
        });
        assert_eq!(reader.act(&notes, 0, LyricAction::Browse(1), 0), None);
        assert_eq!(reader.page, Some(1));
        assert_eq!(reader.act(&notes, 0, LyricAction::Seek(50), 0), None);
        assert_eq!(reader.page, Some(1));
        assert_eq!(
            reader.act(&notes, 0, LyricAction::Seek(24), -50),
            Some(23950)
        );
        assert_eq!(reader.page, None);
        assert_eq!(reader.act(&notes, 0, LyricAction::Language, 0), None);
        assert_eq!(reader.sheet, 1);
        assert_eq!(reader.act(&notes, 0, LyricAction::Seek(3), 0), None);
        assert_eq!(reader.act(&notes, 1, LyricAction::Browse(2), 0), None);
        assert_eq!(reader.page, None);
        reader.act(&notes, 1, LyricAction::Browse(0), 0);
        reader.act(&notes, 1, LyricAction::Follow, 0);
        assert_eq!(reader.page, None);
    }
}
