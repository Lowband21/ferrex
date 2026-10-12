//! One-effect adapter with authority checks at issuance and application.
use super::*;
pub(super) fn pump(state: &mut State) -> Task<DomainMessage> {
    if !state.domains.ui.state.search_sessions.sync.valid(state) {
        return Task::none();
    }
    // Validate retained facts before borrowing the owner. No relabelling on login.
    let mut facts = std::mem::take(
        &mut state.domains.ui.state.search_sessions.sync.pending,
    );
    let mut current = VecDeque::new();
    let mut held = VecDeque::new();
    while let Some((a, f)) = facts.pop_front() {
        if a.is_current(state) && a.snapshot.is_some() {
            current.push_back((a, f));
        } else {
            held.push_back((a, f));
        }
    }
    let b = &mut state.domains.ui.state.search_sessions.sync;
    b.pending = held;
    let Some(c) = &mut b.controller else {
        b.pending.extend(current);
        return Task::none();
    };
    while let Some((a, f)) = current.pop_front() {
        let input = if f.admission.discovery.is_some() {
            Input::RecordedDiscovery(f)
        } else {
            Input::RecordedSearchSucceeded(f)
        };
        if let Err(input) = c.input(input) {
            if let Input::RecordedSearchSucceeded(f)
            | Input::RecordedDiscovery(f) = input
            {
                b.pending.push_back((a, f));
            }
            b.pending.extend(current);
            b.status = Some("History admission held; not yet saved.".into());
            break;
        }
    }
    let Some((key, effect)) = c.next_effect() else {
        return Task::none();
    };
    let id = b.id;
    let authority = b.authority.clone().unwrap();
    let scope = c.snapshot().scope.clone();
    let mut sources = b.sources.clone();
    sources
        .recorded_sessions
        .extend(c.snapshot().recorded.values().map(|r| r.session_id));
    sources
        .recorded_sessions
        .extend(c.pending_facts().map(|f| f.identity.session_id));
    if let Effect::Publish { snapshot, status } = &effect {
        b.snapshot = Some(snapshot.clone());
        // Refresh the visible local index without changing its persisted records.
        let sessions = &mut state.domains.ui.state.search_sessions;
        if let Some(store) = &sessions.store {
            sessions.rows = super::super::history::present(
                store.summaries(),
                Some(snapshot.as_ref()),
            );
        }
        let b = &mut sessions.sync;
        let held = b.sources.held.lock().unwrap();
        b.status = Some(if held.is_empty() {
            format!("{status:?}")
        } else {
            format!("{status:?}; legacy held: {}", held.join("; "))
        });
    }
    Task::perform(
        async move {
            let result = match effect {
                Effect::ReadLegacySource {
                    completed_ids,
                    resume,
                } => EffectResult::Legacy(
                    sources.page(&scope, &completed_ids, &resume).await,
                ),
                Effect::CheckLegacyFence { fence } => {
                    EffectResult::SourceFence(
                        sources.fence(&scope, fence).await,
                    )
                }
                effect => {
                    effect.execute().await.expect("native effect handled")
                }
            };
            Message::Completed {
                binding: id,
                key,
                result: Arc::new(Mutex::new(Some(result))),
            }
        },
        move |msg| scoped(authority.clone(), msg),
    )
}
