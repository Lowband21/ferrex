//! Explicit preview session: authored relationships, no provider or membership writes.
use ferrex_core::api::types::collections::CollectionId;
use ferrex_model::MediaID;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Work {
    pub id: MediaID,
    pub study_ref: String,
    pub title: String,
    pub overview: String,
    pub year: i32,
    pub genres: Vec<String>,
    pub runtime_minutes: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub pair: [MediaID; 2],
    pub heading: String,
    pub premise: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operation {
    Initial,
    Left,
    Right,
    Different,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Route {
    Browse,
    Comparison,
    Inspect,
    Away,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Normal,
    Failure,
    Exhausted,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Idle,
    Pending,
    Failed,
    Exhausted,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    pub session: Uuid,
    pub request: Uuid,
    pub generation: u64,
    pub revision: u64,
    pub scope: String,
    pub operation: Operation,
    pub held: Option<MediaID>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Membership {
    pub media: MediaID,
    pub destination: CollectionId,
    pub destination_title: String,
    pub status: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: Uuid,
    pub packet_hash: String,
    pub works: Vec<Work>,
    pub connections: Vec<Connection>,
    pub current: Option<Connection>,
    pub revision: u64,
    pub generation: u64,
    pub route: Route,
    pub pending: Option<Ticket>,
    pub last_operation: Operation,
    pub seen: Vec<String>,
    pub rejected: Vec<String>,
    pub status: Status,
    pub next_outcome: Outcome,
    pub ignored_responses: u64,
    /// Read-only projection of the production Save controller. Never an Undo authority.
    pub membership: Vec<Membership>,
    pub focus: usize,
    pub notice: Option<String>,
    #[serde(skip)]
    pub origin: Option<BrowseContext>,
    #[serde(skip)]
    pub account: String,
}
/// Retain existing tabs/catalog rather than constructing a fake browse return.
#[derive(Debug, Clone)]
pub struct BrowseContext {
    pub view: crate::domains::ui::types::ViewState,
    /// The navigation depth the preview was entered at.
    pub depth: u32,
    pub scope: crate::domains::ui::shell_ui::Scope,
    pub tab: crate::domains::ui::tabs::TabId,
    pub library: Option<ferrex_model::LibraryId>,
    pub background:
        crate::infra::shader_widgets::background::state::BackgroundShaderState,
    pub focus: crate::domains::ui::views::virtual_carousel::CarouselFocus,
    pub home_carousel:
        Option<crate::domains::ui::views::virtual_carousel::types::CarouselKey>,
    pub scroll: Option<(iced::widget::Id, f32)>,
    pub fingerprint: String,
    pub sort_by: ferrex_core::player_prelude::SortBy,
    pub sort_order: ferrex_core::player_prelude::SortOrder,
    pub genres: Vec<ferrex_core::player_prelude::UiGenre>,
    pub decade: Option<ferrex_core::player_prelude::UiDecade>,
    pub query: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Begin,
    Request(Operation),
    Retry,
    Cancel,
    Reject,
    Browse,
    Resume,
    Inspect(MediaID),
    Return,
    Save(MediaID),
    SetOutcome(Outcome),
    Traverse(bool),
    Activate,
    Received {
        ticket: Ticket,
        result: Result<Option<Connection>, String>,
    },
}
impl Session {
    pub fn new(
        works: Vec<Work>,
        connections: Vec<Connection>,
        packet_hash: String,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            packet_hash,
            works,
            connections,
            current: None,
            revision: 0,
            generation: 0,
            route: Route::Browse,
            pending: None,
            last_operation: Operation::Initial,
            seen: vec![],
            rejected: vec![],
            status: Status::Idle,
            next_outcome: Outcome::Normal,
            ignored_responses: 0,
            membership: vec![],
            focus: 0,
            notice: None,
            origin: None,
            account: String::new(),
        }
    }
    pub fn work(&self, id: MediaID) -> Option<&Work> {
        self.works.iter().find(|w| w.id == id)
    }
    pub fn invalidate(&mut self) {
        self.generation += 1;
        self.pending = None;
        self.status = Status::Idle;
    }
    pub fn begin(
        &mut self,
        operation: Operation,
        scope: String,
    ) -> Option<(Ticket, Result<Option<Connection>, String>)> {
        if (operation == Operation::Initial) != self.current.is_none() {
            return None;
        }
        self.generation += 1;
        let held = self.current.as_ref().and_then(|p| match operation {
            Operation::Left => Some(p.pair[1]),
            Operation::Right => Some(p.pair[0]),
            _ => None,
        });
        let ticket = Ticket {
            session: self.id,
            request: Uuid::new_v4(),
            generation: self.generation,
            revision: self.revision,
            scope,
            operation,
            held,
        };
        self.pending = Some(ticket.clone());
        self.last_operation = operation;
        self.status = Status::Pending;
        self.notice = None;
        let result =
            match std::mem::replace(&mut self.next_outcome, Outcome::Normal) {
                Outcome::Failure => {
                    Err("Couldn’t find a connection. Try again.".into())
                }
                Outcome::Exhausted => Ok(None),
                Outcome::Normal => Ok(self
                    .connections
                    .iter()
                    .filter(|r| {
                        !self.seen.contains(&r.id)
                            && !self.rejected.contains(&r.id)
                    })
                    .find_map(|r| {
                        let mut next = r.clone();
                        if let Some(held) = held {
                            if !next.pair.contains(&held) {
                                return None;
                            }
                            let slot = if operation == Operation::Left {
                                1
                            } else {
                                0
                            };
                            if next.pair[slot] != held {
                                next.pair.swap(0, 1);
                            }
                        }
                        self.valid_pair(&ticket, &next).then_some(next)
                    })),
            };
        Some((ticket, result))
    }
    fn valid_pair(&self, ticket: &Ticket, next: &Connection) -> bool {
        let known = self.connections.iter().any(|r| {
            r.id == next.id
                && r.heading == next.heading
                && r.premise == next.premise
                && (r.pair == next.pair
                    || r.pair == [next.pair[1], next.pair[0]])
        });
        if !known
            || next.pair[0] == next.pair[1]
            || next.pair.iter().any(|id| self.work(*id).is_none())
            || self.seen.contains(&next.id)
            || self.rejected.contains(&next.id)
        {
            return false;
        }
        if let Some(old) = &self.current {
            if next.pair == old.pair || next.pair == [old.pair[1], old.pair[0]]
            {
                return false;
            }
            match ticket.operation {
                Operation::Left if Some(next.pair[1]) != ticket.held => {
                    return false;
                }
                Operation::Right if Some(next.pair[0]) != ticket.held => {
                    return false;
                }
                _ => {}
            }
        }
        true
    }
    pub fn receive(
        &mut self,
        ticket: Ticket,
        result: Result<Option<Connection>, String>,
        scope: &str,
    ) {
        if self.pending.as_ref() != Some(&ticket)
            || ticket.session != self.id
            || ticket.generation != self.generation
            || ticket.revision != self.revision
            || ticket.scope != scope
            || !matches!(self.route, Route::Browse | Route::Comparison)
        {
            self.ignored_responses += 1;
            return;
        }
        if let Ok(Some(next)) = &result {
            if !self.valid_pair(&ticket, next) {
                self.pending = None;
                self.status = Status::Failed;
                self.notice = Some("The result did not preserve this request. Your pair is still here.".into());
                return;
            }
        }
        self.pending = None;
        match result {
            Ok(Some(next)) => {
                self.seen.push(next.id.clone());
                self.current = Some(next);
                self.revision += 1;
                self.route = Route::Comparison;
                self.status = Status::Idle;
                self.focus = 0;
            }
            Ok(None) => self.status = Status::Exhausted,
            Err(message) => {
                self.status = Status::Failed;
                self.notice = Some(message);
            }
        }
    }
    pub fn reject(&mut self) {
        self.invalidate();
        if let Some(current) = &self.current {
            if !self.rejected.contains(&current.id) {
                self.rejected.push(current.id.clone());
                self.revision += 1;
            }
        }
    }
    /// Same semantic actions remain available after every successful comparison.
    pub fn controls(&self) -> Vec<(&'static str, Action)> {
        let mut controls = vec![];
        if let Some(pair) = &self.current {
            // Read each media panel top-to-bottom, then the shared action row.
            for (index, side) in
                [Operation::Left, Operation::Right].into_iter().enumerate()
            {
                controls.push(("Inspect", Action::Inspect(pair.pair[index])));
                controls.push(("Save", Action::Save(pair.pair[index])));
                if self.pending.is_none() {
                    controls.push(("Replace", Action::Request(side)));
                }
            }
            controls.push(("Back to browsing", Action::Browse));
            if self.pending.is_some() {
                controls.push(("Cancel request", Action::Cancel));
            } else {
                controls.push((
                    "Different pair",
                    Action::Request(Operation::Different),
                ));
                if !self.rejected.contains(&pair.id) {
                    controls.push(("Reject connection", Action::Reject));
                }
                if self.status == Status::Failed {
                    controls.push(("Try again", Action::Retry));
                }
            }
        } else if self.pending.is_some() {
            controls.push(("Cancel request", Action::Cancel));
        } else {
            controls.push(("Unexpected connection", Action::Begin));
        }
        for receipt in self
            .membership
            .iter()
            .filter(|m| m.status == "Save unconfirmed")
        {
            if !controls.iter().any(
                |(_, a)| matches!(a, Action::Save(id) if *id == receipt.media),
            ) {
                controls.push(("Review save", Action::Save(receipt.media)));
            }
        }
        controls
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_model::{MovieID, SeriesID};
    fn session() -> Session {
        let ids = [
            MediaID::Movie(MovieID(Uuid::from_u128(1))),
            MediaID::Series(SeriesID(Uuid::from_u128(2))),
            MediaID::Movie(MovieID(Uuid::from_u128(3))),
            MediaID::Series(SeriesID(Uuid::from_u128(4))),
        ];
        Session::new(
            ids.iter()
                .map(|id| Work {
                    id: *id,
                    study_ref: String::new(),
                    title: String::new(),
                    overview: String::new(),
                    year: 2020,
                    genres: vec![],
                    runtime_minutes: None,
                })
                .collect(),
            [
                [ids[0], ids[1]],
                [ids[2], ids[1]],
                [ids[2], ids[3]],
                [ids[0], ids[3]],
            ]
            .iter()
            .enumerate()
            .map(|(i, pair)| Connection {
                id: i.to_string(),
                pair: *pair,
                heading: i.to_string(),
                premise: String::new(),
            })
            .collect(),
            "packet".into(),
        )
    }
    fn complete(s: &mut Session, op: Operation) {
        let (t, r) = s.begin(op, "scope".into()).unwrap();
        s.receive(t, r, "scope");
    }
    #[test]
    fn repeated_corrections_preserve_side_and_relation_rejection_is_not_a_media_ban()
     {
        let mut s = session();
        complete(&mut s, Operation::Initial);
        let held = s.current.as_ref().unwrap().pair[1];
        complete(&mut s, Operation::Left);
        assert_eq!(s.current.as_ref().unwrap().pair[1], held);
        let pair = s.current.as_ref().unwrap().pair;
        s.reject();
        assert_eq!(s.current.as_ref().unwrap().pair, pair);
        assert_eq!(s.works.len(), 4);
        assert!(
            !s.controls()
                .iter()
                .any(|(_, a)| matches!(a, Action::Reject))
        );
        complete(&mut s, Operation::Right);
        assert_eq!(s.current.as_ref().unwrap().pair[0], pair[0]);
        assert!(
            s.controls().iter().any(|(_, a)| matches!(
                a,
                Action::Request(Operation::Different)
            ))
        );
    }
    #[test]
    fn cancelled_retried_changed_scope_revision_and_session_responses_are_fenced()
     {
        let mut s = session();
        let (t, r) = s.begin(Operation::Initial, "scope".into()).unwrap();
        s.invalidate();
        let (new, _) = s.begin(Operation::Initial, "scope".into()).unwrap();
        assert_ne!(t.request, new.request);
        s.receive(t, r, "scope");
        assert!(s.current.is_none());
        let result = Ok(Some(s.connections[0].clone()));
        s.receive(new.clone(), result.clone(), "other");
        assert!(s.current.is_none());
        s.revision += 1;
        s.receive(new.clone(), result.clone(), "scope");
        assert!(s.current.is_none());
        s.revision -= 1;
        s.id = Uuid::new_v4();
        s.receive(new, result, "scope");
        assert!(s.current.is_none());
        assert_eq!(s.ignored_responses, 4);
    }
    #[test]
    fn failure_exhaustion_and_invalid_held_result_preserve_current_and_membership()
     {
        let mut s = session();
        complete(&mut s, Operation::Initial);
        let old = s.current.clone();
        s.membership.push(Membership {
            media: old.as_ref().unwrap().pair[0],
            destination: CollectionId(Uuid::new_v4()),
            destination_title: "Mine".into(),
            status: "Save unconfirmed".into(),
        });
        s.next_outcome = Outcome::Failure;
        complete(&mut s, Operation::Left);
        assert_eq!(s.status, Status::Failed);
        assert_eq!(s.current, old);
        s.next_outcome = Outcome::Exhausted;
        complete(&mut s, Operation::Different);
        assert_eq!(s.status, Status::Exhausted);
        assert_eq!(s.current, old);
        let (t, _) = s.begin(Operation::Left, "scope".into()).unwrap();
        s.receive(t, Ok(Some(s.connections[3].clone())), "scope");
        assert_eq!(s.current, old);
        assert_eq!(s.membership[0].status, "Save unconfirmed");
        assert_eq!(s.status, Status::Failed);
        assert!(s.pending.is_none());
        assert!(s.controls().iter().any(|(_, a)| matches!(a, Action::Retry)));
    }
}
