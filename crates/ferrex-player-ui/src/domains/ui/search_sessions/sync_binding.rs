//! Native lifecycle adapter. B1 Controller is the only synchronization reducer.
pub(crate) mod admissions;
mod effects;
#[cfg(test)]
pub(crate) mod tests;
use super::{
    history_sync::{self as sync, controller::*, store::StoreHandle},
    legacy_export::Sources,
};
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    state::State,
};
use ferrex_player_api::history::HistorySession;
use iced::Task;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum Message {
    Opened {
        binding: Uuid,
        result: Arc<Mutex<Option<Result<Controller, String>>>>,
    },
    Completed {
        binding: Uuid,
        key: EffectKey,
        result: Arc<Mutex<Option<EffectResult>>>,
    },
    Recorded {
        authority: ContentTaskAuthority,
        fact: RecordedFact,
    },
    Refresh,
    Reopen(Uuid),
    Reopened {
        binding: Uuid,
        generation: u64,
        result: Result<
            (
                ferrex_player_api::history::HistoryReopen,
                Option<ferrex_player_api::history::DiscoveryOperation>,
            ),
            String,
        >,
    },
}
#[derive(Debug, Default)]
pub struct Binding {
    id: Uuid,
    authority: Option<ContentTaskAuthority>,
    controller: Option<Controller>,
    opening: bool,
    attempted: bool,
    pending: VecDeque<(ContentTaskAuthority, RecordedFact)>,
    pub status: Option<String>,
    pub snapshot: Option<Arc<sync::Snapshot>>,
    pub(crate) submissions: admissions::Submissions,
    sources: Sources,
}
impl Drop for Binding {
    fn drop(&mut self) {
        self.revoke();
    }
}
impl Binding {
    pub fn revoke(&mut self) {
        if let Some(c) = &mut self.controller {
            self.pending.extend(
                c.take_pending_facts()
                    .into_iter()
                    .filter_map(|f| self.authority.clone().map(|a| (a, f))),
            );
            let _ = c.input(Input::AuthorityRevoked);
        }
        self.controller = None;
        self.opening = false;
        self.snapshot = None;
        self.id = Uuid::new_v4();
    }
    fn valid(&self, state: &State) -> bool {
        self.authority
            .as_ref()
            .is_some_and(|a| a.snapshot.is_some() && a.is_current(state))
    }
    pub(crate) fn epoch(&self) -> Option<i64> {
        self.controller
            .as_ref()
            .and_then(|c| c.snapshot().remote.as_ref().map(|r| r.epoch))
    }
}
fn scoped(authority: ContentTaskAuthority, msg: Message) -> DomainMessage {
    DomainMessage::ContentScoped {
        authority,
        message: Box::new(super::message(super::Message::Sync(msg))),
    }
}
fn sources(state: &State) -> Sources {
    let sessions = &state.domains.ui.state.search_sessions;
    let mut sources = sessions.sync.sources.clone();
    sources.history = sessions.store.clone();
    sources.journals =
        crate::domains::ui::exploration::history_bridge::sources(state);
    sources
}
pub fn initialize(state: &mut State) -> Task<DomainMessage> {
    let Some((authority, grant)) = super::authority(state) else {
        return Task::none();
    };
    let source = sources(state);
    let valid = state.domains.ui.state.search_sessions.sync.valid(state);
    let binding = &mut state.domains.ui.state.search_sessions.sync;
    binding.sources = source;
    if !valid && binding.authority.is_some() {
        binding.revoke();
        binding.attempted = false;
    }
    if binding.attempted {
        return effects::pump(state);
    }
    binding.id = Uuid::new_v4();
    binding.authority = Some(authority.clone());
    binding.attempted = true;
    binding.opening = true;
    let id = binding.id;
    // Capture lineage synchronously, before the Task future is scheduled.
    let session = state
        .api_service
        .history_session(grant.owner_id, grant.server_id);
    Task::perform(
        async move {
            let result = async {
                let session = session
                    .await
                    .map_err(|e| format!("History unavailable: {e:?}"))?;
                let base = tokio::task::spawn_blocking(|| {
                    let dirs = directories::ProjectDirs::from(
                        "",
                        "ferrex",
                        "ferrex-player",
                    )
                    .ok_or("History storage unavailable.")?;
                    let base = dirs
                        .state_dir()
                        .unwrap_or(dirs.data_local_dir())
                        .join("history-sync");
                    std::fs::create_dir_all(&base)
                        .map_err(|_| "History storage unavailable.")?;
                    Ok::<_, String>(base)
                })
                .await
                .map_err(|_| "History storage interrupted.")??;
                open(
                    session,
                    ContentAuthority {
                        account_id: grant.owner_id,
                        server_id: grant.server_id,
                        policy_revision: grant.policy_revision,
                        corpus_revision: grant.corpus_revision,
                    },
                    base,
                )
                .await
            }
            .await;
            Message::Opened {
                binding: id,
                result: Arc::new(Mutex::new(Some(result))),
            }
        },
        move |msg| scoped(authority.clone(), msg),
    )
}
async fn open(
    session: HistorySession,
    authority: ContentAuthority,
    base: std::path::PathBuf,
) -> Result<Controller, String> {
    let (handle, completion) = StoreHandle::open(base, session.scope().into())
        .await
        .map_err(|e| e.to_string())?;
    Controller::bind(session, authority, handle, completion, true)
        .map_err(|e| e.to_string())
}
pub fn update(state: &mut State, msg: Message) -> Task<DomainMessage> {
    if let Message::Recorded { authority, fact } = &msg {
        if authority.snapshot.is_none() || !authority.is_current(state) {
            return Task::none();
        }
        state
            .domains
            .ui
            .state
            .search_sessions
            .sync
            .pending
            .push_back((authority.clone(), fact.clone()));
        return initialize(state);
    }
    if !state.domains.ui.state.search_sessions.sync.valid(state) {
        return Task::none();
    }
    let binding = &mut state.domains.ui.state.search_sessions.sync;
    match msg {
        Message::Opened {
            binding: id,
            result,
        } if id == binding.id => {
            let Some(result) = result.lock().unwrap().take() else {
                return Task::none();
            };
            binding.opening = false;
            match result {
                Ok(c) => {
                    binding.controller = Some(c);
                    binding.status = None;
                }
                Err(e) => binding.status = Some(e),
            }
        }
        Message::Completed {
            binding: id,
            key,
            result,
        } if id == binding.id => {
            let Some(result) = result.lock().unwrap().take() else {
                return Task::none();
            };
            if let Some(c) = &mut binding.controller {
                let _ = c.complete(key, result);
            }
        }
        Message::Reopen(id) => {
            let authority = binding.authority.clone().unwrap();
            let grant = authority.snapshot.as_ref().unwrap();
            let session = state
                .api_service
                .history_session(grant.account_id, grant.server_id);
            let id_binding = binding.id;
            state.domains.ui.state.search_sessions.generation = state
                .domains
                .ui
                .state
                .search_sessions
                .generation
                .wrapping_add(1);
            let generation = state.domains.ui.state.search_sessions.generation;
            return Task::perform(
                async move {
                    let result=async {
                    let session=session.await.map_err(|e|format!("{e:?}"))?;
                    let record=session.reopen(id).await.map_err(|e|format!("{e:?}"))?;
                    let operation=if let Some(reference)=&record.entry.record.discovery {
                        if !matches!(record.discovery_availability,ferrex_player_api::history::HistoryAvailability::Ready){return Err("Discovery is unavailable under current access.".into());}
                        Some(session.read_discovery_operation(reference.request_id).await.map_err(|e|format!("{e:?}"))?)
                    }else{None};
                    Ok((record,operation))
                }.await;
                    Message::Reopened {
                        binding: id_binding,
                        generation,
                        result,
                    }
                },
                move |msg| scoped(authority.clone(), msg),
            );
        }
        Message::Reopened {
            binding: id,
            generation,
            result,
        } if id == binding.id => {
            if generation != state.domains.ui.state.search_sessions.generation {
                return Task::none();
            }
            let (record, operation) = match result {
                Ok(r) => r,
                Err(e) => {
                    binding.status = Some(e);
                    return Task::none();
                }
            };
            let r = record.entry.record;
            // Preserve resident pending recovery: portable reopen cannot overwrite it.
            if state
                .domains
                .ui
                .state
                .exploration
                .journal
                .as_ref()
                .is_some_and(|j| j.pending.is_some())
            {
                binding.status =
                    Some("Recover the pending operation first.".into());
                return Task::none();
            }
            let saved = super::fresh(state, None).task;
            let search = super::SearchCheckpoint {
                query: r.search.query,
                fields: r.search.fields,
                filters: r.search.filters,
                fuzzy: r.search.fuzzy,
                library: r.search.library,
                series: r.search.series,
                scroll_y: 0.,
                card_offsets: Default::default(),
                tab_offsets: [0.; 2],
                selected_group: None,
            };
            state.domains.search.state = search.restore(generation);
            let route = super::enter(
                state,
                super::Route::Results(
                    state.domains.ui.state.search_sessions.active,
                ),
            );
            let task = if let (Some(reference), Some(operation)) =
                (r.discovery, operation)
            {
                if let Err(e)=crate::domains::ui::exploration::history_bridge::apply_readback(state,&reference,operation){state.domains.ui.state.search_sessions.sync.status=Some(e);}
                Task::none()
            } else {
                admissions::reopen(state)
            };
            return Task::batch([saved, route, task]);
        }
        Message::Refresh => {
            if let Some(c) = &mut binding.controller {
                let _ = c.input(Input::RefreshRequested);
            } else {
                binding.attempted = false;
                return initialize(state);
            }
        }
        _ => return Task::none(),
    }
    effects::pump(state)
}
