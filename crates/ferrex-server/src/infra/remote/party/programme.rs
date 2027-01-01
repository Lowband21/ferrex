//! Transfer the installed renderer of an authenticated private channel.
//! Queue IDs and cursor claims on the wire are never programme authority.
use super::*;
use ferrex_core::api::types::catalog::QueueMedia;
use ferrex_core::database::repositories::channels::{
    PostgresChannelRepository, ProgrammeSeat, ProgrammeSeats, ProgrammeTransfer,
};
use ferrex_remote_core::hub::{
    OrderItem, OrderPlan, OrderSource, ProgrammeBinding, ProgrammeKey,
};

fn channels(state: &AppState) -> PostgresChannelRepository {
    PostgresChannelRepository::new(state.postgres().pool().clone())
}

pub(super) struct Offer {
    from: DeviceKey,
    room: Uuid,
    channel: Uuid,
    directive: Uuid,
    pub(super) seats: ProgrammeSeats,
}

impl Offer {
    pub(super) async fn open(
        state: &AppState,
        user: &Viewer,
        from: DeviceKey,
        room: Uuid,
        channel: Uuid,
        directive: Uuid,
    ) -> Look<Self> {
        if !user.can_host
            || room.is_nil()
            || channel.is_nil()
            || directive.is_nil()
            || from.account_id != user.corpus.account_id()
            || from.client_device_id.is_nil()
        {
            return Err(No::Refused);
        }
        let features = crate::infra::config::catalog_features(state.config());
        let request = ProgrammeSeat::Preview {
            device: from.client_device_id,
            directive,
        };
        let seats = channels(state)
            .programme_seats(&user.corpus, features, channel, room, request)
            .await?;
        Ok(Self {
            from,
            room,
            channel,
            directive,
            seats,
        })
    }

    pub(super) fn cursor(&self) -> Look<usize> {
        let active = self.seats.playing.ok_or(No::Refused)?;
        self.seats
            .entries
            .iter()
            .position(|(slot, _)| *slot == active)
            .ok_or(No::Refused)
    }

    pub(super) fn binding(&self) -> Look<ProgrammeBinding> {
        ProgrammeBinding::new(
            self.from.account_id,
            self.channel,
            self.seats.session,
            self.seats.entries.iter().map(|(slot, _)| *slot).collect(),
        )
        .ok_or(No::Refused)
    }

    pub(super) fn plan(&self) -> Look<OrderPlan> {
        let items = self
            .seats
            .entries
            .iter()
            .map(|(_, t)| OrderItem {
                library: t.reference.library.0,
                item: t.reference.item.0,
                version: t.version,
                episode: match t.kind {
                    QueueMedia::Movie => Some(false),
                    QueueMedia::Episode => Some(true),
                    QueueMedia::Catalog => None,
                },
                position_us: 0,
            })
            .collect();
        Ok(OrderPlan {
            prior_session: None,
            index: self.cursor()?,
            items,
            programme: Some(self.binding()?),
            source: OrderSource {
                programme: Some(ProgrammeKey {
                    channel: self.channel,
                    session: self.seats.session,
                    room: self.room,
                }),
                owner: self.from.account_id,
                listed: None,
                collection: None,
                revision: None,
                station: None,
                record_history: !self.seats.independent
                    && self.seats.source.record_history,
            },
            repeat_one: false,
            wrap: false,
        })
    }

    /// Last operation of the lookup. Roll back on drop, including a
    /// disconnected host, a replaced request and an expired admission.
    pub(super) async fn prepare(
        self,
        state: &AppState,
        user: &Viewer,
    ) -> Look<ProgrammeTransfer> {
        let features = crate::infra::config::catalog_features(state.config());
        Ok(channels(state)
            .prepare_programme_transfer(
                &user.corpus,
                features,
                self.channel,
                self.room,
                (self.from.client_device_id, self.directive),
                &self.seats,
            )
            .await?)
    }
}

pub(super) async fn current(
    state: &AppState,
    user: &Viewer,
    source: OrderSource,
    binding: ProgrammeKey,
) -> Look<()> {
    if !user.can_host || source.owner != user.corpus.account_id() {
        return Err(No::Refused);
    }
    let features = crate::infra::config::catalog_features(state.config());
    let seats = channels(state)
        .programme_seats(
            &user.corpus,
            features,
            binding.channel,
            binding.room,
            ProgrammeSeat::Current,
        )
        .await?;
    if seats.session != binding.session
        || source.record_history
            != (!seats.independent && seats.source.record_history)
    {
        return Err(No::Refused);
    }
    Ok(())
}
