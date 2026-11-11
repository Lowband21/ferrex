//! Test support: fixtures that drive the real connection lifecycle (D6).
//!
//! Tests, presets and screenshot fixtures set a signed-in session up
//! natively; these helpers bind the lifecycle to it, and answer its requests
//! as a server would, so every reader takes the lifecycle's authority.

/// Connection lifecycle fixtures.
pub mod connection {
    use crate::connection::*;
    use crate::{common::messages::DomainMessage, state::State};
    use ferrex_core::{
        domain::content_access::ContentAccessSnapshot,
        player_prelude::{User, UserPermissions},
    };
    use ferrex_player_api::content_access::VerifyReply;
    use ferrex_player_auth::types::AuthenticationMode;
    use ferrex_presentation::{
        AccountKey, OpId, ServerKey,
        connection_lifecycle::{
            ConnectionActionKind, ConnectionEvent, ConnectionFailure,
            ConnectionResult, PERSIST_SLOT,
        },
    };
    use iced::Task;

    /// Bind a fixture session through the real lifecycle (tests, presets and
    /// screenshot fixtures): it starts, and is told the stored session, the
    /// probe, the validation and a lease verification of `snapshot` succeeded,
    /// exactly as the server would answer them. The caller has set the native
    /// signed-in state up itself, so the first bind runs no sign-in; later
    /// changes (another verification, a sign-out) run as they always do.
    pub fn install_session(
        state: &mut State,
        user: User,
        permissions: UserPermissions,
        snapshot: ContentAccessSnapshot,
    ) -> Task<DomainMessage> {
        let mut tasks = Vec::new();
        state.connection.fixture = true;
        state.connection.quiet_bind = state.connection.authority.is_none();
        if state.connection.view.is_none() {
            let seed = 0x5eed;
            let result = step(
                state,
                ConnectionEvent::Start {
                    seed,
                    capabilities: capabilities(),
                },
            );
            tasks.push(settle(state, result));
            let result = step(
                state,
                ConnectionEvent::Restored {
                    slot: PERSIST_SLOT.to_owned(),
                    bytes: Vec::new(),
                },
            );
            tasks.push(settle(state, result));
        }
        let Some(server) = server_key(&state.server_url) else {
            return Task::batch(tasks);
        };
        let account = AccountKey(user.id.to_string());
        state.connection.identity =
            Some((user, permissions, AuthenticationMode::Online));
        if state.connection.pending.is_none() {
            // Started already: a new login, verified next.
            let result = step(
                state,
                ConnectionEvent::SignedIn {
                    server: server.clone(),
                    account: account.clone(),
                },
            );
            tasks.push(settle(state, result));
        }
        tasks.push(answer_pending(state, &server, &account, Ok(snapshot)));
        Task::batch(tasks)
    }

