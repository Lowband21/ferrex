//! The channel idea lives for one signed-in player session. A source is
//! attached only from an authorized picker row or a confirmed collection save.
use super::{
    Effect, Message, PersonalState, ReadRequest, ReadResponse, commands,
    model::*, visual,
};
use ferrex_core::api::types::{
    channels::builder::*, collections::CollectionId,
};
use ferrex_player_api::channels::{PersonalChannelCode, PersonalResult};
use ferrex_presentation::navigation::FrameId;
use std::collections::VecDeque;
use uuid::Uuid;

#[path = "builder/view.rs"]
mod presentation;
pub(super) use presentation::view;

const IDEAS: [&str; 3] = [
    "Alternate The Office and Parks and Recreation, two episodes at a time.",
    "Loop cozy mysteries without changing my usual watch progress.",
    "Pick three short comedies for movie night, then stop.",
];

#[derive(Debug, Clone)]
pub enum Action {
    Open,
    Example(usize),
    Input(String),
    Submit,
    Choice(Uuid, usize),
    Defaults,
    Edit,
    Clear,
    Cancel,
    Find,
    More,
    Pick(Uuid, usize),
    BuildCollection,
    EditCollection,
    SavedInstead,
    NewInstead,
    Skip,
    UseSaved,
}

impl Action {
    pub(super) fn id(&self) -> iced::widget::Id {
        match self {
            Self::Input(_) => super::focus_id(&FocusKey::Builder),
            _ => iced::widget::Id::from(format!("channel-builder-{self:?}")),
        }
    }
}

#[derive(Debug, Default)]
pub struct Builder {
    prompt: String,
    answers: Vec<ChannelAnswer>,
    pending: Option<ChannelBuildRequest>,
    question: Option<Question>,
    plan: Option<Box<Plan>>,
    pub(crate) error: Option<String>,
}

#[derive(Debug)]
struct Question {
    id: Uuid,
    question: String,
    choices: Vec<String>,
    typed: String,
}

#[derive(Debug)]
struct Plan {
    destination: Destination,
    search: Search,
    collection: Option<Handoff>,
}

#[derive(Debug)]
enum Destination {
    Personal {
        draft: Draft,
        remaining: VecDeque<PlannedSource>,
    },
    Lineup {
        title: String,
        max_entries: u16,
        collection: SourceIdea,
    },
}

#[derive(Debug, Default)]
struct Search {
    query: String,
    page: PickerPage,
    // Only a unique, complete, exact match on the original lookup may
    // advance without a click. A search the viewer typed always shows rows.
    automatic: bool,
    saved_instead: bool,
    editing_prompt: bool,
}

#[derive(Debug)]
pub(crate) struct Handoff {
    pub session: Uuid,
    pub parent: FrameId,
    pub saved: Option<(CollectionId, String)>,
}

#[derive(Debug, Clone)]
pub struct Lineup {
    pub title: String,
    pub max_entries: u16,
    pub id: CollectionId,
    pub collection_title: String,
}

impl Destination {
    fn idea(&self) -> &SourceIdea {
        match self {
            Self::Personal { remaining, .. } => {
                &remaining.front().expect("source pending").idea
            }
            Self::Lineup { collection, .. } => collection,
        }
    }

    fn idea_mut(&mut self) -> &mut SourceIdea {
        match self {
            Self::Personal { remaining, .. } => {
                &mut remaining.front_mut().expect("source pending").idea
            }
            Self::Lineup { collection, .. } => collection,
        }
    }

    fn title(&self) -> &str {
        match self {
            Self::Personal { draft, .. } => &draft.title,
            Self::Lineup { title, .. } => title,
        }
    }
}

impl Plan {
    fn tab(&self) -> Option<PickerTab> {
        match self.destination.idea() {
            SourceIdea::Series { .. } => Some(PickerTab::Series),
            SourceIdea::BuildCollection { .. }
                if !self.search.saved_instead =>
            {
                None
            }
            _ => Some(PickerTab::Collections),
        }
    }

    fn collection_count(&self) -> Option<u16> {
        if let SourceIdea::BuildCollection {
            target_count: Some(count),
            ..
        } = self.destination.idea()
        {
            return Some(*count);
        }
        // An unspecified lineup uses the full cap. Leave the collection
        // builder's usual count alone unless a smaller limit was requested.
        match &self.destination {
            Destination::Lineup { max_entries, .. }
                if usize::from(*max_entries) < ferrex_core::api::types::channels::CHANNEL_MAX_ENTRIES => Some(*max_entries),
            _ => None,
        }
    }

