//! Server-owned queue transitions. The repository persists this document with
//! its immutable phase attempts and domain receipts in the caller transaction.
//! These transitions cannot authorize an effect or consume a domain token.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RetainedContinuation {
    pub token_id: Uuid,
    pub context: ContextKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EofBoundary {
    pub operation_id: Uuid,
    pub expected_queue_revision: u64,
    pub expected: ExpectedPlayback,
    pub eof: IdentifiedObservation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum BoundaryChoice {
    AdvanceNormally,
    StartEntry { entry: QueueEntry },
    ResumeRetained { continuation: RetainedContinuation },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectedBoundary {
    request: EofBoundary,
    choice: BoundaryChoice,
    finished: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConnectedQueue {
    revision: u64,
    entries: Vec<QueueEntry>,
    continuation: Option<RetainedContinuation>,
    boundary: Option<SelectedBoundary>,
}

impl Default for ConnectedQueue {
    fn default() -> Self {
        Self {
            revision: 1,
            entries: vec![],
            continuation: None,
            boundary: None,
        }
    }
}
impl ConnectedQueue {
    pub fn retained_token_id(&self) -> Option<Uuid> {
        self.continuation.as_ref().map(|c| c.token_id)
    }
    pub fn boundary_operation_id(&self) -> Option<Uuid> {
        self.boundary.as_ref().map(|b| b.request.operation_id)
    }
    pub fn snapshot(&self) -> QueueSnapshot {
        QueueSnapshot {
            version: VERSION,
            revision: self.revision,
            entries: self.entries.clone(),
            unavailable_entry_ids: vec![],
            continuation: self.continuation.as_ref().map(|c| c.context),
            boundary_pending: self.boundary.is_some(),
        }
    }
    fn next_revision(&self) -> Result<u64> {
        self.revision
            .checked_add(1)
            .filter(|v| number(*v))
            .ok_or(ConnectedError::Invalid)
    }
    fn editable(&self, expected: u64) -> Result<u64> {
        if self.revision != expected || self.boundary.is_some() {
            return Err(ConnectedError::ContextChanged);
        }
        self.next_revision()
    }
    /// The repository checks the original submission receipt before calling;
    /// removed/started entries cannot be resurrected by operation replay.
    pub fn append(&mut self, expected: u64, entry: QueueEntry) -> Result<()> {
        let next = self.editable(expected)?;
        require(!entry.entry_id.is_nil() && !entry.operation_id.is_nil())?;
        match &entry.target {
            StartTarget::OrdinaryMedia { media_id, .. }
                if playable(*media_id) =>
            {
                ()
            }
            _ => return Err(ConnectedError::UnsupportedAction),
        }
        require(self.entries.len() < usize::from(MAX_QUEUE_ENTRIES))?;
        require(!self.entries.iter().any(|e| {
            e.entry_id == entry.entry_id || e.operation_id == entry.operation_id
        }))?;
        self.entries.push(entry);
        self.revision = next;
        Ok(())
    }
    pub fn remove(&mut self, expected: u64, id: Uuid) -> Result<()> {
        let next = self.editable(expected)?;
        let index = self
            .entries
            .iter()
            .position(|e| e.entry_id == id)
            .ok_or(ConnectedError::ContextChanged)?;
        self.entries.remove(index);
        self.revision = next;
        Ok(())
    }
    pub fn move_before(
        &mut self,
        expected: u64,
        id: Uuid,
        before: Option<Uuid>,
    ) -> Result<()> {
        let next = self.editable(expected)?;
        require(before != Some(id))?;
        let from = self
            .entries
            .iter()
            .position(|e| e.entry_id == id)
            .ok_or(ConnectedError::ContextChanged)?;
        // Resolve both IDs before mutation, so any refusal leaves the queue intact.
        let to = match before {
            Some(id) => self
                .entries
                .iter()
                .position(|e| e.entry_id == id)
                .ok_or(ConnectedError::ContextChanged)?,
            None => self.entries.len(),
        };
        let entry = self.entries.remove(from);
        self.entries
            .insert(if from < to { to - 1 } else { to }, entry);
        self.revision = next;
        Ok(())
    }
    /// Freeze once before either the retained or normal domain EOF path. The
    /// domain hook validates the full EOF identity; this is selection only.
    pub fn select_eof(
        &mut self,
        request: EofBoundary,
    ) -> Result<BoundaryChoice> {
        if let Some(boundary) = &self.boundary {
            return if boundary.request == request {
                Ok(boundary.choice.clone())
            } else if boundary.request.operation_id == request.operation_id {
                Err(ConnectedError::CommandIdReused)
            } else {
                Err(ConnectedError::ContextChanged)
            };
        }
        let next = self.editable(request.expected_queue_revision)?;
        require(!request.operation_id.is_nil())?;
        let choice = if let Some(entry) = self.entries.first() {
            BoundaryChoice::StartEntry {
                entry: entry.clone(),
            }
        } else if let Some(continuation) = &self.continuation {
            BoundaryChoice::ResumeRetained {
                continuation: continuation.clone(),
            }
        } else {
            BoundaryChoice::AdvanceNormally
        };
        self.boundary = Some(SelectedBoundary {
            request,
            choice: choice.clone(),
            finished: false,
        });
        self.revision = next;
        Ok(choice)
    }
    /// Only the adapter's Applied domain Finish result may enter here, in the
    /// same transaction. An ordinary one-off EOF preserves an existing retained
    /// channel token. A channel EOF must supply its new AfterEof reference.
    pub fn finished(
        &mut self,
        operation_id: Uuid,
        token: Option<RetainedContinuation>,
    ) -> Result<()> {
        let next = self.next_revision()?;
        let boundary = self
            .boundary
            .as_mut()
            .ok_or(ConnectedError::ContextChanged)?;
        if boundary.request.operation_id != operation_id
            || boundary.finished
            || matches!(boundary.choice, BoundaryChoice::AdvanceNormally)
        {
            return Err(ConnectedError::ContextChanged);
        }
        let kind = boundary
            .request
            .expected
            .context
            .as_ref()
            .ok_or(ConnectedError::UnsupportedContext)?
            .kind();
        if kind == ContextKind::Ordinary {
            require(token.is_none())?;
        } else {
            let token = token.ok_or(ConnectedError::Invalid)?;
            require(
                !token.token_id.is_nil()
                    && token.context == kind
                    && self.continuation.is_none(),
            )?;
            self.continuation = Some(token);
        }
        boundary.finished = true;
        self.revision = next;
        Ok(())
    }
    /// Commit only with the acknowledged ordinary start and one-shot Companion
    /// permit. Failed/rolled-back starts leave the selected entry in the queue.
    pub fn started_entry(
        &mut self,
        operation_id: Uuid,
        entry_id: Uuid,
    ) -> Result<()> {
        let next = self.next_revision()?;
        let boundary = self
            .boundary
            .as_ref()
            .ok_or(ConnectedError::ContextChanged)?;
        if boundary.request.operation_id != operation_id
            || !boundary.finished
            || !matches!(&boundary.choice, BoundaryChoice::StartEntry { entry } if entry.entry_id == entry_id)
            || self.entries.first().map(|e| e.entry_id) != Some(entry_id)
        {
            return Err(ConnectedError::ContextChanged);
        }
        self.entries.remove(0);
        self.boundary = None;
        self.revision = next;
        Ok(())
    }
    /// A successful resume consumes the old domain token. Waiting supplies its
    /// successor; prepared playback supplies None. Historical replay cannot call
    /// this method again and never issues prepared execution output.
    pub fn resumed(
        &mut self,
        operation_id: Uuid,
        successor: Option<RetainedContinuation>,
    ) -> Result<()> {
        let next = self.next_revision()?;
        let boundary = self
            .boundary
            .as_ref()
            .ok_or(ConnectedError::ContextChanged)?;
        if boundary.request.operation_id != operation_id
            || !boundary.finished
            || !matches!(&boundary.choice, BoundaryChoice::ResumeRetained { continuation } if self.continuation.as_ref() == Some(continuation))
        {
            return Err(ConnectedError::ContextChanged);
        }
        if let Some(token) = &successor {
            require(
                !token.token_id.is_nil()
                    && self.continuation.as_ref().is_some_and(|old| {
                        old.context == token.context
                            && old.token_id != token.token_id
                    }),
            )?;
        }
        self.continuation = successor;
        self.boundary = None;
        self.revision = next;
        Ok(())
    }
    pub fn advanced_normally(&mut self, operation_id: Uuid) -> Result<()> {
        let next = self.next_revision()?;
        let boundary = self
            .boundary
            .as_ref()
            .ok_or(ConnectedError::ContextChanged)?;
        if boundary.request.operation_id != operation_id
            || boundary.choice != BoundaryChoice::AdvanceNormally
        {
            return Err(ConnectedError::ContextChanged);
        }
        self.boundary = None;
        self.revision = next;
        Ok(())
    }
    /// Explicit fresh head playback consumes only that accepted entry after its
    /// canonical Start is acknowledged in the same outer transaction.
    pub fn explicitly_started_head(
        &mut self,
        expected: u64,
        entry: &QueueEntry,
    ) -> Result<()> {
        let next = self.editable(expected)?;
        require(self.entries.first() == Some(entry))?;
        self.entries.remove(0);
        self.revision = next;
        Ok(())
    }
    /// A fresh explicit Resume consumes the current eligible channel ref once;
    /// a waiting result supplies a distinct successor instead of an old ticket.
    pub fn explicitly_resumed_return(
        &mut self,
        expected: u64,
        token: Uuid,
        successor: Option<RetainedContinuation>,
    ) -> Result<()> {
        let next = self.editable(expected)?;
        let old = self
            .continuation
            .as_ref()
            .ok_or(ConnectedError::ContextChanged)?;
        require(
            old.token_id == token
                && self.entries.is_empty()
                && successor.as_ref().is_none_or(|s| {
                    !s.token_id.is_nil()
                        && s.token_id != token
                        && s.context == old.context
                }),
        )?;
        self.continuation = successor;
        self.revision = next;
        Ok(())
    }
    pub fn superseded_return(
        &mut self,
        expected_revision: u64,
        token: Uuid,
    ) -> Result<()> {
        let next = self.editable(expected_revision)?;
        require(
            self.continuation
                .as_ref()
                .is_some_and(|c| c.token_id == token),
        )?;
        self.continuation = None;
        self.revision = next;
        Ok(())
    }
    /// Repository requires an explicit carry between two incarnations of the
    /// same immutable device/client with proved retired Full lineage. Domain
    /// ownership/eligible device does not change, so its opaque ref stays exact.
    pub fn carry_same_device_to(
        &mut self,
        expected_source: u64,
        destination: &mut Self,
        expected_destination: u64,
    ) -> Result<()> {
        let source_next = self.editable(expected_source)?;
        let destination_next = destination.editable(expected_destination)?;
        require(
            destination.entries.is_empty()
                && destination.continuation.is_none()
                && (!self.entries.is_empty() || self.continuation.is_some()),
        )?;
        destination.entries = std::mem::take(&mut self.entries);
        destination.continuation = self.continuation.take();
        self.revision = source_next;
        destination.revision = destination_next;
        Ok(())
    }
    /// Pair/current-authority and positive source quiescence belong to Services;
    /// token replacement belongs to the domain. This transition only moves the
    /// retained queue after that applied transfer, in the same transaction.
    /// Explicit replacement archives the exact prior document in the session
    /// repository before clearing this active queue. It does not consume tokens.
    pub fn park_for_replacement(&mut self, revision: u64) -> Result<()> {
        let next = self.editable(revision)?;
        self.entries.clear();
        self.continuation = None;
        self.revision = next;
        Ok(())
    }
    pub fn transfer_to(
        &mut self,
        source_revision: u64,
        destination: &mut Self,
        destination_revision: u64,
        successor: Option<RetainedContinuation>,
    ) -> Result<()> {
        let source_next = self.editable(source_revision)?;
        let destination_next = destination.editable(destination_revision)?;
        require(
            destination.entries.is_empty()
                && destination.continuation.is_none(),
        )?;
        require(match (&self.continuation, &successor) {
            (None, None) => true,
            (Some(old), Some(new)) => {
                !new.token_id.is_nil()
                    && old.token_id != new.token_id
                    && old.context == new.context
            }
            _ => false,
        })?;
        destination.entries = std::mem::take(&mut self.entries);
        destination.continuation = successor;
        self.continuation = None;
        self.revision = source_next;
        destination.revision = destination_next;
        Ok(())
    }
}
