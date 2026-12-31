//! A library editor can inspect local alternatives and preview a file
//! before any bytes leave this machine. Pinning never edits a media file.
use super::*;
use crate::domains::ui::artwork::files::{self, LocalImage};
use ferrex_player_kit::{
    Ink, Type, action, attention, label, loading, prose, scroll,
};
use iced::{
    Element, Length, Size,
    widget::{column, container, row},
};

#[derive(Clone, Copy)]
pub enum Input {
    Show,
    Pick,
    Choose(usize),
    Automatic,
    Apply,
    Cancel,
    Reload,
}

pub enum Event {
    Picked(Result<Option<LocalImage>, String>),
    Options(Result<MusicCovers, HistoryError>),
    Saved(Result<MusicCovers, HistoryError>),
}

#[derive(Clone)]
enum Preview {
    Local(LocalImage),
    Member(CoverMember),
    Automatic,
}

#[derive(Default)]
pub(super) struct Panel {
    pub visible: bool,
    current: Option<MusicCovers>,
    preview: Option<Preview>,
    error: Option<String>,
    changed: bool,
}

impl Panel {
    #[cfg(test)]
    pub(super) fn hint(&self) -> Option<MusicCoverHint> {
        self.current.as_ref().and_then(|options| options.hint)
    }

    pub(super) fn pictures(&self) -> impl Iterator<Item = &CatalogTitle> {
        self.current.iter().flat_map(|options| {
            options.candidates.iter().map(|item| &item.title)
        })
    }
}

pub(super) fn allowed(s: &Surface) -> bool {
    s.browser.enabled
        && s.detail.as_ref().is_some_and(|d| {
            s.session().is_some_and(|session| {
                session.can_edit_music_covers(&s.grant, &d.summary)
            })
        })
}

pub(super) fn act(s: &mut Surface, input: Input) -> Task<DomainMessage> {
    if matches!(input, Input::Cancel | Input::Reload) && s.editor.visible {
        if s.changing {
            return Task::none();
        }
        let refresh = s.editor.changed || matches!(input, Input::Reload);
        s.editor = Panel::default();
        s.busy = false;
        s.nav.refresh();
        if refresh {
            return s.on_route().unwrap_or_default();
        }
        return Task::batch([s.art(), s.inline.restore_offset()]);
    }
    if !allowed(s)
        || s.busy
        || !matches!(input, Input::Show) && !s.editor.visible
    {
        return Task::none();
    }
    let Some(title) = s.detail.as_ref().map(|d| d.summary.clone()) else {
        return Task::none();
    };
    let grant = s.grant.clone();
    let connection = s.connection.clone();
    s.editor.error = None;
    match input {
        Input::Automatic
            if s.editor
                .current
                .as_ref()
                .is_some_and(|v| v.source == MusicCoverSource::Manual) =>
        {
            s.editor.preview = Some(Preview::Automatic);
            return Task::none();
        }
        Input::Choose(index) => {
            s.editor.preview = s
                .editor
                .current
                .as_ref()
                .and_then(|v| v.candidates.get(index))
                .cloned()
                .map(Preview::Member);
            return Task::none();
        }
        Input::Pick if s.editor.current.is_some() => {}
        Input::Show => {
            s.editor = Panel {
                visible: true,
                ..Default::default()
            };
            s.notice = None;
        }
        Input::Apply if s.editor.preview.is_some() && !s.editor.changed => {}
        _ => return Task::none(),
    }
    s.nav.refresh();
    let token = s.token();
    s.reviewing = false;
    s.busy = true;
    s.changing = matches!(input, Input::Apply);
    let preview = s.editor.preview.clone();
    Task::perform(
        async move {
            match (input, preview) {
                (Input::Pick, _) => Event::Picked(files::pick().await),
                (Input::Apply, Some(preview)) => {
                    let edit = match &preview {
                        Preview::Local(file) => {
                            CoverEdit::Upload(file.id, &file.bytes)
                        }
                        Preview::Member(member) => CoverEdit::Member(member),
                        Preview::Automatic => CoverEdit::Automatic,
                    };
                    Event::Saved(
                        connection.edit_music_cover(&grant, &title, edit).await,
                    )
                }
                _ => Event::Options(
                    connection
                        .edit_music_cover(&grant, &title, CoverEdit::Inspect)
                        .await,
                ),
            }
        },
        move |event| msg(Message::EditCover(token, Arc::new(event))),
    )
}

