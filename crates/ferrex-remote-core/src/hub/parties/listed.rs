//! Collection readers request offers for the named source. An
//! offer is never a room code, a grant to follow a private order, or a seat.
use super::*;

#[derive(Debug)]
pub(super) struct Offer {
    ticket: Uuid,
    partial: bool,
    room: Uuid,
    occurrence: Uuid,
    queue_revision: u64,
    expires: u64,
}

impl Room {
    pub(super) fn listed(&self) -> bool {
        self.order
            .as_ref()
            .is_some_and(|o| o.plan.source.listed.is_some())
    }

    // Starting a decoder and correcting an already audible clock both
    // report Aligning. Only the latter can keep a listing alive. Transfers
    // still require a settled successor and redemption rechecks access.
    fn listening(&self, screen: &Screen) -> bool {
        screen.link.is_some()
            && !self.excluded(screen.key)
            && (matches!(
                screen.health,
                PartyHealth::Ready | PartyHealth::BestEffort
            ) || (screen.key == self.host
                && matches!(
                    screen.health,
                    PartyHealth::Aligning | PartyHealth::Buffering
                )
                && self.order.as_ref().and_then(|o| o.ready_host).is_some_and(
                    |(host, link, occurrence)| {
                        screen.key == host
                            && screen.link == Some(link)
                            && self.occurrence == Some(occurrence)
                    },
                )))
    }

    pub(super) fn offering(&self) -> bool {
        self.listed()
            && !self.blocked
            && self.screens.len() < MAX_SCREENS
            && self
                .screens
                .iter()
                .any(|s| s.key == self.host && s.can_host && self.listening(s))
    }

    pub(super) fn lists(&self, collection: Uuid) -> bool {
        self.order.as_ref().is_some_and(|o| {
            let source = o.plan.source;
            source.listed.is_some() && source.collection == Some(collection)
        })
    }
}

impl HubCore {
    /// Keep a group's number when a reader refreshes, another group closes,
    /// or the host changes screens. Numbers are local to this collection.
    pub(super) fn listing_number(&self, collection: Uuid) -> u32 {
        let used = self
            .parties
            .rooms
            .values()
            .filter(|r| r.lists(collection))
            .filter_map(|r| r.order.as_ref()?.ordinal)
            .collect::<std::collections::BTreeSet<_>>();
        (1..).find(|i| !used.contains(i)).unwrap()
    }

    pub(super) fn redeem(
        &mut self,
        link: LinkId,
        ticket: Uuid,
        now: Now,
    ) -> Option<Uuid> {
        let offer = self
            .parties
            .offers
            .remove(&link)?
            .into_iter()
            .find(|o| o.ticket == ticket)?;
        let room = self.parties.rooms.get(&offer.room)?;
        (now.us < offer.expires
            && room.offering()
            && room.occurrence == Some(offer.occurrence)
            && room.queue_revision == offer.queue_revision)
            .then_some(offer.room)
    }

    pub(super) fn offer_collection(
        &mut self,
        link: LinkId,
        request: Uuid,
        room: Uuid,
        grant: Option<PartyGrant>,
        now: Now,
    ) {
        let Some(active) = self.parties.rooms.get(&room) else {
            self.refuse_party(link, request, PartyProblem::Unavailable, now);
            return;
        };
        let source = active.order.as_ref().unwrap().plan.source;
        let Some(collection) = source.collection else {
            self.refuse_party(link, request, PartyProblem::Unavailable, now);
            return;
        };
        let Some(reader) = self.key_for(link) else {
            return;
        };
        let offers = self.parties.offers.entry(link).or_default();
        if let Some(grant) = grant.filter(|g| {
            g.can_join
                && active.offering()
                && (matches!(g.live, Some(ChannelGrant::PartialAccess))
                    || (matches!(g.live, Some(ChannelGrant::Order(_)))
                        && g.media.as_ref().map(PartyMedia::target)
                            == active.target()))
        }) && let Some(occurrence) = active.occurrence
        {
            offers.push(Offer {
                ticket: grant.member,
                room,
                occurrence,
                queue_revision: active.queue_revision,
                expires: now.us.saturating_add(30 * SECOND),
                partial: matches!(
                    grant.live,
                    Some(ChannelGrant::PartialAccess)
                ),
            });
        }
        // Follow the ordered map once. Every candidate requires an independent
        // source and cut check, even for a second room with the same starter.
        if let Some((_, next)) = self
            .parties
            .rooms
            .range((
                std::ops::Bound::Excluded(room),
                std::ops::Bound::Unbounded,
            ))
            .find(|(_, r)| r.lists(collection) && r.offering())
        {
            self.request_access(
                link,
                request,
                next.target(),
                Admission::Join {
                    room: next.id,
                    via: Via::Preview,
                },
                now,
            );
            return;
        }
        let groups: Vec<_> = offers
            .iter()
            .filter_map(|offer| {
                let room = self.parties.rooms.get(&offer.room)?;
                if now.us >= offer.expires
                    || !room.offering()
                    || room.occurrence != Some(offer.occurrence)
                    || room.queue_revision != offer.queue_revision
                {
                    return None;
                }
                let host = room.screens.iter().find(|s| s.key == room.host)?;
                let listening = room
                    .screens
                    .iter()
                    .filter(|s| room.listening(s))
                    .map(|s| s.key.account_id)
                    .collect::<std::collections::BTreeSet<_>>()
                    .len() as u32;
                let screen = self
                    .devices
                    .get(&room.host)
                    .filter(|_| reader.account_id == room.host.account_id)
                    .map(|d| {
                        d.display_name
                            .clone()
                            .unwrap_or_else(|| d.state.name.clone())
                    });
                Some(CollectionGroup {
                    ordinal: room.order.as_ref()?.ordinal?,
                    screen,
                    host: host.name.clone(),
                    ticket: offer.ticket,
                    listening,
                    partial: offer.partial,
                })
            })
            .collect();
        if groups.is_empty() {
            self.refuse_party(link, request, PartyProblem::Unavailable, now);
        } else {
            self.party_send(
                link,
                PartyEvent::CollectionOffer { request, groups },
                now,
            );
        }
    }
}
