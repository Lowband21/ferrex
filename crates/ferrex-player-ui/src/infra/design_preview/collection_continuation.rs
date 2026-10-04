//! Finite authored continuation model. Production Save is the membership authority.
pub use super::pair::{BrowseContext, Work};
use ferrex_core::api::types::collections::CollectionId;
use ferrex_model::MediaID;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facet {
    pub id: String,
    pub label: String,
    pub evidence: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Route {
    Collection,
    Exploration,
    Inspect,
    ReferenceSearch,
    Away,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    Undecided,
    Skipped,
    Retained,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Occurrence {
    pub id: Uuid,
    pub media: MediaID,
    pub revision: u64,
    pub decision: Decision,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    More,
    Less,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    ThisSuggestion(Uuid),
    RemainingSuggestions,
    NextSuggestions,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feedback {
    pub occurrence: Option<Uuid>,
    pub facet: String,
    pub direction: Direction,
    pub scope: Scope,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reference {
    pub media: MediaID,
    pub aspect: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operation {
    Initial,
    ReplaceOccurrence(Uuid),
    ReviseRemaining,
    Append,
}
/// Authored route is selected by operation kind, current selected title, and facet.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteReply {
    pub operation: OperationKind,
    pub source: Option<MediaID>,
    pub facet: Option<String>,
    pub results: Vec<MediaID>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OperationKind {
    Initial,
    Replace,
    Remaining,
    Append,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Normal,
    Failure,
    NoAlternative,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Idle,
    Pending,
    Failed,
    NoAlternative,
    Comparing,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    pub session: Uuid,
    pub account: String,
    pub request: Uuid,
    pub generation: u64,
    pub pool_revision: u64,
    pub operation: Operation,
    pub affected: Vec<(Uuid, u64)>,
    pub feedback: Option<Feedback>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Presence {
    Present,
    Absent,
    Unconfirmed,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Membership {
    pub media: MediaID,
    pub destination: CollectionId,
    pub presence: Presence,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Comparison {
    pub ticket: Ticket,
    pub results: Vec<MediaID>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalUndo {
    pub expected_revision: u64,
    pub before: Vec<Occurrence>,
    pub after: Vec<Occurrence>,
    pub feedback_index: Option<usize>,
    pub feedback_committed: Option<Feedback>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: Uuid,
    pub packet_hash: String,
    pub destination: CollectionId,
    pub destination_title: String,
    pub works: Vec<Work>,
    pub facets: Vec<Facet>,
    pub authored_routes: Vec<RouteReply>,
    pub pool: Vec<Occurrence>,
    pub pool_revision: u64,
    pub generation: u64,
    pub pending: Option<Ticket>,
    pub last_operation: Operation,
    pub references: Vec<Reference>,
    pub feedback: Vec<Feedback>,
    pub draft: Option<Feedback>,
    pub comparison: Option<Comparison>,
    pub undo: Option<LocalUndo>,
    pub membership: Vec<Membership>,
    pub unresolved: Vec<(MediaID, CollectionId)>,
    pub review_save: Option<(MediaID, CollectionId)>,
    pub future_facet: Option<String>,
    pub seen: Vec<MediaID>,
    pub pending_reference: Option<MediaID>,
    pub scope_open: bool,
    pub next_outcome: Outcome,
    pub route: Route,
    pub status: Status,
    pub notice: Option<String>,
    pub focus: usize,
    pub collection_return_focus: Option<usize>,
    pub scroll: f32,
    pub ignored_responses: u64,
    #[serde(skip)]
    pub origin: Option<BrowseContext>,
    #[serde(skip)]
    pub account: String,
    #[serde(skip)]
    pub reference_search: Option<ReferenceSearch>,
}
#[derive(Debug, Clone)]
pub struct ReferenceSearch {
    pub session: Uuid,
    pub account: String,
    pub generation: u64,
    pub search: crate::domains::search::SearchState,
    pub selected: Option<MediaID>,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    BeginReference(MediaID),
    ReviewSave {
        media: MediaID,
        destination: CollectionId,
    },
    AtRevision {
        session: Uuid,
        generation: u64,
        revision: u64,
        action: Box<Action>,
    },
    Begin {
        reference: MediaID,
        aspect: String,
    },
    Request(Operation),
    Retry,
    Cancel,
    Save(Uuid),
    Play(Uuid),
    Inspect(Uuid),
    Skip(Uuid),
    Retain(Uuid),
    SelectFeedback {
        occurrence: Option<Uuid>,
        facet: String,
        direction: Direction,
    },
    ChooseScope(Scope),
    ApplyRemaining,
    CancelScope,
    Undo,
    OpenReferenceSearch(String),
    UseReference(MediaID),
    ChooseReferenceAspect(String),
    SetOutcome(Outcome),
    ViewCollection,
    Resume,
    Return,
    Traverse(bool),
    Activate,
    Scroll(f32),
    Received {
        ticket: Ticket,
        result: Result<Vec<MediaID>, String>,
    },
}
impl Session {
    pub fn new(
        destination: CollectionId,
        destination_title: String,
        works: Vec<Work>,
        initial_members: Vec<MediaID>,
        authored_routes: Vec<RouteReply>,
        facets: Vec<Facet>,
        packet_hash: String,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            packet_hash,
            destination,
            destination_title,
            works,
            facets,
            authored_routes,
            pool: vec![],
            pool_revision: 0,
            generation: 0,
            pending: None,
            last_operation: Operation::Initial,
            references: vec![],
            feedback: vec![],
            draft: None,
            comparison: None,
            undo: None,
            membership: initial_members
                .into_iter()
                .map(|media| Membership {
                    media,
                    destination,
                    presence: Presence::Present,
                })
                .collect(),
            unresolved: vec![],
            review_save: None,
            future_facet: None,
            seen: vec![],
            pending_reference: None,
            scope_open: false,
            next_outcome: Outcome::Normal,
            reference_search: None,
            route: Route::Collection,
            status: Status::Idle,
            notice: None,
            focus: 0,
            collection_return_focus: None,
            scroll: 0.,
            ignored_responses: 0,
            origin: None,
            account: String::new(),
        }
    }
    pub fn work(&self, id: MediaID) -> Option<&Work> {
        self.works.iter().find(|w| w.id == id)
    }
    pub fn occurrence(&self, id: Uuid) -> Option<&Occurrence> {
        self.pool.iter().find(|o| o.id == id)
    }
    pub fn is_member(&self, id: MediaID) -> bool {
        self.membership.iter().any(|m| {
            m.media == id
                && m.destination == self.destination
                && m.presence == Presence::Present
        })
    }
    pub fn observe_membership(
        &mut self,
        media: MediaID,
        destination: CollectionId,
        presence: Presence,
    ) {
        if self.work(media).is_none() {
            return;
        }
        if presence == Presence::Unconfirmed {
            if !self.unresolved.contains(&(media, destination)) {
                self.unresolved.push((media, destination));
            }
            return;
        }
        self.unresolved.retain(|key| *key != (media, destination));
        if let Some(m) = self
            .membership
            .iter_mut()
            .find(|m| m.media == media && m.destination == destination)
        {
            m.presence = presence
        } else {
            self.membership.push(Membership {
                media,
                destination,
                presence,
            })
        }
    }
    pub fn invalidate(&mut self) {
        self.generation += 1;
        self.pending = None;
        self.comparison = None;
        if matches!(self.status, Status::Pending | Status::Comparing) {
            self.status = Status::Idle;
        }
    }
    pub fn begin(
        &mut self,
        operation: Operation,
    ) -> Option<(Ticket, Result<Vec<MediaID>, String>)> {
        if self.pending.is_some() || self.comparison.is_some() {
            return None;
        }
        let affected = match operation {
            Operation::Initial if self.pool.is_empty() => vec![],
            Operation::Append => vec![],
            Operation::ReplaceOccurrence(id) => {
                let o = self.occurrence(id)?;
                if o.decision != Decision::Undecided || self.is_member(o.media)
                {
                    return None;
                }
                vec![(id, o.revision)]
            }
            Operation::ReviseRemaining => self
                .pool
                .iter()
                .filter(|o| {
                    o.decision == Decision::Undecided
                        && !self.is_member(o.media)
                })
                .map(|o| (o.id, o.revision))
                .collect(),
            _ => return None,
        };
        if matches!(operation, Operation::ReviseRemaining)
            && affected.is_empty()
        {
            return None;
        }
        self.generation += 1;
        let ticket = Ticket {
            session: self.id,
            account: self.account.clone(),
            request: Uuid::new_v4(),
            generation: self.generation,
            pool_revision: self.pool_revision,
            operation: operation.clone(),
            affected,
            feedback: if matches!(
                operation,
                Operation::ReplaceOccurrence(_) | Operation::ReviseRemaining
            ) {
                self.draft.clone()
            } else {
                None
            },
        };
        let kind = match operation {
            Operation::Initial => OperationKind::Initial,
            Operation::Append => OperationKind::Append,
            Operation::ReplaceOccurrence(_) => OperationKind::Replace,
            Operation::ReviseRemaining => OperationKind::Remaining,
        };
        let source = if let Operation::ReplaceOccurrence(id) = operation {
            self.occurrence(id).map(|o| o.media)
        } else {
            None
        };
        let facet = if matches!(
            operation,
            Operation::ReplaceOccurrence(_) | Operation::ReviseRemaining
        ) {
            self.draft.as_ref().map(|d| d.facet.as_str())
        } else {
            self.future_facet
                .as_deref()
                .or_else(|| self.references.last().map(|r| r.aspect.as_str()))
        };
        let result = self
            .authored_routes
            .iter()
            .find(|r| {
                r.operation == kind
                    && r.source == source
                    && r.facet.as_deref().is_none_or(|f| Some(f) == facet)
            })
            .map(|r| Ok(r.results.clone()))
            .unwrap_or_else(|| Ok(vec![]));
        let result = match self.next_outcome {
            Outcome::Failure => {
                Err("Suggestions unavailable. Try again.".into())
            }
            Outcome::NoAlternative => Ok(vec![]),
            Outcome::Normal => result.map(|r| {
                if operation == Operation::Append {
                    r.into_iter()
                        .filter(|id| {
                            !self.is_member(*id)
                                && !self.pool.iter().any(|o| o.media == *id)
                        })
                        .collect()
                } else {
                    r
                }
            }),
        };
        self.next_outcome = Outcome::Normal;
        self.last_operation = operation;
        self.pending = Some(ticket.clone());
        self.status = Status::Pending;
        self.notice = None;
        Some((ticket, result))
    }
    fn valid(&self, t: &Ticket) -> bool {
        t.session == self.id
            && t.account == self.account
            && t.generation == self.generation
            && t.pool_revision == self.pool_revision
            && t.affected.iter().all(|(id, rev)| {
                self.occurrence(*id).is_some_and(|o| {
                    o.revision == *rev
                        && o.decision == Decision::Undecided
                        && !self.is_member(o.media)
                })
            })
    }
    pub fn receive(&mut self, t: Ticket, result: Result<Vec<MediaID>, String>) {
        if self.pending.as_ref() != Some(&t) {
            self.ignored_responses += 1;
            return;
        }
        if !self.valid(&t) {
            self.pending = None;
            self.status = Status::Failed;
            self.notice = Some("Suggestions changed. Try again.".into());
            return;
        }
        self.pending = None;
        let results = match result {
            Ok(r) => r,
            Err(e) => {
                self.status = Status::Failed;
                self.notice = Some(e);
                return;
            }
        };
        let mut unique = std::collections::HashSet::new();
        let invalid = results.iter().any(|id| {
            self.work(*id).is_none()
                || self.is_member(*id)
                || !unique.insert(*id)
                || self.pool.iter().any(|o| {
                    o.media == *id
                        && !t.affected.iter().any(|(target, _)| *target == o.id)
                })
        });
        if results.is_empty() {
            self.status = Status::NoAlternative;
            self.notice = Some("No alternative found".into());
            return;
        }
        if invalid
            || (!t.affected.is_empty() && results.len() != t.affected.len())
        {
            self.status = Status::Failed;
            self.notice = Some("Invalid suggestion reply. Try again.".into());
            return;
        }
        if t.affected.len() == 1
            && self
                .occurrence(t.affected[0].0)
                .is_some_and(|o| results == vec![o.media])
        {
            self.status = Status::NoAlternative;
            self.notice = Some("No alternative found".into());
            return;
        }
        for id in &results {
            if !self.seen.contains(id) {
                self.seen.push(*id)
            }
        }
        if t.operation == Operation::ReviseRemaining {
            self.comparison = Some(Comparison { ticket: t, results });
            self.status = Status::Comparing;
            return;
        }
        self.commit(t, results);
    }
    fn commit(&mut self, t: Ticket, results: Vec<MediaID>) {
        let mut before = vec![];
        let feedback_index = t.feedback.as_ref().map(|_| self.feedback.len());
        let feedback_committed = t.feedback.clone();
        let mut after = vec![];
        if t.affected.is_empty() {
            for media in results {
                self.pool.push(Occurrence {
                    id: Uuid::new_v4(),
                    media,
                    revision: 0,
                    decision: Decision::Undecided,
                })
            }
        } else {
            for ((id, _), media) in t.affected.iter().zip(results) {
                let o = self.pool.iter_mut().find(|o| o.id == *id).unwrap();
                if o.media == media {
                    continue;
                }
                before.push(o.clone());
                o.media = media;
                o.revision += 1;
                after.push(o.clone())
            }
        }
        if let Some(d) = t.feedback {
            self.feedback.push(d);
            self.draft = None;
        }
        self.pool_revision += 1;
        self.undo = if after.is_empty() {
            None
        } else {
            Some(LocalUndo {
                expected_revision: self.pool_revision,
                before,
                after,
                feedback_index,
                feedback_committed,
            })
        };
        self.status = Status::Idle;
        self.route = Route::Exploration;
    }
    pub fn apply_remaining(&mut self) {
        let Some(c) = self.comparison.take() else {
            return;
        };
        if !self.valid(&c.ticket) {
            self.status = Status::Failed;
            self.notice = Some("Suggestions changed. Compare again.".into());
            return;
        }
        self.commit(c.ticket, c.results)
    }
    pub fn undo(&mut self) -> bool {
        let Some(u) = self.undo.clone() else {
            return false;
        };
        if self.pool_revision != u.expected_revision
            || u.after.iter().any(|o| self.occurrence(o.id) != Some(o))
        {
            return false;
        }
        self.invalidate();
        for old in u.before {
            let current =
                self.pool.iter_mut().find(|o| o.id == old.id).unwrap();
            let revision = current.revision + 1;
            *current = old;
            current.revision = revision
        }
        if let Some(index) = u.feedback_index {
            if self.feedback.get(index) == u.feedback_committed.as_ref() {
                self.feedback.remove(index);
            }
        }
        self.pool_revision += 1;
        self.undo = None;
        self.status = Status::Idle;
        self.notice = None;
        true
    }
    pub fn decide(&mut self, id: Uuid, decision: Decision) {
        if self.pending.is_some() || self.comparison.is_some() {
            return;
        }
        if let Some(o) = self.pool.iter_mut().find(|o| o.id == id) {
            o.decision = decision;
            o.revision += 1;
            self.pool_revision += 1;
            self.undo = None
        }
    }
    pub fn bind(&self, action: Action) -> Action {
        Action::AtRevision {
            session: self.id,
            generation: self.generation,
            revision: self.pool_revision,
            action: Box::new(action),
        }
    }
    pub fn controls(&self) -> Vec<(&'static str, Action)> {
        if self.route == Route::Collection {
            return if self.pool.is_empty() && self.pending_reference.is_none() {
                self.membership
                    .iter()
                    .filter(|m| {
                        m.presence == Presence::Present
                            && m.destination == self.destination
                    })
                    .find(|m| {
                        self.work(m.media)
                            .is_some_and(|w| w.study_ref == "movie-09")
                    })
                    .map(|m| {
                        vec![("Find more", Action::BeginReference(m.media))]
                    })
                    .unwrap_or_default()
            } else {
                vec![("Resume exploration", Action::Resume)]
            };
        }
        if self.route != Route::Exploration {
            return vec![];
        }
        if self.pending.is_some() {
            return vec![("Cancel", Action::Cancel)];
        }
        if let Some(media) = self.pending_reference {
            let lego =
                self.work(media).is_some_and(|w| w.study_ref == "movie-09");
            return vec![
                (
                    if lego {
                        "Worlds with their own rules"
                    } else {
                        "Unusual investigations"
                    },
                    Action::ChooseReferenceAspect(if lego {
                        "world-rules".into()
                    } else {
                        "investigations".into()
                    }),
                ),
                (
                    if lego { "View collection" } else { "Cancel" },
                    if lego {
                        Action::ViewCollection
                    } else {
                        Action::CancelScope
                    },
                ),
            ];
        }
        if self.scope_open {
            let mut c = vec![];
            if let Some(id) = self.draft.as_ref().and_then(|d| d.occurrence) {
                c.push((
                    "This suggestion",
                    Action::ChooseScope(Scope::ThisSuggestion(id)),
                ));
            }
            c.extend([
                (
                    "Remaining suggestions",
                    Action::ChooseScope(Scope::RemainingSuggestions),
                ),
                (
                    "Next suggestions",
                    Action::ChooseScope(Scope::NextSuggestions),
                ),
                ("Cancel", Action::CancelScope),
            ]);
            return c;
        }
        if self.comparison.is_some() {
            return vec![
                ("Apply", Action::ApplyRemaining),
                ("Cancel", Action::CancelScope),
            ];
        }
        let mut c = vec![];
        for o in &self.pool {
            c.push(("Inspect", Action::Inspect(o.id)));
            if !self.is_member(o.media) {
                c.push(("Save", Action::Save(o.id)));
            }
            if o.decision == Decision::Undecided && !self.is_member(o.media) {
                c.push(("Skip", Action::Skip(o.id)));
                if let Some(w) = self.work(o.media) {
                    if w.study_ref == "series-07" {
                        c.push((
                            "Animation −",
                            Action::SelectFeedback {
                                occurrence: Some(o.id),
                                facet: "animation".into(),
                                direction: Direction::Less,
                            },
                        ));
                    }
                    if w.study_ref == "series-11" {
                        c.push((
                            "Dating −",
                            Action::SelectFeedback {
                                occurrence: Some(o.id),
                                facet: "dating".into(),
                                direction: Direction::Less,
                            },
                        ));
                    }
                }
            }
        }
        c.extend([
            (
                "Find more",
                Action::Request(if self.pool.is_empty() {
                    Operation::Initial
                } else {
                    Operation::Append
                }),
            ),
            (
                "Search Castle",
                Action::OpenReferenceSearch("Castle".into()),
            ),
            ("View collection", Action::ViewCollection),
            (
                "More unexpected",
                Action::SelectFeedback {
                    occurrence: None,
                    facet: "unexpected".into(),
                    direction: Direction::More,
                },
            ),
        ]);
        for (media, destination) in &self.unresolved {
            c.push((
                "Review save",
                Action::ReviewSave {
                    media: *media,
                    destination: *destination,
                },
            ));
        }
        if self.undo.is_some() {
            c.push(("Undo revision", Action::Undo));
        }
        if self.status == Status::Failed {
            c.push(("Retry", Action::Retry));
        }
        c
    }
}
#[cfg(test)]
mod tests;
