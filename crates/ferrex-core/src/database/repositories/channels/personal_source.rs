//! Complete authorized renewable programming snapshots. No collection writes or
//! watch mutations occur here; membership remains owned by the collection bridge.
use super::*;
use crate::{
    application::channels::*, domain::content_access::AuthorizedCorpus,
};
use ferrex_model::{MovieID, SeriesID};

use std::collections::{BTreeMap, BTreeSet};

pub(super) async fn resolve_sources_on(
    repo: &PostgresChannelRepository,
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    entries: &[SourceEntry],
    strict: bool,
) -> Result<(Vec<PersonalProgrammingSource>, Vec<SourceNotice>)> {
    let mut sources = Vec::new();
    let mut notices = Vec::new();
    for entry in entries {
        match resolve_source_on(repo, tx, corpus, entry).await {
            Ok(source) => sources.push(source),
            Err(MediaError::NotFound(_)) if !strict => {
                notices.push(SourceNotice {
                    source_id: entry.source_id,
                    state: SourceReadiness::Unavailable,
                    code: "channel_source_unavailable".into(),
                    message: "This source is unavailable.".into(),
                })
            }
            Err(error) => return Err(error),
        }
    }
    Ok((sources, notices))
}
async fn resolve_source_on(
    repo: &PostgresChannelRepository,
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    entry: &SourceEntry,
) -> Result<PersonalProgrammingSource> {
    let libraries = corpus
        .library_ids()
        .iter()
        .map(|id| id.0)
        .collect::<Vec<_>>();
    let snapshot = match entry.source {
        PersonalChannelSource::Collection { collection_id } => Some(
            PostgresCollectionRepository::new(repo.pool.clone())
                .channel_source_on(tx, corpus, collection_id)
                .await?,
        ),
        PersonalChannelSource::Series { .. } => None,
    };
    let ids = if let Some(snapshot) = &snapshot {
        snapshot
            .members
            .iter()
            .map(|m| m.media_id)
            .collect::<Vec<_>>()
    } else {
        match entry.source {
            PersonalChannelSource::Series {
                media_id: MediaID::Series(id),
            } => vec![MediaID::Series(id)],
            _ => return Err(invalid("channel_source_series_required")),
        }
    };
    if ids.len() > MAX_SOURCE_MEMBERS {
        return Err(conflict("channel_source_too_large"));
    }
    if ids.iter().any(|id| matches!(id, MediaID::Season(_))) {
        return Err(invalid("channel_source_season_unsupported"));
    }
    let series_ids = ids
        .iter()
        .filter_map(|id| {
            if let MediaID::Series(id) = id {
                Some(id.0)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    let episode_ids = ids
        .iter()
        .filter_map(|id| {
            if let MediaID::Episode(id) = id {
                Some(id.0)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    let movie_ids = ids
        .iter()
        .filter_map(|id| {
            if let MediaID::Movie(id) = id {
                Some(id.0)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    let series_rows=sqlx::query!("SELECT id,tmdb_id,library_id FROM series WHERE id=ANY($1) AND library_id=ANY($2) ORDER BY id" ,&series_ids,&libraries).fetch_all(&mut **tx).await?;
    let mut used_libraries = BTreeSet::new();
    let mut series_keys = HashMap::new();
    for row in series_rows {
        used_libraries.insert(row.library_id);
        let id: i64 = row
            .tmdb_id
            .ok_or_else(|| conflict("channel_source_identity_unavailable"))?;
        if id <= 0 {
            return Err(conflict("channel_source_identity_unavailable"));
        }
        series_keys.insert(
            row.id.clone(),
            CanonicalSeriesKey {
                provider: CanonicalProvider::Tmdb,
                series_id: id as u64,
            },
        );
    }
    if series_keys.len() != series_ids.iter().collect::<HashSet<_>>().len() {
        return Err(not_found());
    }
    let rows=sqlx::query!(r#"SELECT er.id,er.series_id,s.library_id,er.tmdb_series_id,s.tmdb_id,er.season_number,er.episode_number,
        COALESCE(em.name,'Episode '||er.episode_number::text) AS "title!",em.runtime,
        COALESCE(es.position,wp.position,0)::real AS position,COALESCE(es.duration,wp.duration)::real AS duration,
        COALESCE(es.is_completed,false) OR EXISTS(SELECT 1 FROM user_completed_media c
            LEFT JOIN media_files af ON af.id=c.media_uuid
            JOIN episode_references ae ON ae.id=COALESCE(af.media_id,c.media_uuid)
            JOIN series ass ON ass.id=ae.series_id
            WHERE c.user_id=$4 AND c.media_type=3 AND ae.tmdb_series_id=er.tmdb_series_id
              AND ae.season_number=er.season_number AND ae.episode_number=er.episode_number AND ass.library_id=ANY($3)) AS "completed!"
        FROM episode_references er JOIN series s ON s.id=er.series_id
        JOIN season_references se ON se.id=er.season_id AND se.series_id=s.id AND se.library_id=s.library_id
            AND se.season_number=er.season_number AND se.tmdb_series_id=er.tmdb_series_id
        JOIN media_files f ON f.id=er.file_id AND (f.media_id=er.id OR EXISTS (SELECT 1 FROM episode_file_memberships m WHERE m.file_id=f.id AND m.episode_id=er.id)) AND f.media_type='episode' AND f.library_id=s.library_id
        LEFT JOIN episode_metadata em ON em.episode_id=er.id
        LEFT JOIN user_episode_state es ON es.user_id=$4 AND es.tmdb_series_id=er.tmdb_series_id AND es.season_number=er.season_number AND es.episode_number=er.episode_number
        LEFT JOIN user_watch_progress wp ON wp.user_id=$4 AND wp.media_uuid=er.id AND wp.media_type=3
        WHERE (er.series_id=ANY($1) AND er.season_number>0 OR er.id=ANY($2)) AND s.library_id=ANY($3)
          AND f.is_available AND f.tombstoned_at IS NULL
        ORDER BY er.series_id,er.season_number,er.episode_number,er.id LIMIT $5"# ,&series_ids,&episode_ids,&libraries,corpus.account_id(),MAX_SOURCE_EXPANSION as i64+1).fetch_all(&mut **tx).await?;
    if rows.len() > MAX_SOURCE_EXPANSION {
        return Err(conflict("channel_source_too_large"));
    }
    let mut episodes: HashMap<Uuid, Vec<PersonalProgrammingItem>> =
        HashMap::new();
    let mut direct = HashMap::new();
    for row in rows {
        used_libraries.insert(row.library_id);
        let id: i64 = row.tmdb_series_id.clone();
        let series_id: i64 = row
            .tmdb_id
            .ok_or_else(|| conflict("channel_source_identity_unavailable"))?;
        let season: i16 = row.season_number.clone();
        let episode: i16 = row.episode_number.clone();
        if id <= 0 || id != series_id || season < 0 || episode < 0 {
            return Err(conflict("channel_source_identity_unavailable"));
        }
        let key = CanonicalMediaKey::Episode {
            provider: CanonicalProvider::Tmdb,
            series_id: id as u64,
            season_number: season as u16,
            episode_number: episode as u16,
        };
        let media_id = MediaID::Episode(EpisodeID(row.id.clone()));
        let item = PersonalProgrammingItem {
            item: ForecastItem {
                media_id,
                canonical_media_key: key,
                title: row.title.clone(),
                duration_ms: duration_ms(
                    row.duration.clone(),
                    row.runtime.clone(),
                ),
                resume_position_ms: position_ms(row.position.clone()),
            },
            ordinary_completed: row.completed.clone(),
        };
        direct.insert(media_id, item.clone());
        episodes
            .entry(row.series_id.clone())
            .or_default()
            .push(item);
    }
    let rows=sqlx::query!(r#"SELECT mr.id,mr.tmdb_id,mr.library_id,COALESCE(mm.title,mr.title) AS "title!",mm.runtime,wp.position,wp.duration,
        EXISTS(SELECT 1 FROM user_completed_media c LEFT JOIN media_files af ON af.id=c.media_uuid
            JOIN movie_references am ON am.id=COALESCE(af.media_id,c.media_uuid)
            WHERE c.user_id=$3 AND c.media_type=0 AND am.tmdb_id=mr.tmdb_id AND am.library_id=ANY($2)) AS "completed!"
        FROM movie_references mr JOIN media_files f ON f.id=mr.file_id AND f.media_id=mr.id AND f.library_id=mr.library_id AND f.media_type='movie'
        LEFT JOIN movie_metadata mm ON mm.movie_id=mr.id
        LEFT JOIN user_watch_progress wp ON wp.user_id=$3 AND wp.media_uuid=mr.id AND wp.media_type=0
        WHERE mr.id=ANY($1) AND mr.library_id=ANY($2) AND f.is_available AND f.tombstoned_at IS NULL ORDER BY mr.id"# ,&movie_ids,&libraries,corpus.account_id()).fetch_all(&mut **tx).await?;
    for row in rows {
        used_libraries.insert(row.library_id);
        let id: i64 = row.tmdb_id;
        if id <= 0 {
            return Err(conflict("channel_source_identity_unavailable"));
        }
        let media_id = MediaID::Movie(MovieID(row.id.clone()));
        direct.insert(
            media_id,
            PersonalProgrammingItem {
                item: ForecastItem {
                    media_id,
                    canonical_media_key: CanonicalMediaKey::Movie {
                        provider: CanonicalProvider::Tmdb,
                        movie_id: id as u64,
                    },
                    title: row.title.clone(),
                    duration_ms: duration_ms(
                        row.duration.clone(),
                        row.runtime.clone(),
                    ),
                    resume_position_ms: position_ms(row.position.clone()),
                },
                ordinary_completed: row.completed.clone(),
            },
        );
    }
    if used_libraries.len() > MAX_SOURCE_LIBRARIES {
        return Err(conflict("channel_source_library_limit_exceeded"));
    }
    let source_libraries = used_libraries
        .into_iter()
        .map(ferrex_model::LibraryId)
        .collect::<Vec<_>>();
    let mut members: Vec<PersonalProgrammingMember> = Vec::new();
    let mut member_indices = HashMap::new();
    let mut seen_items = HashSet::new();
    for id in &ids {
        let (key, items) = match id {
            MediaID::Series(SeriesID(id)) => (
                series_keys.get(id).ok_or_else(not_found)?.storage_key(),
                episodes.remove(id).unwrap_or_default(),
            ),
            id => {
                let Some(item) = direct.remove(id) else {
                    continue;
                };
                (item.item.canonical_media_key.cursor_key(), vec![item])
            }
        };
        let at = if let Some(at) = member_indices.get(&key) {
            *at
        } else {
            let at = members.len();
            member_indices.insert(key.clone(), at);
            members.push(PersonalProgrammingMember {
                canonical_key: key.clone(),
                items: Vec::new(),
            });
            at
        };
        for item in items {
            if seen_items.insert(item.item.canonical_media_key) {
                members[at].items.push(item);
            }
        }
    }
    for member in &mut members {
        member.items.sort_by_key(|i| i.item.canonical_media_key);
    }
    let expanded_count = members.iter().map(|m| m.items.len()).sum::<usize>();
    if expanded_count > MAX_SOURCE_EXPANSION {
        return Err(conflict("channel_source_too_large"));
    }
    let structural = members
        .iter()
        .map(|m| {
            (
                &m.canonical_key,
                m.items
                    .iter()
                    .map(|i| {
                        (
                            &i.item.media_id,
                            &i.item.canonical_media_key,
                            &i.item.title,
                            &i.item.duration_ms,
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    let programming_hash =
        channel_content_hash(&structural).map_err(contract_error)?;
    let collection_evidence = if let Some(snapshot) = snapshot {
        Some(CollectionSourceEvidence {
            version: COLLECTION_SOURCE_VERSION,
            server_id: corpus.server_id(),
            owner_id: corpus.account_id(),
            collection_id: snapshot.collection_id,
            definition_revision: snapshot.definition_revision,
            kind: snapshot.kind,
            rule_hash: snapshot.rule_hash,
            published_revision: snapshot.published_revision,
            policy_revision: corpus.policy_revision(),
            corpus_revision: corpus.corpus_revision(),
            libraries: source_libraries,
            logical_count: ids.len() as u32,
            logical_hash: channel_content_hash(&ids).map_err(contract_error)?,
            expanded_count: expanded_count as u32,
            expansion_hash: programming_hash.clone(),
            programming_hash: programming_hash.clone(),
            expansion_version: 2,
            complete: true,
            evaluated_at: Utc::now().timestamp_millis(),
        })
    } else {
        None
    };
    Ok(PersonalProgrammingSource {
        entry: entry.clone(),
        evidence: SourceEvidence {
            source_id: entry.source_id,
            source_revision: collection_evidence
                .as_ref()
                .map_or(0, |s| s.definition_revision),
            programming_hash,
            policy_revision: corpus.policy_revision(),
            corpus_revision: corpus.corpus_revision(),
            collection_evidence,
            canonical_series_key: if series_ids.len() == 1 {
                series_keys.get(&series_ids[0]).copied()
            } else {
                None
            },
            complete: true,
            evaluated_at: Utc::now().timestamp_millis(),
        },
        members,
    })
}
fn position_ms(value: Option<f32>) -> u64 {
    value
        .filter(|p| p.is_finite() && *p > 0.)
        .map_or(0, |p| (p as f64 * 1000.) as u64)
}
fn duration_ms(seconds: Option<f32>, minutes: Option<i32>) -> Option<u64> {
    seconds
        .filter(|d| d.is_finite() && *d > 0.)
        .map(|d| (d as f64 * 1000.) as u64)
        .or_else(|| minutes.filter(|d| *d > 0).map(|d| d as u64 * 60_000))
}

pub(super) async fn load_cursors_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    channel: Uuid,
) -> Result<BTreeMap<String, PersonalCursorSnapshot>> {
    let rows=sqlx::query!("SELECT cursor_id,canonical_key,cycle,revision,initialized_from FROM channel_shared_cursors WHERE owner_id=$1 AND channel_id=$2 ORDER BY canonical_key" ,owner,channel).fetch_all(&mut **tx).await?;
    let mut cursors = BTreeMap::new();
    for row in rows {
        let id: Uuid = row.cursor_id.clone();
        let cycle: i64 = row.cycle.clone();
        let items=sqlx::query!("SELECT p.*,COALESCE(NOT v.playback_closed,false) AS \"viewing_open!\" FROM channel_item_progress p LEFT JOIN watch_viewings v ON v.owner_id=p.owner_id AND v.viewing_id=p.viewing_id WHERE p.owner_id=$1 AND p.cursor_id=$2 AND p.cycle=$3 ORDER BY p.canonical_media_key" ,owner,id,cycle).fetch_all(&mut **tx).await?;
        let mut progress = BTreeMap::new();
        for p in items {
            progress.insert(
                p.canonical_media_key.clone(),
                PersonalItemProgress {
                    position_ms: super::personal::u64_from(
                        p.position_ms.clone(),
                    )?,
                    duration_ms: p
                        .duration_ms
                        .map(super::personal::u64_from)
                        .transpose()?,
                    completed: p.is_completed.clone(),
                    viewing_id: p.viewing_id.clone(),
                    viewing_open: p.viewing_open.clone(),
                },
            );
        }
        let key: String = row.canonical_key.clone();
        cursors.insert(
            key.clone(),
            PersonalCursorSnapshot {
                cursor_id: id,
                canonical_key: key,
                cycle: super::personal::u64_from(cycle)?,
                revision: super::personal::u64_from(row.revision.clone())?,
                initialized_from: match row.initialized_from.as_str() {
                    "from_ordinary" => IndependentStart::FromOrdinary,
                    "beginning" => IndependentStart::Beginning,
                    _ => return Err(conflict("channel_cursor_corrupt")),
                },
                items: progress,
            },
        );
    }
    Ok(cursors)
}
/// Populate missing cursors on a simulation copy. The caller decides whether
/// to persist them after explicit initialization checks; forecast never does.
pub(super) fn initialize_cursors(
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
