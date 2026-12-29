//! Preview-only connected assisted-curation story, using production media views.

mod input;

use ferrex_model::MovieID;
use iced::{
    Element, Length, Task, Theme,
    widget::{
        Column, Row, Space, button, column, container, row, scrollable, text,
        text_input,
    },
};

use ferrex_player_ui::{
    common::messages::DomainMessage,
    domains::ui::{
        messages::UiMessage,
        shell_ui::UiShellMessage,
        views::{
            grid::cards::movie_reference_card_with_state,
            virtual_carousel::types::CarouselKey,
        },
    },
    infra::design_preview::{
        DesignPreviewMessage,
        curation::{
            Action, Effect, FeedbackReason, FeedbackScope, FocusTarget, Route,
            Session, Surface,
        },
    },
    state::State,
};

fn message(action: Action) -> DomainMessage {
    DomainMessage::DesignPreview(DesignPreviewMessage::Curation(action))
}

fn surface_id(surface: Surface) -> &'static str {
    match surface {
        Surface::Candidates => "assisted-curation-candidates",
        Surface::Library => "assisted-curation-library",
    }
}

fn restore_scroll(
    surface: Surface,
    y: f32,
    generation: u64,
    epoch: u64,
) -> Task<DomainMessage> {
    use iced::advanced::widget::{operate, operation};
    operate(operation::scope(
        input::root_id(generation, epoch),
        operation::scrollable::scroll_to(
            iced::widget::Id::from(surface_id(surface)),
            iced::widget::scrollable::AbsoluteOffset {
                x: Some(0.0),
                y: Some(y),
            },
        ),
    ))
}