    fn can_skip(&self) -> bool {
        matches!(&self.destination, Destination::Personal { draft, remaining }
            if !draft.sources.is_empty() || remaining.len() > 1)
    }
}

impl Builder {
    pub(super) fn in_progress(&self) -> bool {
        !self.prompt.trim().is_empty() || self.plan.is_some()
    }

    pub(crate) fn collection_prompt(&self) -> Option<&str> {
        let plan = self.plan.as_ref()?;
        if plan.tab().is_none()
            && let SourceIdea::BuildCollection { prompt, .. } =
                plan.destination.idea()
        {
            return (!prompt.trim().is_empty()
                && prompt.len() <= MAX_PROMPT_BYTES)
                .then_some(prompt.trim());
        }
        None
    }

    pub(crate) fn handoff(&self) -> Option<&Handoff> {
        self.plan.as_ref()?.collection.as_ref()
    }

    pub(crate) fn begin_collection(&mut self, session: Uuid, parent: FrameId) {
        if let Some(plan) = &mut self.plan {
            plan.collection = Some(Handoff {
                session,
                parent,
                saved: None,
            });
        }
    }

    /// Editing the query above a completed proposal forks the search. Only
    /// the active edit keeps this channel's return path. The old proposal
    /// remains a standalone draft in collection history.
    pub(crate) fn collection_edited(&mut self, previous: Uuid, next: Uuid) {
        if let Some(handoff) =
            self.plan.as_mut().and_then(|plan| plan.collection.as_mut())
            && handoff.session == previous
            && handoff.saved.is_none()
        {
            handoff.session = next;
        }
    }

    pub(crate) fn collection_count(&self, session: Uuid) -> Option<u16> {
        self.collection_context(session)?;
        self.plan.as_ref()?.collection_count()
    }

    pub(crate) fn collection_context(
        &self,
        session: Uuid,
    ) -> Option<(&str, &str)> {
        let plan = self.plan.as_ref()?;
        let handoff = plan.collection.as_ref()?;
        (handoff.session == session && handoff.saved.is_none()).then(|| {
            (plan.destination.title(), plan.destination.idea().title())
        })
    }

    pub(crate) fn unavailable(&mut self, session: Uuid) {
        if self.collection_context(session).is_some()
            && let Some(plan) = &mut self.plan
        {
            plan.collection = None;
            self.error = Some("That collection is no longer available. Build a new one or choose a saved collection.".into());
        }
    }

    pub(crate) fn saved(
        &mut self,
        session: Uuid,
        id: CollectionId,
        title: String,
    ) -> Option<FrameId> {
        let handoff = self.plan.as_mut()?.collection.as_mut()?;
        if session != handoff.session
            || handoff.saved.is_some()
            || id.0.is_nil()
        {
            return None;
        }
        handoff.saved = Some((id, title));
        Some(handoff.parent)
    }
}

fn focus() -> Vec<Effect> {
    vec![Effect::Focus(FocusKey::Builder)]
}

