//! Strict receipt, target, occurrence and observation checks for device playback.
use super::*;

fn ticket(d: &ChannelPlaybackDirective) -> &ChannelPlaybackTicket {
    match d {
        ChannelPlaybackDirective::Finite(t) => t,
        ChannelPlaybackDirective::Personal(t) => &t.ticket,
    }
}

fn matches_ticket(
    doc: &ChannelSessionDocument,
    d: &ChannelPlaybackDirective,
) -> bool {
    match (doc, d) {
        (
            ChannelSessionDocument::Finite(s),
            ChannelPlaybackDirective::Finite(t),
        ) => s.ticket.as_ref() == Some(t),
        (
            ChannelSessionDocument::Personal(s),
            ChannelPlaybackDirective::Personal(t),
        ) => s.ticket.as_ref() == Some(t),
        _ => false,
    }
}

fn same_occurrence(
    a: &ChannelPlaybackDirective,
    b: &ChannelPlaybackDirective,
) -> bool {
    let before = ticket(a);
    let after = ticket(b);
    before.occurrence_id == after.occurrence_id
        && before.media_id == after.media_id
        && before.session_id == after.session_id
        && match (a, b) {
            (
                ChannelPlaybackDirective::Personal(x),
                ChannelPlaybackDirective::Personal(y),
            ) => x.viewing_binding == y.viewing_binding,
            (
                ChannelPlaybackDirective::Finite(_),
                ChannelPlaybackDirective::Finite(_),
            ) => true,
            _ => false,
        }
}

// Personal pause deliberately retires the executable ticket. The paused
// session and the original binding must still name exactly the same item.
fn paused_binding(
    doc: &ChannelSessionDocument,
    prior: &ChannelPlaybackDirective,
    generation: u64,
) -> bool {
    let (
        ChannelSessionDocument::Personal(s),
        ChannelPlaybackDirective::Personal(p),
    ) = (doc, prior)
    else {
        return false;
    };
    let Some(turn) = &s.current_turn else {
        return false;
    };
    let Some(row) = turn.items.get(usize::from(s.item_index)) else {
        return false;
    };
    let binding = &p.viewing_binding;
    s.ticket.is_none()
        && p.ticket.server_generation.checked_add(1) == Some(generation)
        && s.id == p.ticket.session_id
        && turn.turn_id == binding.turn_id
        && turn.source_id == binding.source_id
        && row.occurrence_id == p.ticket.occurrence_id
        && row.viewing_id == binding.viewing_id
        && row.canonical_media_key == binding.canonical_media_key
        && row.progress_policy == binding.progress_policy
        && row.cursor_id == binding.cursor_id
        && row.cursor_cycle == binding.cursor_cycle
        && row.notice.is_none()
}

fn retained_binding(
    doc: &ChannelSessionDocument,
    prior: &ChannelPlaybackDirective,
    generation: u64,
    paused: bool,
) -> bool {
    if paused && matches!(doc, ChannelSessionDocument::Personal(_)) {
        paused_binding(doc, prior, generation)
    } else {
        matches_ticket(doc, prior)
            && ticket(prior).server_generation == generation
    }
}

