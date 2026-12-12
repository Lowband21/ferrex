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
                RouteState::Dialing { result, requested } => {
                    *requested = true;
                    self.set_status(BridgeStatus::Connecting);
                    result.clone()
                }
                _ => {
                    *acquisition = if matches!(*slot, RouteState::Idle) {
                        PathAcquisition::Dial
                    } else {
                        PathAcquisition::Redial
                    };
                    self.start_dial(&mut slot, true)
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
        };
        if requested {
            self.set_status(BridgeStatus::Connecting);
        }
        let state = self.clone();
        self.tasks.spawn(async move {
            let warm = (!requested && !state.cancel.is_cancelled())
                .then(|| state.measure_path());
            let start = Instant::now();
            let outcome = state.attempt(replacing).await.map_err(Arc::new);
            if let Some(finish) = warm {
                finish(PathAcquisition::Redial, outcome.is_ok());
            }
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
            publish.send_replace(Some(outcome));
        });
        result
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
                state.start_dial(&mut slot, false);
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
