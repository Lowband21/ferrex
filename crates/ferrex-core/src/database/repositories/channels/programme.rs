//! Snapshot collection programming on the same channel mode, session
//! reducer, receipts and immutable lineup storage as finite video channels.
use super::super::catalog::{CatalogFeatures, PostgresCatalogRepository};
use super::*;
use crate::{
    api::types::{
        catalog::{ItemId, ItemRef, OrderSource, PlayTarget, QueueMedia},
        channels::programme::*,
        collections::{CollectionTarget, OrderedCollectionEntry},
    },
    application::channels::{apply_programme, new_programme_session},
    domain::content_access::AuthorizedCorpus,
};
use ferrex_model::LibraryId;
use sqlx::PgConnection;

mod interruption;
mod planning;
pub(super) mod room;
mod transport;

const KIND: &str = "collection_order";

#[derive(Clone, Serialize, Deserialize)]
struct Definition {
    id: Uuid,
    revision: u64,
    archived: bool,
    preview: ProgrammePreview,
}

#[derive(Clone, Serialize, Deserialize)]
struct Stored {
    kind: String,
    definition: Definition,
    session: ProgrammeSession,
    // Updating a definition cannot change a playing session's history policy.
    source: OrderSource,
    independent: bool,
}

impl Stored {
    fn version(&self) -> ProgrammeVersion {
        ProgrammeVersion {
            channel: self.definition.id,
            revision: self.definition.revision,
        }
    }

    fn summary(&self) -> ProgrammeSummary {
        ProgrammeSummary {
            archived: self.definition.archived,
            version: self.version(),
            selection: self.definition.preview.selection.clone(),
            independent: self.independent,
            position: self.session.cursor as u16,
            count: self.session.lineup.entries.len() as u16,
            status: self.session.status,
            installed_revision: self.session.lineup.definition_revision,
            session_revision: self.session.revision,
        }
    }

    fn install(&mut self) {
        let preview = &self.definition.preview;
        self.session = new_programme_session(
            self.definition.id,
            self.definition.revision,
            &preview.entries,
        );
        self.source = preview.source;
        self.independent = preview.independent();
    }

    async fn save(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
    ) -> Result<()> {
        PostgresChannelRepository::store_channel_document(
            tx,
            owner,
            self.definition.id,
            self.definition.revision,
            self.session.lineup.id,
            serde_json::to_value(self)?,
        )
        .await
    }
}

struct Viewer {
    owner: Uuid,
    libraries: HashSet<Uuid>,
    features: CatalogFeatures,
    catalog: PostgresCatalogRepository,
}

impl Viewer {
    async fn permitted(
        &self,
        tx: &mut PgConnection,
        record: &Stored,
    ) -> Result<()> {
        if record.kind != KIND
            || record.definition.archived
            || record.definition.id != record.session.channel_id
            || record.definition.preview.source.collection
                != record.source.collection
            || record.session.lineup.entries.iter().any(|e| {
                !self.libraries.contains(&e.media_id.reference.library.0)
            })
        {
            return Err(not_found());
        }
        self.catalog
            .source_on(tx, self.owner, &self.libraries, record.source, false)
            .await
    }

    /// Include artwork, credits and durations only when a reader opens
    /// a lineup. Position reports only need the masked titles below.
    async fn cards(
        &self,
        tx: &mut PgConnection,
        entries: &mut [ProgrammeEntry],
    ) -> Result<Vec<OrderedCollectionEntry>> {
        let rows = entries
            .iter()
            .map(|e| (e.occurrence_id, e.media_id))
            .collect::<Vec<_>>();
        let cards =
            PostgresCatalogRepository::entry_cards(tx, self.owner, &rows)
                .await?;
        if cards.len() != entries.len() {
            return Err(not_found());
        }
        for (entry, card) in entries.iter_mut().zip(&cards) {
            entry.title.clone_from(&card.title);
        }
        Ok(cards)
    }

