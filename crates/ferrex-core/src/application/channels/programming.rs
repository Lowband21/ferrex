//! Common programme state for forecasts, individual sessions and shared runs.
//! Derive the next order from the accepted round so a retry sees the same order.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn next_round(
    round: &RoundState,
    definition: &PersonalChannelDefinitionV2,
) -> Result<RoundState, ChannelContractError> {
    use rand::{SeedableRng, seq::SliceRandom};
    let number = round
        .number
        .checked_add(1)
        .filter(|v| *v <= i64::MAX as u64)
        .ok_or_else(|| conflict("channel_round_exhausted"))?;
    let digest = Sha256::digest(
        format!("{}:{}:{}", round.round_id, number, definition.revision)
            .as_bytes(),
    );
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    let mut seed = [0u8; 32];
    seed.copy_from_slice(&digest);
    let mut source_ids = definition
        .sources
        .iter()
        .map(|s| s.source_id)
        .collect::<Vec<_>>();
    if definition.source_order == SourceOrder::ShuffledRounds {
        source_ids.shuffle(&mut rand::rngs::StdRng::from_seed(seed));
    }
    Ok(RoundState {
        round_id: Uuid::from_bytes(bytes),
        number,
        source_ids,
        next_index: 0,
        visited_source_ids: Vec::new(),
    })
}

/// Populate missing cursors on a simulation copy. The caller decides whether
/// to persist them after explicit initialization checks; forecast never does.
pub(crate) fn initialize_cursors(
    sources: &[PersonalProgrammingSource],
    cursors: &mut BTreeMap<String, PersonalCursorSnapshot>,
    allocate: bool,
) -> Vec<CursorInitialization> {
    let mut evidence = Vec::new();
    let established = cursors.keys().cloned().collect::<BTreeSet<_>>();
    for source in sources.iter().filter(|s| {
        s.entry.progress_policy == ChannelProgressPolicy::Independent
    }) {
        for member in &source.members {
            let existing = cursors.get(&member.canonical_key);
            let retained = established.contains(&member.canonical_key);
            let choice = if retained {
                source.entry.independent_start
            } else {
                sources
                    .iter()
                    .filter(|s| {
                        s.entry.progress_policy
                            == ChannelProgressPolicy::Independent
                            && s.members.iter().any(|m| {
                                m.canonical_key == member.canonical_key
                            })
                    })
                    .find_map(|s| s.entry.independent_start)
            };
            let series_key = member
                .items
                .first()
                .and_then(|i| i.item.canonical_media_key.series_key())
                .or(source.evidence.canonical_series_key);
            let media_key = member.items.first().and_then(|i| {
                matches!(
                    i.item.canonical_media_key,
                    CanonicalMediaKey::Movie { .. }
                )
                .then_some(i.item.canonical_media_key)
            });
            evidence.push(CursorInitialization {
                source_id: source.entry.source_id,
                canonical_series_key: series_key,
                canonical_media_key: media_key,
                disposition: if retained {
                    InitializationDisposition::RetainExisting
                } else if choice.is_some() {
                    InitializationDisposition::Initialize
                } else {
                    InitializationDisposition::RequiresChoice
                },
                selected_start: choice,
                cursor_id: retained
                    .then(|| existing.map(|c| c.cursor_id))
                    .flatten(),
                cursor_revision: retained
                    .then(|| existing.map(|c| c.revision))
                    .flatten(),
            });
            if existing.is_none() {
                let start = choice.unwrap_or(IndependentStart::Beginning);
                let items = if start == IndependentStart::FromOrdinary {
                    member
                        .items
                        .iter()
                        .map(|i| {
                            (
                                i.item.canonical_media_key.storage_key(),
                                PersonalItemProgress {
                                    position_ms: i.item.resume_position_ms,
                                    duration_ms: i.item.duration_ms,
                                    completed: i.ordinary_completed,
                                    viewing_id: None,
                                    viewing_open: false,
                                },
                            )
                        })
                        .collect()
                } else {
                    BTreeMap::new()
                };
                cursors.insert(
                    member.canonical_key.clone(),
                    PersonalCursorSnapshot {
                        cursor_id: if allocate {
                            Uuid::now_v7()
                        } else {
                            Uuid::nil()
                        },
                        canonical_key: member.canonical_key.clone(),
                        cycle: 0,
                        revision: 0,
                        initialized_from: start,
                        items,
                    },
                );
            }
        }
    }
    evidence
}
