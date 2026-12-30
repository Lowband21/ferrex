//! Channel-specific permission checks. Neither a public listing nor a live
//! clock is a media grant. Recheck the source, audience and exact edition at
//! every admission, refresh and transition. A regular invitation never calls
//! this resolver.
use super::*;
use ferrex_core::{
    api::types::sharing::{ChannelProgress, SharingVisibility},
    database::repositories::channels::{
        PostgresChannelRepository, PrivateChannelChange, PrivateProgramme,
        SharedChannelChange,
    },
};
use ferrex_remote_core::{
    hub::{
        ChannelAuthority, ChannelCheck, ChannelGrant, ChannelPresenter,
        LiveChannel,
    },
    party::{ChannelLink, LiveNavigation},
};

struct Audience<'a> {
    state: &'a AppState,
    repo: PostgresChannelRepository,
    channel: Uuid,
    user: &'a Viewer,
    viewers: &'a [PartyViewer],
}

impl Audience<'_> {
    async fn validate(
        &self,
        media: &PartyMedia,
        progress: ChannelProgress,
    ) -> Option<()> {
        check_viewers(self.state, self.user, self.viewers, media).await?;
        for seat in self.viewers {
            if seat.account == self.user.corpus.account_id() {
                continue;
            }
            let other = self
                .state
                .unit_of_work()
                .content_access
                .resolve_corpus(seat.account)
                .await
                .ok()?;
            if self
                .repo
                .channel_progress_for(&other, self.channel)
                .await
                .ok()?
                != progress
            {
                return None;
            }
        }
        Some(())
    }

    async fn follow(
        &self,
        key: DeviceKey,
        source: DeviceKey,
        launch: Uuid,
        target: PartyTarget,
    ) -> Option<ChannelGrant> {
        let publisher = viewer(self.state, source.account_id).await?;
        if !publisher.can_host || (source != key && !self.user.can_join) {
            return None;
        }
        let programme = self
            .repo
            .channel_programme_for(
                &publisher.corpus,
                source.client_device_id,
                self.channel,
                &self.user.corpus,
            )
            .await
            .ok()??;
        if programme.media_id != media_id(target.item, target.episode) {
            return None;
        }
        exact(self.state, &publisher.corpus, target).await?;
        let media = exact(self.state, &self.user.corpus, target).await?;
        self.validate(&media, ChannelProgress::Individual).await?;
        still_current(self.state, &publisher.corpus).await?;
        let live = Box::new(LiveChannel {
            link: ChannelLink {
                playlist: None,
                channel: self.channel,
                previous: false,
                next: false,
                next_turn: false,
            },
            authority: ChannelAuthority::Presenter(ChannelPresenter {
                device: source,
                launch,
                member: Uuid::new_v4(),
                name: publisher.name,
            }),
            title: label(programme.title)?,
            occurrence: Uuid::new_v5(
                &programme.occurrence_id,
                source.account_id.as_bytes(),
            ),
            record_history: programme.record_history,
        });
        Some(ChannelGrant::Programme {
            live,
            media,
            position_us: 0,
        })
    }

    async fn native(&self, key: DeviceKey) -> Option<ChannelGrant> {
        if self
            .state
            .context()
            .remote()
            .party_progress
            .private_room(key.account_id)
            .is_some()
        {
            return Some(ChannelGrant::Busy);
        }
        Some(
            match self.repo.channel_presence(key.account_id).await.ok()? {
                None => ChannelGrant::LocalIdle,
                Some(player) if player.room.is_some() => {
                    if !self
                        .repo
                        .retire_private_presence(key.account_id, player.room?)
                        .await
                        .ok()?
                    {
                        return None;
                    }
                    ChannelGrant::LocalIdle
                }
                Some(player) if player.device == key.client_device_id => {
                    ChannelGrant::Local
                }
                Some(player) => ChannelGrant::Occupied {
                    launch: player.launch,
                    stamp: player.stamp,
                },
            },
        )
    }

    async fn private(
        &self,
        key: DeviceKey,
        room: Uuid,
        mut change: PrivateChannelChange,
    ) -> Option<ChannelGrant> {
        if !self.user.can_host
            || self.viewers.iter().any(|s| s.account != key.account_id)
        {
            return None;
        }
        if change == PrivateChannelChange::Start
            && self
                .state
                .context()
                .remote()
                .party_progress
                .private_room(key.account_id)
                .is_some_and(|active| active != room)
        {
            return Some(ChannelGrant::Busy);
        }
        // HTTP EOF and the room's Finished can arrive in either order. Wait
        // outside the transaction for the confirmed sample. If delivery was
        // lost, advance without inventing a completion or playback position.
        let started = tokio::time::Instant::now();
        loop {
            let result = self
                .repo
                .private_channel(&self.user.corpus, self.channel, room, change)
                .await
                .ok()?;
            match result {
                PrivateProgramme::Native => return self.native(key).await,
                PrivateProgramme::Busy => return Some(ChannelGrant::Busy),
                PrivateProgramme::Empty => return Some(ChannelGrant::Empty),
                PrivateProgramme::AwaitingEof => {
                    let PrivateChannelChange::Finished(id) = change else {
                        return None;
                    };
                    if started.elapsed() >= std::time::Duration::from_secs(2) {
                        change = PrivateChannelChange::Next(id);
                    } else {
                        tokio::time::sleep(std::time::Duration::from_millis(
                            100,
                        ))
                        .await;
                    }
                }
                PrivateProgramme::Playing {
                    title,
                    media,
                    occurrence,
                    position_ms,
                    previous,
                    next,
                    next_turn,
                } => {
                    let media =
                        resolve(self.state, &self.user.corpus, media).await?;
                    self.validate(&media, ChannelProgress::Individual).await?;
                    still_current(self.state, &self.user.corpus).await?;
                    return Some(ChannelGrant::Programme {
                        live: Box::new(LiveChannel {
                            link: ChannelLink {
                                channel: self.channel,
                                previous,
                                next,
                                next_turn,
                                playlist: None,
                            },
                            authority: ChannelAuthority::Private {
                                account: key.account_id,
                            },
                            title: label(title)?,
                            occurrence,
                            record_history: false,
                        }),
                        media,
                        position_us: position_ms.saturating_mul(1000),
                    });
                }
            }
        }
    }

    async fn shared(
        &self,
        change: SharedChannelChange,
    ) -> Option<ChannelGrant> {
        // A single compare-and-swap winner chooses the initial shuffled
        // round. A concurrent Start reads that winner. Next is never retried.
        for _ in 0..2 {
            let plan = self
                .repo
                .plan_shared_channel(&self.user.corpus, self.channel, change)
                .await
                .ok()?;
            let selection = if let Some(item) = &plan.current {
                let media =
                    resolve(self.state, &self.user.corpus, item.media_id)
                        .await?;
                self.validate(&media, ChannelProgress::Shared).await?;
                let live = Box::new(LiveChannel {
                    link: ChannelLink {
                        playlist: None,
                        channel: self.channel,
                        previous: plan.previous,
                        next: plan.next,
                        next_turn: false,
                    },
                    authority: ChannelAuthority::Shared,
                    title: label(item.title.clone())?,
                    occurrence: item.occurrence_id,
                    record_history: item.record_history,
                });
                ChannelGrant::Programme {
                    live,
                    media,
                    position_us: plan.position_ms.saturating_mul(1000),
                }
            } else if matches!(
                change,
                SharedChannelChange::Start | SharedChannelChange::Next(_)
            ) {
                ChannelGrant::Empty
            } else {
                return None;
            };
            still_current(self.state, &self.user.corpus).await?;
            if self.repo.commit_shared_channel(&plan).await.ok()? {
                return Some(selection);
            }
            if change != SharedChannelChange::Start {
                return None;
            }
        }
        None
    }
}