/// Reopen only a bounded, validated fixture session from explicit capture data.
/// This is a review checkpoint, not user-session autosave or server persistence.
pub(crate) fn load_checkpoint(
    path: &std::path::Path,
) -> Result<Session, String> {
    let metadata =
        std::fs::metadata(path).map_err(|error| error.to_string())?;
    if metadata.len() > 1_048_576 {
        return Err("checkpoint exceeds 1 MiB".into());
    }
    let value: serde_json::Value = serde_json::from_slice(
        &std::fs::read(path).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    let preview = value.get("design_preview").unwrap_or(&value);
    if preview.get("scenario").and_then(|value| value.as_str())
        != Some("DesktopAssistedCuration")
    {
        return Err("capture is not the assisted-curation fixture".into());
    }
    let mut session: Session = serde_json::from_value(
        preview
            .get("assisted_curation")
            .cloned()
            .ok_or("missing session")?,
    )
    .map_err(|error| error.to_string())?;
    let catalog = crate::app::presets::curation_catalog();
    let valid_id = |id: &MovieID| catalog.iter().any(|title| title.id == *id);
    let valid_choices =
        |choices: &ferrex_player_ui::infra::design_preview::curation::Choices| {
            [
                &choices.references,
                &choices.saved,
                &choices.skipped,
                &choices.disliked,
            ]
            .iter()
            .all(|values| values.len() <= catalog.len())
                && choices
                    .references
                    .iter()
                    .chain(&choices.saved)
                    .chain(&choices.skipped)
                    .chain(&choices.disliked)
                    .all(valid_id)
                && choices.excluded_directions.iter().all(|direction| {
                    catalog.iter().any(|title| title.direction == *direction)
                })
        };
    if !valid_choices(&session.choices)
        || !session.proposed.iter().all(valid_id)
        || session.proposed.len() > catalog.len()
        || session.revision > u64::MAX / 2
        || session.next_request > u64::MAX / 2
        || session.keyboard.epoch > u64::MAX / 2
        || [&session.keyboard.target, &session.keyboard.detail_return, &session.keyboard.library_return,
            &session.keyboard.feedback_return, &session.keyboard.away_return].iter().filter_map(|target| target.as_ref()).any(|target| {
                target.media_id().is_some_and(|id| !valid_id(&id)) || matches!(target, FocusTarget::RemoveDirection(direction) if !catalog.iter().any(|title| title.direction == *direction))
            })
        || session.query.len() > 512
        || session.history.len() > 256
        || !session
            .history
            .iter()
            .all(|change| valid_choices(&change.before))
        || session
            .feedback
            .as_ref()
            .is_some_and(|draft| !valid_id(&draft.target))
        || matches!(session.route, Route::Detail(id) if !valid_id(&id))
        || [session.candidates_scroll_y, session.library_scroll_y]
            .iter()
            .any(|y| !y.is_finite() || *y < 0.0)
    {
        return Err("checkpoint references unsupported fixture data".into());
    }
    session.catalog = catalog;
    session.pending = None;
    session.notice = "Restored review checkpoint. Saved members remain local; unfinished requests were discarded.".into();
    Ok(session)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_preserves_choices_but_drops_pending_work_and_rejects_unknown_media()
     {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.json");
        let mut session = Session::new(crate::app::presets::curation_catalog());
        let id = session.catalog[1].id;
        session.update(Action::Save(id));
        session.update(Action::FindMore { fail: false });
        assert!(session.pending.is_some());
        let write = |session: &Session| {
            std::fs::write(&path, serde_json::to_vec(&serde_json::json!({
            "design_preview": {"scenario": "DesktopAssistedCuration", "assisted_curation": session}
        })).unwrap()).unwrap()
        };
        write(&session);
        let restored = load_checkpoint(&path).unwrap();
        assert_eq!(restored.id, session.id);
        assert_eq!(restored.choices, session.choices);
        assert!(restored.pending.is_none());
        session.library_scroll_y = -1.0;
        write(&session);
        assert!(load_checkpoint(&path).is_err());
        session.library_scroll_y = 0.0;
        write(&session);
        // Previously captured review checkpoints had one candidate scroll field.
        let mut legacy: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let legacy_session = legacy["design_preview"]["assisted_curation"]
            .as_object_mut()
            .unwrap();
        legacy_session.remove("candidates_scroll_y");
        legacy_session.remove("library_scroll_y");
        legacy_session.remove("detail_origin");
        legacy_session.insert("scroll_y".into(), serde_json::json!(42.0));
        std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let legacy_restored = load_checkpoint(&path).unwrap();
        assert_eq!(legacy_restored.candidates_scroll_y, 42.0);
        assert_eq!(legacy_restored.library_scroll_y, 0.0);
        session.choices.saved.push(MovieID(uuid::Uuid::new_v4()));
        write(&session);
        assert!(load_checkpoint(&path).is_err());
    }
}

pub(crate) fn update(state: &mut State, action: Action) -> Task<DomainMessage> {
    let Some(preview) = state.design_preview.as_mut() else {
        return Task::none();
    };
    let generation = preview.generation;
    let Some(session) = preview.curation.as_mut() else {
        return Task::none();
    };
    let old_epoch = session.keyboard.epoch;
    let effect = session.update(action);
    let sync = if session.keyboard.epoch != old_epoch {
        session
            .keyboard
            .target
            .clone()
            .map(|target| {
                input::synchronize(
                    target,
                    session.keyboard.epoch,
                    (session.route == Route::Workspace)
                        .then(|| session.surface()),
                    generation,
                    session.id,
                )
            })
            .unwrap_or_else(Task::none)
    } else {
        Task::none()
    };
    let delayed_request = matches!(&effect, Effect::Request { .. });
    let epoch = session.keyboard.epoch;
    let task = match effect {
        Effect::None => Task::none(),
        Effect::RestoreSurface { surface, y }
        | Effect::RevealScroll { surface, y } => {
            restore_scroll(surface, y, generation, epoch)
        }
        Effect::Request {
            ticket,
            fail,
            candidates,
        } => crate::design_preview::fence(
            Task::perform(
                async move {
                    tokio::time::sleep(std::time::Duration::from_millis(1400))
                        .await;
                    let result = if fail {
                        Err("Simulated authoring timeout — no suggestions were lost.".into())
                    } else {
                        Ok(candidates)
                    };
                    (ticket, result)
                },
                |(ticket, result)| message(Action::Received { ticket, result }),
            ),
            generation,
        ),
        Effect::Inspect(id) => crate::update::update(
            state,
            DomainMessage::Ui(UiShellMessage::ViewMovieDetails(id).into()),
        ),
        Effect::Leave => crate::update::update(
            state,
            DomainMessage::Ui(UiShellMessage::NavigateHome.into()),
        ),
    };
    // Do not hold focus updates behind a delayed fixture request. Operations run
    // against the current view; their replies carry generation + focus epoch.
    if delayed_request {
        Task::batch([task, sync])
    } else {
        task.chain(sync)
    }
}

/// Preserve the session when production media components open detail or Back.
/// All interception is conditional on this explicit preview story existing.
pub(crate) fn observe_navigation(
    state: &mut State,
    message: &DomainMessage,
) -> Option<Task<DomainMessage>> {
    let session = state.design_preview.as_mut()?.curation.as_mut()?;
    match message {
        DomainMessage::Ui(UiMessage::Shell(
            UiShellMessage::ViewMovieDetails(id),
        )) if session.route == Route::Workspace
            || matches!(session.route, Route::Detail(_)) =>
        {
            if session.route == Route::Workspace {
                session.update(Action::Inspect(*id));
            }
        }
        DomainMessage::Ui(UiMessage::Shell(UiShellMessage::NavigateBack))
            if matches!(session.route, Route::Detail(_)) =>
        {
            return Some(update(state, Action::Return));
        }
        DomainMessage::Ui(UiMessage::Shell(
            UiShellMessage::NavigateHome | UiShellMessage::SelectScope(_),
        )) if matches!(session.route, Route::Detail(_)) => {
            session.route = Route::Away;
        }
        _ => {}
    }
    None
}

pub(crate) fn view<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage, Theme>,
) -> Element<'a, DomainMessage, Theme> {
    let Some(session) = state
        .design_preview
        .as_ref()
        .and_then(|preview| preview.curation.as_ref())
    else {
        return content;
    };
    if session.route == Route::Workspace {
        return input::scope(
            workspace(state, session),
            state.design_preview.as_ref().unwrap().generation,
            session.id,
            session.keyboard.epoch,
        );
    }

    let mut controls = Row::new().spacing(10).align_y(iced::Alignment::Center);
    match session.route {
        Route::Entry => {
            controls = controls
                .push(text("Explore from this title").size(18))
                .push(focus_button(
                    session,
                    FocusTarget::Begin,
                    "Explore from Aurora Transit",
                ))
                .push(text("Reference only; nothing saved yet.").size(13));
        }
        Route::Detail(id) => {
            controls = controls
                .push(focus_button(
                    session,
                    FocusTarget::Return,
                    "Back to exploration",
                ))
                .push(focus_button(
                    session,
                    FocusTarget::DetailReference(id),
                    "Use as reference",
                ))
                .push(focus_button(
                    session,
                    FocusTarget::DetailSave(id),
                    if session.choices.saved.contains(&id) {
                        "Saved here"
                    } else {
                        "Save in session"
                    },
                ))
                .push(
                    text(format!(
                        "{} saved · {} references",
                        session.choices.saved.len(),
                        session.choices.references.len()
                    ))
                    .size(13),
                );
        }
        Route::Away => {
            controls = controls
                .push(text("Exploration kept here").size(18))
                .push(focus_button(
                    session,
                    FocusTarget::Return,
                    "Resume exploration",
                ))
                .push(
                    text(format!(
                        "{} saved · {} references · same preview process",
                        session.choices.saved.len(),
                        session.choices.references.len()
                    ))
                    .size(13),
                );
        }
        Route::Workspace => unreachable!(),
    }
    input::scope(
        column![
            container(controls.wrap())
                .padding(10)
                .width(Length::Fill)
                .style(container::dark),
            content
        ]
        .into(),
        state.design_preview.as_ref().unwrap().generation,
        session.id,
        session.keyboard.epoch,
    )
}

