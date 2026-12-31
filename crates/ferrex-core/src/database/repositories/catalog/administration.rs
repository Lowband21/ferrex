//! Administrative details for ordinary local libraries. Keep filesystem
//! paths out of the viewing directory, even for the same account.
use super::*;
use crate::domain::server_changes::{Change, Target};
use serde_json::json;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CatalogSchedule {
    pub enabled: bool,
    pub regular: bool,
    pub minutes: u32,
}

impl Default for CatalogSchedule {
    fn default() -> Self {
        Self {
            enabled: true,
            regular: false,
            minutes: 60,
        }
    }
}

impl CatalogSchedule {
    pub(super) fn interval(self) -> Result<i32> {
        i32::try_from(self.minutes)
            .ok()
            .filter(|v| *v > 0)
            .ok_or_else(invalid)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct LibrarySetup {
    pub id: LibraryId,
    pub family: LibraryFamily,
    pub name: String,
    pub paths: Vec<String>,
    pub watch: bool,
    pub schedule: CatalogSchedule,
    pub anime_lookup: Option<AnimeLookup>,
    pub music_lookup: bool,
}

impl LibrarySetup {
    pub fn source(&self) -> CatalogSource {
        CatalogSource {
            id: self.id,
            family: self.family,
            roots: self.paths.iter().map(PathBuf::from).collect(),
            watch: self.watch && self.schedule.enabled,
        }
    }

    fn settings(&self) -> serde_json::Value {
        json!({
            "name": self.name, "library_type": self.family.code(), "paths": self.paths,
            "watch_for_changes": self.watch, "enabled": self.schedule.enabled,
            "auto_scan": self.schedule.regular, "scan_interval_minutes": self.schedule.minutes,
            "anime_lookup":self.anime_lookup,
            "music_lookup":self.music_lookup,
        })
    }
}

impl PostgresCatalogRepository {
    pub async fn library_settings(
        &self,
        account: uuid::Uuid,
    ) -> Result<Vec<LibrarySetup>> {
        let rows = sqlx::query!(
            "SELECT id, name, library_type, paths, enabled, watch_for_changes,
                    auto_scan, scan_interval_minutes,anime_lookup,music_lookup FROM ferrex.libraries
             WHERE library_type IN ('music', 'mixed_video')
               AND ferrex.content_account_can_read_library($1, id)
             ORDER BY lower(name), id",
            account
        )
        .fetch_all(&self.pool)
        .await?;
        let mut result = Vec::new();
        for row in rows {
            let family = LibraryFamily::from_code(&row.library_type)
                .ok_or_else(invalid)?;
            if self.require_family(family).is_err() {
                continue;
            }
            result.push(LibrarySetup {
                id: LibraryId(row.id),
                family,
                name: row.name,
                paths: row.paths,
                watch: row.watch_for_changes,
                music_lookup: row.music_lookup,
                anime_lookup: row
                    .anime_lookup
                    .as_deref()
                    .and_then(AnimeLookup::from_code),
                schedule: CatalogSchedule {
                    enabled: row.enabled,
                    regular: row.auto_scan,
                    minutes: row.scan_interval_minutes.max(1) as u32,
                },
            });
        }
        Ok(result)
    }

    /// A form edit must match the reviewed settings, and can never change
    /// family or audience. Invalidate unfinished scans in the same transaction.
    pub async fn update_settings(
        &self,
        corpus: &AuthorizedCorpus,
        was: &LibrarySetup,
        now: &LibrarySetup,
    ) -> Result<()> {
        self.require_family(was.family)?;
        if !matches!(
            was.family,
            LibraryFamily::Music | LibraryFamily::MixedVideo
        ) || was.id != now.id
            || was.family != now.family
            || (now.music_lookup && now.family != LibraryFamily::Music)
            || (now.anime_lookup.is_some()
                && now.family != LibraryFamily::MixedVideo)
            || now.name.trim().is_empty()
            || now.name.len() > 255
            || now.name.chars().any(char::is_control)
            || !(1..=64).contains(&now.paths.len())
        {
            return Err(invalid());
        }
        if !corpus.permits_library(was.id) {
            return Err(missing());
        }
        let mut tx = self.pool.begin().await?;
        let changed = sqlx::query!(
            "UPDATE ferrex.libraries SET name=$1, paths=$2, enabled=$3,
                    watch_for_changes=$4, auto_scan=$5, scan_interval_minutes=$6,anime_lookup=$16, music_lookup=$18, updated_at=now()
             WHERE id=$7 AND library_type=$8 AND name=$9 AND paths=$10 AND enabled=$11
               AND watch_for_changes=$12 AND auto_scan=$13 AND scan_interval_minutes=$14
               AND ferrex.content_account_can_read_library($15, id)
               AND anime_lookup IS NOT DISTINCT FROM $17 AND music_lookup=$19",
            &now.name, &now.paths, now.schedule.enabled, now.watch,
            now.schedule.regular, now.schedule.interval()?, was.id.0, was.family.code(),
            &was.name, &was.paths, was.schedule.enabled, was.watch,
            was.schedule.regular, was.schedule.interval()?, corpus.account_id(),
            now.anime_lookup.map(AnimeLookup::code),was.anime_lookup.map(AnimeLookup::code),
            now.music_lookup,was.music_lookup
        ).execute(&mut *tx).await.map_err(|error| {
            match error.as_database_error().and_then(|e| e.constraint()) {
                Some("catalog_library_roots" | "libraries_name_key") => conflict(),
                _ => error.into(),
            }
        })?;
        if changed.rows_affected() != 1 {
            return Err(conflict());
        }
        sqlx::query!(
            "UPDATE ferrex.catalog_scans SET generation=generation+1, completed_at=now()
             WHERE library_id=$1", was.id.0
        ).execute(&mut *tx).await?;
        self.author
            .with_account(Some(corpus.account_id()))
            .record(
                &mut *tx,
                Change::new(
                    "library.update",
                    Target::library(now.id, &now.name),
                    format!("Changed the library {}", now.name),
                )
                .before(was.settings())
                .after(now.settings()),
            )
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct CompletedWalk {
    pub library: LibraryId,
    pub asked: bool,
    pub began: chrono::DateTime<chrono::Utc>,
    pub result: &'static str,
    pub folders: u64,
    pub inspected: u64,
    pub problems: u64,
}

impl PostgresCatalogRepository {
    pub async fn record_walk(&self, walk: &CompletedWalk) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!(
            "INSERT INTO ferrex.catalog_walks(library_id,asked,began,result,folders,inspected,problems)
             SELECT id,$2,$3,$4,$5,$6,$7 FROM ferrex.libraries WHERE id=$1",
            walk.library.0, walk.asked, walk.began, walk.result,
            walk.folders as i64, walk.inspected as i64, walk.problems as i64
        ).execute(&mut *tx).await?;
        sqlx::query!(
            "DELETE FROM ferrex.catalog_walks WHERE id IN
               (SELECT id FROM ferrex.catalog_walks WHERE library_id=$1
                ORDER BY finished DESC, id OFFSET 20)",
            walk.library.0
        )
        .execute(&mut *tx)
        .await?;
        if walk.result == "completed" {
            sqlx::query!(
                "UPDATE ferrex.libraries SET last_scan=now() WHERE id=$1",
                walk.library.0
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn due_sources(&self) -> Result<Vec<CatalogSource>> {
        let rows = sqlx::query!(
            "SELECT id,library_type,paths,watch_for_changes FROM ferrex.libraries l
             WHERE l.enabled AND l.auto_scan AND l.library_type IN ('music','mixed_video')
               AND NOT EXISTS (SELECT FROM ferrex.catalog_walks w
                 WHERE w.library_id=l.id AND w.finished >
                   now()-make_interval(mins => greatest(1,l.scan_interval_minutes)))
             ORDER BY last_scan NULLS FIRST, id"
        ).fetch_all(&self.pool).await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let family = LibraryFamily::from_code(&r.library_type)?;
                self.require_family(family).ok()?;
                Some(CatalogSource {
                    id: LibraryId(r.id),
                    family,
                    roots: r.paths.into_iter().map(PathBuf::from).collect(),
                    watch: r.watch_for_changes,
                })
            })
            .collect())
    }
}

impl PostgresCatalogRepository {
    pub async fn refresh_evidence(&self, id: LibraryId) -> Result<()> {
        sqlx::query!("UPDATE ferrex.catalog_assets SET probe_version=0 WHERE library_id=$1",id.0)
            .execute(&self.pool).await?;
        Ok(())
    }
}

impl PostgresCatalogRepository {
    /// Read the current enrollment before a manual lookup. A caller
    /// cannot enable scans or fetch artwork by changing a preview body.
    pub async fn anime_lookup(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
    ) -> Result<Option<AnimeLookup>> {
        if self.require_family(LibraryFamily::MixedVideo).is_err()
            || !corpus.permits_library(library)
        {
            return Ok(None);
        }
        Ok(sqlx::query_scalar!(
            "SELECT anime_lookup FROM ferrex.libraries
             WHERE id=$1 AND library_type='mixed_video' AND enabled
                AND ferrex.content_account_can_read_library($2,id)",
            library.0,
            corpus.account_id()
        )
        .fetch_optional(&self.pool)
        .await?
        .flatten()
        .as_deref()
        .and_then(AnimeLookup::from_code))
    }
}

impl PostgresCatalogRepository {
    /// Revalidate after waiting for a provider slot. An edit retires the
    /// generation, even if the same settings are selected again later.
    /// A manual picture request has no scan generation.
    pub async fn provider_request_allowed(
        &self,
        library: LibraryId,
        generation: Option<i64>,
        image: bool,
    ) -> Result<bool> {
        self.require_family(LibraryFamily::MixedVideo)?;
        Ok(sqlx::query_scalar!(
            r#"SELECT EXISTS(
                SELECT FROM ferrex.libraries l
                WHERE l.id=$1 AND l.library_type='mixed_video' AND l.enabled
                  AND (NOT $3 OR l.anime_lookup IN ('review_artwork','automatic_artwork'))
                  AND (($2::bigint IS NULL AND $3) OR (
                        l.anime_lookup IN ('automatic','automatic_artwork')
                        AND EXISTS(SELECT FROM ferrex.catalog_scans s
                             WHERE s.library_id=l.id AND s.generation=$2)))
            ) AS "allowed!""#,library.0,generation,image
        ).fetch_one(&self.pool).await?)
    }
}
