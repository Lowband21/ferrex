//! An ordered Home placement is a window of visible items, not a page of
//! positions from the owner’s editor. A missing album still has its saved
//! position in the editor, even if a whole page of music is offline.
use super::*;

impl Repository {
    pub async fn ordered_home_window(
        &self,
        account: Uuid,
        id: CollectionId,
        revision: u64,
        features: CatalogFeatures,
        limit: usize,
    ) -> Result<Vec<(CollectionTarget, String)>> {
        if limit > ORDERED_PAGE {
            return Err(conflict("collection_window_limit"));
        }
        bounded(async {
            let mut tx = self.authoring_tx().await?;
            let corpus = channel_source::corpus_on(&mut tx, account).await?;
            let (head, entries) =
                self.source_on(&mut tx, &corpus, features, id).await?;
            if head.revision != revision {
                return Err(conflict("home_authority_changed"));
            }

            let mut chosen = Vec::with_capacity(limit);
            // The usual case needs just one batch. Never re-evaluate the
            // source, reread a revision, or deduplicate repeated positions.
            for batch in entries.chunks(ORDERED_PAGE) {
                if chosen.len() >= limit {
                    break;
                }
                let targets = batch.iter().filter_map(|v| v.target).collect();
                let labels =
                    resolve(&mut tx, &corpus, features, targets).await?;
                for target in batch.iter().filter_map(|v| v.target) {
                    if let Some(label) =
                        labels.get(&target).filter(|l| l.available)
                    {
                        chosen.push((target, label.title.clone()));
                        if chosen.len() == limit {
                            break;
                        }
                    }
                }
            }
            tx.commit().await?;
            Ok(chosen)
        })
        .await
    }
}
