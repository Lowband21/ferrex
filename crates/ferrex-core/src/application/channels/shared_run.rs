//! Commit one turn at a time. The same rotation, caught-up and collection
//! rules drive individual and shared playback. Only the source of the
//! traversal and completion information changes.
use super::*;
use ferrex_model::MediaID;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SharedChannelChange {
    Start,
    Current(Uuid),
    Previous(Uuid),
    Next(Uuid),
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(crate) struct Selection {
    pub(crate) media: MediaID,
    pub(crate) identity: Option<CanonicalMediaKey>,
    pub(crate) turn: Option<(Uuid, Uuid)>,
    pub(crate) record_history: bool,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Run {
    pub(crate) occurrence: Uuid,
    revision: u64,
    pub(crate) items: Vec<Selection>,
    pub(crate) index: usize,
    rotation: Option<Rotation>,
}

impl Run {
    pub(crate) fn new(revision: u64) -> Self {
        Self {
            occurrence: Uuid::now_v7(),
            revision,
            items: Vec::new(),
            index: 0,
            rotation: None,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Rotation {
    round: RoundState,
    traversals: BTreeMap<Uuid, PersonalTraversal>,
    cursors: BTreeMap<String, PersonalCursorSnapshot>,
    played: BTreeSet<String>,
}

impl Rotation {
    fn new(definition: &PersonalChannelDefinitionV2) -> Self {
        Self {
            round: new_personal_round(
                &definition.sources,
                definition.source_order,
                0,
            ),
            traversals: BTreeMap::new(),
            cursors: BTreeMap::new(),
            played: BTreeSet::new(),
        }
    }

    fn next(
        &mut self,
        definition: &PersonalChannelDefinitionV2,
        mut sources: Vec<PersonalProgrammingSource>,
    ) -> Result<Vec<Selection>, ChannelContractError> {
        // Resolve membership as the current viewer, but never import that
        // person's library history into a shared schedule.
        for source in &mut sources {
            if source.entry.progress_policy
                == ChannelProgressPolicy::Independent
            {
                source.entry.independent_start =
                    Some(IndependentStart::Beginning);
            }
            for item in source.members.iter_mut().flat_map(|m| &mut m.items) {
                item.item.resume_position_ms = 0;
                item.ordinary_completed = self
                    .played
                    .contains(&item.item.canonical_media_key.storage_key());
            }
        }
        initialize_cursors(&sources, &mut self.cursors, false);
        // The rest of this round and at most one complete fresh round.
        let mut renewed = false;
        loop {
            if usize::from(self.round.next_index) >= self.round.source_ids.len()
            {
                if renewed || definition.sources.is_empty() {
                    return Ok(Vec::new());
                }
                self.round = next_round(&self.round, definition)?;
                renewed = true;
            }
            let id = self.round.source_ids[usize::from(self.round.next_index)];
            self.round.next_index += 1;
            self.round.visited_source_ids.push(id);
            let Some(source) = sources.iter().find(|s| s.entry.source_id == id)
            else {
                continue;
            };
            let traversal = self.traversals.entry(id).or_default();
            let Some(turn) = schedule_personal_turn(
                source,
                traversal,
                &self.cursors,
                definition.turn_length,
            )?
            else {
                continue;
            };
            for key in turn.repeat_keys {
                if let Some(cursor) = self.cursors.get_mut(&key) {
                    cursor.cycle += 1;
                    cursor.items.clear();
                }
            }
            let record_history =
                source.entry.progress_policy == ChannelProgressPolicy::Ordinary;
            let turn_id = Uuid::now_v7();
            let mut items = Vec::new();
            for scheduled in turn.items {
                *traversal = scheduled.traversal_after;
                let key = scheduled.item.canonical_media_key.storage_key();
                if record_history {
                    self.played.insert(key);
                } else if let Some(cursor) =
                    self.cursors.get_mut(&scheduled.member_key)
                {
                    cursor.items.insert(
                        key,
                        PersonalItemProgress {
                            completed: true,
                            ..Default::default()
                        },
                    );
                }
                items.push(Selection {
                    media: scheduled.item.media_id,
                    identity: Some(scheduled.item.canonical_media_key),
                    turn: Some((turn_id, id)),
                    record_history,
                });
            }
            return Ok(items);
        }
    }
}

impl Run {
    /// Navigation always names the occurrence seen by the caller. A finite
    /// run keeps its accepted order until the first Start after exhaustion.
    pub(crate) fn select(
        &mut self,
        change: SharedChannelChange,
        revision: u64,
        personal: bool,
    ) -> Result<bool, ChannelContractError> {
        use SharedChannelChange::*;
        if let Previous(occ) | Next(occ) | Current(occ) = change
            && self.occurrence != occ
        {
            return Err(conflict("channel_occurrence_changed"));
        }
        match change {
            Previous(_) => {
                self.index = self
                    .index
                    .checked_sub(1)
                    .ok_or_else(|| conflict("channel_no_previous"))?;
            }
            Next(_) => {
                if self.index >= self.items.len() {
                    return Err(conflict("channel_exhausted"));
                }
                self.index += 1;
            }
            Start if self.index >= self.items.len() && !personal => {
                *self = Self::new(revision)
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(crate) fn fill_lineup(&mut self, definition: &ChannelDefinition) {
        if self.items.is_empty() {
            self.items = definition
                .preview
                .entries
                .iter()
                .map(|entry| Selection {
                    media: entry.media_id,
                    identity: None,
                    turn: None,
                    record_history: true,
                })
                .collect();
        }
    }

    pub(crate) fn extend(
        &mut self,
        definition: &PersonalChannelDefinitionV2,
        sources: Vec<PersonalProgrammingSource>,
    ) -> Result<(), ChannelContractError> {
        let rotation = self
            .rotation
            .get_or_insert_with(|| Rotation::new(definition));
        if self.revision != definition.revision {
            rotation.round = next_round(&rotation.round, definition)?;
            self.revision = definition.revision;
        }
        // Navigation through an ongoing channel must stay bounded even
        // when every series repeats forever.
        let trim = self.index.saturating_sub(32);
        self.items.drain(..trim);
        self.index -= trim;
        self.items.extend(rotation.next(definition, sources)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SharedChannelChange::*;
    use ferrex_model::{EpisodeID, SeriesID};

    fn fixture(
        independent: bool,
    ) -> (PersonalChannelDefinitionV2, PersonalProgrammingSource) {
        let source_id = Uuid::now_v7();
        let entry = SourceEntry {
            source_id,
            source: PersonalChannelSource::Series {
                media_id: MediaID::Series(SeriesID(Uuid::now_v7())),
            },
            collection_processing: CollectionProcessing::AfterEpisode,
            progress_policy: if independent {
                ChannelProgressPolicy::Independent
            } else {
                ChannelProgressPolicy::Ordinary
            },
            independent_start: independent
                .then_some(IndependentStart::FromOrdinary),
            caught_up: if independent {
                CaughtUpBehavior::Repeat
            } else {
                CaughtUpBehavior::Wait
            },
        };
        let definition = PersonalChannelDefinitionV2 {
            id: Uuid::now_v7(),
            schema_version: PERSONAL_CHANNEL_SCHEMA_VERSION,
            revision: 1,
            title: "Series".into(),
            archived: false,
            source_order: SourceOrder::Ordered,
            turn_length: TurnLength::OneItem,
            sources: vec![entry.clone()],
            follow_role: None,
        };
        let key = CanonicalMediaKey::Episode {
            provider: CanonicalProvider::Tmdb,
            series_id: 1,
            season_number: 1,
            episode_number: 1,
        };
        let source = PersonalProgrammingSource {
            entry,
            evidence: SourceEvidence {
                source_id,
                source_revision: 1,
                programming_hash: "v1".into(),
                policy_revision: 1,
                corpus_revision: 1,
                collection_evidence: None,
                canonical_series_key: key.series_key(),
                complete: true,
                evaluated_at: 0,
            },
            members: vec![PersonalProgrammingMember {
                canonical_key: key.cursor_key(),
                items: vec![PersonalProgrammingItem {
                    item: ForecastItem {
                        media_id: MediaID::Episode(EpisodeID(Uuid::now_v7())),
                        canonical_media_key: key,
                        title: "Pilot".into(),
                        duration_ms: Some(60_000),
                        resume_position_ms: 56_000,
                    },
                    ordinary_completed: true,
                }],
            }],
        };
        (definition, source)
    }

    #[test]
    fn shared_reruns_retain_a_bounded_history_after_round_trips() {
        let (definition, source) = fixture(true);
        let mut run = Run::new(1);
        for _ in 0..72 {
            run.extend(&definition, vec![source.clone()]).unwrap();
            assert!(!run.items[run.index].record_history);
            assert!(run.items.len() <= 33);
            let mut saved: Run =
                serde_json::from_value(serde_json::to_value(&run).unwrap())
                    .unwrap();
            assert!(!saved.select(Start, 1, true).unwrap());
            assert_eq!(
                saved.items[saved.index].turn,
                run.items[run.index].turn
            );
            assert!(saved.select(Next(run.occurrence), 1, true).unwrap());
            run = saved;
        }
        assert_eq!(run.index, 33);
        assert!(run.select(Previous(run.occurrence), 1, true).unwrap());
        assert_eq!(run.index, 32);
    }

    #[test]
    fn group_progress_uses_its_own_history_for_regular_sources_and_waits_when_caught_up()
     {
        let (definition, source) = fixture(false);
        let mut run = Run::new(1);
        run.extend(&definition, vec![source.clone()]).unwrap();
        assert!(run.items[0].record_history);
        assert!(run.select(Previous(run.occurrence), 1, true).is_err());
        assert!(run.select(Next(Uuid::now_v7()), 1, true).is_err());
        assert!(run.select(Next(run.occurrence), 1, true).unwrap());
        run.extend(&definition, vec![source]).unwrap();
        assert_eq!(run.index, run.items.len());
        assert!(!run.select(Start, 1, true).unwrap());
    }
}