    /// Refresh captions for the reader, including newly hidden episode
    /// titles. The accepted lineup must remain byte-stable in storage.
    async fn project(
        &self,
        tx: &mut PgConnection,
        session: &mut ProgrammeSession,
    ) -> Result<()> {
        let entries = &mut session.lineup.entries;
        let targets = entries.iter().map(|e| e.media_id).collect::<Vec<_>>();
        let titles = PostgresCatalogRepository::order_titles(
            tx, self.owner, &targets, false,
        )
        .await?;
        if titles.len() != entries.len() {
            return Err(not_found());
        }
        for (entry, title) in entries.iter_mut().zip(titles) {
            entry.title = title;
        }
        Ok(())
    }

    async fn read(&self, tx: &mut PgConnection, id: Uuid) -> Result<Stored> {
        let record = load(tx, self.owner, id).await?.ok_or_else(not_found)?;
        self.permitted(tx, &record).await?;
        Ok(record)
    }
}

async fn load(
    tx: &mut PgConnection,
    owner: Uuid,
    id: Uuid,
) -> Result<Option<Stored>> {
    let value = sqlx::query_scalar!(
        "SELECT document FROM ferrex.channels WHERE owner_id=$1 AND id=$2 AND published_by IS NULL AND document->>'kind'='collection_order'",
        owner, id
    ).fetch_optional(tx).await?;
    value
        .map(serde_json::from_value)
        .transpose()
        .map_err(Into::into)
}

impl PostgresChannelRepository {
    pub async fn programme(
        &self,
        corpus: &AuthorizedCorpus,
        features: CatalogFeatures,
        action: ProgrammeAction,
    ) -> Result<ProgrammeReply> {
        let mut tx = self.source_transaction().await?;
        let owner = corpus.account_id();
        let selection = self.lock_selection(owner, &mut tx).await?;
        let catalog = PostgresCatalogRepository::new(self.pool.clone())
            .with_features(features);
        let libraries = catalog.order_audience(&mut tx, corpus).await?;
        let viewer = Viewer {
            owner,
            features,
            libraries,
            catalog,
        };
        let result = collection_source::bounded(async {
            match action {
                ProgrammeAction::Directory => {
                    let docs = sqlx::query_scalar!(
                        "SELECT document FROM ferrex.channels WHERE owner_id=$1 AND published_by IS NULL AND document->>'kind'='collection_order' ORDER BY created_at,id",
                        owner
                    ).fetch_all(&mut *tx).await?;
                    let mut visible = Vec::new();
                    for document in docs {
                        let mut record: Stored = serde_json::from_value(document)?;
                        let summary=record.summary();
                        // Include an archived channel only for the same
                        // authorized owner, for the guide’s Restore action.
                        record.definition.archived=false;
                        match viewer.permitted(&mut tx,&record).await {
                            Ok(()) => visible.push(summary),
                            Err(MediaError::NotFound(_)) => (),
                            Err(error) => return Err(error),
                        }
                    }
                    Ok(ProgrammeReply::Directory(visible))
                }
                ProgrammeAction::Read { channel } => {
                    let mut record = viewer.read(&mut tx, channel).await?;
                    if record.session.status==ChannelSessionStatus::Exhausted
                        && record.session.lineup.definition_revision!=record.definition.revision {
                        // Preview the source and history mode the next explicit
                        // restart will install. Reading never mutates the cursor.
                        let revision=record.session.revision;
                        record.install();
                        record.session.revision=revision;
                        record.session.status=ChannelSessionStatus::Exhausted;
                        viewer.permitted(&mut tx,&record).await?;
                    }
                    let cards=viewer.cards(&mut tx,&mut record.session.lineup.entries).await?;
                    Ok(ProgrammeReply::Programme(Box::new(Programme {
                        cards,summary: record.summary(), session: record.session,
                        mode: selection.mode, source: record.source,
                    })))
                }
                ProgrammeAction::Preview(input) => {
                    let preview = planning::preview(self, &viewer, &mut tx, input).await?;
                    Ok(ProgrammeReply::Preview(preview))
                }
                mutation => self.change_programme(&viewer, &mut tx, selection, mutation).await,
            }
        }).await?;
        tx.commit().await?;
        Ok(result)
    }

