//! Authorize a bounded set of channel ids without materializing an unopened
//! session. Keep display fields separate from executable playback authority.
use super::*;
use crate::domain::content_access::AuthorizedCorpus;

pub(super) struct ChannelHeader {
    pub id: Uuid,
    pub title: String,
    pub kind: HomeChannelKindV1,
    pub session_id: Uuid,
    pub session_revision: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
}

impl PostgresChannelRepository {
    /// Authorization in the caller's transaction, shared by Home, Sync Play and the guide.
    /// The 20-ID bound applies to each read window.
    /// No mode/session, programming, membership or watch state is initialized.
    pub(crate) async fn authorized_channel_ids_in_transaction(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        requested_ids: &[Uuid],
    ) -> crate::error::Result<Vec<Uuid>> {
        Ok(self
            .authorized_headers_on(tx, corpus, requested_ids)
            .await?
            .into_iter()
            .map(|header| header.id)
            .collect())
    }

    pub(super) async fn authorized_headers_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        requested_ids: &[Uuid],
    ) -> Result<Vec<ChannelHeader>> {
        if requested_ids.len() > HOME_CHANNEL_SUMMARIES_MAX
            || requested_ids.iter().any(Uuid::is_nil)
            || requested_ids.iter().collect::<HashSet<_>>().len()
                != requested_ids.len()
        {
            return Err(invalid("channel_home_ids_request_invalid"));
        }
        read::check_corpus_on(tx, corpus).await?;
        let values = sqlx::query!(
            r#"SELECT id AS "id!", document->>'kind' AS "kind?", document->'definition' AS "definition!",
                    document #>> '{session,id}' AS "session_id?",
                    document #>> '{session,revision}' AS "revision?",
                    document #>> '{session,position_ms}' AS "position?",
                    document #>> '{session,duration_ms}' AS "duration?",
                    CASE WHEN COALESCE(document->>'kind','finite')='finite' THEN
                       COALESCE(content_account_can_read_channel_preview($1,document->'definition'->'preview')
                          AND content_account_can_read_entries($1,document->'session'->'lineup'->'entries'),false)
                    ELSE true END AS "readable!"
               FROM readable_channels WHERE owner_id=$1 AND id=ANY($2)"#,
            corpus.account_id(),requested_ids,
        ).fetch_all(&mut **tx).await?;
        let mut documents = values
            .into_iter()
            .filter(|row| row.readable)
            .map(|row| (row.id, row))
            .collect::<HashMap<_, _>>();
        let mut candidates = Vec::new();
        let mut query = read::SourceQuery::default();
        for &id in requested_ids {
            let Some(row) = documents.remove(&id) else {
                continue;
            };
            let (kind, title, sources) = match row.kind.as_deref() {
                Some("personal") => {
                    let definition: PersonalChannelDefinitionV2 =
                        serde_json::from_value(row.definition)?;
                    if definition.id != id {
                        return Err(invalid("channel_home_document_invalid"));
                    }
                    if definition.archived {
                        continue;
                    }
                    query
                        .include(&definition.sources)
                        .map_err(contract_error)?;
                    (
                        HomeChannelKindV1::Personal,
                        definition.title,
                        definition.sources,
                    )
                }
                None | Some("finite") => {
                    let definition: ChannelDefinition =
                        serde_json::from_value(row.definition)?;
                    if definition.id != id {
                        return Err(invalid("channel_home_document_invalid"));
                    }
                    if definition.archived {
                        continue;
                    }
                    // The batch already checked owner, preview and lineup.
                    // Check the seal without repeating the preview query or
                    // loading directory-only collection state for every card.
                    collection_source::saved_collection(
                        corpus,
                        &definition.preview,
                    )?;
                    (
                        HomeChannelKindV1::Finite,
                        definition.preview.request.title,
                        Vec::new(),
                    )
                }
                Some("collection_order") => continue,
                _ => return Err(invalid("channel_home_document_invalid")),
            };
            let session_id = row
                .session_id
                .and_then(|id| Uuid::parse_str(&id).ok())
                .filter(|id| !id.is_nil())
                .ok_or_else(|| invalid("channel_home_document_invalid"))?;
            let header = ChannelHeader {
                id,
                title,
                kind,
                session_id,
                session_revision: row
                    .revision
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| invalid("channel_home_document_invalid"))?,
                position_ms: row
                    .position
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_default(),
                duration_ms: row
                    .duration
                    .and_then(|v| v.parse().ok())
                    .filter(|duration| *duration > 0),
            };
            candidates.push((header, sources));
        }
        // Check all authored references in a single trip, including duplicates
        // shared by channels. Never resolve collection members or programme turns.
        let readable = query.readable_on(tx, corpus).await?;
        Ok(candidates
            .into_iter()
            .filter_map(|(header, sources)| {
                readable.includes(&sources).then_some(header)
            })
            .collect())
    }
}