impl ChannelPlaybackCommand {
    /// Decode only the negotiated response. Never recover a load from a
    /// superseded replay, the saved session or a mismatched device.
    pub fn decode(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ChannelPlayback, Refusal> {
        let expected = &self.target;
        let (mode, doc, directive, receipt) =
            if expected.client.support().personal {
                let wire: NegotiatedChannelCommandResponse =
                    response::decode(status, retry_after, body, MAX_BYTES)?;
                (wire.mode, wire.session, wire.directive, Some(wire.receipt))
            } else {
                let wire: ChannelCommandResponse =
                    response::decode(status, retry_after, body, MAX_BYTES)?;
                (
                    wire.mode,
                    wire.session.map(ChannelSessionDocument::Finite),
                    wire.directive.map(ChannelPlaybackDirective::Finite),
                    None,
                )
            };
        let doc = doc.ok_or(Refusal::Malformed)?;
        let session = state::project_session(doc.clone())?;
        if !state::valid_mode(&mode)
            || mode.revision <= expected.mode
            || mode.generation < expected.generation
            || session.channel_id != expected.channel.to_string()
            || session.kind != expected.kind
            || (self.intent != Intent::Tune(ChannelTune::Switch)
                && session.revision <= expected.session)
            || receipt.as_ref().is_some_and(|r| {
                r.command_id != self.operation
                    || r.mode_revision != mode.revision
                    || r.session_revision != Some(session.revision)
                    || (!r.directive_current
                        && (r.replayed || directive.is_some()))
            })
        {
            return Err(Refusal::Malformed);
        }
        let owned = mode.active_channel_id == Some(expected.channel)
            && mode.device_id == Some(expected.device);
        let retained = self.intent == Intent::Control(ChannelControl::Resume);
        let mut load = None;
        let mut start_ms = 0;
        let mut last = None;
        let next = if let Some(new) = directive {
            let t = ticket(&new);
            if !self.intent.loads()
                || !owned
                || session.phase != ChannelPhase::Playing
                || !matches_ticket(&doc, &new)
                || t.lease_epoch.is_some()
                || t.server_generation != mode.generation
                || t.server_generation <= expected.generation
                || session.item.as_ref() != Some(&t.media_id.into())
                || t.resume_position_ms != session.position_ms
            {
                return Err(Refusal::Malformed);
            }
            if retained {
                if !self
                    .previous
                    .as_ref()
                    .is_some_and(|prior| same_occurrence(prior, &new))
                {
                    return Err(Refusal::Malformed);
                }
                last = self.sample;
            } else {
                load = session.item.clone();
                start_ms = t.resume_position_ms;
            }
            Some(new)
        } else {
            match self.intent {
                Intent::Control(
                    ChannelControl::Checkpoint | ChannelControl::Pause,
                ) => {
                    let prior =
                        self.previous.as_ref().ok_or(Refusal::Malformed)?;
                    let paused =
                        self.intent == Intent::Control(ChannelControl::Pause);
                    let t = ticket(prior);
                    if !owned
                        || session.item.as_ref() != Some(&t.media_id.into())
                        || session.phase
                            != if paused {
                                ChannelPhase::Paused
                            } else {
                                ChannelPhase::Playing
                            }
                        || !retained_binding(
                            &doc,
                            prior,
                            mode.generation,
                            paused,
                        )
                    {
                        return Err(Refusal::Malformed);
                    }
                    last = self.sample;
                    Some(prior.clone())
                }
                Intent::Control(ChannelControl::Exit)
                | Intent::Tune(ChannelTune::Exit)
                    if mode.active_channel_id.is_some()
                        || mode.device_id.is_some() =>
                {
                    return Err(Refusal::Malformed);
                }
                _ if retained
                    || self.intent.loads()
                        && session.phase == ChannelPhase::Playing =>
                {
                    return Err(Refusal::Malformed);
                }
                _ => None,
            }
        };
        let nav = next.is_some() && expected.client.support().item_navigation;
        let (previous, forward, skip) = match &doc {
            ChannelSessionDocument::Finite(s) => {
                let another = s.cursor + 1 < s.lineup.entries.len();
                (s.cursor > 0, another, !(nav && another))
            }
            ChannelSessionDocument::Personal(s) => {
                // NextItem also crosses the turn boundary or returns from a
                // replay. Only the server chooses the next playable item.
                // Replays have a single-item turn and reject SkipTurn. Offer
                // that separate action only when it can skip extra items.
                let more_in_turn =
                    s.current_turn.as_ref().is_some_and(|turn| {
                        usize::from(s.item_index) + 1 < turn.items.len()
                    });
                (
                    s.previous_item
                        .as_ref()
                        .is_some_and(|i| i.notice.is_none()),
                    true,
                    session.phase == ChannelPhase::Playing
                        && (!nav || more_in_turn),
                )
            }
        };
        let can_skip_turn = next.is_some() && skip;
        Ok(ChannelPlayback {
            target: Target {
                mode: mode.revision,
                generation: mode.generation,
                session: session.revision,
                ..expected.clone()
            },
            view: ChannelPlaybackView {
                session,
                load,
                start_ms,
                can_next: nav && forward,
                can_previous: nav && previous,
                can_skip_turn,
                can_exit: owned && self.intent != Intent::Apply,
            },
            ticket: next,
            last,
        })
    }
}
