//! A local proposal for one session's future occurrences. No playback authority.
use super::{ChannelEntry, ChannelSession, upcoming_start};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct UpcomingDraft {
    pub id: Uuid,
    // Advance on every edit and review transition. Delayed activations of an
    // old row must not act on a different occurrence at the same index.
    pub(super) action_id: Uuid,
    pub base: ChannelSession,
    pub order: Vec<Uuid>,
    history: Vec<Vec<Uuid>>,
    reviewed: Option<Vec<Uuid>>,
    discard_prompt: bool,
}

impl UpcomingDraft {
    pub fn new(session: &ChannelSession) -> Self {
        Self {
            id: Uuid::new_v4(),
            action_id: Uuid::new_v4(),
            base: session.clone(),
            order: session
                .lineup
                .entries
                .iter()
                .skip(upcoming_start(session))
                .map(|entry| entry.occurrence_id)
                .collect(),
            history: Vec::new(),
            reviewed: None,
            discard_prompt: false,
        }
    }

    pub fn before(&self) -> &[ChannelEntry] {
        &self.base.lineup.entries
            [upcoming_start(&self.base).min(self.base.lineup.entries.len())..]
    }

    pub fn entry(&self, id: Uuid) -> Option<&ChannelEntry> {
        self.before().iter().find(|entry| entry.occurrence_id == id)
    }

    pub fn removed(&self) -> Vec<&ChannelEntry> {
        self.before()
            .iter()
            .filter(|entry| !self.order.contains(&entry.occurrence_id))
            .collect()
    }

    pub fn is_dirty(&self) -> bool {
        !self
            .order
            .iter()
            .copied()
            .eq(self.before().iter().map(|entry| entry.occurrence_id))
    }

    // A move can also put an item back where it started.
    pub(super) fn just_moved(&self, index: usize) -> bool {
        self.history.last().is_some_and(|previous| {
            previous.len() == self.order.len()
                && previous.get(index) != self.order.get(index)
        })
    }

    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn is_reviewed(&self) -> bool {
        self.reviewed.as_ref() == Some(&self.order) && self.is_dirty()
    }

    pub fn is_stale(&self, session: Option<&ChannelSession>) -> bool {
        session != Some(&self.base)
    }

    pub(super) fn bind(
        &self,
        message: super::ChannelsMessage,
    ) -> super::ChannelsMessage {
        super::ChannelsMessage::UpcomingAction(
            self.action_id,
            Box::new(message),
        )
    }

    pub(crate) fn discarding(&self) -> bool {
        self.discard_prompt
    }

    pub(super) fn discard_prompt(&mut self, show: bool) {
        let show = show && self.is_dirty();
        if self.discard_prompt != show {
            self.discard_prompt = show;
            // An activation from before the prompt cannot confirm a discard.
            self.action_id = Uuid::new_v4();
        }
    }

    pub fn invalidate_review(&mut self) {
        self.discard_prompt(false);
        if self.reviewed.take().is_some() {
            self.action_id = Uuid::new_v4();
        }
    }

    fn changed(&mut self) {
        self.discard_prompt = false;
        self.reviewed = None;
        self.action_id = Uuid::new_v4();
    }

    pub fn move_entry(&mut self, from: usize, to: usize) -> bool {
        if from == to || from >= self.order.len() || to >= self.order.len() {
            return false;
        }
        self.history.push(self.order.clone());
        let occurrence = self.order.remove(from);
        self.order.insert(to, occurrence);
        self.changed();
        true
    }

    pub fn remove_entry(&mut self, index: usize) -> bool {
        let Some(id) = self.order.get(index).copied() else {
            return false;
        };
        if self.entry(id).is_none_or(|entry| entry.locked) {
            return false;
        }
        self.history.push(self.order.clone());
        self.order.remove(index);
        self.changed();
        true
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.history.pop() else {
            return false;
        };
        self.order = previous;
        self.changed();
        true
    }