    /// Answer the fixture session's pending requests as the server would, until
    /// none is pending: the stored session, the probe, the validation and the
    /// verification with `Ok`'s snapshot; or fail the first with `Err`'s failure.
    pub(crate) fn answer_pending(
        state: &mut State,
        server: &ServerKey,
        account: &AccountKey,
        answer: Result<ContentAccessSnapshot, ConnectionFailure>,
    ) -> Task<DomainMessage> {
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let Some(pending) = state.connection.pending.take() else {
                break;
            };
            let op = match &pending {
                Pending::Read(op)
                | Pending::Probe(op)
                | Pending::Validate(op)
                | Pending::Verify(op, _) => *op,
            };
            let snapshot = match &answer {
                Ok(snapshot) => snapshot,
                Err(failure) => {
                    let result = ConnectionResult::Failed { failure: *failure };
                    let stepped = step(state, ConnectionEvent::Effect { op, result });
                    tasks.push(settle(state, stepped));
                    break;
                }
            };
            let result = match pending {
                Pending::Read(_) => ConnectionResult::StoredSession {
                    server: Some(server.clone()),
                    account: Some(account.clone()),
                },
                Pending::Probe(_) => ConnectionResult::Reachable,
                Pending::Validate(_) => ConnectionResult::Validated {
                    account: account.clone(),
                },
                Pending::Verify(_, nonce) => {
                    let reply = VerifyReply {
                        lease: ferrex_presentation::access_lease::LeaseReply::Lease {
                            version: 2,
                            request_nonce: nonce,
                            server_now: snapshot.verified_at.to_rfc3339_opts(
                                chrono::SecondsFormat::Nanos,
                                true,
                            ),
                        },
                        snapshot: snapshot.clone(),
                        started_mono_us: crate::host_now().mono_us,
                    };
                    state.connection.verified = Some(reply.snapshot.clone());
                    ConnectionResult::Verified {
                        snapshot: reply.shared(),
                        lease: reply.lease,
                        started_mono_us: reply.started_mono_us,
                    }
                }
            };
            let stepped = step(state, ConnectionEvent::Effect { op, result });
            tasks.push(settle(state, stepped));
        }
        Task::batch(tasks)
    }

    /// Fixture helpers that drive the real lifecycle.

        /// Bind the session a fixture's native state describes: the signed-in
        /// user of `auth_flow`, its permissions, and `content_access`'s snapshot
        /// (a fresh hour-long grant on a fixture server when it has none).
        pub fn bind(state: &mut State) {
            use crate::domains::auth::types::AuthenticationFlow;
            let AuthenticationFlow::Authenticated { user, .. } =
                &state.domains.auth.state.auth_flow
            else {
                return;
            };
            let user = user.clone();
            let permissions =
                state.domains.auth.state.user_permissions.clone().unwrap_or(
                    UserPermissions {
                        user_id: user.id,
                        roles: Vec::new(),
                        permissions: std::collections::HashMap::new(),
                        permission_details: None,
                    },
                );
            let snapshot = state
                .content_access
                .as_deref()
                .cloned()
                .map(|mut snapshot| {
                    // Another account on the same fixture server and libraries.
                    snapshot.account_id = user.id;
                    snapshot
                })
                .unwrap_or_else(|| snapshot_for(user.id));
            if state.connection.authority.is_none() {
                drop(install_session(state, user, permissions, snapshot));
                return;
            }
            // Bound already: the fixture re-describes its session (another
            // account, server, API or access) as a new session of the real
            // lifecycle, with a new epoch, quietly.
            state.connection.quiet = true;
            let server = server_key(&state.server_url);
            if state.connection.controller.authority().map(|a| &a.server)
                != server.as_ref()
            {
                let (_, opened) = open_picker(state);
                drop(settle(state, opened));
                let chosen = server_chosen(state);
                drop(settle(state, chosen));
            }
            if let Some(server) = server {
                let account = AccountKey(user.id.to_string());
                state.connection.identity =
                    Some((user, permissions, AuthenticationMode::Online));
                let signed_in = step(
                    state,
                    ConnectionEvent::SignedIn {
                        server: server.clone(),
                        account: account.clone(),
                    },
                );
                drop(settle(state, signed_in));
                drop(answer_pending(state, &server, &account, Ok(snapshot)));
            }
            state.connection.quiet = false;
        }

        /// The fixture signed out natively: the lifecycle binds no session, with
        /// a new epoch, quietly.
        pub fn unbind(state: &mut State) {
            state.connection.quiet = true;
            let result = activate(state, ConnectionActionKind::SignOut);
            drop(settle(state, result));
            state.connection.quiet = false;
        }

        /// Sign a fixture user in natively and bind it: for fixtures that only
        /// marked the state signed in.
        pub fn sign_in(state: &mut State) {
            use crate::domains::auth::types::{
                AuthenticationFlow, AuthenticationMode,
            };
            let now = chrono::Utc::now();
            state.is_authenticated = true;
            state.domains.auth.state.is_authenticated = true;
            state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
                user: User {
                    id: uuid::Uuid::from_u128(0xfe77_e500_0000_4000_8000_0000_0000_0002),
                    username: "fixture".into(),
                    display_name: "Fixture".into(),
                    avatar_url: None,
                    created_at: now,
                    updated_at: now,
                    last_login: None,
                    is_active: true,
                    email: None,
                    preferences: Default::default(),
                },
                mode: AuthenticationMode::Online,
            };
            bind(state);
        }

        /// Start the lifecycle with no stored session: signed out, so the login
        /// flow and the server picker are offered.
        pub fn signed_out(state: &mut State) {
            state.connection.fixture = true;
            if state.connection.view.is_none() {
                let started = step(
                    state,
                    ConnectionEvent::Start {
                        seed: 0x5eed,
                        capabilities: capabilities(),
                    },
                );
                drop(settle(state, started));
                let restored = step(
                    state,
                    ConnectionEvent::Restored {
                        slot: PERSIST_SLOT.to_owned(),
                        bytes: Vec::new(),
                    },
                );
                drop(settle(state, restored));
            }
            if let Some(Pending::Read(op)) = state.connection.pending.take() {
                let result = ConnectionResult::StoredSession {
                    server: server_key(&state.server_url),
                    account: None,
                };
                let stepped = step(state, ConnectionEvent::Effect { op, result });
                drop(settle(state, stepped));
            }
        }

        /// Start with a stored session for `account`: the lifecycle probes the
        /// server next.
        pub fn restore(state: &mut State, account: uuid::Uuid) {
            signed_out_or_start(state);
            if let Some(Pending::Read(op)) = state.connection.pending.take() {
                let result = ConnectionResult::StoredSession {
                    server: server_key(&state.server_url),
                    account: Some(AccountKey(account.to_string())),
                };
                let stepped = step(state, ConnectionEvent::Effect { op, result });
                drop(settle(state, stepped));
            }
        }

        /// Fail the request the lifecycle asked for.
        pub fn fail(state: &mut State, failure: ConnectionFailure) {
            let (Some(server), account) = (
                server_key(&state.server_url),
                state.connection.authority().map(|a| a.account.clone()),
            ) else {
                return;
            };
            let account = account.unwrap_or(AccountKey(String::new()));
            drop(answer_pending(state, &server, &account, Err(failure)));
        }

        /// The request the lifecycle asked for, by name.
        pub fn requested(state: &State) -> Option<&'static str> {
            state.connection.pending.as_ref().map(|pending| match pending {
                Pending::Read(_) => "read",
                Pending::Probe(_) => "probe",
                Pending::Validate(_) => "validate",
                Pending::Verify(..) => "verify",
            })
        }

        fn signed_out_or_start(state: &mut State) {
            state.connection.fixture = true;
            if state.connection.view.is_none() {
                let started = step(
                    state,
                    ConnectionEvent::Start {
                        seed: 0x5eed,
                        capabilities: capabilities(),
                    },
                );
                drop(settle(state, started));
            }
        }

        /// A fresh hour-long grant for `account` on a fixture server.
        pub fn snapshot_for(account: uuid::Uuid) -> ContentAccessSnapshot {
            let now = chrono::Utc::now();
            ContentAccessSnapshot {
                account_id: account,
                server_id: uuid::Uuid::from_u128(0xfe77_e500_0000_4000_8000_0000_0000_0001),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: Vec::new(),
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            }
        }

        /// A verification the lifecycle asked for and the fixture holds back.
        #[derive(Debug, Clone)]
        pub struct Held(OpId, String);

        /// Ask for a verification now (a wake from suspend) and hold it back.
        pub fn hold_verification(state: &mut State) -> Option<Held> {
            let resumed = step(state, ConnectionEvent::Resumed { slept_us: 1 });
            drop(settle(state, resumed));
            match state.connection.pending.take() {
                Some(Pending::Verify(op, nonce)) => Some(Held(op, nonce)),
                other => {
                    state.connection.pending = other;
                    None
                }
            }
        }

        /// Deliver a held verification's answer, however late.
        pub fn deliver(
            state: &mut State,
            held: Held,
            answer: Result<ContentAccessSnapshot, ConnectionFailure>,
        ) -> Task<DomainMessage> {
            let Held(op, nonce) = held;
            let account = match &answer {
                Ok(snapshot) => AccountKey(snapshot.account_id.to_string()),
                Err(_) => AccountKey(String::new()),
            };
            let Some(server) = server_key(&state.server_url) else {
                return Task::none();
            };
            let pending = state.connection.pending.replace(Pending::Verify(op, nonce));
            let task = answer_pending(state, &server, &account, answer);
            state.connection.pending = pending;
            task
        }

        /// A new login of the bound account, verified with `snapshot`: another
        /// session (epoch) of the same account and server.
        pub fn relogin(
            state: &mut State,
            snapshot: ContentAccessSnapshot,
        ) -> Task<DomainMessage> {
            let (Some(server), Some((user, permissions, _))) =
                (server_key(&state.server_url), state.connection.identity.clone())
            else {
                return Task::none();
            };
            let account = AccountKey(user.id.to_string());
            let signed_in = login_succeeded(state, user, permissions);
            let signed_in = settle(state, signed_in);
            let answered = answer_pending(state, &server, &account, Ok(snapshot));
            Task::batch([signed_in, answered])
        }

        /// One ticker sample `after_us` past the grant's deadline with no
        /// suspend: the grant lapsed.
        pub fn lapse(state: &mut State, after_us: u64) -> Task<DomainMessage> {
            let deadline = match state.connection.controller.grant() {
                Some(ferrex_presentation::access_lease::AccessGrant::Lease {
                    deadline_mono_us,
                    ..
                }) => deadline_mono_us,
                _ => crate::host_now().mono_us,
            };
            let boot_us = deadline.saturating_add(after_us);
            let gap = state.connection.gap_us.unwrap_or_else(|| {
                ferrex_player_foundation::host_clock::suspend_inclusive_us()
                    .saturating_sub(
                        ferrex_player_foundation::host_clock::monotonic_us(),
                    )
            });
            state.connection.gap_us = Some(gap);
            let result = clock(state, boot_us, boot_us.saturating_sub(gap));
            settle(state, result)
        }

        /// Verify access again now (as on a wake from suspend) and answer it:
        /// `Ok` as the server's reply for that snapshot, or the failure.
        pub fn reverify(
            state: &mut State,
            answer: Result<ContentAccessSnapshot, ConnectionFailure>,
        ) -> Task<DomainMessage> {
            let resumed = step(state, ConnectionEvent::Resumed { slept_us: 1 });
            let resumed = settle(state, resumed);
            let (Some(server), Some(account)) = (
                server_key(&state.server_url),
                state.connection.authority().map(|a| a.account.clone()),
            ) else {
                return resumed;
            };
            let answered = answer_pending(state, &server, &account, answer);
            Task::batch([resumed, answered])
        }
}