    async fn change_programme(
        &self,
        viewer: &Viewer,
        tx: &mut Transaction<'_, Postgres>,
        selection: presence::Selection,
        action: ProgrammeAction,
    ) -> Result<ProgrammeReply> {
        let owner = viewer.owner;
        let (change, id) = match &action {
            ProgrammeAction::Publish {
                change, replace, ..
            } => (*change, replace.map(|v| v.channel)),
            ProgrammeAction::Archive {
                change, expected, ..
            } => (*change, Some(expected.channel)),
            ProgrammeAction::Insert(request) => {
                (request.change, Some(request.ticket.channel_id))
            }
            ProgrammeAction::Control {
                channel, request, ..
            } => (request.command_id, Some(*channel)),
            _ => return Err(invalid("invalid_programme_action")),
        };
        if change.is_nil() {
            return Err(invalid("invalid_programme_change"));
        }
        // A guide read is never a capability to steer a room. Even the
        // owning account must go through its controller, or explicitly
        // take over playback and retire that room's renderer.
        if selection.renderer.and_then(|r| r.room).is_some()
            && matches!(
                &action,
                ProgrammeAction::Insert(_) | ProgrammeAction::Control { .. }
            )
            && !matches!(
                &action,
                ProgrammeAction::Control {
                    request: ProgrammeControl {
                        command: ProgrammeCommand::TakeOver { .. }
                            | ProgrammeCommand::AcquireIdle { .. },
                        ..
                    },
                    ..
                }
            )
        {
            return Err(conflict("channel_playback_owned_by_another_device"));
        }
        let command = json!({"programme":action});
        if let Some(value) = receipt(owner, change, &command, tx).await? {
            let mut reply: ProgrammeReply = serde_json::from_value(value)?;
            if let ProgrammeReply::Controlled(answer) = &mut reply {
                let record = viewer.read(tx, id.ok_or_else(not_found)?).await?;
                if answer.mode != selection.mode
                    || answer.session.as_ref().is_some_and(|s| {
                        s.id != record.session.id
                            || s.revision != record.session.revision
                    })
                {
                    return Err(conflict("channel_receipt_reconcile_required"));
                }
                if let Some(session) = answer.session.as_mut() {
                    viewer.project(tx, session).await?;
                }
            }
            return Ok(reply);
        }
        let answer = match action {
            ProgrammeAction::Publish {
                preview,
                content_hash,
                accept_subset,
                replace,
                ..
            } => {
                let record = planning::publish(
                    self,
                    viewer,
                    tx,
                    preview,
                    &content_hash,
                    accept_subset,
                    replace,
                )
                .await?;
                record.save(tx, owner).await?;
                ProgrammeReply::Saved(record.version())
            }
            ProgrammeAction::Archive {
                expected, archived, ..
            } => {
                let mut record = load(tx, owner, expected.channel)
                    .await?
                    .ok_or_else(not_found)?;
                if expected != record.version()
                    || record.definition.archived == archived
                    || selection.mode.active_channel_id
                        == Some(expected.channel)
                {
                    return Err(conflict(
                        "channel_revision_changed_or_playing",
                    ));
                }
                record.definition.revision =
                    record.definition.revision.checked_add(1).ok_or_else(
                        || conflict("channel_revision_exhausted"),
                    )?;
                record.definition.archived = archived;
                if !archived {
                    viewer.permitted(tx, &record).await?;
                }
                record.save(tx, owner).await?;
                ProgrammeReply::Archived
            }
            ProgrammeAction::Insert(request) => {
                interruption::insert(viewer, tx, selection, request).await?
            }
            ProgrammeAction::Control {
                channel,
                request,
                stop_at_boundary,
            } => {
                self.control_programme(
                    viewer,
                    tx,
                    selection,
                    channel,
                    request,
                    stop_at_boundary,
                )
                .await?
            }
            _ => return Err(invalid("invalid_programme_action")),
        };
        write_receipt(
            owner,
            change,
            command,
            serde_json::to_value(&answer)?,
            tx,
        )
        .await?;
        Ok(answer)
    }
}