    pub fn validate(
        &self,
        session: Option<&ChannelSession>,
    ) -> Result<(), &'static str> {
        if self.is_stale(session) {
            return Err(
                "This session changed. Your draft is still shown; discard it and reload before editing again.",
            );
        }
        if self.order.is_empty() && !self.base.has_started {
            return Err("Keep at least one title to start this lineup.");
        }
        let mut seen = HashSet::new();
        for id in &self.order {
            if !seen.insert(*id) || self.entry(*id).is_none() {
                return Err(
                    "The draft must contain each future occurrence at most once.",
                );
            }
        }
        if self
            .before()
            .iter()
            .any(|entry| entry.locked && !seen.contains(&entry.occurrence_id))
        {
            return Err("Locked upcoming items must remain in this session.");
        }
        if !self.is_dirty() {
            return Err("There are no upcoming changes to apply.");
        }
        Ok(())
    }

    pub fn review(
        &mut self,
        session: Option<&ChannelSession>,
    ) -> Result<(), &'static str> {
        self.validate(session)?;
        self.reviewed = Some(self.order.clone());
        self.action_id = Uuid::new_v4();
        Ok(())
    }

    pub fn validate_apply(
        &self,
        session: Option<&ChannelSession>,
    ) -> Result<(), &'static str> {
        self.validate(session)?;
        if self.discarding() || !self.is_reviewed() {
            return Err("Review the upcoming changes before applying them.");
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct UpcomingApply {
    pub command_id: Uuid,
    pub draft_id: Uuid,
    pub channel_id: Uuid,
    pub session_id: Uuid,
    pub revision: u64,
    pub order: Vec<Uuid>,
}

impl UpcomingApply {
    pub fn matches(&self, draft: &UpcomingDraft) -> bool {
        self.draft_id == draft.id
            && self.channel_id == draft.base.channel_id
            && self.session_id == draft.base.id
            && self.revision == draft.base.revision
            && self.order == draft.order
    }
}

/// A reload reads authority without submitting another command. Only a
/// superseding revision can settle an unconfirmed ApplyUpcoming this way.
/// Playback and terminal commands retain their own receipt requirements.
impl super::ChannelsState {
    pub(super) fn upcoming_reload_allowed(&self, draft_id: Uuid) -> bool {
        if self.busy || self.refresh_request.is_some() {
            return false;
        }
        let Some(draft) = self.upcoming.as_ref().filter(|draft| {
            draft.id == draft_id && self.selected == Some(draft.base.channel_id)
        }) else {
            return false;
        };
        self.commands.pending.as_ref().is_none_or(|request| {
            self.upcoming_apply.as_ref().is_some_and(|sent| {
                sent.command_id == request.command_id && sent.matches(draft)
                    && matches!(&request.command,super::ChannelCommand::ApplyUpcoming{channel_id, occurrence_ids}
                        if *channel_id==sent.channel_id && occurrence_ids==&sent.order)
            })
        })
    }

    pub(super) fn finish_upcoming_reload(&mut self, draft_id: Uuid) {
        if !self.upcoming_reload_allowed(draft_id) {
            return;
        }
        if let Some(request) = &self.commands.pending {
            let changed = self.mode.mode.revision
                > request.expected_mode_revision
                || super::selected_session(self).is_some_and(|saved| {
                    Some(saved.revision) > request.expected_session_revision
                });
            if !changed {
                self.error=Some("The server still shows the previous order. Your changes haven’t been confirmed. Retry the original request or check again.".into());
                return;
            }
            self.commands.pending = None;
            self.command_failure = None;
        }
        self.upcoming = None;
        self.upcoming_apply = None;
        self.error = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::api::types::channels::{
        ChannelLineup, ChannelSessionStatus,
    };
    use ferrex_model::MediaID;

    fn session() -> ChannelSession {
        ChannelSession {
            id: Uuid::from_u128(1),
            channel_id: Uuid::from_u128(2),
            revision: 7,
            lineup: ChannelLineup {
                id: Uuid::from_u128(3),
                definition_revision: 2,
                content_hash: "original".into(),
                entries: (10..15)
                    .map(|id| ChannelEntry {
                        occurrence_id: Uuid::from_u128(id),
                        media_id: MediaID::default(),
                        title: format!("Title {id}"),
                        duration_ms: None,
                        resume_position_ms: 0,
                        source_media_id: MediaID::default(),
                        locked: id == 13,
                    })
                    .collect(),
            },
            cursor: 0,
            has_started: true,
            position_ms: 420_000,
            duration_ms: None,
            status: ChannelSessionStatus::Paused,
            ticket: None,
            last_engine_generation: None,
            last_event_sequence: None,
        }
    }

    #[test]
    fn stop_after_current_is_only_possible_once_there_is_a_current_title() {
        let mut base = session();
        base.lineup.entries.truncate(2);
        base.has_started = false;
        let mut draft = UpcomingDraft::new(&base);
        assert!(draft.remove_entry(0));
        assert!(draft.remove_entry(0));
        assert!(draft.review(Some(&base)).is_err());
        assert!(draft.undo());
        draft.review(Some(&base)).unwrap();

        base.has_started = true;
        let mut draft = UpcomingDraft::new(&base);
        assert!(draft.remove_entry(0));
        assert!(draft.order.is_empty());
        draft.review(Some(&base)).unwrap();
        assert!(draft.validate_apply(Some(&base)).is_ok());
    }

    #[test]
    fn jumping_with_a_required_title_keeps_the_intervening_order_and_undo_history()
     {
        let base = session();
        let mut draft = UpcomingDraft::new(&base);
        let original = draft.order.clone();
        let required = original[2];
        assert!(draft.move_entry(2, 0));
        assert_eq!(
            draft.order,
            [required, original[0], original[1], original[3]]
        );
        assert!(!draft.remove_entry(0));
        draft.review(Some(&base)).unwrap();
        assert!(draft.move_entry(0, 3));
        assert!(!draft.is_reviewed());
        assert_eq!(
            draft.order,
            [original[0], original[1], original[3], required]
        );
        assert!(draft.undo());
        assert!(draft.undo());
        assert_eq!(draft.order, original);
    }

    #[test]
    fn undo_is_local_and_every_edit_invalidates_review() {
        let base = session();
        let mut draft = UpcomingDraft::new(&base);
        let original = draft.order.clone();
        assert!(draft.move_entry(1, 2));
        let reordered = draft.order.clone();
        draft.review(Some(&base)).unwrap();
        assert!(draft.is_reviewed());
        assert!(draft.remove_entry(3));
        assert!(!draft.is_reviewed());
        assert_eq!(draft.removed().len(), 1);
        assert!(draft.undo());
        assert_eq!(draft.order, reordered);
        assert!(!draft.is_reviewed());
        assert!(draft.undo());
        assert_eq!(draft.order, original);
        assert!(!draft.can_undo());
        assert!(!draft.is_dirty());
        assert_eq!(draft.base, base);
    }

    #[test]
    fn invalid_moves_and_locked_removal_create_no_history() {
        let base = session();
        let mut draft = UpcomingDraft::new(&base);
        assert!(!draft.move_entry(0, 0));
        assert!(!draft.move_entry(3, 4));
        assert!(!draft.move_entry(usize::MAX, 0));
        assert!(!draft.remove_entry(usize::MAX));
        assert!(!draft.remove_entry(2));
        assert!(!draft.can_undo());
        assert!(!draft.is_dirty());
    }

    #[test]
    fn apply_requires_review_current_session_and_preserved_locked_membership() {
        let base = session();
        let mut draft = UpcomingDraft::new(&base);
        draft.move_entry(1, 2);
        assert!(draft.validate_apply(Some(&base)).is_err());
        draft.review(Some(&base)).unwrap();
        assert!(draft.validate_apply(Some(&base)).is_ok());
        let mut changed = base.clone();
        changed.revision += 1;
        assert!(draft.validate_apply(Some(&changed)).is_err());
        changed = base.clone();
        changed.id = Uuid::new_v4();
        assert!(draft.validate_apply(Some(&changed)).is_err());
        assert!(draft.validate_apply(None).is_err());
        draft.order.retain(|id| *id != Uuid::from_u128(13));
        assert!(draft.review(Some(&base)).is_err());
        draft = UpcomingDraft::new(&base);
        draft.order.push(base.lineup.entries[0].occurrence_id);
        assert!(draft.review(Some(&base)).is_err());
        draft = UpcomingDraft::new(&base);
        draft.order.push(draft.order[0]);
        assert!(draft.review(Some(&base)).is_err());
    }
}