pub(super) fn update(state: &mut PersonalState, action: Action) -> Vec<Effect> {
    if !state.visible
        || state.authority.is_none()
        || !state.builder_available
        || state.limits.is_none()
        || state.draft.is_some()
    {
        return vec![];
    }
    if matches!(action, Action::Open)
        && state.presentation.route == Route::Directory
    {
        let mut effects =
            state.navigate(Route::Builder, FocusKey::Builder, true);
        effects.extend(resume(state));
        return effects;
    }
    if state.presentation.route != Route::Builder {
        return vec![];
    }
    if matches!(action, Action::Cancel) {
        suspend(state);
        state.reads.leave_target(&ReadTarget::Build);
        state.reads.leave_target(&ReadTarget::FindSource);
        return focus();
    }
    if state.reads.in_flight(&ReadTarget::Build)
        || state.reads.in_flight(&ReadTarget::FindSource)
    {
        return vec![];
    }
    let builder = &mut state.builder;
    match action {
        Action::Input(text) => {
            builder.error = None;
            if let Some(plan) = &mut builder.plan {
                if plan.search.editing_prompt
                    && let SourceIdea::BuildCollection { prompt, .. } =
                        plan.destination.idea_mut()
                {
                    *prompt = text;
                } else if plan.tab().is_some() {
                    plan.search.query = text;
                    plan.search.page = PickerPage::default();
                    plan.search.automatic = false;
                }
            } else if let Some(question) = &mut builder.question {
                question.typed = text;
            } else {
                builder.prompt = text;
            }
            vec![]
        }
        Action::Example(index)
            if builder.plan.is_none() && builder.question.is_none() =>
        {
            if let Some(example) = IDEAS.get(index) {
                builder.prompt = (*example).into();
                builder.error = None;
            }
            focus()
        }
        Action::Edit | Action::Clear => {
            let prompt = if matches!(action, Action::Edit) {
                std::mem::take(&mut builder.prompt)
            } else {
                String::new()
            };
            *builder = Builder {
                prompt,
                ..Default::default()
            };
            focus()
        }
        Action::Choice(id, index) => {
            let Some(answer) = builder
                .question
                .as_ref()
                .filter(|q| q.id == id)
                .and_then(|q| q.choices.get(index))
                .cloned()
            else {
                return vec![];
            };
            send(state, Some(answer), false)
        }
        Action::Submit if builder.plan.is_none() => {
            let answer =
                builder.question.as_ref().map(|q| q.typed.trim().to_owned());
            send(state, answer, false)
        }
        Action::Defaults if builder.question.is_some() => {
            send(state, None, true)
        }
        Action::Find | Action::More => {
            lookup(state, matches!(action, Action::More))
        }
        Action::Pick(page, index) => {
            let Some(item) = builder
                .plan
                .as_ref()
                .map(|p| &p.search.page)
                .filter(|p| p.generation == page)
                .and_then(|p| p.items.get(index))
                .cloned()
            else {
                return vec![];
            };
            accept(state, item.target, item.title)
        }
        Action::BuildCollection if builder.collection_prompt().is_some() => {
            vec![Effect::BuildCollection]
        }
        Action::EditCollection => {
            let Some(plan) = &mut builder.plan else {
                return vec![];
            };
            if plan.collection.is_some() {
                return vec![];
            }
            let idea = plan.destination.idea_mut();
            match idea {
                SourceIdea::SavedCollection { title } => {
                    *idea = SourceIdea::BuildCollection {
                        title: title.clone(),
                        prompt: title.clone(),
                        target_count: None,
                    };
                }
                SourceIdea::BuildCollection { .. } => {}
                _ => return vec![],
            }
            plan.search = Search {
                editing_prompt: true,
                ..Default::default()
            };
            builder.error = None;
            focus()
        }
        Action::SavedInstead | Action::NewInstead => {
            let Some(plan) = &mut builder.plan else {
                return vec![];
            };
            if !matches!(
                plan.destination.idea(),
                SourceIdea::BuildCollection { .. }
            ) {
                return vec![];
            }
            let saved_instead = matches!(action, Action::SavedInstead);
            builder.error = None;
            plan.search = Search {
                saved_instead,
                ..Default::default()
            };
            if saved_instead {
                lookup(state, false)
            } else {
                vec![]
            }
        }
        Action::Skip if builder.plan.as_ref().is_some_and(|p| p.can_skip()) => {
            advance(state)
        }
        Action::UseSaved => resume(state),
        _ => vec![],
    }
}

fn send(
    state: &mut PersonalState,
    answer: Option<String>,
    use_defaults: bool,
) -> Vec<Effect> {
    let builder = &mut state.builder;
    let mut answers = builder.answers.clone();
    if let (Some(question), Some(answer)) = (&mut builder.question, answer) {
        question.typed.clone_from(&answer);
        answers.push(ChannelAnswer {
            question: question.question.clone(),
            answer,
        });
    }
    let request = ChannelBuildRequest {
        request_id: Uuid::new_v4(),
        prompt: builder.prompt.trim().to_owned(),
        answers,
        use_defaults,
    };
    if !request.valid() {
        builder.error =
            Some("Enter a shorter, non-empty idea or answer.".into());
        return vec![];
    }
    builder.error = None;
    builder.pending = Some(request.clone());
    state.request(ReadTarget::Build, ReadRequest::Build(Box::new(request)))
}

pub(super) fn suspend(state: &mut PersonalState) {
    if state.builder.pending.take().is_some() {
        state.builder.error = Some(
            "Stopped building. Your idea and answers are still here.".into(),
        );
    }
    if state.reads.in_flight(&ReadTarget::FindSource) {
        state.builder.error = Some(
            "Search stopped. Try another search when you’re ready.".into(),
        );
    }
}

