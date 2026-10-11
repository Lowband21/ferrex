//! Finite History-only effects. Foundation wraps every call/result in its current
//! ContentTaskAuthority and owns source parsing, lifecycle and retained sessions.
use super::{
    store::{Completion, DispatchGrant, StoreHandle},
    *,
};
use ferrex_player_api::history::{
    DiscoveryOperation, HistoryError, HistoryFailure, HistoryImport,
    HistoryImportEntry, HistoryKind, HistoryPage, HistoryPut, HistoryRecord,
    HistorySession,
};
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectKey {
    pub incarnation: Uuid,
    pub pass_id: Uuid,
    pub effect_id: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentAuthority {
    pub account_id: Uuid,
    pub server_id: Uuid,
    pub policy_revision: i64,
    pub corpus_revision: i64,
}
/// Foundation constructs this only from an accepted explicit submission, never
/// a draft, append page or reopen. All fields are frozen before enqueueing.
#[derive(Debug, Clone)]
pub struct RecordedFact {
    pub identity: RecordedIdentity,
    pub admission: Admission,
}
#[derive(Debug, Clone)]
pub enum Input {
    RecordedSearchSucceeded(RecordedFact),
    RecordedDiscovery(RecordedFact),
    RefreshRequested,
    AuthorityRevoked,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Complete,
    Budget,
    Held,
    Storage(StoreError),
    Transport(HistoryError),
    Revoked,
}

/// Source owner revokes synchronously on local delete/clear/change. A successful
/// CAS is the source authorization point; already granted work may finish.
#[derive(Debug, Clone)]
pub struct SourceLease(Arc<AtomicU8>);
impl Default for SourceLease {
    fn default() -> Self {
        Self::new()
    }
}
impl SourceLease {
    pub fn new() -> Self {
        Self(Arc::new(AtomicU8::new(0)))
    }
    pub fn revoke(&self) {
        self.0.fetch_or(2, Ordering::SeqCst);
    }
    pub fn is_current(&self) -> bool {
        self.0.load(Ordering::SeqCst) & 2 == 0
    }
    fn grant(&self) -> Result<SourcePermit, StoreError> {
        self.0
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| StoreError::Revoked)?;
        Ok(SourcePermit(self.clone()))
    }
}
#[derive(Debug)]
pub struct SourcePermit(SourceLease);
impl Drop for SourcePermit {
    fn drop(&mut self) {
        self.0.0.fetch_and(!1, Ordering::SeqCst);
    }
}
#[derive(Debug, Clone)]
pub struct LegacySourceSnapshot {
    pub version: u32,
    pub source: MigrationSource,
    pub generation: u64,
    pub clear_cutoff: u64,
    pub deleted_ids: BTreeSet<Uuid>,
    pub lease: SourceLease,
    /// At most 50 validated records from this exact source generation. Held
    /// references are included as Awaiting; they are never reported LocalOnly.
    pub admissions: Vec<Admission>,
    pub next_cursor: Option<String>,
}
#[derive(Debug)]
pub struct CheckedSourceFence {
    /// Exact echoed request, validated against the current source by its owner.
    pub fence: ImportFence,
    pub lease: SourceLease,
}
#[derive(Debug)]
pub enum Effect {
    Commit {
        handle: StoreHandle,
        transition: Transition,
    },
    ReadHistoryPage {
        session: HistorySession,
        cursor: Option<String>,
    },
    ResolveDiscovery {
        session: HistorySession,
        request_id: Uuid,
    },
    ReadLegacySource {
        completed_ids: BTreeSet<Uuid>,
        resume: BTreeMap<Uuid, MigrationCursor>,
    },
    CheckLegacyFence {
        fence: ImportFence,
    },
    ExecuteGranted {
        grant: DispatchGrant,
        source: Option<SourcePermit>,
    },
    Publish {
        snapshot: Arc<Snapshot>,
        status: Stop,
    },
    ContinuePass,
}
#[derive(Debug)]
pub enum EffectResult {
    Stored(Result<Completion, StoreError>),
    Page(Result<HistoryPage, HistoryError>),
    Discovery(Result<DiscoveryOperation, HistoryError>),
    Legacy(Result<Option<LegacySourceSnapshot>, StoreError>),
    SourceFence(Result<CheckedSourceFence, StoreError>),
    Mutation(Result<HistoryMutationResponse, HistoryError>),
    Done,
}
impl Effect {
    /// Execute native effects outside UI update. Source effects are deliberately
    /// returned to foundation; complete them with the matching typed result.
    pub async fn execute(self) -> Result<EffectResult, Self> {
        Ok(match self {
            Self::Commit { handle, transition } => {
                EffectResult::Stored(match handle.try_submit(transition) {
                    Ok(p) => p.finish().await,
                    Err(e) => Err(e.error),
                })
            }
            Self::ReadHistoryPage { session, cursor } => EffectResult::Page(
                session.list(Some(100), cursor.as_deref()).await,
            ),
            Self::ResolveDiscovery {
                session,
                request_id,
            } => EffectResult::Discovery(
                session.read_discovery_operation(request_id).await,
            ),
            Self::ExecuteGranted { grant, source } => {
                let result = grant.execute().await;
                drop(source);
                EffectResult::Mutation(result)
            }
            Self::Publish { .. } | Self::ContinuePass => EffectResult::Done,
            other => return Err(other),
        })
    }
}
#[derive(Debug, Clone)]
enum Work {
    First,
    Commit(Transition),
    Begin(Uuid),
    Grant(Uuid),
    Resolve(Uuid),
    Qualify(Uuid, Option<HistoryDiscovery>),
    Stage(Uuid),
    Import(Vec<Uuid>, Uuid, u64),
    FlushImports,
    Source,
    Recover,
    List(Option<String>),
    Head,
    Finish(Stop),
}
#[derive(Debug)]
enum Waiting {
    Commit(Transition),
    First,
    Page,
    Head,
    Resolve(Uuid),
    Source,
    Fence(Uuid, bool),
    Mutation(Uuid),
    Publish,
    Continue,
}
/// One outstanding effect (stricter than one IO plus one HTTP); no polling timer.
#[derive(Debug)]
pub struct Controller {
    session: HistorySession,
    authority: ContentAuthority,
    handle: StoreHandle,
    completion: Completion,
    pass: Uuid,
    serial: u64,
    waiting: Option<(EffectKey, Waiting)>,
    work: VecDeque<Work>,
    facts: VecDeque<RecordedFact>,
    failed_commit: Option<Transition>,
    active: bool,
    revoked: bool,
    refresh: bool,
    /// Facts accepted after this pass's recovery snapshot need a fresh pass,
    /// even if Finish durably drains them before publishing completion.
    recovery_scheduled: bool,
    ticks: usize,
    attempts: usize,
    index: Option<RemoteIndex>,
    cursors: BTreeSet<String>,
    pages: usize,
    restarts: usize,
    leases: BTreeMap<Uuid, (u64, SourceLease)>,
    legacy: bool,
    import_batch: Option<(Vec<Uuid>, Uuid, u64)>,
    total: usize,
}
impl Controller {
    pub fn bind(
        session: HistorySession,
        authority: ContentAuthority,
        handle: StoreHandle,
        completion: Completion,
        legacy: bool,
    ) -> Result<Self, StoreError> {
        if !completion.is_current(&handle)
            || completion.snapshot().scope != Scope::from(session.scope())
            || authority.account_id != session.scope().account_id
            || authority.server_id != session.scope().server_id
            || authority.policy_revision < 0
            || authority.corpus_revision < 0
            || session.check_current().is_err()
        {
            return Err(StoreError::Revoked);
        }
        Ok(Self {
            session,
            authority,
            handle,
            completion,
            pass: Uuid::new_v4(),
            serial: 0,
            waiting: None,
            work: VecDeque::new(),
            facts: VecDeque::new(),
            failed_commit: None,
            active: false,
            revoked: false,
            refresh: true,
            recovery_scheduled: false,
            ticks: 0,
            attempts: 0,
            index: None,
            cursors: BTreeSet::new(),
            pages: 0,
            restarts: 0,
            leases: BTreeMap::new(),
            legacy,
            import_batch: None,
            total: 0,
        })
    }
    pub fn snapshot(&self) -> &Snapshot {
        self.completion.snapshot()
    }
    /// Rejected inputs are returned intact; foundation must retain/report them.
    pub fn input(&mut self, input: Input) -> Result<(), Input> {
        if matches!(input, Input::AuthorityRevoked) {
            self.handle.revoke();
            self.revoked = true;
            self.active = false;
            self.work.clear();
            return Ok(());
        }
        if self.revoked {
            return Err(input);
        }
        match &input {
            Input::RefreshRequested => self.refresh = true,
            Input::RecordedSearchSucceeded(f) | Input::RecordedDiscovery(f) => {
                let discovery = matches!(input, Input::RecordedDiscovery(_));
                if !f.admission.validate()
                    || f.identity.session_id.is_nil()
                    || f.identity.submission_id.is_nil()
                    || !matches!(
                        f.admission.provenance.source,
                        Source::Submitted
                    )
                    || discovery != f.admission.discovery.is_some()
                    || f.admission.provenance.policy_revision
                        != self.authority.policy_revision
                    || f.admission.provenance.corpus_revision
                        != self.authority.corpus_revision
                    || self.facts.len() >= 256
                {
                    return Err(input);
                }
                self.facts.push_back(f.clone());
                // Admissions can persist during a pass, but never bypass its fresh observation.
                if !self.active || self.recovery_scheduled {
                    self.refresh = true;
                }
            }
            Input::AuthorityRevoked => unreachable!(),
        }
        Ok(())
    }
    /// Accepted but not yet durable facts remain owned here on IO failure. The
    /// foundation may recover them for a replacement bind or an honest held UI.
    pub fn pending_facts(&self) -> impl Iterator<Item = &RecordedFact> {
        self.facts.iter()
    }
    pub fn take_pending_facts(&mut self) -> Vec<RecordedFact> {
        self.facts.drain(..).collect()
    }
    fn emit(
        &mut self,
        effect: Effect,
        waiting: Waiting,
    ) -> (EffectKey, Effect) {
        self.serial += 1;
        let key = EffectKey {
            incarnation: self.handle.incarnation(),
            pass_id: self.pass,
            effect_id: self.serial,
        };
        self.total += 1;
        self.waiting = Some((key, waiting));
        (key, effect)
    }
    fn stop(&mut self, status: Stop) {
        self.work.clear();
        self.refresh = false;
        self.work.push_back(Work::Finish(status));
    }
    fn commit(&mut self, t: Transition) -> (EffectKey, Effect) {
        self.emit(
            Effect::Commit {
                handle: self.handle.clone(),
                transition: t.clone(),
            },
            Waiting::Commit(t),
        )
    }
    fn source_valid(&self, f: &ImportFence) -> bool {
        self.leases
            .get(&f.source_id)
            .is_some_and(|(g, l)| *g == f.generation && l.is_current())
    }
    fn internal_source(&self, id: Uuid) -> bool {
        id == self.snapshot().store_id
            && self.snapshot().migration_sources.get(&id).is_some_and(|s| {
                s.fingerprint == format!("unwitnessed-submissions:{}", id)
            })
    }
    fn completed_ids(&self) -> BTreeSet<Uuid> {
        self.snapshot()
            .receipts
            .values()
            .flat_map(|r| {
                r.entry_id
                    .into_iter()
                    .chain(r.imports.iter().map(|i| i.source_entry_id))
            })
            .collect()
    }
    /// Call only inside foundation's current authority gate. No IO happens here.
    pub fn next_effect(&mut self) -> Option<(EffectKey, Effect)> {
        if self.revoked || self.waiting.is_some() {
            return None;
        }
        if self.session.check_current().is_err() {
            self.handle.revoke();
            self.revoked = true;
            return None;
        }
        if !self.active {
            if !self.refresh {
                return None;
            }
            self.refresh = false;
            self.recovery_scheduled = false;
            self.active = true;
            self.pass = Uuid::new_v4();
            self.ticks = 0;
            self.attempts = 0;
            self.total = 0;
            self.import_batch = None;
            self.restarts = 0;
            self.index = None;
            self.work.clear();
            self.work.push_back(Work::First);
        }
        if self.total >= 4096
            && !matches!(self.work.front(), Some(Work::Finish(_)))
        {
            self.stop(Stop::Budget);
        }
        if self.ticks >= 8 {
            self.ticks = 0;
            return Some(self.emit(Effect::ContinuePass, Waiting::Continue));
        }
        self.ticks += 1;
        // Keep input until the actual durable acknowledgement, including QueueFull.
        if let Some(f) = self
            .facts
            .front()
            .filter(|_| {
                matches!(
                    self.work.front(),
                    Some(
                        Work::First
                            | Work::Recover
                            | Work::Finish(
                                Stop::Complete
                                    | Stop::Held
                                    | Stop::Transport(_)
                            )
                    )
                )
            })
            .cloned()
        {
            return Some(self.commit(Transition::AdmitRecorded {
                admission: f.admission,
                identity: f.identity,
            }));
        }
        let work = self.work.pop_front()?;
        match work {
            Work::First => Some(self.emit(
                Effect::ReadHistoryPage {
                    session: self.session.clone(),
                    cursor: None,
                },
                Waiting::First,
            )),
            Work::Commit(t) => Some(self.commit(t)),
            Work::Recover => {
                if let Some(t) = self.failed_commit.take() {
                    self.work.push_front(Work::Recover);
                    self.work.push_front(Work::Commit(t));
                    return self.next_effect();
                }
                self.recovery_scheduled = true;
                let ids: Vec<_> =
                    self.snapshot().outbox.keys().copied().collect();
                for id in ids.into_iter().rev() {
                    self.work.push_front(Work::Begin(id));
                }
                let done = self.completed_ids();
                let queued: BTreeSet<_> = self
                    .snapshot()
                    .outbox
                    .values()
                    .filter_map(|o| o.command.metadata().ok())
                    .flat_map(|m| m.entry_ids)
                    .collect();
                for a in self
                    .snapshot()
                    .admissions
                    .values()
                    .cloned()
                    .collect::<Vec<_>>()
                {
                    if !done.contains(&a.id)
                        && !queued.contains(&a.id)
                        && !self.snapshot().deleted_ids.contains(&a.id)
                        && a.qualification != Qualification::ClearSuppressed
                    {
                        self.work.push_back(Work::Resolve(a.id));
                    }
                }
                if self.legacy && self.session.import_supported() {
                    self.work.push_back(Work::Source);
                }
                self.work.push_back(Work::FlushImports);
                self.work.push_back(Work::List(None));
                self.next_effect()
            }
            Work::Begin(id) | Work::Grant(id) => {
                let grant = matches!(work, Work::Grant(_));
                let Some(o) = self.snapshot().outbox.get(&id) else {
                    self.stop(Stop::Held);
                    return self.next_effect();
                };
                let m = o.command.metadata().ok()?;
                if self.snapshot().remote.as_ref().is_none_or(|r| {
                    r.epoch != m.epoch
                        || (m.kind == HistoryCommandKind::Import
                            && !r.legacy_import_allowed)
                }) || (matches!(
                    m.kind,
                    HistoryCommandKind::Put | HistoryCommandKind::Import
                ) && (self.snapshot().clear_barrier.is_some()
                    || m.entry_ids
                        .iter()
                        .any(|e| self.snapshot().deleted_ids.contains(e))))
                {
                    // Suppressed immutable work remains on disk; it cannot block fresh reads.
                    return self.next_effect();
                }
                if matches!(
                    m.kind,
                    HistoryCommandKind::Put | HistoryCommandKind::Import
                ) && m.entry_ids.iter().any(|id| {
                    self.snapshot().admissions.get(id).is_none_or(|a| {
                        a.provenance.policy_revision
                            != self.authority.policy_revision
                            || a.provenance.corpus_revision
                                != self.authority.corpus_revision
                    })
                }) {
                    self.stop(Stop::Held);
                    return self.next_effect();
                }
                if m.kind == HistoryCommandKind::Import {
                    let Some(f) =
                        self.snapshot().import_fences.get(&id).cloned()
                    else {
                        self.stop(Stop::Held);
                        return self.next_effect();
                    };
                    if !self.internal_source(f.source_id)
                        && !self.source_valid(&f)
                    {
                        return Some(self.emit(
                            Effect::CheckLegacyFence { fence: f },
                            Waiting::Fence(id, grant),
                        ));
                    }
                }
                if !grant {
                    if self.attempts >= 256 {
                        self.stop(Stop::Budget);
                        return self.next_effect();
                    }
                    self.attempts += 1;
                    self.work.push_front(Work::Grant(id));
                    return Some(self.commit(Transition::Begin(id)));
                }
                let permit = if let Some(f) =
                    self.snapshot().import_fences.get(&id)
                {
                    if self.internal_source(f.source_id) {
                        None
                    } else {
                        match self.leases.get(&f.source_id).unwrap().1.grant() {
                            Ok(p) => Some(p),
                            Err(e) => {
                                self.stop(Stop::Storage(e));
                                return self.next_effect();
                            }
                        }
                    }
                } else {
                    None
                };
                match self.handle.try_grant(&self.completion, id, &self.session)
                {
                    Ok(grant) => Some(self.emit(
                        Effect::ExecuteGranted {
                            grant,
                            source: permit,
                        },
                        Waiting::Mutation(id),
                    )),
                    Err(e) => {
                        self.stop(Stop::Storage(e));
                        self.next_effect()
                    }
                }
            }
            Work::Resolve(id) => {
                let a = &self.snapshot().admissions[&id];
                if let Source::Legacy { source_id, .. } = a.provenance.source {
                    if !self
                        .leases
                        .get(&source_id)
                        .is_some_and(|(_, l)| l.is_current())
                    {
                        return self.next_effect();
                    }
                }
                if a.provenance.policy_revision
                    != self.authority.policy_revision
                    || a.provenance.corpus_revision
                        != self.authority.corpus_revision
                {
                    return self.next_effect();
                }
                if a.qualification == Qualification::UnsupportedPayload {
                    self.work.push_front(Work::Qualify(id, None));
                    return self.next_effect();
                }
                match &a.discovery {
                    Some(d) => {
                        let request_id = match d {
                            DiscoveryReference::Awaiting { request_id } => {
                                *request_id
                            }
                            DiscoveryReference::Verified { reference } => {
                                reference.request_id
                            }
                        };
                        Some(self.emit(
                            Effect::ResolveDiscovery {
                                session: self.session.clone(),
                                request_id,
                            },
                            Waiting::Resolve(id),
                        ))
                    }
                    None => {
                        self.work.push_front(Work::Qualify(id, None));
                        self.next_effect()
                    }
                }
            }
            Work::Qualify(id, discovery) => {
                let a = self.snapshot().admissions[&id].clone();
                let r = self.snapshot().remote.as_ref().unwrap();
                if a.provenance.observed_epoch.is_some_and(|e| e != r.epoch)
                    || self.snapshot().clear_barrier.is_some()
                {
                    return self.next_effect();
                }
                let source = match a.provenance.source {
                    Source::Legacy { source_id, .. } => Some(source_id),
                    Source::Submitted
                        if a.provenance.observed_epoch.is_none() =>
                    {
                        Some(self.snapshot().store_id)
                    }
                    _ => None,
                };
                if source.is_some()
                    && (!r.legacy_import_allowed
                        || !self.session.import_supported())
                {
                    return self.next_effect();
                }
                if let Some(source) = source {
                    if !self.snapshot().migration_sources.contains_key(&source)
                    {
                        self.work.push_front(Work::Qualify(id, discovery));
                        return Some(self.commit(Transition::RegisterSource(
                            MigrationSource {
                                id: source,
                                fingerprint: format!(
                                    "unwitnessed-submissions:{}",
                                    source
                                ),
                            },
                        )));
                    }
                }
                let evidence = QualificationEvidence {
                    epoch: r.epoch,
                    payload_digest: a.payload_digest().ok()?,
                    discovery,
                    import_source: source,
                };
                self.work.push_front(Work::Stage(id));
                Some(self.commit(Transition::QualifyAdmission {
                    id,
                    expected_sequence: a.local_sequence,
                    evidence,
                }))
            }
            Work::Stage(id) => {
                let a = &self.snapshot().admissions[&id];
                let q = &self.snapshot().qualified[&id];
                if let Some(source) = q.import_source {
                    let generation = match a.provenance.source {
                        Source::Legacy { .. } => {
                            self.leases.get(&source).map_or(0, |(g, _)| *g)
                        }
                        _ => 0,
                    };
                    match &mut self.import_batch {
                        Some((ids, s, g))
                            if *s == source
                                && *g == generation
                                && ids.len() < 50 =>
                        {
                            if !ids.contains(&id) {
                                ids.push(id);
                            }
                        }
                        None => {
                            self.import_batch =
                                Some((vec![id], source, generation))
                        }
                        _ => {}
                    }
                    return self.next_effect();
                }
                if a.qualification == Qualification::UnsupportedPayload {
                    return self.next_effect();
                }
                let request = HistoryPut {
                    schema_version: 1,
                    mutation_id: Uuid::new_v4(),
                    epoch: q.epoch,
                    expected_revision: None,
                    record: self.record(id),
                };
                match self
                    .session
                    .prepare_put(request)
                    .and_then(|p| self.session.durable_command(&p))
                {
                    Ok(command) => {
                        let id = command.metadata().unwrap().mutation_id;
                        self.work.push_front(Work::Begin(id));
                        Some(self.commit(Transition::Stage(command)))
                    }
                    Err(e) => {
                        self.stop(Stop::Transport(e));
                        self.next_effect()
                    }
                }
            }
            Work::FlushImports => {
                if let Some((ids, s, g)) = self.import_batch.take() {
                    self.work.push_front(Work::Import(ids, s, g));
                }
                self.next_effect()
            }
            Work::Import(ids, source_id, generation) => {
                if !self.internal_source(source_id)
                    && !self.leases.get(&source_id).is_some_and(|(g, l)| {
                        *g == generation && l.is_current()
                    })
                {
                    self.stop(Stop::Held);
                    return self.next_effect();
                }
                let request = HistoryImport {
                    schema_version: 1,
                    mutation_id: Uuid::new_v4(),
                    epoch: self.snapshot().remote.as_ref().unwrap().epoch,
                    source_id,
                    entries: ids
                        .iter()
                        .map(|id| HistoryImportEntry {
                            source_entry_id: *id,
                            record: (self.snapshot().admissions[id]
                                .qualification
                                != Qualification::UnsupportedPayload)
                                .then(|| self.record(*id)),
                        })
                        .collect(),
                };
                if serde_json::to_vec(&request)
                    .map_or(true, |v| v.len() > 1024 * 1024)
                {
                    self.stop(Stop::Storage(StoreError::Limit));
                    return self.next_effect();
                }
                match self
                    .session
                    .prepare_import(request)
                    .and_then(|p| self.session.durable_command(&p))
                {
                    Ok(command) => {
                        let id = command.metadata().unwrap().mutation_id;
                        self.work.push_front(Work::Begin(id));
                        Some(self.commit(Transition::StageImport {
                            command,
                            fence: ImportFence {
                                source_id,
                                generation,
                                entry_ids: ids,
                            },
                        }))
                    }
                    Err(e) => {
                        self.stop(Stop::Transport(e));
                        self.next_effect()
                    }
                }
            }
            Work::Source => {
                if !self
                    .snapshot()
                    .remote
                    .as_ref()
                    .unwrap()
                    .legacy_import_allowed
                {
                    return self.next_effect();
                }
                Some(self.emit(
                    Effect::ReadLegacySource {
                        completed_ids: self.completed_ids(),
                        resume: self.snapshot().migration_cursors.clone(),
                    },
                    Waiting::Source,
                ))
            }
            Work::List(cursor) => {
                if cursor.is_none() {
                    self.index = None;
                    self.pages = 0;
                    self.cursors.clear();
                }
                Some(self.emit(
                    Effect::ReadHistoryPage {
                        session: self.session.clone(),
                        cursor,
                    },
                    Waiting::Page,
                ))
            }
            Work::Head => Some(self.emit(
                Effect::ReadHistoryPage {
                    session: self.session.clone(),
                    cursor: None,
                },
                Waiting::Head,
            )),
            Work::Finish(status) => {
                self.active = false;
                if status == Stop::Complete {
                    self.refresh |= !self.facts.is_empty();
                } else {
                    // Late facts may arrive after stop() cleared the request.
                    // Persist them, but never turn an error into an auto-retry.
                    self.refresh = false;
                }
                Some(self.emit(
                    Effect::Publish {
                        snapshot: self.completion.snapshot.clone(),
                        status,
                    },
                    Waiting::Publish,
                ))
            }
        }
    }
    fn record(&self, id: Uuid) -> HistoryRecord {
        let a = &self.snapshot().admissions[&id];
        let q = &self.snapshot().qualified[&id];
        HistoryRecord {
            schema_version: 1,
            id,
            recorded_at: a.recorded_at,
            search: a.search.clone(),
            kind: if q.discovery.is_some() {
                HistoryKind::Discovery
            } else {
                HistoryKind::Search
            },
            discovery: q.discovery.clone(),
        }
    }
    fn restart_pages(&mut self) {
        if self.restarts == 0 {
            self.restarts += 1;
            self.work.clear();
            self.work.push_back(Work::List(None));
        } else {
            self.stop(Stop::Held);
        }
    }
    /// Reject mismatched/duplicate completion without consuming the expected one.
    pub fn complete(
        &mut self,
        key: EffectKey,
        result: EffectResult,
    ) -> Result<(), StoreError> {
        if self.revoked || self.waiting.as_ref().is_none_or(|(k, _)| *k != key)
        {
            return Err(StoreError::Revoked);
        }
        let valid = matches!(
            (&self.waiting.as_ref().unwrap().1, &result),
            (Waiting::Commit(_), EffectResult::Stored(_))
                | (
                    Waiting::First | Waiting::Page | Waiting::Head,
                    EffectResult::Page(_)
                )
                | (Waiting::Resolve(_), EffectResult::Discovery(_))
                | (Waiting::Source, EffectResult::Legacy(_))
                | (Waiting::Fence(..), EffectResult::SourceFence(_))
                | (Waiting::Mutation(_), EffectResult::Mutation(_))
                | (Waiting::Publish | Waiting::Continue, EffectResult::Done)
        );
        if !valid {
            return Err(StoreError::Invalid);
        }
        let (_, waiting) = self.waiting.take().unwrap();
        match (waiting, result) {
            (Waiting::Commit(t), EffectResult::Stored(result)) => {
                match result {
                    Ok(c) if c.is_current(&self.handle) => {
                        if matches!(t, Transition::AdmitRecorded { .. }) {
                            self.facts.pop_front();
                        }
                        self.completion = c;
                    }
                    Ok(_) => self.stop(Stop::Revoked),
                    Err(e) => {
                        if matches!(
                            t,
                            Transition::Stage(_)
                                | Transition::StageImport { .. }
                                | Transition::Acknowledge { .. }
                                | Transition::Admit(_)
                                | Transition::RegisterSource(_)
                        ) {
                            self.failed_commit = Some(t);
                        }
                        self.stop(Stop::Storage(e));
                    }
                }
            }
            (Waiting::First, EffectResult::Page(result)) => match result {
                Ok(p) => {
                    self.work.push_back(Work::Commit(Transition::Observe(
                        observation(&p),
                    )));
                    self.work.push_back(Work::Recover);
                }
                Err(e) => self.stop(Stop::Transport(e)),
            },
            (Waiting::Page, EffectResult::Page(result)) => match result {
                Ok(p) => {
                    let anchor = observation(&p);
                    if self.index.as_ref().is_some_and(|i| i.anchor != anchor) {
                        self.restart_pages();
                        return Ok(());
                    }
                    let index = self.index.get_or_insert(RemoteIndex {
                        anchor,
                        entries: vec![],
                        complete: false,
                    });
                    index.entries.extend(p.entries);
                    self.pages += 1;
                    if index.validate().is_err() {
                        self.stop(Stop::Storage(StoreError::Invalid));
                        return Ok(());
                    }
                    match p.next_cursor {
                        Some(c)
                            if !c.is_empty()
                                && self.cursors.insert(c.clone()) =>
                        {
                            if self.pages < 10 {
                                self.work.push_front(Work::List(Some(c)));
                            } else {
                                self.work.push_front(Work::Head);
                            }
                        }
                        Some(_) => {
                            self.stop(Stop::Storage(StoreError::Invalid))
                        }
                        None => {
                            index.complete = true;
                            self.work.push_front(Work::Head);
                        }
                    }
                }
                Err(e) if e.failure == HistoryFailure::Conflict => {
                    self.restart_pages()
                }
                Err(e) => self.stop(Stop::Transport(e)),
            },
            (Waiting::Head, EffectResult::Page(result)) => match result {
                Ok(p)
                    if self
                        .index
                        .as_ref()
                        .is_some_and(|i| i.anchor == observation(&p)) =>
                {
                    let index = self.index.take().unwrap();
                    // Observe first, then bind commit CAS to the resulting store sequence.
                    let sequence = self.snapshot().sequence;
                    self.work.push_back(Work::Commit(Transition::Observe(
                        index.anchor.clone(),
                    )));
                    self.work.push_back(Work::Commit(
                        Transition::CommitRemoteIndex {
                            expected_sequence: sequence + 1,
                            index,
                        },
                    ));
                    self.work.push_back(Work::Finish(Stop::Complete));
                }
                Ok(_) => self.restart_pages(),
                Err(e) if e.failure == HistoryFailure::Conflict => {
                    self.restart_pages()
                }
                Err(e) => self.stop(Stop::Transport(e)),
            },
            (Waiting::Resolve(id), EffectResult::Discovery(result)) => {
                match result {
                    Ok(o) => {
                        let a = &self.snapshot().admissions[&id];
                        if o.authority.owner_id != self.authority.account_id
                            || o.authority.server_id != self.authority.server_id
                            || o.authority.policy_revision
                                != self.authority.policy_revision
                            || o.authority.corpus_revision
                                != self.authority.corpus_revision
                        {
                            self.stop(Stop::Held);
                            return Ok(());
                        }
                        let r = match &a.discovery {
                            Some(DiscoveryReference::Awaiting {
                                request_id,
                            }) if *request_id == o.request_id => {
                                HistoryDiscovery {
                                    request_id: *request_id,
                                    proposal_id: o.record.proposal_id,
                                    run_id: o.record.run_id,
                                    proposal_revision: None,
                                }
                            }
                            Some(DiscoveryReference::Verified {
                                reference,
                            }) if reference.request_id == o.request_id
                                && reference.proposal_id
                                    == o.record.proposal_id
                                && reference.run_id == o.record.run_id
                                && reference
                                    .proposal_revision
                                    .as_ref()
                                    .is_none_or(|r| {
                                        Some(r) == o.proposal_revision.as_ref()
                                    }) =>
                            {
                                reference.clone()
                            }
                            _ => {
                                self.stop(Stop::Held);
                                return Ok(());
                            }
                        };
                        self.work.push_front(Work::Qualify(id, Some(r)));
                    }
                    Err(e) => self.stop(Stop::Transport(e)),
                }
            }
            (Waiting::Source, EffectResult::Legacy(result)) => match result {
                Ok(Some(s)) => {
                    let mut seen = BTreeSet::new();
                    if s.version != 1 || s.source.id.is_nil() || s.source.fingerprint.is_empty() || s.admissions.len() > 50 || !s.lease.is_current()
                        || s.next_cursor.as_ref().is_some_and(|v| v.is_empty() || v.len() > 1024)
                        || self.snapshot().migration_cursors.get(&s.source.id).is_some_and(|old|
                            old.generation > s.generation || (old.generation == s.generation && old.next.is_some() && old.next == s.next_cursor))
                        || s.admissions.iter().any(|a| !a.validate() || !seen.insert(a.id) || !matches!(a.provenance.source, Source::Legacy { source_id, source_entry_id, source_sequence } if source_id == s.source.id && source_entry_id == a.id && source_sequence <= s.generation)) {
                        self.stop(Stop::Storage(StoreError::Invalid)); return Ok(());
                    }
                    self.leases.insert(s.source.id, (s.generation, s.lease));
                    let done = self.completed_ids();
                    let mut work = vec![Work::Commit(
                        Transition::RegisterSource(s.source.clone()),
                    )];
                    for a in s.admissions {
                        let Source::Legacy {
                            source_sequence, ..
                        } = a.provenance.source
                        else {
                            unreachable!()
                        };
                        if source_sequence <= s.clear_cutoff
                            || s.deleted_ids.contains(&a.id)
                            || done.contains(&a.id)
                        {
                            continue;
                        }
                        work.push(Work::Commit(Transition::Admit(a.clone())));
                        work.push(Work::Resolve(a.id));
                    }
                    // Revisit retained held projections from earlier source pages now
                    // that this generation's source lease is available again.
                    for a in self.snapshot().admissions.values() {
                        if matches!(a.provenance.source, Source::Legacy { source_id, source_sequence, .. }
                            if source_id == s.source.id && source_sequence > s.clear_cutoff)
                            && !seen.contains(&a.id)
                            && !done.contains(&a.id)
                            && !s.deleted_ids.contains(&a.id)
                            && !self.snapshot().deleted_ids.contains(&a.id)
                            && a.qualification != Qualification::ClearSuppressed
                        {
                            work.push(Work::Resolve(a.id));
                        }
                    }
                    work.push(Work::Commit(Transition::UpdateSourceCursor {
                        source_id: s.source.id,
                        cursor: MigrationCursor {
                            generation: s.generation,
                            next: s.next_cursor,
                        },
                    }));
                    for w in work.into_iter().rev() {
                        self.work.push_front(w);
                    }
                }
                Ok(None) => {}
                Err(e) => self.stop(Stop::Storage(e)),
            },
            (Waiting::Fence(id, grant), EffectResult::SourceFence(result)) => {
                match result {
                    Ok(checked)
                        if checked.lease.is_current()
                            && self.snapshot().import_fences.get(&id)
                                == Some(&checked.fence) =>
                    {
                        let f = checked.fence;
                        self.leases
                            .insert(f.source_id, (f.generation, checked.lease));
                        self.work.push_front(if grant {
                            Work::Grant(id)
                        } else {
                            Work::Begin(id)
                        });
                    }
                    Ok(_) => self.stop(Stop::Held),
                    Err(e) => self.stop(Stop::Storage(e)),
                }
            }
            (Waiting::Mutation(id), EffectResult::Mutation(result)) => {
                match result {
                    Ok(response) => self.work.push_front(Work::Commit(
                        Transition::Acknowledge {
                            mutation_id: id,
                            response,
                        },
                    )),
                    Err(e) => {
                        self.stop(Stop::Transport(e));
                        self.work.push_front(Work::Commit(
                            Transition::MarkUnresolved(id),
                        ));
                    }
                }
            }
            (Waiting::Publish | Waiting::Continue, EffectResult::Done) => {}
            _ => unreachable!(),
        }
        Ok(())
    }
}
fn observation(p: &HistoryPage) -> RemoteObservation {
    RemoteObservation {
        epoch: p.epoch,
        revision: p.revision,
        legacy_import_allowed: p.legacy_import_allowed,
    }
}
#[cfg(test)]
#[path = "controller/tests.rs"]
mod tests;
