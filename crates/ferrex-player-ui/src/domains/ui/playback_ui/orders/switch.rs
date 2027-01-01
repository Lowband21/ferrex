//! A replacement is checked with the current output still playing.
//! Cancellation, a new attempt, or a changed grant retires the check.
//! Neither resolving a title nor reading a source opens a playback lease.
use super::*;

pub(super) async fn verify(
    connection: CatalogConnection,
    grant: FeatureGrant,
    source: OrderSource,
    launch: bool,
) -> Result<OrderSource, Failure> {
    match connection
        .working_order(&grant, OrderAction::Verify { source, launch })
        .await
        .map_err(Failure::from)?
    {
        OrderReply::Verified { source: confirmed } if confirmed == source => {
            Ok(confirmed)
        }
        _ => Err(Failure::Unavailable),
    }
}

fn abort(state: &mut State, why: &'static str) -> Task<DomainMessage> {
    if !player::offered(state) && catalog::downloads::offline_player(state) {
        catalog::downloads::switch_unavailable(state);
        return Task::none();
    }
    state.orders.notice = Some(why);
    state.orders.reveal();
    Task::none()
}

pub(super) fn commit(state: &mut State, launch: Launch) -> Task<DomainMessage> {
    if state.orders.leaving() || state.orders.opening.is_some() {
        return Task::none();
    }
    if let Launch::Catalog(ref message) = launch
        && bridge::launch_title(state, message).is_none()
    {
        return abort(
            state,
            "That selection changed. Choose the item again to switch playback.",
        );
    }
    player::sample(state);
    state.orders.browsing = matches!(&launch, Launch::Start(_))
        && super::super::background::browsing(state);
    state.orders.replacing_attempt =
        Some(state.domains.player.state.playback_attempt);
    state.orders.pending = Some(launch);
    Task::none()
}

fn confirm_after(
    state: &mut State,
    launch: Launch,
    title: String,
    probe: impl Future<Output = Result<(), Failure>> + Send + 'static,
) -> Task<DomainMessage> {
    let key = Uuid::new_v4();
    state.orders.prompt = Some(Prompt {
        id: key,
        attempt: state.domains.player.state.playback_attempt,
        title,
        request: Confirmation::Checking(launch, Instant::now()),
    });
    Task::perform(
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(15), probe)
                .await
                .unwrap_or(Err(Failure::Retry))
        },
        move |response| msg(Action::Preflight(key, response)),
    )
}

pub(super) fn prepare(
    state: &mut State,
    launch: Launch,
) -> Task<DomainMessage> {
    let (queue, start): (&Queue, Option<Start>) = match &launch {
        Launch::Video(message, _) => {
            let Some(probe) = library::check_direct(state, message) else {
                return abort(
                    state,
                    "This video is no longer available. Reopen it to check playback.",
                );
            };
            return confirm_after(
                state,
                launch,
                "the selected video".into(),
                probe,
            );
        }
        Launch::Catalog(message) => {
            let Some(title) = bridge::launch_title(state, message) else {
                return abort(
                    state,
                    "That selection changed. Open it again to switch playback.",
                );
            };
            if matches!(message.as_ref(), catalog::Message::Device(..)) {
                let Some(check) = bridge::check_download(state, message) else {
                    return abort(
                        state,
                        "This download changed. Open it again to switch playback.",
                    );
                };
                return confirm_after(state, launch, title, async move {
                    check.await.then_some(()).ok_or(Failure::Unavailable)
                });
            }
            if matches!(
                message.as_ref(),
                catalog::Message::Click(_, catalog::Action::ResumeQueue)
            ) {
                return commit(state, launch);
            }
            let Some(read) = bridge::check_browser(state, message) else {
                return abort(
                    state,
                    "Open the item again to check whether it can play.",
                );
            };
            return confirm_after(state, launch, title, async move {
                read.await.then_some(()).ok_or(Failure::Unavailable)
            });
        }
        Launch::Start(start) => {
            let Some(q) = state.orders.current.as_ref() else {
                return Task::none();
            };
            (q, Some(*start))
        }
        Launch::From(queue, entry) => (queue, queue.order.start(*entry)),
        Launch::Replace(queue, true) => (queue, queue.order.resume()),
        _ => return commit(state, launch),
    };
    let Some(start) = start else {
        return abort(state, "This queue has no playable items left.");
    };
    let target = start.entry.target;
    let source = queue.order.state().source;
    let fresh =
        queue.writer.revision == 0 && queue.order.state().cursor.is_none();
    if target.kind != QueueMedia::Catalog
        && library::launch(state, start).is_none()
    {
        return abort(
            state,
            "The selected video version is no longer available.",
        );
    }
    let video = library::check(state, target);
    let Some((connection, grant)) = connection(state) else {
        return abort(state, "Reconnect to check access before switching.");
    };
    let catalog = bridge::session_pair(state);
    let title = queue.label(start.entry.occurrence).to_owned();
    confirm_after(state, launch, title, async move {
        if let Some(source) = source {
            verify(connection, grant, source, fresh).await?;
        }
        if target.kind == QueueMedia::Catalog {
            let (session, connection) = catalog.ok_or(Failure::Unavailable)?;
            if !bridge::check_target(session, connection, target).await {
                return Err(Failure::Unavailable);
            }
        } else {
            video.ok_or(Failure::Unavailable)?.await?;
        }
        Ok(())
    })
}

pub(super) fn finish(
    state: &mut State,
    key: Uuid,
    answer: Result<(), Failure>,
) -> Task<DomainMessage> {
    let Some(Confirmation::Checking(launch, _)) =
        update::take_prompt(state, key)
    else {
        return Task::none();
    };
    match answer {
        Ok(()) => commit(state, launch),
        Err(_) if matches!(&launch,Launch::Catalog(message) if matches!(message.as_ref(),catalog::Message::Device(..))) => {
            abort(
                state,
                "This download is unavailable. Check the saved copy before switching.",
            )
        }
        Err(Failure::Retry | Failure::Disconnected) => abort(
            state,
            "The server couldn’t confirm this selection. Reconnect and try again.",
        ),
        Err(_) => abort(
            state,
            "This item or its collection changed. Open it again before switching.",
        ),
    }
}