pub(super) fn resume(state: &mut PersonalState) -> Vec<Effect> {
    if let Some((id, title)) =
        state.builder.handoff().and_then(|h| h.saved.clone())
        && state
            .builder
            .plan
            .as_ref()
            .is_some_and(|p| p.tab().is_none())
        && state.draft.is_none()
        && state.visible
        && state.presentation.route == Route::Builder
    {
        return accept(state, SourceTarget::Collection(id), title);
    }
    vec![]
}

pub(super) fn completed(
    state: &mut PersonalState,
    target: ReadTarget,
    result: PersonalResult<ReadResponse>,
) -> Vec<Effect> {
    if state.presentation.route != Route::Builder
        || !state.visible
        || state.draft.is_some()
    {
        return vec![];
    }
    let builder = &mut state.builder;
    match (target, result) {
        (ReadTarget::Build, Ok(ReadResponse::Built(response))) => {
            let Some(request) = builder.pending.take() else {
                return vec![];
            };
            if !response.valid_for(&request) {
                builder.error = Some(
                    "Couldn’t verify the suggested rules. Try again.".into(),
                );
                return vec![];
            }
            builder.error = None;
            let destination = match response.suggestion {
                ChannelSuggestion::Question { question, choices } => {
                    builder.answers = request.answers;
                    builder.question = Some(Question {
                        id: response.request_id,
                        question,
                        choices,
                        typed: String::new(),
                    });
                    return focus();
                }
                ChannelSuggestion::Personal {
                    title,
                    source_order,
                    turn_length,
                    sources,
                } => {
                    let mut draft = Draft::new();
                    draft.title = title;
                    draft.source_order = commands::order(source_order);
                    draft.set_turn_size(commands::turn_size(turn_length));
                    if !state.limits.as_ref().is_some_and(|limits| {
                        draft.turn_size(limits).is_ok()
                            && sources.len() <= limits.max_sources
                            && limits
                                .source_orders
                                .contains(&draft.source_order)
                            && sources.iter().all(|s| {
                                limits.processing.contains(
                                    &commands::processing(
                                        s.collection_processing,
                                    ),
                                ) && limits
                                    .caught_up
                                    .contains(&commands::caught_up(s.caught_up))
                            })
                    }) {
                        builder.error = Some("These settings aren’t available on this server. Try a simpler schedule.".into());
                        return vec![];
                    }
                    Destination::Personal {
                        draft,
                        remaining: sources.into(),
                    }
                }
                ChannelSuggestion::Lineup {
                    title,
                    max_entries,
                    collection,
                } => {
                    if !state.collection_lineups {
                        builder.error = Some("This server can’t make a lineup from a collection. Try an ongoing channel.".into());
                        return vec![];
                    }
                    Destination::Lineup {
                        title,
                        max_entries,
                        collection,
                    }
                }
            };
            // Only dismiss an answered question once the schedule can
            // actually be applied with this server's capabilities.
            builder.answers = request.answers;
            builder.question = None;
            builder.plan = Some(Box::new(Plan {
                destination,
                search: Search::default(),
                collection: None,
            }));
            start_source(state)
        }
        (
            ReadTarget::FindSource,
            Ok(ReadResponse::Picker {
                items,
                next_cursor,
                append,
            }),
        ) => {
            let Some(plan) = &mut builder.plan else {
                return vec![];
            };
            let Some(tab) = plan.tab() else { return vec![] };
            let search = &mut plan.search;
            if !append {
                search.page = PickerPage::default();
            }
            let page = &mut search.page;
            for row in items {
                if matches!(
                    (&row.target, tab),
                    (SourceTarget::Series(_), PickerTab::Series)
                        | (SourceTarget::Collection(_), PickerTab::Collections)
                ) && !page.items.iter().any(|old| old.target == row.target)
                {
                    page.items.push(row);
                }
            }
            page.loaded = true;
            page.cursor = next_cursor;
            if std::mem::take(&mut search.automatic) && page.cursor.is_none() {
                let mut exact = page.items.iter().filter(|item| {
                    item.title.trim().to_lowercase()
                        == search.query.trim().to_lowercase()
                });
                if let Some(item) = exact.next().cloned()
                    && exact.next().is_none()
                {
                    return accept(state, item.target, item.title);
                }
            }
            focus()
        }
        (ReadTarget::Build, Err(error)) => {
            builder.pending = None;
            builder.error = Some(match (error.status, error.code) {
                (Some(429), _) => "Discovery is busy. Give it a moment and try again.",
                (Some(404 | 503), _) | (_, PersonalChannelCode::Unsupported) => "The channel builder is unavailable. Try again later or make a channel by hand.",
                (Some(504), _) => "The channel builder took too long. Try again.",
                (Some(502), _) | (_, PersonalChannelCode::Protocol) => "Couldn’t turn that into a schedule. Try again or rephrase your idea.",
                _ => "Couldn’t reach the channel builder. Check the connection and try again.",
            }.into());
            vec![]
        }
        _ => {
            builder.pending = None;
            builder.error =
                Some("Couldn’t confirm the results. Please try again.".into());
            vec![]
        }
    }
}

