//! Channel-specific permission checks. Neither a public listing nor a live
//! clock is a media grant. Recheck the source, audience and exact edition at
//! every admission, refresh and transition. A regular invitation never calls
//! this resolver.
use super::*;
use ferrex_core::{
    api::types::sharing::ChannelProgress,
    database::repositories::channels::{
        PostgresChannelRepository, SharedChannelChange,
    },
};
use ferrex_remote_core::{
    hub::{ChannelCheck, ChannelGrant, ChannelPresenter, LiveChannel},
    party::ChannelLink,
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
                channel: self.channel,
                previous: false,
                next: false,
            },
            presenter: Some(ChannelPresenter {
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
                        channel: self.channel,
                        previous: plan.previous,
                        next: plan.next,
                    },
                    presenter: None,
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
        viewers,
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
            if audience
                .repo
                .channel_progress_for(&user.corpus, *channel)
                .await
                .ok()?
                == ChannelProgress::Individual
            {
                return Some(
                    match audience
                        .repo
                        .channel_presence(key.account_id)
                        .await
                        .ok()?
                    {
                        None => ChannelGrant::LocalIdle,
                        Some(player)
                            if player.device == key.client_device_id =>
                        {
                            ChannelGrant::Local
                        }
                        Some(player) => ChannelGrant::Occupied {
                            launch: player.launch,
                            stamp: player.stamp,
                        },
                    },
                );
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
            audience
                .shared(SharedChannelChange::Current(occurrence))
                .await
        }
        ChannelCheck::Step {
            occurrence,
            previous,
        } => {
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
            let change = if previous {
                SharedChannelChange::Previous(occurrence)
            } else {
                SharedChannelChange::Next(occurrence)
            };
            audience.shared(change).await
        }
        ChannelCheck::Waiting => None,
    }
}
