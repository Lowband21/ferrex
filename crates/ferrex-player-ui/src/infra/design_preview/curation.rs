//! Deterministic assisted-curation interaction model for the opt-in preview.
//! No provider, persistence, watch-state, or collection mutation lives here.

use ferrex_model::MovieID;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogTitle {
    pub id: MovieID,
    pub title: String,
    pub note: String,
    pub direction: String,
    pub intense: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FeedbackScope {
    Title,
    Direction,
    Session,
}

impl std::fmt::Display for FeedbackScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Title => "Only this title",
            Self::Direction => "This suggestion direction",
            Self::Session => "This exploration",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FeedbackReason {
    TooIntense,
    WrongFit,
}

impl std::fmt::Display for FeedbackReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooIntense => "Too intense",
            Self::WrongFit => "Wrong fit for this exploration",
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackDraft {
    pub target: MovieID,
    pub scope: FeedbackScope,
    pub reason: FeedbackReason,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choices {
    pub references: Vec<MovieID>,
    pub saved: Vec<MovieID>,
    pub skipped: Vec<MovieID>,
    pub disliked: Vec<MovieID>,
    pub excluded_directions: Vec<String>,
    pub prefer_calm: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalChange {
    pub label: String,
    pub before: Choices,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Route {
    Entry,
    Workspace,
    Detail(MovieID),
    Away,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Surface {
    Candidates,
    Library,
}

/// Stable control identity; media targets never depend on their position in a row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FocusTarget {
    Begin,
    Return,
    Undo,
    Leave,
    OpenLibrary,
    CloseLibrary,
    Search,
    FindMore,
    TryFailure,
    Retry,
    ReferenceInspect(MovieID),
    RemoveReference(MovieID),
    SavedInspect(MovieID),
    RemoveSaved(MovieID),
    DetailReference(MovieID),
    DetailSave(MovieID),
    CardInspect(Surface, MovieID),
    CardSave(Surface, MovieID),
    CardReference(MovieID),
    CardSkip(MovieID),
    CardFeedback(MovieID),
    Reason(FeedbackReason),
    Scope(FeedbackScope),
    ApplyFeedback,
    CancelFeedback,
    RevisitSkipped(MovieID),
    RevisitExcluded(MovieID),
    RemoveDirection(String),
    AllowIntensity,
}

impl FocusTarget {
    pub fn media_id(&self) -> Option<MovieID> {
        match self {
            Self::ReferenceInspect(id)
            | Self::RemoveReference(id)
            | Self::SavedInspect(id)
            | Self::RemoveSaved(id)
            | Self::DetailReference(id)
            | Self::DetailSave(id)
            | Self::CardInspect(_, id)
            | Self::CardSave(_, id)
            | Self::CardReference(id)
            | Self::CardSkip(id)
            | Self::CardFeedback(id)
            | Self::RevisitSkipped(id)
            | Self::RevisitExcluded(id) => Some(*id),
            _ => None,
        }
    }

    fn action(&self) -> Option<Action> {
        Some(match self {
            Self::Begin => Action::Begin,
            Self::Return => Action::Return,
            Self::Undo => Action::Undo,
            Self::Leave => Action::Leave,
            Self::OpenLibrary => Action::OpenLibrary,
            Self::CloseLibrary => Action::CloseLibrary,
            Self::Search => return None,
            Self::FindMore | Self::Retry => Action::FindMore { fail: false },
            Self::TryFailure => Action::FindMore { fail: true },
            Self::ReferenceInspect(id)
            | Self::SavedInspect(id)
            | Self::CardInspect(_, id) => Action::Inspect(*id),
            Self::RemoveReference(id) => Action::RemoveReference(*id),
            Self::RemoveSaved(id) => Action::RemoveSaved(*id),
            Self::DetailReference(id) | Self::CardReference(id) => {
                Action::AddReference(*id)
            }
            Self::DetailSave(id) | Self::CardSave(_, id) => Action::Save(*id),
            Self::CardSkip(id) => Action::Skip(*id),
            Self::CardFeedback(id) => Action::OpenFeedback(*id),
            Self::Reason(reason) => Action::FeedbackReason(*reason),
            Self::Scope(scope) => Action::FeedbackScope(*scope),
            Self::ApplyFeedback => Action::ApplyFeedback,
            Self::CancelFeedback => Action::CancelFeedback,
            Self::RevisitSkipped(id) | Self::RevisitExcluded(id) => {
                Action::Reconsider(*id)
            }
            Self::RemoveDirection(direction) => {
                Action::RemoveDirection(direction.clone())
            }
            Self::AllowIntensity => Action::AllowIntensity,
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeyboardFocus {
    pub target: Option<FocusTarget>,
    pub visible: bool,
    pub epoch: u64,
    pub detail_return: Option<FocusTarget>,
    pub library_return: Option<FocusTarget>,
    pub feedback_return: Option<FocusTarget>,
    pub away_return: Option<FocusTarget>,
    pub last_reveal: Option<RevealGeometry>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RevealGeometry {
    pub top: f32,
    pub height: f32,
    pub viewport_height: f32,
    pub content_height: f32,
    pub previous_offset: f32,
    pub offset: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestTicket {
    pub session_id: Uuid,
    pub input_revision: u64,
    pub request_id: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: Uuid,
    /// Monotonic user-decision revision. Undo advances it, never rewinds it.
    pub revision: u64,
    pub catalog: Vec<CatalogTitle>,
    pub choices: Choices,
    pub proposed: Vec<MovieID>,
    pub history: Vec<LocalChange>,
    pub pending: Option<RequestTicket>,
    pub next_request: u64,
    pub ignored_responses: u64,
    pub route: Route,
    pub library_open: bool,
    pub query: String,
    #[serde(default, alias = "scroll_y")]
    pub candidates_scroll_y: f32,
    #[serde(default)]
    pub library_scroll_y: f32,
    #[serde(default)]
    pub detail_origin: Option<Surface>,
    #[serde(default)]
    pub keyboard: KeyboardFocus,
    pub feedback: Option<FeedbackDraft>,
    pub notice: String,
    pub failure: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Action {
    TraverseFocus {
        backwards: bool,
        search_focused: bool,
    },
    ActivateFocused {
        search_focused: bool,
    },
    ActivateTarget(FocusTarget),
    Back,
    FocusMeasured {
        target: FocusTarget,
        epoch: u64,
        surface: Surface,
        geometry: RevealGeometry,
    },
    Begin,
    FindMore {
        fail: bool,
    },
    Received {
        ticket: RequestTicket,
        result: Result<Vec<MovieID>, String>,
    },
    Save(MovieID),
    RemoveSaved(MovieID),
    Skip(MovieID),
    Reconsider(MovieID),
    AddReference(MovieID),
    RemoveReference(MovieID),
    RemoveDirection(String),
    AllowIntensity,
    OpenFeedback(MovieID),
    FeedbackScope(FeedbackScope),
    FeedbackReason(FeedbackReason),
    ApplyFeedback,
    CancelFeedback,
    Undo,
    Inspect(MovieID),
    Return,
    Leave,
    OpenLibrary,
    CloseLibrary,
    Search(String),
    Scrolled {
        surface: Surface,
        y: f32,
    },
}

#[derive(Debug, Clone)]
pub enum Effect {
    None,
    Request {
        ticket: RequestTicket,
        fail: bool,
        candidates: Vec<MovieID>,
    },
    Inspect(MovieID),
    Leave,
    RestoreSurface {
        surface: Surface,
        y: f32,
    },
    RevealScroll {
        surface: Surface,
        y: f32,
    },
}

impl Session {
    pub fn new(catalog: Vec<CatalogTitle>) -> Self {
        let references = catalog
            .first()
            .map(|title| vec![title.id])
            .unwrap_or_default();
        Self {
            id: Uuid::new_v4(), revision: 0, catalog,
            choices: Choices { references, ..Choices::default() },
            proposed: Vec::new(), history: Vec::new(), pending: None,
            next_request: 0, ignored_responses: 0, route: Route::Entry,
            library_open: false, query: String::new(), candidates_scroll_y: 0.0,
            library_scroll_y: 0.0, detail_origin: None, feedback: None,
            keyboard: KeyboardFocus::default(),
            notice: "Start from the title you are already viewing. References are not saved members.".into(),
            failure: None,
        }
    }

    pub fn title(&self, id: MovieID) -> Option<&CatalogTitle> {
        self.catalog.iter().find(|title| title.id == id)
    }

    pub fn surface(&self) -> Surface {
        if self.library_open {
            Surface::Library
        } else {
            Surface::Candidates
        }
    }

    fn restore_surface(&self) -> Effect {
        Effect::RestoreSurface {
            surface: self.surface(),
            y: if self.library_open {
                self.library_scroll_y
            } else {
                self.candidates_scroll_y
            },
        }
    }

    fn allowed(&self, id: MovieID) -> bool {
        self.title(id).is_some_and(|title| {
            !self.choices.disliked.contains(&id)
                && !self.choices.excluded_directions.contains(&title.direction)
                && !(self.choices.prefer_calm && title.intense)
        })
    }

    pub fn visible_candidates(&self) -> Vec<MovieID> {
        self.proposed
            .iter()
            .copied()
            .filter(|id| {
                !self.choices.saved.contains(id)
                    && !self.choices.references.contains(id)
                    && !self.choices.skipped.contains(id)
                    && self.allowed(*id)
            })
            .collect()
    }

    fn change(&mut self, label: &str, edit: impl FnOnce(&mut Choices)) {
        let before = self.choices.clone();
        edit(&mut self.choices);
        if before == self.choices {
            return;
        }
        self.history.push(LocalChange {
            label: label.into(),
            before,
        });
        self.revision += 1;
        let superseded = self.pending.take().is_some();
        self.failure = None;
        self.notice = if superseded {
            format!(
                "{label}. The pending response is superseded; your choices take priority."
            )
        } else {
            format!(
                "{label}. Saved in this preview session; Undo is available."
            )
        };
    }

    fn request(&mut self, fail: bool) -> Effect {
        self.next_request += 1;
        let ticket = RequestTicket {
            session_id: self.id,
            input_revision: self.revision,
            request_id: self.next_request,
        };
        self.pending = Some(ticket);
        self.failure = None;
        self.notice = "Looking for more; current candidates and saved members stay available.".into();
        let candidates = self
            .catalog
            .iter()
            .filter(|title| {
                !self.proposed.contains(&title.id)
                    && !self.choices.references.contains(&title.id)
                    && !self.choices.saved.contains(&title.id)
                    && !self.choices.skipped.contains(&title.id)
                    && self.allowed(title.id)
            })
            .take(3)
            .map(|title| title.id)
            .collect();
        Effect::Request {
            ticket,
            fail,
            candidates,
        }
    }

    pub fn library_results(&self) -> Vec<MovieID> {
        let query = self.query.to_lowercase();
        self.catalog
            .iter()
            .filter(|title| title.title.to_lowercase().contains(&query))
            .map(|title| title.id)
            .collect()
    }

    /// Same control identities drive pointer dispatch, keyboard traversal and rendering.
    pub fn all_focus_targets(&self) -> Vec<FocusTarget> {
        use FocusTarget as F;
        match self.route {
            Route::Entry => return vec![F::Begin],
            Route::Away => return vec![F::Return],
            Route::Detail(id) => {
                let mut targets = vec![F::Return, F::DetailReference(id)];
                if !self.choices.saved.contains(&id) {
                    targets.push(F::DetailSave(id));
                }
                return targets;
            }
            Route::Workspace => {}
        }
        let mut targets = Vec::new();
        if !self.history.is_empty() {
            targets.push(F::Undo);
        }
        targets.push(F::Leave);
        for id in &self.choices.references {
            targets.extend([F::ReferenceInspect(*id), F::RemoveReference(*id)]);
        }
        targets.push(F::OpenLibrary);
        for id in &self.choices.saved {
            targets.extend([F::SavedInspect(*id), F::RemoveSaved(*id)]);
        }
        if self.library_open {
            targets.extend([F::Search, F::CloseLibrary]);
            for id in self.library_results() {
                if !self.choices.saved.contains(&id) {
                    targets.push(F::CardSave(Surface::Library, id));
                }
                targets.extend([
                    F::CardReference(id),
                    F::CardInspect(Surface::Library, id),
                ]);
            }
        } else {
            targets.extend([F::FindMore, F::TryFailure]);
            if self.failure.is_some() {
                targets.push(F::Retry);
            }
            for id in self.visible_candidates() {
                targets.extend([
                    F::CardSave(Surface::Candidates, id),
                    F::CardSkip(id),
                    F::CardInspect(Surface::Candidates, id),
                    F::CardFeedback(id),
                ]);
            }
        }
        if self.feedback.is_some() {
            targets.extend(Self::feedback_targets());
        }
        targets.extend(
            self.choices.skipped.iter().copied().map(F::RevisitSkipped),
        );
        targets.extend(
            self.choices
                .disliked
                .iter()
                .copied()
                .map(F::RevisitExcluded),
        );
        targets.extend(
            self.choices
                .excluded_directions
                .iter()
                .cloned()
                .map(F::RemoveDirection),
        );
        if self.choices.prefer_calm {
            targets.push(F::AllowIntensity);
        }
        targets
    }

    fn feedback_targets() -> Vec<FocusTarget> {
        use FocusTarget as F;
        vec![
            F::Reason(FeedbackReason::WrongFit),
            F::Reason(FeedbackReason::TooIntense),
            F::Scope(FeedbackScope::Title),
            F::Scope(FeedbackScope::Direction),
            F::Scope(FeedbackScope::Session),
            F::ApplyFeedback,
            F::CancelFeedback,
        ]
    }

    pub fn focus_targets(&self) -> Vec<FocusTarget> {
        if self.route == Route::Workspace && self.feedback.is_some() {
            Self::feedback_targets()
        } else {
            self.all_focus_targets()
        }
    }

    fn set_focus(&mut self, target: Option<FocusTarget>) {
        self.keyboard.target = target;
        self.keyboard.epoch = self.keyboard.epoch.wrapping_add(1);
    }

    fn reconcile_focus(&mut self, prior: &[FocusTarget]) {
        let targets = self.focus_targets();
        let Some(current) = self.keyboard.target.clone() else {
            return;
        };
        if targets.contains(&current) {
            return;
        }
        let same_media = current
            .media_id()
            .and_then(|id| targets.iter().find(|t| t.media_id() == Some(id)))
            .cloned();
        let position = prior.iter().position(|t| t == &current).unwrap_or(0);
        self.set_focus(same_media.or_else(|| {
            targets
                .get(position.min(targets.len().saturating_sub(1)))
                .cloned()
        }));
    }

    pub fn update(&mut self, action: Action) -> Effect {
        let prior = self.focus_targets();
        let action = match action {
            Action::TraverseFocus {
                backwards,
                search_focused,
            } => {
                self.keyboard.visible = true;
                if search_focused {
                    self.keyboard.target = Some(FocusTarget::Search);
                }
                let at =
                    self.keyboard.target.as_ref().and_then(|target| {
                        prior.iter().position(|t| t == target)
                    });
                let next = if prior.is_empty() {
                    None
                } else {
                    let index = match at {
                        Some(index) if backwards => {
                            (index + prior.len() - 1) % prior.len()
                        }
                        Some(index) => (index + 1) % prior.len(),
                        None if backwards => prior.len() - 1,
                        None => 0,
                    };
                    prior.get(index).cloned()
                };
                self.set_focus(next);
                return Effect::None;
            }
            Action::ActivateFocused { search_focused } => {
                self.keyboard.visible = true;
                if search_focused {
                    // Enter exits typing to inspection; it never saves or requests suggestions.
                    let first =
                        self.library_results().first().copied().map(|id| {
                            FocusTarget::CardInspect(Surface::Library, id)
                        });
                    self.set_focus(first.or(Some(FocusTarget::Search)));
                    return Effect::None;
                }
                let target = self
                    .keyboard
                    .target
                    .clone()
                    .filter(|t| prior.contains(t))
                    .or_else(|| prior.first().cloned());
                self.set_focus(target.clone());
                let Some(action) = target.and_then(|target| target.action())
                else {
                    return Effect::None;
                };
                action
            }
            Action::ActivateTarget(target) => {
                if !self.all_focus_targets().contains(&target) {
                    return Effect::None;
                }
                self.keyboard.visible = false;
                self.set_focus(Some(target.clone()));
                let Some(action) = target.action() else {
                    return Effect::None;
                };
                action
            }
            Action::Back => {
                self.keyboard.visible = true;
                match self.route {
                    Route::Workspace if self.feedback.is_some() => {
                        Action::CancelFeedback
                    }
                    Route::Workspace if self.library_open => {
                        Action::CloseLibrary
                    }
                    Route::Workspace => Action::Leave,
                    Route::Detail(_) | Route::Away => Action::Return,
                    Route::Entry => return Effect::None,
                }
            }
            Action::FocusMeasured {
                target,
                epoch,
                surface,
                geometry,
            } if self.route == Route::Workspace
                && surface == self.surface()
                && epoch == self.keyboard.epoch
                && self.keyboard.target.as_ref() == Some(&target)
                && self.focus_targets().contains(&target)
                && [
                    geometry.top,
                    geometry.height,
                    geometry.viewport_height,
                    geometry.content_height,
                    geometry.previous_offset,
                    geometry.offset,
                ]
                .iter()
                .all(|v| v.is_finite() && *v >= 0.0) =>
            {
                self.keyboard.last_reveal = Some(geometry);
                // Iced widget operations do not emit the user on_scroll callback.
                // Keep the exact accepted destination for the later detail return.
                match surface {
                    Surface::Candidates => {
                        self.candidates_scroll_y = geometry.offset
                    }
                    Surface::Library => self.library_scroll_y = geometry.offset,
                }
                if (geometry.offset - geometry.previous_offset).abs() < 0.5 {
                    return Effect::None;
                }
                return Effect::RevealScroll {
                    surface,
                    y: geometry.offset,
                };
            }
            Action::FocusMeasured { .. } => return Effect::None,
            action => action,
        };
        let returning_from = self.route;
        let restore = match &action {
            Action::Inspect(_) if self.route == Route::Workspace => {
                self.keyboard.detail_return = self.keyboard.target.clone();
                Some(FocusTarget::Return)
            }
            Action::Return => match returning_from {
                Route::Detail(_) => self.keyboard.detail_return.take(),
                Route::Away => self.keyboard.away_return.take(),
                _ => None,
            },
            Action::OpenLibrary => {
                self.keyboard.library_return = self.keyboard.target.clone();
                Some(FocusTarget::Search)
            }
            Action::CloseLibrary => self
                .keyboard
                .library_return
                .take()
                .or(Some(FocusTarget::OpenLibrary)),
            Action::OpenFeedback(_) => {
                self.keyboard.feedback_return = self.keyboard.target.clone();
                Some(FocusTarget::Scope(FeedbackScope::Title))
            }
            Action::CancelFeedback | Action::ApplyFeedback => {
                self.keyboard.feedback_return.take()
            }
            Action::Leave => {
                self.keyboard.away_return = self.keyboard.target.clone();
                Some(FocusTarget::Return)
            }
            Action::Begin => Some(FocusTarget::FindMore),
            Action::Search(_) => Some(FocusTarget::Search),
            _ => None,
        };
        let effect = self.update_inner(action);
        if let Some(target) = restore {
            self.set_focus(Some(target));
        }
        self.reconcile_focus(&prior);
        effect
    }

    fn update_inner(&mut self, action: Action) -> Effect {
        match action {
            Action::Begin => {
                self.route = Route::Workspace;
                return self.request(false);
            }
            Action::FindMore { fail } => return self.request(fail),
            Action::Received { ticket, result } => {
                if self.pending != Some(ticket)
                    || ticket.session_id != self.id
                    || ticket.input_revision != self.revision
                {
                    self.ignored_responses += 1;
                    return Effect::None;
                }
                self.pending = None;
                match result {
                    Ok(ids) => {
                        let count = ids.len();
                        for id in ids {
                            if self.title(id).is_some()
                                && !self.proposed.contains(&id)
                            {
                                self.proposed.push(id);
                            }
                        }
                        self.notice = if count == 0 {
                            "No more matches in this small fixture. Adjust a direction, Undo, or add from the library.".into()
                        } else {
                            format!(
                                "{count} provisional suggestions. Save any subset; nothing is saved automatically."
                            )
                        };
                    }
                    Err(error) => {
                        self.failure = Some(error);
                        self.notice = "Your references, candidates and saved members are unchanged. Retry when ready.".into();
                    }
                }
            }
            Action::Save(id) if self.title(id).is_some() => {
                self.change("Saved title", |choices| {
                    if !choices.saved.contains(&id) {
                        choices.saved.push(id);
                    }
                    choices.skipped.retain(|value| *value != id);
                    choices.disliked.retain(|value| *value != id);
                })
            }
            Action::RemoveSaved(id) => self.change(
                "Removed saved member; no dislike recorded",
                |choices| choices.saved.retain(|value| *value != id),
            ),
            Action::Skip(id) if self.title(id).is_some() => self.change(
                "Skipped for now; no dislike or direction change",
                |choices| {
                    if !choices.skipped.contains(&id) {
                        choices.skipped.push(id);
                    }
                },
            ),
            Action::Reconsider(id) => {
                self.change("Cleared title-specific skip and exclusion", |choices| {
                    choices.skipped.retain(|value| *value != id);
                    choices.disliked.retain(|value| *value != id);
                });
                if !self.allowed(id) {
                    self.notice.push_str(" This title remains hidden by broader steering; remove that direction or allow intense suggestions below.");
                }
            }
            Action::AddReference(id) if self.title(id).is_some() => self
                .change(
                    "Added reference; not automatically saved",
                    |choices| {
                        if !choices.references.contains(&id) {
                            choices.references.push(id);
                        }
                    },
                ),
            Action::RemoveReference(id) => self
                .change("Removed reference", |choices| {
                    choices.references.retain(|value| *value != id)
                }),
            Action::RemoveDirection(direction) => self.change(
                "Removed direction filter; saved members and references retained",
                |choices| choices.excluded_directions.retain(|value| *value != direction),
            ),
            Action::AllowIntensity => self.change(
                "Allowed intense suggestions; saved members and references retained",
                |choices| choices.prefer_calm = false,
            ),
            Action::OpenFeedback(id) if self.title(id).is_some() => {
                self.feedback = Some(FeedbackDraft {
                    target: id,
                    scope: FeedbackScope::Title,
                    reason: FeedbackReason::WrongFit,
                })
            }
            Action::FeedbackScope(scope) => {
                if let Some(draft) = &mut self.feedback {
                    draft.scope = scope;
                }
            }
            Action::FeedbackReason(reason) => {
                if let Some(draft) = &mut self.feedback {
                    draft.reason = reason;
                }
            }
            Action::ApplyFeedback => {
                if let Some(draft) = self.feedback.take() {
                    let direction = self
                        .title(draft.target)
                        .map(|title| title.direction.clone())
                        .unwrap_or_default();
                    let label = format!("Feedback applied to {}", draft.scope);
                    self.change(&label, |choices| match draft.scope {
                        FeedbackScope::Title => {
                            if !choices.disliked.contains(&draft.target) {
                                choices.disliked.push(draft.target);
                            }
                        }
                        FeedbackScope::Direction => {
                            if !choices.excluded_directions.contains(&direction)
                            {
                                choices.excluded_directions.push(direction);
                            }
                        }
                        FeedbackScope::Session => {
                            if draft.reason == FeedbackReason::TooIntense {
                                choices.prefer_calm = true;
                            } else if !choices
                                .excluded_directions
                                .contains(&direction)
                            {
                                choices.excluded_directions.push(direction);
                            }
                        }
                    });
                }
            }
            Action::CancelFeedback => self.feedback = None,
            Action::Undo => {
                if let Some(change) = self.history.pop() {
                    self.choices = change.before;
                    self.revision += 1;
                    self.pending = None;
                    self.failure = None;
                    self.feedback = None;
                    self.notice = format!(
                        "Undid: {}. Earlier responses cannot overwrite this revision.",
                        change.label
                    );
                }
            }
            Action::Inspect(id) if self.title(id).is_some() => {
                if self.route == Route::Workspace {
                    self.detail_origin = Some(self.surface());
                }
                self.route = Route::Detail(id);
                return Effect::Inspect(id);
            }
            Action::Return => {
                if let Some(origin) = self.detail_origin.take() {
                    self.library_open = origin == Surface::Library;
                }
                self.route = Route::Workspace;
                return self.restore_surface();
            }
            Action::Leave => {
                self.route = Route::Away;
                return Effect::Leave;
            }
            Action::OpenLibrary => {
                self.library_open = true;
                self.feedback = None;
                return self.restore_surface();
            }
            Action::CloseLibrary => {
                self.library_open = false;
                return self.restore_surface();
            }
            Action::Search(query) => self.query = query,
            Action::Scrolled { surface, y }
                if self.route == Route::Workspace
                    && surface == self.surface()
                    && y.is_finite() && y >= 0.0 => {
                match surface {
                    Surface::Candidates => self.candidates_scroll_y = y,
                    Surface::Library => self.library_scroll_y = y,
                }
            }
            _ => {}
        }
        Effect::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn session() -> Session {
        Session::new(
            (0..7)
                .map(|index| CatalogTitle {
                    id: MovieID(Uuid::from_u128(index + 1)),
                    title: format!("Title {index}"),
                    note: String::new(),
                    direction: if index % 2 == 0 {
                        "quiet"
                    } else {
                        "spectacle"
                    }
                    .into(),
                    intense: index % 2 != 0,
                })
                .collect(),
        )
    }
    fn request(session: &mut Session) -> (RequestTicket, Vec<MovieID>) {
        let Effect::Request {
            ticket, candidates, ..
        } = session.update(Action::FindMore { fail: false })
        else {
            panic!("request")
        };
        (ticket, candidates)
    }
    #[test]
    fn partial_acceptance_skip_and_return_preserve_distinct_choices() {
        let mut s = session();
        let (ticket, ids) = request(&mut s);
        s.update(Action::Received {
            ticket,
            result: Ok(ids.clone()),
        });
        s.update(Action::Save(ids[0]));
        s.update(Action::Skip(ids[1]));
        assert_eq!(s.choices.saved, vec![ids[0]]);
        assert!(s.choices.disliked.is_empty());
        assert_eq!(s.visible_candidates(), vec![ids[2]]);
        let choices = s.choices.clone();
        s.update(Action::Leave);
        s.update(Action::Return);
        assert_eq!(s.choices, choices);
        s.update(Action::Undo);
        assert!(s.choices.skipped.is_empty());
        assert_eq!(s.choices.saved, vec![ids[0]]);
    }
    #[test]
    fn late_results_cannot_cross_session_revision_or_newer_request() {
        let mut s = session();
        let (first, ids) = request(&mut s);
        s.update(Action::AddReference(ids[0]));
        s.update(Action::Undo);
        s.update(Action::Received {
            ticket: first,
            result: Ok(ids),
        });
        assert!(s.proposed.is_empty());
        assert_eq!(s.ignored_responses, 1);
        let (old, _) = request(&mut s);
        let (new, ids) = request(&mut s);
        s.update(Action::Received {
            ticket: old,
            result: Err("old failure".into()),
        });
        assert_eq!(s.pending, Some(new));
        assert!(s.failure.is_none());
        let mut wrong = new;
        wrong.session_id = Uuid::new_v4();
        s.update(Action::Received {
            ticket: wrong,
            result: Ok(ids.clone()),
        });
        assert_eq!(s.pending, Some(new));
        s.update(Action::Received {
            ticket: new,
            result: Ok(ids),
        });
        assert_eq!(s.proposed.len(), 3);
    }
    #[test]
    fn scoped_feedback_does_not_remove_saved_members_and_can_be_undone() {
        let mut s = session();
        let (ticket, ids) = request(&mut s);
        s.update(Action::Received {
            ticket,
            result: Ok(ids.clone()),
        });
        s.update(Action::Save(ids[0]));
        s.update(Action::OpenFeedback(ids[2]));
        s.update(Action::FeedbackScope(FeedbackScope::Direction));
        s.update(Action::ApplyFeedback);
        assert!(s.choices.disliked.is_empty());
        assert_eq!(s.choices.saved, vec![ids[0]]);
        assert_eq!(s.choices.excluded_directions, vec!["spectacle"]);
        s.update(Action::Undo);
        assert!(s.choices.excluded_directions.is_empty());
        s.update(Action::OpenFeedback(ids[2]));
        s.update(Action::ApplyFeedback);
        assert_eq!(s.choices.disliked, vec![ids[2]]);
        assert!(s.choices.excluded_directions.is_empty());
        let before = s.choices.clone();
        let (ticket, _) = request(&mut s);
        s.update(Action::Received {
            ticket,
            result: Err("Simulated timeout".into()),
        });
        assert_eq!(s.choices, before);
        assert!(s.failure.is_some());
    }

    #[test]
    fn steering_can_be_removed_after_saves_and_reconsider_reports_remaining_filter()
     {
        let mut s = session();
        let (ticket, ids) = request(&mut s);
        s.update(Action::Received {
            ticket,
            result: Ok(ids.clone()),
        });
        s.update(Action::Skip(ids[2]));
        s.update(Action::OpenFeedback(ids[0]));
        s.update(Action::FeedbackScope(FeedbackScope::Direction));
        s.update(Action::ApplyFeedback);
        s.update(Action::Save(ids[1]));
        let saved = s.choices.saved.clone();
        let references = s.choices.references.clone();
        s.update(Action::Reconsider(ids[2]));
        assert!(s.choices.skipped.is_empty());
        assert!(!s.visible_candidates().contains(&ids[2]));
        assert!(s.notice.contains("remains hidden by broader steering"));
        s.update(Action::RemoveDirection("spectacle".into()));
        assert!(s.visible_candidates().contains(&ids[2]));
        assert_eq!(s.choices.saved, saved);
        assert_eq!(s.choices.references, references);

        s.update(Action::OpenFeedback(ids[0]));
        s.update(Action::FeedbackScope(FeedbackScope::Session));
        s.update(Action::FeedbackReason(FeedbackReason::TooIntense));
        s.update(Action::ApplyFeedback);
        assert!(!s.visible_candidates().contains(&ids[2]));
        s.update(Action::AllowIntensity);
        assert!(s.visible_candidates().contains(&ids[2]));
        assert_eq!(s.choices.saved, saved);
        assert_eq!(s.choices.references, references);
    }

    #[test]
    fn candidates_library_and_detail_return_keep_independent_scroll_origins() {
        let mut s = session();
        s.update(Action::Begin);
        s.update(Action::Scrolled {
            surface: Surface::Candidates,
            y: 412.0,
        });
        assert!(matches!(
            s.update(Action::OpenLibrary),
            Effect::RestoreSurface {
                surface: Surface::Library,
                y: 0.0
            }
        ));
        s.update(Action::Search("Title".into()));
        s.update(Action::Scrolled {
            surface: Surface::Library,
            y: 91.0,
        });
        // A delayed scroll notification from the hidden surface cannot corrupt its origin.
        s.update(Action::Scrolled {
            surface: Surface::Candidates,
            y: 999.0,
        });
        s.update(Action::Inspect(s.catalog[2].id));
        assert_eq!(s.detail_origin, Some(Surface::Library));
        s.update(Action::Scrolled {
            surface: Surface::Library,
            y: 888.0,
        });
        assert!(matches!(
            s.update(Action::Return),
            Effect::RestoreSurface {
                surface: Surface::Library,
                y: 91.0
            }
        ));
        assert_eq!(s.query, "Title");
        assert!(matches!(
            s.update(Action::CloseLibrary),
            Effect::RestoreSurface {
                surface: Surface::Candidates,
                y: 412.0
            }
        ));
        s.update(Action::Inspect(s.catalog[3].id));
        assert!(matches!(
            s.update(Action::Return),
            Effect::RestoreSurface {
                surface: Surface::Candidates,
                y: 412.0
            }
        ));
        s.update(Action::Leave);
        assert!(matches!(
            s.update(Action::Return),
            Effect::RestoreSurface {
                surface: Surface::Candidates,
                y: 412.0
            }
        ));
        assert!(matches!(
            s.update(Action::OpenLibrary),
            Effect::RestoreSurface {
                surface: Surface::Library,
                y: 91.0
            }
        ));
    }
    #[test]
    fn keyboard_search_and_layered_back_restore_exact_controls_without_saving()
    {
        let mut s = session();
        s.update(Action::Begin);
        let id = s.catalog[2].id;
        s.update(Action::ActivateTarget(FocusTarget::OpenLibrary));
        assert_eq!(s.keyboard.target, Some(FocusTarget::Search));
        s.update(Action::Search(s.catalog[2].title.clone()));
        s.update(Action::ActivateFocused {
            search_focused: true,
        });
        assert_eq!(
            s.keyboard.target,
            Some(FocusTarget::CardInspect(Surface::Library, id))
        );
        assert!(s.choices.saved.is_empty());
        s.update(Action::Scrolled {
            surface: Surface::Library,
            y: 321.0,
        });
        assert!(
            matches!(s.update(Action::ActivateFocused { search_focused: false }), Effect::Inspect(value) if value == id)
        );
        assert!(matches!(
            s.update(Action::Back),
            Effect::RestoreSurface {
                surface: Surface::Library,
                y: 321.0
            }
        ));
        assert_eq!(
            s.keyboard.target,
            Some(FocusTarget::CardInspect(Surface::Library, id))
        );
        s.update(Action::Back);
        assert!(!s.library_open);
        assert_eq!(s.keyboard.target, Some(FocusTarget::OpenLibrary));
        s.update(Action::Back);
        assert_eq!(s.route, Route::Away);
        s.update(Action::ActivateFocused {
            search_focused: false,
        });
        assert_eq!(s.route, Route::Workspace);
        assert_eq!(s.keyboard.target, Some(FocusTarget::OpenLibrary));
        assert!(s.choices.saved.is_empty());
    }

    #[test]
    fn keyboard_feedback_traps_and_restores_and_stale_geometry_cannot_scroll() {
        let mut s = session();
        s.update(Action::Begin);
        let (ticket, ids) = request(&mut s);
        s.update(Action::Received {
            ticket,
            result: Ok(ids.clone()),
        });
        let origin = FocusTarget::CardFeedback(ids[0]);
        s.update(Action::ActivateTarget(origin.clone()));
        s.update(Action::TraverseFocus {
            backwards: true,
            search_focused: false,
        });
        assert_eq!(
            s.keyboard.target,
            Some(FocusTarget::Reason(FeedbackReason::TooIntense))
        );
        s.update(Action::Back);
        assert!(s.feedback.is_none());
        assert_eq!(s.keyboard.target, Some(origin.clone()));
        let epoch = s.keyboard.epoch;
        let geometry = RevealGeometry {
            top: 800.0,
            height: 30.0,
            viewport_height: 400.0,
            content_height: 1000.0,
            previous_offset: 0.0,
            offset: 438.0,
        };
        assert!(matches!(
            s.update(Action::FocusMeasured {
                target: origin.clone(),
                epoch,
                surface: Surface::Candidates,
                geometry
            }),
            Effect::RevealScroll { y: 438.0, .. }
        ));
        assert_eq!(
            s.candidates_scroll_y, 438.0,
            "programmatic reveal must also persist the return offset"
        );
        s.update(Action::TraverseFocus {
            backwards: false,
            search_focused: false,
        });
        assert!(matches!(
            s.update(Action::FocusMeasured {
                target: origin,
                epoch,
                surface: Surface::Candidates,
                geometry
            }),
            Effect::None
        ));
        let current = s.keyboard.target.clone();
        let (ticket, ids) = request(&mut s);
        s.update(Action::Received {
            ticket,
            result: Ok(ids),
        });
        assert_eq!(
            s.keyboard.target, current,
            "response arrival must not steal focus"
        );
    }
}