pub(super) fn received(state: &mut State, event: &Event) -> DomainUpdateResult {
    let Some(s) = state.catalog.surface.as_mut().filter(|s| s.editor.visible)
    else {
        return none();
    };
    s.busy = false;
    s.changing = false;
    match event {
        Event::Picked(Ok(Some(file))) => {
            s.editor.preview = Some(Preview::Local(file.clone()))
        }
        Event::Picked(Ok(None)) => {}
        Event::Picked(Err(message)) => s.editor.error = Some(message.clone()),
        Event::Options(Ok(options)) => s.editor.current = Some(options.clone()),
        Event::Saved(Ok(_)) => {
            s.editor = Panel::default();
            let refresh = s.on_route().unwrap_or_default();
            feed::invalidate(&mut state.catalog);
            return done(refresh);
        }
        Event::Saved(Err(e)) | Event::Options(Err(e)) => {
            if matches!(
                e.failure,
                HistoryFailure::Reauthentication
                    | HistoryFailure::AccessDenied
                    | HistoryFailure::IdentityChanged
            ) {
                s.editor = Panel::default();
                return failure(state, e.clone());
            }
            let uncertain = matches!(event, Event::Saved(_))
                && e.delivery
                    == ferrex_player_api::history::Delivery::Uncertain;
            s.editor.changed = uncertain
                || matches!(
                    e.failure,
                    HistoryFailure::Conflict
                        | HistoryFailure::Missing
                        | HistoryFailure::Gone
                );
            let message = if uncertain {
                "The server didn’t confirm this change. Reload the cover before trying again."
            } else if s.editor.changed {
                "This selection is out of date. Reload the cover to see the current choices."
            } else if matches!(event, Event::Saved(_)) {
                "Couldn’t save this cover. Check the image and connection, then try again."
            } else {
                "Couldn’t load cover choices. Check your connection and try again."
            };
            s.editor.error = Some(message.into());
        }
    }
    done(s.art())
}

fn missing_help(hint: MusicCoverHint) -> &'static str {
    match hint {
        MusicCoverHint::Artist => {
            "Artist pictures can come from this artist’s albums or songs. You can also choose one here."
        }
        MusicCoverHint::ArchiveOff => {
            "No local cover was found. Cover Art Archive for Music is off in the server’s Experimental settings."
        }
        MusicCoverHint::AwaitScan => {
            "Run a Music scan or wait for the current scan to finish before checking automatic artwork."
        }
        MusicCoverHint::NeedsRelease => {
            "No exact release is available. Tag this edition or enable MusicBrainz matching for this Music library and scan again."
        }
        MusicCoverHint::CheckMatches => {
            "No edition is confirmed for the cover yet. After matching finishes, check Album matches in Review."
        }
        MusicCoverHint::Pending => {
            "This release is eligible for a Cover Art Archive lookup. Ferrex checks missing covers in the background."
        }
        MusicCoverHint::RetryLater => {
            "The archive did not return a usable image. Ferrex will wait before retrying. You can still choose a cover here."
        }
    }
}

