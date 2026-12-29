//! One revisioned canonical selector across independent source overlaps.
use super::personal_source::{SourceRead, resolve_sources_on};
use super::*;
use crate::application::channels::PersonalProgrammingSource;
use crate::{
    database::repositories::collections::channel_source::corpus_on,
    domain::content_access::AuthorizedCorpus,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Selector {
    pub key: CanonicalSeriesKey,
    pub revision: u64,
    pub selection: IndependentSeriesSelectionV1,
}
pub(super) type SelectorMap = BTreeMap<String, Selector>;
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct SelectorPlan {
    pub base: SelectorMap,
    pub proposed: SelectorMap,
}

pub(super) fn normalize(
    selection: &IndependentSeriesSelectionV1,
) -> Result<IndependentSeriesSelectionV1> {
    let IndependentSeriesSelectionV1::Only { windows } = selection else {
        return Ok(IndependentSeriesSelectionV1::All);
    };
    if windows.len() > SELECTION_MAX_WINDOWS {
        return Err(invalid("channel_request_invalid"));
    }
    let mut seasons: BTreeMap<u16, Vec<(u16, u16)>> = BTreeMap::new();
    let mut whole = BTreeSet::new();
    for window in windows {
        match (window.first_episode, window.last_episode) {
            (None, None) => {
                whole.insert(window.season_number);
            }
            (Some(first), Some(last)) if first <= last => {
                seasons
                    .entry(window.season_number)
                    .or_default()
                    .push((first, last));
            }
            _ => return Err(invalid("channel_request_invalid")),
        }
    }
    let mut result = Vec::new();
    let keys: BTreeSet<_> = whole
        .iter()
        .copied()
        .chain(seasons.keys().copied())
        .collect();
    for season in keys {
        if whole.contains(&season) {
            result.push(SeriesEpisodeWindowV1 {
                season_number: season,
                first_episode: None,
                last_episode: None,
            });
        } else {
            let mut ranges = seasons.remove(&season).unwrap_or_default();
            ranges.sort_unstable();
            let mut merged: Vec<(u16, u16)> = Vec::new();
            for (first, last) in ranges {
                if let Some(previous) = merged.last_mut() {
                    if first <= previous.1
                        || previous.1.checked_add(1) == Some(first)
                    {
                        previous.1 = previous.1.max(last);
                        continue;
                    }
                }
                merged.push((first, last));
            }
            result.extend(merged.into_iter().map(|(first, last)| {
                SeriesEpisodeWindowV1 {
                    season_number: season,
                    first_episode: Some(first),
                    last_episode: Some(last),
                }
            }));
        }
    }
    Ok(IndependentSeriesSelectionV1::Only { windows: result })
}
fn key_on(value: &str) -> Result<CanonicalSeriesKey> {
    let (provider, tail) =
        if let Some(tail) = value.strip_prefix("v1:tmdb:series:") {
            (CanonicalProvider::Tmdb, tail)
        } else if let Some(tail) = value.strip_prefix("v1:local:series:") {
            (CanonicalProvider::Local, tail)
        } else {
            return Err(conflict("channel_selection_identity_unavailable"));
        };
    let series_id = tail
        .parse()
        .map_err(|_| conflict("channel_selection_identity_unavailable"))?;
    let key = CanonicalSeriesKey {
        provider,
        series_id,
    };
    if !key.is_valid() {
        return Err(conflict("channel_selection_identity_unavailable"));
    }
    Ok(key)
}
pub(super) async fn load_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    channel: Uuid,
) -> Result<SelectorMap> {
    let rows=sqlx::query!("SELECT canonical_series_key,revision,selection FROM channel_independent_selections WHERE owner_id=$1 AND channel_id=$2 ORDER BY canonical_series_key",
        owner, channel).fetch_all(&mut **tx).await?;
    rows.into_iter()
        .map(|r| (r.canonical_series_key, r.revision, r.selection))
        .map(|(text, revision, value)| {
            Ok((
                text.clone(),
                Selector {
                    key: key_on(&text)?,
                    revision: personal::u64_from(revision)?,
                    selection: serde_json::from_value(value)?,
                },
            ))
        })
        .collect()
}
pub(super) fn membership(
    sources: &[PersonalProgrammingSource],
) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for source in sources.iter().filter(|source| {
        source.entry.progress_policy == ChannelProgressPolicy::Independent
    }) {
        if let Some(key) = source.evidence.canonical_series_key {
            keys.insert(key.storage_key());
        }
        for member in &source.members {
            // Series membership exists even when expansion has no episodes.
            // Its key came from the authorized, unfiltered source resolver.
            if let Ok(key) = key_on(&member.canonical_key) {
                keys.insert(key.storage_key());
            }
            for item in &member.items {
                if let Some(key) = item.item.canonical_media_key.series_key() {
                    keys.insert(key.storage_key());
                }
            }
        }
    }
    keys
}
async fn requested_key_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    id: MediaID,
) -> Result<CanonicalSeriesKey> {
    let MediaID::Series(id) = id else {
        return Err(invalid("channel_request_invalid"));
    };
    let libraries: Vec<_> =
        corpus.library_ids().iter().map(|id| id.0).collect();
    let (provider,series_id) = sqlx::query!("SELECT tmdb_id,local_watch_id FROM series WHERE id=$1 AND library_id=ANY($2)",
        id.0, &libraries).fetch_optional(&mut **tx).await?
        .and_then(|row| CanonicalProvider::resolve(row.tmdb_id,row.local_watch_id))
        .ok_or_else(not_found)?;
    let key = CanonicalSeriesKey {
        provider,
        series_id,
    };
    if !key.is_valid() {
        return Err(not_found());
    }
    Ok(key)
}
pub(super) async fn plan_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    channel: Option<Uuid>,
    sources: &[PersonalProgrammingSource],
    edits: &[IndependentSelectionEditV1],
) -> Result<SelectorPlan> {
    if edits.len() > SELECTION_MAX_EDITS {
        return Err(invalid("channel_request_invalid"));
    }
    let base = if let Some(channel) = channel {
        load_on(tx, corpus.account_id(), channel).await?
    } else {
        SelectorMap::new()
    };
    let mut proposed = base.clone();
    let members = membership(sources);
    let mut seen = BTreeMap::new();
    for edit in edits {
        let key = requested_key_on(tx, corpus, edit.series_id).await?;
        let text = key.storage_key();
        if !members.contains(&text) {
            return Err(conflict("channel_selection_membership_changed"));
        }
        let revision = base.get(&text).map_or(0, |selector| selector.revision);
        if revision != edit.expected_selection_revision {
            return Err(conflict("channel_selection_revision_changed"));
        }
        let selection = normalize(&edit.selection)?;
        if seen
            .insert(text.clone(), selection.clone())
            .is_some_and(|prior| prior != selection)
        {
            return Err(conflict("channel_selection_alias_conflict"));
        }
        proposed.insert(
            text,
            Selector {
                key,
                revision,
                selection,
            },
        );
    }
    Ok(SelectorPlan { base, proposed })
}
pub(super) async fn persist_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    channel: Uuid,
    definition_revision: u64,
    plan: &SelectorPlan,
) -> Result<()> {
    if load_on(tx, owner, channel).await? != plan.base {
        return Err(conflict("channel_preview_stale"));
    }
    for (text, selector) in &plan.proposed {
        if plan
            .base
            .get(text)
            .is_some_and(|base| base.selection == selector.selection)
        {
            continue;
        }
        let revision = selector
            .revision
            .checked_add(1)
            .filter(|r| *r <= i64::MAX as u64)
            .ok_or_else(|| conflict("channel_revision_exhausted"))?;
        sqlx::query!("INSERT INTO channel_independent_selections(owner_id,channel_id,canonical_series_key,revision,selection,definition_revision) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(owner_id,channel_id,canonical_series_key) DO UPDATE SET revision=EXCLUDED.revision,selection=EXCLUDED.selection,definition_revision=EXCLUDED.definition_revision,updated_at=now()",
            owner, channel, text, revision as i64, serde_json::to_value(&selector.selection)?, i64::try_from(definition_revision).map_err(|_|conflict("channel_revision_exhausted"))?).execute(&mut **tx).await?;
    }
    Ok(())
}
pub(super) fn filtered(
    source: &PersonalProgrammingSource,
    selectors: &SelectorMap,
) -> PersonalProgrammingSource {
    let mut result = source.clone();
    if source.entry.progress_policy != ChannelProgressPolicy::Independent {
        return result;
    }
    for member in &mut result.members {
        member.items.retain(|item| {
            let CanonicalMediaKey::Episode {
                season_number,
                episode_number,
                ..
            } = item.item.canonical_media_key
            else {
                return true;
            };
            let Some(selector) =
                selectors.get(&item.item.canonical_media_key.cursor_key())
            else {
                return true;
            };
            match &selector.selection {
                IndependentSeriesSelectionV1::All => true,
                IndependentSeriesSelectionV1::Only { windows } => {
                    windows.iter().any(|window| {
                        window.season_number == season_number
                            && match (window.first_episode, window.last_episode)
                            {
                                (None, None) => true,
                                (Some(first), Some(last)) => {
                                    first <= episode_number
                                        && episode_number <= last
                                }
                                _ => false,
                            }
                    })
                }
            }
        });
    }
    result
}
/// Display defaults qualify first edits without entering the persistence plan.
fn projection(
    selectors: &SelectorMap,
    members: &BTreeSet<String>,
) -> Result<SelectorMap> {
    let mut projected = selectors.clone();
    for text in members {
        if !projected.contains_key(text) {
            projected.insert(
                text.clone(),
                Selector {
                    key: key_on(text)?,
                    revision: 0,
                    selection: IndependentSeriesSelectionV1::All,
                },
            );
        }
    }
    Ok(projected)
}
pub(super) async fn qualified_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    selectors: &SelectorMap,
    members: &BTreeSet<String>,
) -> Result<Vec<QualifiedIndependentSelectionV1>> {
    let projected = projection(selectors, members)?;
    qualified_rows_on(tx, corpus, &projected, members).await
}
async fn qualified_rows_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    selectors: &SelectorMap,
    members: &BTreeSet<String>,
) -> Result<Vec<QualifiedIndependentSelectionV1>> {
    let libraries: Vec<_> =
        corpus.library_ids().iter().map(|id| id.0).collect();
    let mut items = Vec::new();
    for (text, selector) in selectors {
        let locator:Option<(Uuid,String)>=sqlx::query!(r#"SELECT s.id,COALESCE(sm.name,s.title) AS "title!" FROM series s LEFT JOIN series_metadata sm ON sm.series_id=s.id WHERE ((NOT $3::boolean AND s.tmdb_id=$1) OR ($3 AND s.tmdb_id IS NULL AND s.local_watch_id=$1)) AND s.library_id=ANY($2) ORDER BY s.id LIMIT 1"#,
            i64::try_from(selector.key.series_id).map_err(|_|not_found())?, &libraries, selector.key.provider == CanonicalProvider::Local).fetch_optional(&mut **tx).await?
            .map(|r| (r.id, r.title));
        let editable = locator.is_some() && members.contains(text);
        let (series_id, title) = locator.map_or((None, None), |(id, title)| {
            (
                Some(MediaID::Series(ferrex_model::SeriesID(id))),
                Some(title),
            )
        });
        items.push(QualifiedIndependentSelectionV1 {
            canonical_series_key: selector.key,
            selection: selector.selection.clone(),
            selection_revision: selector.revision,
            content_revision: corpus.corpus_revision(),
            policy_revision: corpus.policy_revision(),
            series_id,
            title,
            editable,
        });
    }
    Ok(items)
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    owner: Uuid,
    channel: Uuid,
    definition: u64,
    policy: i64,
    content: i64,
    membership: String,
    after: String,
}
impl PostgresChannelRepository {
    pub async fn independent_selections(
        &self,
        owner: Uuid,
        channel: Uuid,
        query: SelectionActivityQueryV1,
    ) -> Result<IndependentSelectionsV1> {
        validate_query(&query, INDEPENDENT_SELECTION_VERSION, false)?;
        let limit = query.limit.unwrap_or(50) as usize;
        let mut tx = self.source_transaction().await?;
        let corpus = corpus_on(&mut tx, owner).await?;
        let stored = self.load_personal_on(&mut tx, owner, channel).await?;
        let selectors = load_on(&mut tx, owner, channel).await?;
        let cursor = if let Some(cursor) = query.cursor {
            if cursor.len() > 2048 {
                return Err(conflict("channel_reconcile_required"));
            }
            let cursor: Cursor = serde_json::from_slice(
                &URL_SAFE_NO_PAD
                    .decode(cursor)
                    .map_err(|_| conflict("channel_reconcile_required"))?,
            )
            .map_err(|_| conflict("channel_reconcile_required"))?;
            if cursor.owner != owner
                || cursor.channel != channel
                || cursor.definition != stored.definition.revision
                || cursor.policy != corpus.policy_revision()
                || cursor.content != corpus.corpus_revision()
            {
                return Err(conflict("channel_reconcile_required"));
            }
            Some(cursor)
        } else {
            None
        };
        let (sources, _) = resolve_sources_on(
            self,
            &mut tx,
            &corpus,
            &stored.definition.sources,
            SourceRead::IndividualWithNotices,
        )
        .await?;
        let members = membership(&sources);
        let membership_revision =
            channel_content_hash(&members).map_err(contract_error)?;
        if cursor
            .as_ref()
            .is_some_and(|cursor| cursor.membership != membership_revision)
        {
            return Err(conflict("channel_reconcile_required"));
        }
        let after = cursor.map(|cursor| cursor.after);
        let page: SelectorMap = projection(&selectors, &members)?
            .into_iter()
            .filter(|(key, _)| after.as_ref().is_none_or(|after| key > after))
            .take(limit + 1)
            .collect();
        let has_more = page.len() > limit;
        let page: SelectorMap = page.into_iter().take(limit).collect();
        let next_cursor = if has_more {
            Some(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&Cursor {
                owner,
                channel,
                definition: stored.definition.revision,
                policy: corpus.policy_revision(),
                content: corpus.corpus_revision(),
                membership: membership_revision,
                after: page.last_key_value().ok_or_else(not_found)?.0.clone(),
            })?))
        } else {
            None
        };
        let items =
            qualified_rows_on(&mut tx, &corpus, &page, &members).await?;
        tx.commit().await?;
        Ok(IndependentSelectionsV1 {
            version: INDEPENDENT_SELECTION_VERSION,
            channel_id: channel,
            definition_revision: stored.definition.revision,
            items,
            next_cursor,
        })
    }
}
pub(super) fn validate_query(
    query: &SelectionActivityQueryV1,
    version: u16,
    activity: bool,
) -> Result<()> {
    if query.version != Some(version) {
        return Err(conflict(if activity {
            "channel_activity_upgrade_required"
        } else {
            "channel_independent_selection_upgrade_required"
        }));
    }
    if query.personal_channels_version != Some(PERSONAL_CHANNELS_VERSION) {
        return Err(conflict("channel_personal_upgrade_required"));
    }
    if query.collection_source_version != Some(COLLECTION_SOURCE_VERSION) {
        return Err(conflict("channel_source_upgrade_required"));
    }
    let limit = query.limit.unwrap_or(if activity { 20 } else { 50 });
    if limit == 0 || limit > if activity { 50 } else { 100 } {
        return Err(invalid("channel_request_invalid"));
    }
    Ok(())
}
