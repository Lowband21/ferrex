//! Listening options are scoped to a single saved order. Editing a
//! selection here only stages changes. Saving is one revision-checked write.
use super::*;
use ferrex_core::api::types::catalog::LibraryId;
use ferrex_player_kit::{Ink, action, label, scroll, space, statement};
use iced::{
    Element, Length,
    widget::{Column, Row, row},
};

#[derive(Debug, Clone)]
pub enum Step {
    Open,
    Close,
    Record(bool),
    Include(LibraryId),
    Page(LibraryId, usize),
    Save,
    Retry,
    Reply(Uuid, Box<Result<ListeningPreview, (String, bool)>>),
}

#[derive(Debug, Default, Clone)]
pub(super) struct Options {
    preview: Option<ListeningPreview>,
    record: bool,
    selected: Vec<LibraryId>,
    pending: Option<(Uuid, CollectionListeningAction)>,
    retry: Option<CollectionListeningAction>,
}

impl Options {
    fn changed(&self, preview: &ListeningPreview) -> bool {
        self.record != preview.record_listens
            || preview
                .projections
                .iter()
                .any(|p| p.enabled != self.selected.contains(&p.library))
    }
    fn stage(&mut self, step: Step) -> Option<CollectionListeningAction> {
        if self.pending.is_some() {
            return None;
        }
        if let Some(request) = &self.retry {
            return matches!(step, Step::Retry).then(|| request.clone());
        }
        if matches!(step, Step::Open) && self.preview.is_none() {
            return Some(CollectionListeningAction::Inspect);
        }
        let current = self.preview.as_ref()?;
        match step {
            Step::Record(on) => self.record = on,
            Step::Include(library) if current.public => {
                let row = current
                    .projections
                    .iter()
                    .find(|p| p.library == library)?;
                if self.selected.contains(&library) {
                    self.selected.retain(|v| *v != library);
                } else if row.enabled || current.bridge && row.tracks > 0 {
                    self.selected.push(library);
                }
            }
            Step::Page(library, offset)
                if current.public
                    && current
                        .projections
                        .iter()
                        .any(|p| p.library == library && offset < p.tracks) =>
            {
                return Some(CollectionListeningAction::Page {
                    library,
                    offset,
                    digest: current.digest.clone(),
                    revision: current.revision,
                });
            }
            Step::Save if self.changed(current) => {
                return Some(CollectionListeningAction::Update {
                    operation_id: Uuid::new_v4(),
                    revision: current.revision,
                    digest: current.digest.clone(),
                    record_listens: self.record,
                    libraries: self.selected.clone(),
                });
            }
            _ => {}
        }
        None
    }
    fn received(
        &mut self,
        current: ListeningPreview,
        request: &CollectionListeningAction,
    ) {
        if matches!(request, CollectionListeningAction::Inspect) {
            self.record = current.record_listens;
            self.selected = current
                .projections
                .iter()
                .filter(|p| p.enabled)
                .map(|p| p.library)
                .collect();
        }
        self.preview = Some(current);
        self.retry = None;
    }
}
pub(super) fn eligible(base: &OrderedCollectionPage) -> bool {
    base.editable
        && base.library_playlist.is_none()
        && base.access.is_none()
        && (!base.record_listens
            || base.entries.iter().any(|e| {
                e.catalog_kind
                    .as_deref()
                    .is_some_and(|kind| kind.starts_with("music."))
            }))
}

