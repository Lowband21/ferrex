//! Each bridge owns one dial. Callers can leave independently, and a failed
//! dial fans out to all of its waiters instead of repeating once per request.
use super::*;
use tokio::time::Instant;

type Outcome = Result<DirectRoute, Arc<anyhow::Error>>;
type Pending = watch::Receiver<Option<Outcome>>;

#[derive(Default)]
pub(super) enum RouteState {
    #[default]
    Idle,
    // A previously verified connection closed. Keep the distinction from
    // a cold start even if an automatic replacement also failed.
    Lost,
    Dialing {
        result: Pending,
        requested: bool,
        testing: Option<DirectRoute>,
    },
    Ready {
        route: DirectRoute,
        // A warm replacement that nobody used must not create a redial loop.
        requested: bool,
    },
}

impl Shared {
    pub(super) async fn acquire(
        self: &Arc<Self>,
        acquisition: &mut PathAcquisition,
    ) -> anyhow::Result<DirectRoute> {
        let mut result = {
            let mut slot = self.connection.lock().await;
            ensure!(!self.cancel.is_cancelled(), "connection closed");
            match &mut *slot {
                RouteState::Ready { route, requested } if route.is_open() => {
                    *requested = true;
                    return Ok(route.clone());
                }
                RouteState::Dialing {
                    result,
                    requested,
                    testing,
                } => {
                    *requested = true;
                    if testing.is_none() {
                        self.set_status(BridgeStatus::Connecting);
                    }
                    result.clone()
                }
                _ => {
                    *acquisition = if matches!(*slot, RouteState::Idle) {
                        PathAcquisition::Dial
                    } else {
                        PathAcquisition::Redial
                    };
                    self.start_dial(&mut slot, true, None)
                }
            }
        };
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => anyhow::bail!("connection closed"),
            received = result.changed() => received?,
        }
        ensure!(!self.cancel.is_cancelled(), "connection closed");
        let outcome = result.borrow().clone().expect("one result per dial");
        outcome.map_err(|error| {
            if error.is::<IdentityMismatch>() {
                IdentityMismatch.into()
            } else if error.is::<NoDirectPath>() {
                NoDirectPath.into()
            } else {
                anyhow::anyhow!(error)
            }
        })
    }

    fn start_dial(
        self: &Arc<Self>,
        slot: &mut RouteState,
        requested: bool,
        stalled: Option<(DirectRoute, u64)>,
    ) -> Pending {
        // A caller and the observer can race to replace a used route.
        // Share one retry across the candidates in either case.
        let replacing = matches!(
            slot,
            RouteState::Ready {
                requested: true,
                ..
            }
        );
        let redial = !matches!(slot, RouteState::Idle);
        let (publish, result) = watch::channel(None);
        *slot = RouteState::Dialing {
            result: result.clone(),
            requested,
            testing: stalled.as_ref().map(|(route, _)| route.clone()),
        };
        if requested && stalled.is_none() {
            self.set_status(BridgeStatus::Connecting);
        }
        let state = self.clone();
        self.tasks.spawn(async move {
            let warm = (!requested && !state.cancel.is_cancelled())
                .then(|| state.measure_path());
            let start = Instant::now();
            let outcome = tokio::select! {
                biased;
                _ = recovered(stalled.as_ref()) => None,
                result = state.attempt(replacing) => Some(result.map_err(Arc::new)),
            };
            let mut slot = state.connection.lock().await;
            let RouteState::Dialing {
                requested: joined, ..
            } = &*slot
            else {
                return;
            };
            let used = *joined;
            if state.cancel.is_cancelled() {
                *slot = RouteState::Idle;
                return;
            }
            if let Some((old, received)) = stalled {
                // Keep the original connection if it made progress while the
                // candidate was being authenticated. A failed candidate alone
                // is never grounds to discard an open connection.
                if old.is_open() && (old.direct_bytes_received() != received || !matches!(outcome, Some(Ok(_)))) {
                    if let Some(Ok(extra)) = outcome {
                        extra.connection().close(0u32.into(), b"original recovered");
                    }
                    *slot = RouteState::Ready { route: old.clone(), requested: true };
                    publish.send_replace(Some(Ok(old)));
                    return;
                }
                if old.is_open() {
                    old.connection().close(1u32.into(), b"silent path replaced");
                }
            }
            let outcome = outcome.unwrap_or_else(|| Err(Arc::new(anyhow::anyhow!("path closed during recovery"))));
            let status = match &outcome {
                Ok(route) => {
                    *slot = RouteState::Ready {
                        route: route.clone(),
                        requested: used,
                    };
                    state.observe(route.clone());
                    BridgeStatus::Direct
                }
                Err(error) => {
                    *slot = if redial {
                        RouteState::Lost
                    } else {
                        RouteState::Idle
                    };
                    if error.is::<IdentityMismatch>() {
                        BridgeStatus::IdentityMismatch
                    } else if error.is::<NoDirectPath>() {
                        BridgeStatus::NoDirectRoute
                    } else {
                        BridgeStatus::Unavailable
                    }
                }
            };
            state.set_status(status);
            tracing::debug!(
                ?status,
                assisted = state.relayed,
                warm = !requested,
                elapsed_ms = start.elapsed().as_millis() as u64,
                "direct connection attempt finished"
            );
            drop(slot);
            if let Some(finish) = warm {
                finish(PathAcquisition::Redial, outcome.is_ok());
            }
            publish.send_replace(Some(outcome));
        });
        result
    }

    /// A genuine handoff can leave an apparently open QUIC connection
    /// silent until idle timeout. Only an outstanding session read arms this
    /// guard. An ordinary focus change, image miss or write cannot start it.
    pub(super) async fn guard_read(self: &Arc<Self>, route: &DirectRoute) {
        let mut hints = self.handoff.subscribe();
        let hint = *hints
            .wait_for(|hint| {
                hint.is_some_and(|(generation, when)| {
                    generation == self.generation.load(Ordering::Relaxed)
                        && when.elapsed() < Duration::from_secs(12)
                })
            })
            .await
            .expect("bridge owns sender");
        // Validation may read profile and permissions concurrently. Only
        // one of the blocked reads probes this route.
        let Ok(_checking) = self.checking.try_lock() else {
            return;
        };
        let before = route.direct_bytes_received();
        tokio::time::sleep(Duration::from_secs(1)).await;
        if !route.is_open() || route.direct_bytes_received() != before {
            return;
        }
        // A slow handler isn't a dead route. Give the pinned peer another
        // half second to acknowledge a credential-free identity check.
        if matches!(
            tokio::time::timeout(
                Duration::from_millis(500),
                self.verify_identity(route)
            )
            .await,
            Ok(Ok(()))
        ) || route.direct_bytes_received() != before
        {
            return;
        }
        let mut slot = self.connection.lock().await;
        if matches!(&*slot, RouteState::Ready {route: live, ..} if live.same_connection(route))
            && route.is_open()
            && route.direct_bytes_received() == before
            && !self.cancel.is_cancelled()
            && self.handoff.send_if_modified(|current| {
                if current.is_none()
                    || current.map(|h| h.0) != hint.map(|h| h.0)
                {
                    return false;
                }
                *current = None;
                true
            })
        {
            // The existing pool owns the candidate, even if this read is
            // cancelled. Callers and the loss observer cannot start a second.
            self.start_dial(&mut slot, true, Some((route.clone(), before)));
        }
    }

    fn observe(self: &Arc<Self>, observed: DirectRoute) {
        let state = self.clone();
        let established = Instant::now();
        self.tasks.spawn(async move {
            tokio::select! {
                biased;
                _ = state.cancel.cancelled() => return,
                _ = observed.close_when_path_lost() => {}
            }
            // Never log the peer's close frame, addresses or the local URL.
            use iroh::endpoint::ConnectionError;
            let reason = match observed.connection().close_reason() {
                Some(ConnectionError::TimedOut) => "timeout",
                Some(ConnectionError::ApplicationClosed(_)) => "peer_close",
                Some(ConnectionError::Reset) => "reset",
                Some(ConnectionError::LocallyClosed) if state.relayed => {
                    "direct_path_lost"
                }
                _ => "transport",
            };
            tracing::debug!(
                reason,
                assisted = state.relayed,
                open_ms = established.elapsed().as_millis() as u64,
                "direct connection ended"
            );
            let mut slot = state.connection.lock().await;
            if let RouteState::Dialing {
                testing: Some(old), ..
            } = &*slot
                && old.same_connection(&observed)
            {
                // A spare is already being verified. Announce real loss
                // without racing it with another warm dial.
                state.set_status(BridgeStatus::Connecting);
                return;
            }
            let RouteState::Ready { route, requested } = &*slot else {
                return;
            };
            // A request that beat the observer may have already reconnected.
            if state.cancel.is_cancelled() || !route.same_connection(&observed)
            {
                return;
            }
            let warm = *requested;
            state.set_status(BridgeStatus::Unavailable);
            if warm {
                state.start_dial(&mut slot, false, None);
            } else {
                *slot = RouteState::Lost;
            }
        });
    }

    async fn attempt(
        self: &Arc<Self>,
        replacing: bool,
    ) -> anyhow::Result<DirectRoute> {
        let attempt = async {
            let mut discovered = self.discovered.lock().await;
            let retry_refusal = &AtomicBool::new(replacing);
            crate::discovery::connect_with_discovery(
                &self.descriptor,
                &mut discovered,
                |descriptor| async move {
                    self.dial(&descriptor, retry_refusal).await
                },
                || async {
                    crate::discovery::DirectoryClient::new(
                        self.descriptor.directory_url.as_deref().ok_or_else(
                            || anyhow::anyhow!("directory not configured"),
                        )?,
                    )?
                    .lookup(&self.descriptor.endpoint_key)
                    .await
                },
            )
            .await
        };
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => anyhow::bail!("connection closed"),
            result = tokio::time::timeout(Duration::from_secs(12), attempt) =>
                result.map_err(|_| anyhow::anyhow!("direct connection timed out"))?,
        }
    }
}

async fn recovered(stalled: Option<&(DirectRoute, u64)>) {
    let Some((route, received)) = stalled else {
        return std::future::pending().await;
    };
    while route.is_open() {
        if route.direct_bytes_received() != *received {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    std::future::pending().await
}