fn focus_button<'a>(
    session: &Session,
    target: FocusTarget,
    label: impl Into<String>,
) -> Element<'a, DomainMessage> {
    let enabled = session.all_focus_targets().contains(&target);
    let focused = session.keyboard.visible
        && session.keyboard.target.as_ref() == Some(&target);
    let id = input::target_id(&target, session.id);
    container(
        button(text(label.into()))
            .on_press_maybe(
                enabled.then(|| message(Action::ActivateTarget(target))),
            )
            .style(move |theme: &Theme, status| {
                let mut style = button::primary(theme, status);
                if focused {
                    style.border = iced::Border {
                        color: theme.extended_palette().background.base.text,
                        width: 2.0,
                        radius: 4.0.into(),
                    };
                }
                style
            }),
    )
    .id(id)
    .into()
}

fn label(session: &Session, id: MovieID) -> String {
    session
        .title(id)
        .map(|title| title.title.clone())
        .unwrap_or_else(|| "Unavailable title".into())
}

fn workspace<'a>(
    state: &'a State,
    session: &'a Session,
) -> Element<'a, DomainMessage, Theme> {
    let sizes = &state.domains.ui.state.size_provider;
    let mut header = row![
        text("Explore from your references").size(sizes.font.title),
        focus_button(session, FocusTarget::Undo, "Undo last change"),
        focus_button(session, FocusTarget::Leave, "Leave for library"),
    ]
    .spacing(12)
    .align_y(iced::Alignment::Center);
    if let Some(change) = session.history.last() {
        header = header.push(
            text(format!("Last: {}", change.label)).size(sizes.font.small),
        );
    }
    let mut references = Row::new()
        .spacing(8)
        .align_y(iced::Alignment::Center)
        .push(text("References").size(sizes.font.subtitle));
    for id in &session.choices.references {
        references = references
            .push(focus_button(
                session,
                FocusTarget::ReferenceInspect(*id),
                label(session, *id),
            ))
            .push(focus_button(
                session,
                FocusTarget::RemoveReference(*id),
                "×",
            ));
    }
    references = references.push(focus_button(
        session,
        FocusTarget::OpenLibrary,
        "Add from library",
    ));
    let mut content = Column::new().spacing(14).padding(18)
        .push(header.wrap())
        .push(references.wrap())
        .push(text("References steer suggestions. Saved members below are your choices; neither implies a global like or dislike.").size(sizes.font.small));

    let mut saved = Row::new().spacing(8).align_y(iced::Alignment::Center);
    for id in &session.choices.saved {
        saved = saved
            .push(focus_button(
                session,
                FocusTarget::SavedInspect(*id),
                label(session, *id),
            ))
            .push(focus_button(
                session,
                FocusTarget::RemoveSaved(*id),
                "Remove saved",
            ));
    }
    content = content.push(
        text(format!(
            "Saved members ({}) — local to this session",
            session.choices.saved.len()
        ))
        .size(sizes.font.subtitle),
    );
    content = if session.choices.saved.is_empty() {
        content.push(text("Save any subset of suggestions or add a title directly from the library.").size(sizes.font.body))
    } else {
        content.push(saved.wrap())
    };

    if session.library_open {
        let ids = session.library_results();
        content = content.push(row![
            text("Find in the fixture library").size(sizes.font.subtitle),
            container(text_input("Search a title (optional)", &session.query).id(input::search_id(session.id)).on_input(|query| message(Action::Search(query))).width(280)).id(input::target_id(&FocusTarget::Search, session.id)),
            focus_button(session, FocusTarget::CloseLibrary, "Back to suggestions"),
        ].spacing(10).wrap())
            .push(text("Browse first; these are local fixture results, not a server search.").size(sizes.font.small))
            .push(cards(state, session, &ids, true));
    } else {
        let candidates = session.visible_candidates();
        content = content.push(
            row![
                text(format!("Provisional candidates ({})", candidates.len()))
                    .size(sizes.font.subtitle),
                focus_button(
                    session,
                    FocusTarget::FindMore,
                    if session.pending.is_some() {
                        "Request another batch"
                    } else {
                        "Find more"
                    }
                ),
                focus_button(
                    session,
                    FocusTarget::TryFailure,
                    "Try failed response"
                ),
            ]
            .spacing(10)
            .wrap(),
        );
        // The fixture always reports what changed. Keep that place the
        // same size while a batch is pending or when it fails.
        content = content.push(
            scrollable(text(&session.notice).size(sizes.font.small))
                .height(sizes.font.small * 2.8),
        );
        if candidates.is_empty() && session.pending.is_none() {
            content = content.push(text("No undecided candidates here. Find more, revisit skipped titles, or add from the library.").size(sizes.font.body));
        }
        content = content.push(cards(state, session, &candidates, false));
    }

    if let Some(draft) = &session.feedback {
        let target = session
            .title(draft.target)
            .expect("validated feedback title");
        let impact = match draft.scope {
            FeedbackScope::Title => format!("Hide {} from undecided and future suggestions in this session. Other titles and directions stay available.", target.title),
            FeedbackScope::Direction => format!("Hide every undecided and future ‘{}’ suggestion. Saved members stay saved.", target.direction),
            FeedbackScope::Session if draft.reason == FeedbackReason::TooIntense => "Hide every intense suggestion across this exploration. Saved members stay saved.".into(),
            FeedbackScope::Session => format!("Hide every undecided and future ‘{}’ suggestion in this exploration. Saved members stay saved.", target.direction),
        };
        let apply_label = match draft.scope {
            FeedbackScope::Title => "Hide this title",
            FeedbackScope::Direction => "Hide this direction",
            FeedbackScope::Session
                if draft.reason == FeedbackReason::TooIntense =>
            {
                "Hide intense suggestions"
            }
            FeedbackScope::Session => "Hide this direction",
        };
        content = content.push(column![
            text(format!("Feedback on {}", target.title)).size(sizes.font.subtitle),
            row![
                focus_button(session, FocusTarget::Reason(FeedbackReason::WrongFit), "Wrong fit"),
                focus_button(session, FocusTarget::Reason(FeedbackReason::TooIntense), "Too intense"),
            ].spacing(8).wrap(),
            text(format!("Reason: {} · Apply to: {}", draft.reason, draft.scope)).size(sizes.font.small),
            row![
                focus_button(session, FocusTarget::Scope(FeedbackScope::Title), "Only this title"),
                focus_button(session, FocusTarget::Scope(FeedbackScope::Direction), "This suggestion direction"),
                focus_button(session, FocusTarget::Scope(FeedbackScope::Session), "This exploration"),
                focus_button(session, FocusTarget::ApplyFeedback, apply_label),
                focus_button(session, FocusTarget::CancelFeedback, "Cancel feedback"),
            ].spacing(8).wrap(),
            text(impact).size(sizes.font.body),
            text("Deterministic fixture filter, not model refinement. No profile, watch history or library metadata is changed.").size(sizes.font.small),
        ].spacing(8));
    }

    if !session.choices.skipped.is_empty()
        || !session.choices.disliked.is_empty()
    {
        let mut revisits = Row::new().spacing(8);
        for id in &session.choices.skipped {
            revisits = revisits.push(focus_button(
                session,
                FocusTarget::RevisitSkipped(*id),
                format!("Revisit skipped: {}", label(session, *id)),
            ));
        }
        for id in &session.choices.disliked {
            revisits = revisits.push(focus_button(
                session,
                FocusTarget::RevisitExcluded(*id),
                format!("Reconsider excluded: {}", label(session, *id)),
            ));
        }
        content = content.push(revisits.wrap());
    }
    if !session.choices.excluded_directions.is_empty()
        || session.choices.prefer_calm
    {
        content = content.push(
            text(format!(
                "Current steering: {}{}",
                session
                    .choices
                    .excluded_directions
                    .iter()
                    .map(|value| format!("avoid {value}"))
                    .collect::<Vec<_>>()
                    .join(" · "),
                if session.choices.prefer_calm {
                    " · hide intense suggestions"
                } else {
                    ""
                }
            ))
            .size(sizes.font.small),
        );
        let mut steering = Row::new().spacing(8);
        for direction in &session.choices.excluded_directions {
            steering = steering.push(focus_button(
                session,
                FocusTarget::RemoveDirection(direction.clone()),
                format!("Remove direction: {direction}"),
            ));
        }
        if session.choices.prefer_calm {
            steering = steering.push(focus_button(
                session,
                FocusTarget::AllowIntensity,
                "Allow intense suggestions",
            ));
        }
        content = content.push(steering.wrap());
    }
    content = content.push(text("Leaving retains this session while the preview stays open. Reset clears it. Publishing a collection and restart persistence are not implemented in this experiment.").size(sizes.font.small))
        .push(Space::new().height(110));
    let surface = session.surface();
    let page =
        container(scrollable(content).id(surface_id(surface)).on_scroll(
            move |viewport| {
                message(Action::Scrolled {
                    surface,
                    y: viewport.absolute_offset().y,
                })
            },
        ))
        .width(Length::Fill)
        .height(Length::Fill);
    let retry = session
        .failure
        .as_ref()
        .filter(|_| !session.library_open)
        .map(|why| {
            let button =
                focus_button(session, FocusTarget::Retry, "Retry suggestions");
            container(
                column![text(why).size(sizes.font.body), button].spacing(8),
            )
            .padding(14)
            .max_width(360)
            .style(container::dark)
        });
    let corner = container(Column::new().push(retry))
        .padding(16)
        .align_right(Length::Fill)
        .align_bottom(Length::Fill);
    iced::widget::stack![page, corner].into()
}