pub(super) fn change(
    state: &mut State,
    id: CollectionId,
    step: Step,
) -> DomainUpdateResult {
    let none = || DomainUpdateResult::task(Task::none());
    if !collections_tab(state)
        .and_then(|tab| tab.workspaces.get(&id))
        .and_then(|w| w.ordered.authority.as_ref())
        .is_some_and(|a| a.is_current(state))
    {
        return none();
    }
    let e = editor(state, id);
    if !e.active
        || e.editing
        || e.retry.is_some()
        || !e.base.as_ref().is_some_and(eligible)
    {
        return none();
    }
    let Some(session) = e.session.clone() else {
        return none();
    };
    if let Step::Reply(key, result) = step {
        let Some(options) = e.options.as_mut() else {
            return none();
        };
        if options.pending.as_ref().map(|p| p.0) != Some(key) {
            return none();
        }
        let Some((_, request)) = options.pending.take() else {
            return none();
        };
        e.busy = false;
        match *result {
            Ok(_)
                if matches!(
                    request,
                    CollectionListeningAction::Update { .. }
                ) =>
            {
                e.options = None;
                e.base = None;
                return open(state, id, None, None);
            }
            Ok(reply)
                if e.base
                    .as_ref()
                    .is_some_and(|b| b.revision == reply.revision) =>
            {
                options.received(reply, &request);
            }
            Ok(_) => {
                e.options = None;
                e.note=Some("This collection changed. Reload before editing listening options.".into());
            }
            Err((why, uncertain)) => {
                if uncertain
                    && matches!(
                        request,
                        CollectionListeningAction::Update { .. }
                    )
                {
                    options.retry = Some(request);
                    e.note=Some("Save could not be confirmed. Retry to check the same change.".into());
                } else {
                    e.options = None;
                    e.note = Some(why);
                }
            }
        }
        return none();
    }
    if e.busy {
        return none();
    }
    if matches!(step, Step::Close) {
        if e.options.as_ref().is_some_and(|o| o.retry.is_some()) {
            e.options = None;
            e.base = None;
            return open(state, id, None, None);
        }
        e.options = None;
        e.note = None;
        return none();
    }
    if matches!(step, Step::Open) && e.options.is_none() {
        e.options = Some(Options::default());
    }
    let Some(options) = e.options.as_mut() else {
        return none();
    };
    let Some(request) = options.stage(step) else {
        return none();
    };
    let key = Uuid::new_v4();
    options.pending = Some((key, request.clone()));
    e.note = None;
    e.busy = true;
    let task = Task::perform(
        async move {
            session.listening(id, &request).await.map_err(|error| {
                let uncertain = error.delivery == Delivery::Uncertain;
                (authoring_error_message(error), uncertain)
            })
        },
        move |reply| {
            done(Action::Listening(id, Step::Reply(key, Box::new(reply))))
        },
    );
    DomainUpdateResult::task(guarded_collection_task(
        state,
        CollectionOperation::Ordered(id),
        task,
    ))
}