fn start_source(state: &mut PersonalState) -> Vec<Effect> {
    let Some(plan) = &mut state.builder.plan else {
        return vec![];
    };
    plan.collection = None;
    plan.search = Search {
        query: plan.destination.idea().title().into(),
        automatic: true,
        ..Default::default()
    };
    state.builder.error = None;
    if plan.tab().is_none() {
        return vec![];
    }
    lookup(state, false)
}

fn lookup(state: &mut PersonalState, more: bool) -> Vec<Effect> {
    let Some(plan) = &state.builder.plan else {
        return vec![];
    };
    let Some(tab) = plan.tab() else { return vec![] };
    let query = plan.search.query.clone();
    let cursor = if more {
        let Some(cursor) = plan.search.page.cursor.clone() else {
            return vec![];
        };
        Some(cursor)
    } else {
        None
    };
    state.builder.error = None;
    state.request(
        ReadTarget::FindSource,
        ReadRequest::Picker { tab, query, cursor },
    )
}

fn accept(
    state: &mut PersonalState,
    target: SourceTarget,
    title: String,
) -> Vec<Effect> {
    let Some(plan) = &mut state.builder.plan else {
        return vec![];
    };
    match &mut plan.destination {
        Destination::Personal { draft, remaining } => {
            let Some(source) = remaining.front() else {
                return vec![];
            };
            let Some(id) = draft.add_source(target, title) else {
                state.builder.error = Some("That source is already in the rotation. Choose another or skip it.".into());
                return vec![];
            };
            let row = draft.source_mut(id).expect("added source");
            row.progress = commands::progress(source.progress_policy);
            row.start = source.independent_start.map(commands::start_at);
            row.processing = commands::processing(source.collection_processing);
            row.caught_up = commands::caught_up(source.caught_up);
            advance(state)
        }
        Destination::Lineup {
            title: name,
            max_entries,
            ..
        } => {
            let SourceTarget::Collection(id) = target else {
                return vec![];
            };
            vec![Effect::BuildLineup(Lineup {
                id,
                collection_title: title,
                title: name.clone(),
                max_entries: *max_entries,
            })]
        }
    }
}

fn advance(state: &mut PersonalState) -> Vec<Effect> {
    let Some(plan) = &mut state.builder.plan else {
        return vec![];
    };
    let Destination::Personal { draft, remaining } = &mut plan.destination
    else {
        return vec![];
    };
    if remaining.len() > 1 {
        remaining.pop_front();
        return start_source(state);
    }
    if state.draft.is_some()
        || state
            .limits
            .as_ref()
            .is_none_or(|limits| draft.validate(limits).is_err())
    {
        state.builder.error = Some(
            "This schedule can’t be used. Edit the idea to try again.".into(),
        );
        return vec![];
    }
    let id = draft.id;
    state.draft = Some(std::mem::take(draft));
    state.preview = None;
    state.forecast_error = None;
    state.definition_review = None;
    state.preset_seed = None;
    state.preset_follow = None;
    state.builder = Builder::default();
    // Replace the builder so Back from review goes to the guide.
    let mut effects =
        state.navigate(Route::Sources(id), FocusKey::Name(id), false);
    effects.extend(state.preview());
    effects
}

pub(crate) fn finish_lineup(state: &mut PersonalState) {
    state.builder = Builder::default();
    if let Some(parent) = state.parents.pop()
        && state.restore_presentation(&parent)
    {
        return;
    }
    state.navigate(Route::Directory, FocusKey::NewChannel, false);
}

#[cfg(test)]
pub(crate) use tests::seed_collection_step;
#[cfg(test)]
#[path = "builder/tests.rs"]
mod tests;