pub(super) async fn authorize(
    state: &AppState,
    key: DeviceKey,
    user: &Viewer,
    check: &PartyCheck,
) -> Option<ChannelGrant> {
    let PartyLookup::Channel {
        channel,
        action,
        private_run,
        viewers,
        ..
    } = check.lookup.as_ref()
    else {
        return None;
    };
    let audience = Audience {
        state,
        repo: PostgresChannelRepository::new(state.postgres().pool().clone()),
        channel: *channel,
        user,
        viewers,
    };
    match *action {
        ChannelCheck::Tune { alone } => {
            let (visibility, progress) = audience
                .repo
                .channel_playback_policy_for(&user.corpus, *channel)
                .await
                .ok()?;
            if progress == ChannelProgress::Individual {
                if !alone
                    && user.can_host
                    && visibility == SharingVisibility::Private
                    && let Some(room) = *private_run
                {
                    return audience
                        .private(key, room, PrivateChannelChange::Start)
                        .await;
                }
                return audience.native(key).await;
            }
            if alone || !user.can_host {
                return None;
            }
            audience.shared(SharedChannelChange::Start).await
        }
        ChannelCheck::Follow {
            device,
            launch,
            target,
        } => audience.follow(key, device, launch, target).await,
        ChannelCheck::Current { occurrence } => {
            if let Some(room) = *private_run {
                return audience
                    .private(
                        key,
                        room,
                        PrivateChannelChange::Current(occurrence),
                    )
                    .await;
            }
            audience
                .shared(SharedChannelChange::Current(occurrence))
                .await
        }
        ChannelCheck::Step { occurrence, .. }
        | ChannelCheck::Finished { occurrence } => {
            if !viewers.iter().any(|s| {
                s.account == key.account_id
                    && if s.hosting {
                        user.can_host
                    } else {
                        user.can_join
                    }
            }) {
                return None;
            }
            if let Some(room) = *private_run {
                let change = match *action {
                    ChannelCheck::Finished { .. } => {
                        PrivateChannelChange::Finished(occurrence)
                    }
                    ChannelCheck::Step { step, .. } => match step {
                        LiveNavigation::Previous => {
                            PrivateChannelChange::Previous(occurrence)
                        }
                        LiveNavigation::Next => {
                            PrivateChannelChange::Next(occurrence)
                        }
                        LiveNavigation::NextTurn => {
                            PrivateChannelChange::NextTurn(occurrence)
                        }
                    },
                    _ => return None,
                };
                return audience.private(key, room, change).await;
            }
            let change = match *action {
                ChannelCheck::Step {
                    step: LiveNavigation::Previous,
                    ..
                } => SharedChannelChange::Previous(occurrence),
                ChannelCheck::Step {
                    step: LiveNavigation::Next,
                    ..
                }
                | ChannelCheck::Finished { .. } => {
                    SharedChannelChange::Next(occurrence)
                }
                _ => return None,
            };
            audience.shared(change).await
        }
        ChannelCheck::Waiting | ChannelCheck::Pick { .. } => None,
    }
}