pub(super) fn view<'a>(
    state: &'a State,
    id: CollectionId,
    e: &'a Editor,
    options: &'a Options,
) -> Element<'a, UiMessage> {
    let kit = &state.domains.ui.state.size_provider.kit();
    let gap = kit.px(space::SMALL);
    let cmd = move |s| message(Action::Listening(id, s));
    let mut body = Column::new().spacing(gap).padding(kit.px(space::EDGE));
    let Some(preview) = &options.preview else {
        return body.push(label(kit, "Checking listening options…")).into();
    };
    let ready = !e.busy && options.retry.is_none();
    let actions = row![
        action(
            kit,
            if options.retry.is_some() {
                "Retry save"
            } else {
                "Save changes"
            }
        )
        .lead()
        .on_press_maybe(
            (!e.busy && options.retry.is_some())
                .then(|| cmd(Step::Retry))
                .or_else(|| (ready && options.changed(preview))
                    .then(|| cmd(Step::Save)))
        ),
        action(
            kit,
            if options.retry.is_some() {
                "Reload"
            } else {
                "Cancel"
            }
        )
        .bare()
        .on_press_maybe((!e.busy).then(|| cmd(Step::Close))),
    ]
    .spacing(gap);
    body = body
        .push(
            statement(kit, preview.title.as_str())
                .note("Listening options", Ink::Dim)
                .wide(),
        )
        .push(actions);
    if let Some(why) = &e.note {
        body = body.push(label(kit, why.as_str()).lines(3));
    }
    let history = row![
        action(kit, "Record history")
            .on(options.record)
            .on_press_maybe(ready.then(|| cmd(Step::Record(true)))),
        action(kit, "Independent")
            .on(!options.record)
            .on_press_maybe(ready.then(|| cmd(Step::Record(false))))
    ]
    .spacing(gap);
    let mut list=Column::new().spacing(gap).push(history.wrap()).push(label(kit,if options.record{
        "Each listener saves their own progress and listening history."
    }else{
        "Playing this collection leaves progress and listening history unchanged, including songs and videos added to the queue."
    }).lines(4));
    list = list.push(statement(kit, "Music Assistant").wide());
    if !preview.public {
        list=list.push(label(kit,"Only Public playlists can be offered to Music Assistant. Change visibility in Share first.").lines(3));
    } else {
        if !preview.bridge {
            list = list.push(
                label(kit, "Music Assistant is disabled on this server.")
                    .lines(2),
            );
        }
        if preview.projections.is_empty() {
            list = list.push(
                label(kit, "There are no compatible audio tracks to share.")
                    .lines(2),
            );
        } else {
            list=list.push(label(kit,"Read-only access follows this playlist’s saved order. Changes within included libraries appear automatically. Each connection sees only audio from its authorized libraries.").lines(5));
        }
        for p in &preview.projections {
            let included = options.selected.contains(&p.library);
            let enable = ready
                && (included || p.enabled || preview.bridge && p.tracks > 0);
            let excluded = preview.entries.saturating_sub(p.included);
            list=list.push(statement(kit,p.name.as_str())
                .note(format!("{} tracks · {excluded} of {} saved entries omitted",p.tracks,preview.entries),Ink::Dim)
                .trail(action(kit,if included{"Included"}else{"Include library"}).on(included)
                    .on_press_maybe(enable.then(||cmd(Step::Include(p.library))))).wide());
            for (i, label_text) in p.titles.iter().enumerate() {
                list = list.push(
                    label(kit, format!("{}    {label_text}", p.offset + i + 1))
                        .lines(1),
                );
            }
            if p.tracks > LISTENING_SAMPLE {
                list = list.push(
                    Row::new()
                        .spacing(gap)
                        .push(action(kit, "Previous").bare().on_press_maybe(
                            (ready && p.offset > 0).then(|| {
                                cmd(Step::Page(
                                    p.library,
                                    p.offset.saturating_sub(LISTENING_SAMPLE),
                                ))
                            }),
                        ))
                        .push(
                            action(kit, "Next").bare().on_press_maybe(
                                (ready
                                    && p.offset + LISTENING_SAMPLE < p.tracks)
                                    .then(|| {
                                        cmd(Step::Page(
                                            p.library,
                                            p.offset + LISTENING_SAMPLE,
                                        ))
                                    }),
                            ),
                        ),
                );
            }
        }
    }
    body.push(scroll(kit, list).height(Length::Fill)).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_never_implicitly_includes_another_library_and_retries_the_same_operation()
     {
        let a = LibraryId(Uuid::new_v4());
        let b = LibraryId(Uuid::new_v4());
        let mut options = Options::default();
        let current = ListeningPreview {
            collection_id: CollectionId(Uuid::new_v4()),
            revision: 42,
            digest: "current".into(),
            title: "Saved".into(),
            entries: 2,
            bridge: true,
            public: true,
            record_listens: true,
            projections: [a, b]
                .into_iter()
                .map(|library| ListeningProjection {
                    name: "Shelf".into(),
                    library,
                    enabled: false,
                    offset: 0,
                    titles: vec!["Part".into()],
                    tracks: 1,
                    included: 1,
                })
                .collect(),
        };
        options.received(current.clone(), &CollectionListeningAction::Inspect);
        assert!(options.stage(Step::Save).is_none());
        options.stage(Step::Include(a));
        options.stage(Step::Record(false));
        let page = options.stage(Step::Page(b, 0)).unwrap();
        options.received(current.clone(), &page);
        let request = options.stage(Step::Save).unwrap();
        assert!(
            matches!(&request,CollectionListeningAction::Update{record_listens:false,revision:42,libraries,..} if libraries==&[a])
        );
        options.retry = Some(request.clone());
        assert!(options.stage(Step::Include(b)).is_none());
        assert_eq!(options.stage(Step::Retry).unwrap(), request);
        for public in [false, true] {
            let mut options = Options::default();
            options.received(
                ListeningPreview {
                    public,
                    bridge: !public,
                    ..current.clone()
                },
                &CollectionListeningAction::Inspect,
            );
            options.stage(Step::Include(a));
            assert!(options.stage(Step::Save).is_none());
        }
    }
}