pub(super) fn view<'a>(
    state: &'a State,
    s: &'a Surface,
    title: &'a CatalogTitle,
) -> Element<'a, UiMessage> {
    let k = &state.domains.ui.state.size_provider.kit();
    let send = |input| s.click(Action::EditCover(input));
    let panel = &s.editor;
    let edge = (state.window_size.width * 0.34).min(k.px(240.));
    let size = Size::new(edge, edge);
    let mut page = column![
        label(k, "Edit cover").size(Type::Statement).strong(),
        label(k, title.title.as_str()).lines(2).fill(),
    ]
    .spacing(k.px(14.))
    .width(Length::Fill)
    .max_width(k.px(920.));
    if let Some(message) = panel.error.as_deref() {
        page = page.push(attention(k, message, ""));
    }
    if let Some(current) = &panel.current {
        let source = match current.source {
            MusicCoverSource::Missing => "No cover",
            MusicCoverSource::Archive => "Cover Art Archive",
            MusicCoverSource::Library => "From the library",
            MusicCoverSource::Manual => "Chosen by a library manager",
        };
        let current_art = column![
            s.art_view(title, size),
            label(k, source).size(Type::Small).lines(2)
        ]
        .spacing(k.px(6.))
        .width(edge);
        let mut comparison = row![current_art].spacing(k.px(22.));
        let mut words = "Choose a JPEG, PNG or WebP file up to 8 MiB. You can preview it here before saving.";
        if let Some(preview) = &panel.preview {
            words = "Everyone with access to this library will see your selection. Scans keep it until you restore automatic artwork.";
            match preview {
                Preview::Member(member) => {
                    comparison = comparison.push(
                        column![
                            s.art_view(&member.title, size),
                            label(k, member.title.title.as_str())
                                .size(Type::Small)
                                .lines(2)
                        ]
                        .spacing(k.px(6.))
                        .width(edge),
                    );
                }
                Preview::Local(file) => {
                    let picture = iced::widget::image(file.preview.clone())
                        .content_fit(iced::ContentFit::Contain)
                        .width(edge)
                        .height(edge)
                        .border_radius(k.px(6.));
                    comparison = comparison.push(
                        column![
                            picture,
                            label(k, "New cover").size(Type::Small)
                        ]
                        .spacing(k.px(6.))
                        .width(edge),
                    );
                }
                Preview::Automatic => {
                    words = "Remove this choice for everyone and use the library’s automatic artwork. The cover may be empty if no image is available."
                }
            }
        }
        page = page.push(comparison.wrap());
        if panel.preview.is_none()
            && let Some(hint) = current.hint
        {
            page =
                page.push(prose(k, missing_help(hint), Type::Body, Ink::Text));
        }
        page = page.push(prose(k, words, Type::Small, Ink::Soft));
        let mut bar = row![].spacing(k.px(8.));
        if panel.preview.is_some() && !panel.changed {
            let save = if matches!(panel.preview, Some(Preview::Automatic)) {
                "Confirm restore"
            } else {
                "Save cover"
            };
            bar = bar.push(
                action(k, save)
                    .lead()
                    .id("catalog-cover-save")
                    .busy(s.changing)
                    .on_press_maybe((!s.busy).then(|| send(Input::Apply))),
            );
        }
        if !panel.changed {
            bar = bar.push(
                action(k, "Choose image…")
                    .id("catalog-cover-file")
                    .disabled(s.busy)
                    .on_press(send(Input::Pick)),
            );
            if current.source == MusicCoverSource::Manual
                && !matches!(panel.preview, Some(Preview::Automatic))
            {
                bar = bar.push(
                    action(k, "Restore automatic…")
                        .id("catalog-cover-restore")
                        .disabled(s.busy)
                        .on_press(send(Input::Automatic)),
                );
            }
        } else {
            bar = bar.push(
                action(k, "Reload cover")
                    .lead()
                    .on_press(send(Input::Reload)),
            );
        }
        bar = bar.push(
            action(k, "Cancel")
                .bare()
                .disabled(s.changing)
                .on_press(send(Input::Cancel)),
        );
        page = page.push(bar.wrap());
        if !current.candidates.is_empty() && !panel.changed {
            let small = Size::new(k.px(96.), k.px(96.));
            let pictures=row(current.candidates.iter().enumerate().map(|(index,member)|{
                let picked=matches!(&panel.preview,Some(Preview::Member(m)) if m.title.target==member.title.target);
                let button=action(k,member.title.title.as_str()).id(format!("cover-choice-{index}"))
                    .on(picked).disabled(s.busy).width(Length::Fill).on_press(send(Input::Choose(index)));
                column![iced::widget::button(s.art_view(&member.title,small)).style(iced::widget::button::text)
                    .on_press_maybe((!s.busy).then(||send(Input::Choose(index)))),
                    button].align_x(iced::Alignment::Center).width(k.px(142.)).spacing(k.px(4.)).into()
            })).spacing(k.px(12.)).wrap();
            page = page
                .push(
                    label(
                        k,
                        if title.kind == "music.release" {
                            "Other covers on this album"
                        } else {
                            "Covers from this artist"
                        },
                    )
                    .strong(),
                )
                .push(pictures);
        }
    } else if s.busy {
        page = page.push(loading(k, "Looking for covers…", ""));
    } else {
        page =
            page.push(action(k, "Reload cover").on_press(send(Input::Reload)));
    }
    let wash =
        artwork::wash(title.cover_path.as_ref().and_then(|p| s.covers.get(p)));
    let interior = container(page).padding(k.px(28.)).center_x(Length::Fill);
    container(scroll(k, interior))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style::default().background(wash))
        .into()
}
