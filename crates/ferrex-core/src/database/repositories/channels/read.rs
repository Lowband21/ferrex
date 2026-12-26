//! Account-scoped programme reads shared by the guide, Home and live playback.
//! Reading playback never initializes mode, schedules a turn or issues a ticket.
use super::*;
use crate::{
    application::channels::ChannelContractError,
    database::repositories::collections::channel_source::corpus_on,
    domain::content_access::AuthorizedCorpus,
};

pub(super) async fn check_corpus_on(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
) -> Result<()> {
    let current = corpus_on(tx, corpus.account_id()).await?;
    if current.server_id() != corpus.server_id()
        || current.policy_revision() != corpus.policy_revision()
        || current.corpus_revision() != corpus.corpus_revision()
        || current.library_ids() != corpus.library_ids()
    {
        return Err(conflict("channel_home_authority_changed"));
    }
    Ok(())
}

pub(super) async fn mode_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
) -> Result<ChannelMode> {
    Ok(sqlx::query_scalar!(
        r#"SELECT document AS "document!" FROM channel_modes WHERE owner_id=$1"#,
        owner,
    )
    .fetch_optional(&mut **tx)
    .await?
    .map(serde_json::from_value)
    .transpose()?
    .unwrap_or_default())
}

/// The audience, library and active lineup must all be readable. Personal
/// sources are checked separately before disclosing a programme.
pub(super) async fn documents_on(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, Value>> {
    let values = sqlx::query!(
            r#"SELECT id AS "id!",document AS "document!" FROM readable_channels WHERE owner_id=$1 AND id=ANY($2)
                 AND CASE WHEN document->>'kind'='personal' THEN true ELSE
                    content_account_can_read_channel_preview($1,document->'definition'->'preview')
                    AND content_account_can_read_entries($1,document->'session'->'lineup'->'entries') END"#,
            owner,ids,
        ).fetch_all(&mut **tx).await?;
    Ok(values.into_iter().map(|r| (r.id, r.document)).collect())
}

/// Batch direct references from a guide, a Home row or a single playback
/// request. Only the result of the account-scoped read can authorize one.
#[derive(Default)]
pub(super) struct SourceQuery {
    series: HashSet<Uuid>,
    collections: HashSet<Uuid>,
}

pub(super) struct ReadableSources(SourceQuery);

impl SourceQuery {
    pub(super) fn add_collection(&mut self, id: Uuid) {
        self.collections.insert(id);
    }

    pub(super) fn include(
        &mut self,
        sources: &[SourceEntry],
    ) -> std::result::Result<(), ChannelContractError> {
        for entry in sources {
            match entry.source {
                PersonalChannelSource::Collection { collection_id } => {
                    self.add_collection(collection_id.0);
                }
                PersonalChannelSource::Series {
                    media_id: MediaID::Series(id),
                } => {
                    self.series.insert(id.0);
                }
                PersonalChannelSource::Series { .. } => {
                    return Err(ChannelContractError::Invalid(
                        "channel_source_series_required".into(),
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) async fn readable_on(
        self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
    ) -> Result<ReadableSources> {
        let mut readable = Self::default();
        if self.series.is_empty() && self.collections.is_empty() {
            return Ok(ReadableSources(readable));
        }
        let libraries = corpus
            .library_ids()
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        let series = self.series.into_iter().collect::<Vec<_>>();
        let collections = self.collections.into_iter().collect::<Vec<_>>();
        let rows = sqlx::query!(
                r#"SELECT id AS "id!", false AS "collection!" FROM series WHERE id=ANY($1) AND library_id=ANY($2)
                   UNION ALL
                   SELECT id,true FROM collection_definitions WHERE id=ANY($3) AND owner_type='user'
                       AND collection_visible_to(collection_definitions,$4) AND kind<>'system'
                       AND archived_at IS NULL AND deleted_at IS NULL AND (library_id IS NULL OR library_id=ANY($2))"#,
                &series,&libraries,&collections,corpus.account_id()
            ).fetch_all(&mut **tx).await?;
        for row in rows {
            if row.collection {
                readable.add_collection(row.id);
            } else {
                readable.series.insert(row.id);
            }
        }
        Ok(ReadableSources(readable))
    }
}

impl ReadableSources {
    pub(super) fn has_collection(&self, id: Uuid) -> bool {
        self.0.collections.contains(&id)
    }

    pub(super) fn includes(&self, sources: &[SourceEntry]) -> bool {
        sources.iter().all(|entry| match entry.source {
            PersonalChannelSource::Collection { collection_id } => {
                self.has_collection(collection_id.0)
            }
            PersonalChannelSource::Series {
                media_id: MediaID::Series(id),
            } => self.0.series.contains(&id.0),
            PersonalChannelSource::Series { .. } => false,
        })
    }
}