fn cards<'a>(
    state: &'a State,
    session: &'a Session,
    ids: &[MovieID],
    library: bool,
) -> Element<'a, DomainMessage, Theme> {
    let width = state
        .domains
        .ui
        .state
        .scaled_layout
        .container_width
        .max(205.0);
    let mut cards =
        Row::new().spacing(state.domains.ui.state.scaled_layout.poster_gap);
    for id in ids {
        let id = *id;
        let Some(title) = session.title(id) else {
            continue;
        };
        let key = CarouselKey::Custom(if library {
            "AssistedLibrary"
        } else {
            "AssistedCandidates"
        });
        let poster = movie_reference_card_with_state(
            state,
            id,
            false,
            true,
            None,
            Some(&key),
        )
        .map(move |message| {
            if let UiMessage::Shell(UiShellMessage::ViewMovieDetails(id)) =
                message
            {
                self::message(Action::ActivateTarget(FocusTarget::CardInspect(
                    if library {
                        Surface::Library
                    } else {
                        Surface::Candidates
                    },
                    id,
                )))
            } else {
                DomainMessage::Ui(message)
            }
        });
        let surface = if library {
            Surface::Library
        } else {
            Surface::Candidates
        };
        let primary = row![
            focus_button(
                session,
                FocusTarget::CardSave(surface, id),
                if session.choices.saved.contains(&id) {
                    "Saved here"
                } else {
                    "Save"
                }
            ),
            if library {
                focus_button(
                    session,
                    FocusTarget::CardReference(id),
                    "Use as reference",
                )
            } else {
                focus_button(session, FocusTarget::CardSkip(id), "Skip")
            },
        ]
        .spacing(6)
        .wrap();
        let mut inspect = row![focus_button(
            session,
            FocusTarget::CardInspect(surface, id),
            "Inspect"
        )]
        .spacing(6);
        if !library {
            inspect = inspect.push(focus_button(
                session,
                FocusTarget::CardFeedback(id),
                "Not a fit…",
            ));
        }
        let card = column![
            poster,
            text(&title.note).size(12),
            primary,
            inspect.wrap()
        ]
        .spacing(6)
        .width(width);
        cards = cards.push(card);
    }
    cards.wrap().into()
}
