//! Small, complete projection of the authorized collection window. All
//! sources keep their canonical positions even when a title occurs twice.
use super::*;

impl PostgresCatalogRepository {
    pub async fn collection_window(
        &self,
        corpus: &AuthorizedCorpus,
        items: &[ItemRef],
    ) -> Result<Vec<Summary>> {
        let Some(first) = items.first() else {
            return Ok(Vec::new());
        };
        if items.len() > 40
            || items
                .iter()
                .any(|item| !corpus.permits_library(item.library))
        {
            return Err(missing());
        }
        let (libraries, subjects): (Vec<_>, Vec<_>) = items
            .iter()
            .map(|item| (item.library.0, item.item.0))
            .unzip();
        let mut tx = self.authorized(corpus, first.library).await?;
        let rows = sqlx::query_file!(
            "src/database/repositories/catalog/collection_window.sql",
            &libraries,
            &subjects
        )
        .fetch_all(&mut *tx)
        .await?;
        if rows.len() != items.len() {
            return Err(conflict());
        }
        let mut result = Vec::with_capacity(items.len());
        for (target, row) in items.iter().copied().zip(rows) {
            if row.ord != result.len() as i64 + 1 {
                return Err(conflict());
            }
            let family =
                LibraryFamily::from_code(&row.family).ok_or_else(missing)?;
            self.require_family(family)?;
            let byline = row
                .artist
                .filter(|_| family == LibraryFamily::Music)
                .and_then(|value| grid::compact(&value, 192));
            result.push(Summary {
                target,
                kind: row.kind,
                title: row.title,
                revision: row.revision,
                available: true,
                cover_revision: row.cover,
                byline,
                gap_from: None,
            });
        }
        Self::redact_titles_on(&mut tx, corpus.account_id(), &mut result)
            .await?;
        tx.commit().await?;
        Ok(result)
    }
}
