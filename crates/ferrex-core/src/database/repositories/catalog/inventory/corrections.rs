//! Land a reviewed selection in one transaction. The scanner always
//! saves the last good local evidence and reapplies only the edited fields.
use super::*;
use crate::domain::{
    scan::catalog::{LocalFields, VideoLink},
    server_changes::{Change, Target},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const REVIEW_LIMIT: usize = 50;

pub(super) fn patch_value(patch: &LocalCorrection) -> Result<Value> {
    let mut value = serde_json::to_value(patch)?;
    value
        .as_object_mut()
        .ok_or_else(invalid)?
        .retain(|_, v| !v.is_null());
    Ok(value)
}

pub(super) fn project(
    kind: ItemKind,
    fields: &mut LocalFields,
    patch: &LocalCorrection,
) -> Result<ItemKind> {
    if *patch == LocalCorrection::default() {
        return Ok(kind);
    }
    let mut projected = kind;
    if let Some(title) = &patch.title {
        fields.title = Some(title.trim().into());
    }
    let notes = fields.notes.as_mut().ok_or_else(invalid)?;
    if let Some(m) = &mut notes.music {
        if !patch.valid(LibraryFamily::Music) {
            return Err(invalid());
        }
        if let Some(value) = &patch.artist {
            m.artists = vec![value.trim().into()];
            m.artist_ids.clear();
            fields.creator = m.artists.first().cloned();
        }
        if let Some(value) = &patch.album_artist {
            m.album_artists = vec![value.trim().into()];
            m.album_artist_ids.clear();
        }
        if let Some(value) = &patch.collection {
            m.album = Some(value.trim().into());
            fields.album.clone_from(&m.album);
            m.release_id = None;
            m.release_group_id = None;
            m.release_track_id = None;
        }
        if patch.collection.is_some() || patch.album_artist.is_some() {
            fields.album_key = m.album.as_ref().map(|title| {
                format!(
                    "review:{}",
                    json!([
                        title.to_lowercase(),
                        m.album_artists,
                        m.edition,
                        m.catalog_number
                    ])
                )
            });
        }
        if let Some(value) = &patch.number {
            m.track = Some(value.parse().map_err(|_| invalid())?);
        }
        m.disc = patch.volume.or(m.disc);
        if let Some(release) = &patch.release {
            m.release_id = Some(release.release);
            m.release_group_id = release.group;
            m.recording_id = Some(release.recording);
            m.release_track_id = Some(release.track);
            (m.artist_ids, m.artists) = release.artists.iter().cloned().unzip();
            (m.album_artist_ids, m.album_artists) =
                release.album_artists.iter().cloned().unzip();
            m.year = release.year.or(m.year);
            if release.country.is_some() {
                m.country.clone_from(&release.country);
            }
            if release.catalog_number.is_some() {
                m.catalog_number.clone_from(&release.catalog_number);
            }
            fields.creator = m.artists.first().cloned();
            fields.album_key = Some(format!("mb:release:{}", release.release));
        }
        if let Some(recording) = &patch.recording {
            fields.video_link = Some(VideoLink {
                recording: recording.trim().to_owned(),
                same_timeline: patch.linked_timing.unwrap_or(false),
            });
        } else if let Some(timing) = patch.linked_timing {
            fields
                .video_link
                .as_mut()
                .ok_or_else(invalid)?
                .same_timeline = timing;
        }
    } else if let Some(a) = &mut notes.anime {
        if !patch.valid(LibraryFamily::MixedVideo) {
            return Err(invalid());
        }
        if let Some(scenes) = &patch.scenes {
            if !fields.episodes.is_empty() {
                return Err(invalid());
            }
            notes.markers.clone_from(scenes);
        }
        if let Some(value) = &patch.collection {
            a.series = Some(value.trim().into());
        }
        if let Some(value) = &patch.franchise {
            a.franchise =
                (!value.trim().is_empty()).then(|| value.trim().to_owned());
        }
        if let Some(matched) = patch.catalog_match {
            if patch
                .episode_key
                .as_deref()
                .or(a.episode_key.as_deref())
                .is_some_and(|key| key.trim() != matched.reference())
            {
                return Err(invalid());
            }
            a.catalog_match = Some(matched);
        }
        if let Some(key) = &patch.series_key {
            a.series_key = Some(key.trim().into());
        }
        if let Some(key) = &patch.episode_key {
            if a.episode_key.as_deref() != Some(key.trim()) {
                a.timeline = None;
                a.preferred_cut = false;
            }
            a.episode_key = Some(key.trim().into());
        }
        if let Some(name) = &patch.cut {
            a.cut = Some(name.trim().into());
        }
        if let Some(key) = &patch.timeline {
            a.timeline = Some(key.trim().into());
        }
        if let Some(flag) = patch.preferred_cut {
            a.preferred_cut = flag;
        }
        if (a.timeline.is_some() || a.preferred_cut) && a.episode_key.is_none()
        {
            return Err(invalid());
        }
        if a.synopsis.is_none() {
            a.synopsis.clone_from(&patch.synopsis);
        }
        if let Some(alias) = &patch.alias
            && !a.aliases.iter().any(|s| s == alias.trim())
        {
            if a.aliases.len() >= 64 {
                return Err(invalid());
            }
            a.aliases.push(alias.trim().into());
        }
        if let Some(data) = &patch.catalog_details {
            // Keep sidecar values and their order. Provider descriptions
            // are overlays, so Reset and Undo can remove them exactly.
            for name in &data.aliases {
                if a.aliases.len() < 64 && !a.aliases.contains(name) {
                    a.aliases.push(name.clone());
                }
            }
            if a.genres.is_empty() {
                a.genres.clone_from(&data.genres);
            }
            if a.studios.is_empty() {
                a.studios.clone_from(&data.studios);
            }
            if matches!(
                patch.catalog_match,
                Some(ReleaseMatch::TmdbMovie { .. })
            ) {
                if a.cast.is_empty() {
                    a.cast.clone_from(&data.cast);
                }
                if a.directors.is_empty() {
                    a.directors.clone_from(&data.directors);
                }
                if a.writers.is_empty() {
                    a.writers.clone_from(&data.writers);
                }
                a.released = a.released.or(data.premiered);
                a.year = a.year.or_else(|| {
                    a.released.and_then(|date| {
                        u16::try_from(chrono::Datelike::year(&date)).ok()
                    })
                });
            }
        }
        if patch.film == Some(true) {
            if patch.number.is_some()
                || patch.volume.is_some()
                || patch.absolute.is_some()
            {
                return Err(invalid());
            }
            projected = ItemKind::Movie;
            a.episode = None;
            a.season = None;
            a.absolute = None;
        } else if patch.film == Some(false) || patch.number.is_some() {
            projected = ItemKind::Episode;
        }
        if let Some(n) = &patch.number {
            a.episode = Some(n.clone());
        }
        if let Some(n) = &patch.absolute {
            a.absolute = Some(n.clone());
        }
        a.season = patch.volume.or(a.season);
        if let Some(optional) = patch.optional {
            a.optional = optional;
            if optional {
                a.order = None;
            }
        }
        a.order = patch.story.or(a.order);
        a.disc_order = patch.disc_order.or(a.disc_order);
        a.broadcast = patch.broadcast.or(a.broadcast);
        a.chronological = patch.chronological.or(a.chronological);
        a.released = patch.released.or(a.released);
        if (projected == ItemKind::Episode
            && (a.episode.is_none()
                || a.series.is_none() && a.franchise.is_none()))
            || (projected == ItemKind::Movie
                && (patch.volume.is_some() || patch.absolute.is_some()))
            || ([
                patch.story,
                patch.disc_order,
                patch.broadcast,
                patch.chronological,
            ]
            .iter()
            .any(Option::is_some)
                && a.series.is_none()
                && a.franchise.is_none())
        {
            return Err(invalid());
        }
    } else {
        return Err(invalid());
    }
    if serde_json::to_vec(notes)?.len() > MAX_NOTES_BYTES {
        return Err(invalid());
    }
    Ok(projected)
}

// Never apply the catalog description of a different assignment to
// the incoming evidence. Keep it as the current version until acceptance,
// and as the undo version after acceptance. Ordering, local cut choices,
// scene edits and art preferences are independent of the provider details.
pub(super) fn proposal_base(
    mut edit: LocalCorrection,
    pending: bool,
) -> LocalCorrection {
    if pending && edit.catalog_match.take().is_some() {
        edit.catalog_details = None;
        edit.title = None;
        edit.alias = None;
        edit.collection = None;
        edit.series_key = None;
        edit.synopsis = None;
        edit.number = None;
        edit.volume = None;
        edit.absolute = None;
        edit.released = None;
        edit.film = None;
    }
    edit
}

fn summary(kind: ItemKind, fields: &LocalFields, preferred: bool) -> String {
    let mut parts =
        vec![fields.title.as_deref().unwrap_or("Untitled").to_string()];
    if let Some(m) = fields.notes.as_ref().and_then(|n| n.music.as_ref()) {
        if m.video {
            parts.push("Video".into());
        }
        if !m.artists.is_empty() {
            parts.push(m.artists.join(", "));
        }
        if let Some(name) = &m.album {
            parts.push(name.clone());
        }
        if !m.album_artists.is_empty() {
            parts.push(format!("Album artist {}", m.album_artists.join(", ")));
        }
        if let Some(disc) = m.disc {
            parts.push(format!("Disc {disc}"));
        }
        if let Some(track) = m.track {
            parts.push(format!("Track {track}"));
        }
        if let Some(id) = m.release_id {
            parts.push(format!("Release {id}"));
        }
        if let Some(y) = m.year {
            parts.push(y.to_string());
        }
        if let Some(id) = m.catalog_number.as_ref() {
            parts.push(id.clone());
        }
        if let Some(link) = &fields.video_link {
            let timing = if link.same_timeline {
                "matching time"
            } else {
                "separate cut"
            };
            parts.push(format!("{} ({timing})", link.recording));
        }
    } else if let Some(a) = fields.notes.as_ref().and_then(|n| n.anime.as_ref())
    {
        let time = |ms: u64| {
            format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
        };
        for marker in fields.notes.iter().flat_map(|n| &n.markers) {
            let label = match marker.kind {
                MarkerKind::Opening => "Opening",
                MarkerKind::Ending => "Ending",
                MarkerKind::Recap => "Recap",
                MarkerKind::Preview => "Preview",
                MarkerKind::PostCredits => "After credits",
            };
            parts.push(format!(
                "{label} {}–{}",
                time(marker.start_ms),
                time(marker.end_ms)
            ));
        }
        if kind == ItemKind::Movie {
            parts.push("Film".into());
        }
        if let Some(name) = &a.series {
            parts.push(format!("Series {name}"));
        }
        if let Some(name) = &a.franchise {
            parts.push(format!("Franchise {name}"));
        }
        if let Some(matched) = a.catalog_match {
            parts.push(format!("Metadata {}", matched.reference()));
            if !a.genres.is_empty() {
                parts.push(a.genres.join(", "));
            }
            if !a.studios.is_empty() {
                parts.push(a.studios.join(", "));
            }
            if !a.cast.is_empty() {
                parts.push(format!(
                    "Cast {}",
                    a.cast
                        .iter()
                        .take(4)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
        for label in &fields.references {
            parts.push(format!("NFO {label}"));
        }
        if let Some(id) = &a.series_key {
            parts.push(id.clone());
        }
        if let Some(id) = &a.episode_key {
            parts.push(id.clone());
        }
        if let Some(name) = &a.cut {
            parts.push(format!("Cut {name}"));
        }
        if let Some(key) = &a.timeline {
            parts.push(format!("Same timeline {key}"));
        }
        if a.preferred_cut {
            parts.push("Preferred version".into());
        }
        if let Some(n) = &a.episode {
            parts.push(format!("S{} E{n}", a.season.unwrap_or(1)));
        }
        if let Some(n) = &a.absolute {
            parts.push(format!("Absolute {n}"));
        }
        if let Some(n) = a.order {
            parts.push(format!("Story {n}"));
        }
        if let Some(n) = a.broadcast {
            parts.push(format!("Broadcast {n}"));
        }
        if let Some(n) = a.disc_order {
            parts.push(format!("Disc order {n}"));
        }
        if let Some(n) = a.chronological {
            parts.push(format!("Chronological {n}"));
        }
        if let Some(date) = a.released {
            parts.push(date.to_string());
        }
        if a.optional {
            parts.push("Optional".into());
        }
        if !a.aliases.is_empty() {
            parts.push(a.aliases.join(", "));
        }
        if let Some(synopsis) = &a.synopsis {
            parts.push(synopsis.clone());
        }
    }
    if preferred {
        parts.push("Preferred cover".into());
    }
    parts.join(" · ")
}

impl PostgresCatalogRepository {
    pub(super) async fn remember_source(
        tx: &mut PgConnection,
        target: ItemRef,
        kind: ItemKind,
        fields: &LocalFields,
    ) -> Result<LocalCorrection> {
        let value = serde_json::to_value(fields)?;
        let updated = sqlx::query_scalar!(
            "INSERT INTO ferrex.catalog_review_sources AS r(library_id,item_id,input_kind,evidence)
             VALUES($1,$2,$3,$4)
             ON CONFLICT(library_id,item_id) DO UPDATE SET
                input_kind=excluded.input_kind,evidence=excluded.evidence,revision=r.revision+1
             WHERE (r.input_kind,r.evidence) IS DISTINCT FROM (excluded.input_kind,excluded.evidence)
             RETURNING correction",
            target.library.0,target.item.0,kind.code(),value
        ).fetch_optional(&mut *tx).await?;
        let correction = if let Some(value) = updated {
            value
        } else {
            sqlx::query_scalar!(
                "SELECT correction FROM ferrex.catalog_review_sources WHERE library_id=$1 AND item_id=$2",
                target.library.0,target.item.0
            ).fetch_one(&mut *tx).await?
        };
        Ok(serde_json::from_value(correction)?)
    }
}

impl PostgresCatalogRepository {
    /// A single revision mismatch aborts the entire selection, including
    /// relationship, credit and artwork changes. No files are written.
    pub async fn review_local(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ReviewLocalRequest,
    ) -> Result<LocalReviewPage> {
        let library = LibraryId(request.library);
        let mut tx = self.authorized(corpus, library).await?;
        let (_, family) = Self::snapshot_on(&mut tx, library).await?;
        if !matches!(family, LibraryFamily::Music | LibraryFamily::MixedVideo) {
            return Err(missing());
        }
        let name = sqlx::query_scalar!(
            "SELECT name FROM ferrex.libraries WHERE id=$1 AND enabled AND private_owner_id IS NULL",
            request.library
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let has_repairs = family == LibraryFamily::MixedVideo
            && sqlx::query_scalar!(
                r#"SELECT EXISTS(SELECT FROM ferrex.catalog_anime_repairs
                WHERE library_id=$1 AND missing_since IS NULL) AS "found!""#,
                request.library
            )
            .fetch_one(&mut *tx)
            .await?;
        let has_moves=family==LibraryFamily::Music && sqlx::query_scalar!(
            r#"SELECT EXISTS(SELECT FROM ferrex.catalog_audio_move_requests WHERE library_id=$1) AS "found!""#,request.library
        ).fetch_one(&mut *tx).await?;
        let mut selected = std::collections::BTreeMap::new();
        let mut change = None;
        let mut apply = false;
        let automatic_only =
            matches!(&request.action, ReviewLocal::Automatic { .. });
        let pending_only =
            matches!(&request.action, ReviewLocal::Awaiting { .. });
        let (filter, after, edited) = match &request.action {
            ReviewLocal::Moves { .. } | ReviewLocal::DecideMove { .. } => {
                if family != LibraryFamily::Music {
                    return Err(missing());
                }
                let response = self
                    .review_arrivals(&mut tx, corpus, request, &name, has_moves)
                    .await?;
                tx.commit().await?;
                return Ok(response);
            }
            ReviewLocal::Repairs { query, after }
            | ReviewLocal::Automatic { query, after }
            | ReviewLocal::Awaiting { query, after } => {
                if family != LibraryFamily::MixedVideo
                    || query.len() > 256
                    || query.chars().any(char::is_control)
                {
                    return Err(invalid());
                }
                (query.trim(), *after, false)
            }
            ReviewLocal::Find {
                query,
                after,
                edited,
            } => {
                if query.len() > 256 || query.chars().any(char::is_control) {
                    return Err(invalid());
                }
                (query.trim(), *after, *edited)
            }
            ReviewLocal::Revise {
                targets,
                revision,
                commit,
            } => {
                if !(1..=REVIEW_LIMIT).contains(&targets.len()) {
                    return Err(invalid());
                }
                for target in targets {
                    if target.id.is_nil()
                        || target.revision <= 0
                        || selected.insert(target.id, target.revision).is_some()
                    {
                        return Err(invalid());
                    }
                }
                if matches!(revision, LocalRevision::Retag { .. })
                    && (targets.len() != 1 || family != LibraryFamily::Music)
                {
                    return Err(invalid());
                }
                if let LocalRevision::Change(patch) = revision
                    && (!patch.valid(family)
                        || **patch == LocalCorrection::default()
                        || (targets.len() > 1
                            && (patch.title.is_some()
                                || patch.number.is_some()
                                || patch.absolute.is_some()
                                || patch.story.is_some()
                                || patch.disc_order.is_some()
                                || patch.chronological.is_some()
                                || patch.released.is_some()
                                || patch.broadcast.is_some()
                                || patch.scenes.is_some()
                                || patch.episode_key.is_some()
                                || patch.catalog_match.is_some()
                                || patch.timeline.is_some()
                                || patch.preferred_cut.is_some()
                                || patch.prefer_cover == Some(true))))
                {
                    return Err(invalid());
                }
                if matches!(
                    revision,
                    LocalRevision::Lookup
                        | LocalRevision::BrowseTmdb { .. }
                        | LocalRevision::CheckTmdb { .. }
                        | LocalRevision::DetectScenes
                ) {
                    return Err(invalid());
                }
                if let LocalRevision::Matched(items) = revision {
                    let mut seen = std::collections::HashSet::new();
                    if items.len() > targets.len()
                        || (*commit && items.len() != targets.len())
                        || items.iter().any(|entry| {
                            !selected.contains_key(&entry.id)
                                || !seen.insert(entry.id)
                                || !entry.fields.valid(family)
                                || entry.fields == LocalCorrection::default()
                                || entry.fields.prefer_cover.is_some()
                        })
                    {
                        return Err(invalid());
                    }
                }
                change = Some(revision);
                apply = *commit;
                ("", None, false)
            }
        };
        if matches!(request.action, ReviewLocal::Repairs { .. }) {
            use crate::api::types::catalog::{LocalRepair, RepairReason};
            let rows=sqlx::query!(r#"SELECT id AS "id!",relative_path AS "path!",issue AS "issue!"
                FROM ferrex.catalog_anime_repairs
                WHERE library_id=$1 AND missing_since IS NULL
                  AND ($2::uuid IS NULL OR id>$2) AND ($3::text='' OR strpos(lower(relative_path),lower($3))>0)
                ORDER BY id LIMIT $4"#,request.library,after,filter,REVIEW_LIMIT as i64+1
            ).fetch_all(&mut *tx).await?;
            let next =
                (rows.len() > REVIEW_LIMIT).then(|| rows[REVIEW_LIMIT - 1].id);
            let mut repairs = Vec::with_capacity(rows.len());
            for row in rows.into_iter().take(REVIEW_LIMIT) {
                repairs.push(LocalRepair {
                    filename: row.path,
                    reason: match row.issue.as_str() {
                        "probe_failed" => RepairReason::Probe,
                        "invalid_metadata" => RepairReason::Metadata,
                        "family_mismatch" => RepairReason::Format,
                        "replacement_pending" => RepairReason::Replacement,
                        _ => return Err(invalid()),
                    },
                });
            }
            tx.commit().await?;
            return Ok(LocalReviewPage {
                library: request.library,
                automatic_filter: true,
                has_repairs,
                has_moves,
                moves: Vec::new(),
                entries: Vec::new(),
                repairs,
                next,
                applied: false,
                source: None,
                suggestions: Vec::new(),
                choices: Vec::new(),
                tmdb_issue: None,
            });
        }
        let ids: Vec<_> = selected.keys().copied().collect();
        let rows = sqlx::query!(
            r#"SELECT r.item_id AS "item_id!",r.revision AS "revision!",r.input_kind AS "input_kind!",
                     r.evidence AS "evidence!",r.correction AS "correction!",r.previous,
                     a.relative_path,a.duration_ms,r.title_pinned AS "title_pinned!",
                     r.pending_audio->>'label' AS "incoming?",r.retain_audio AS "retain_audio!",
                     coalesce(n.notes#>>'{anime,catalog_match,source}' IN ('tmdb_episode','tmdb_movie'),false) AS "progress_match!",
                     EXISTS(SELECT FROM ferrex.reviewed_watch_versions x
                         WHERE x.library_id=r.library_id AND x.item_id=r.item_id) AS "joined!",
                     scan.verified_with_id AS "verified_with_id?",pending.lookup_issue AS "issue?",r.has_cover AS "has_cover!",r.pending AS "pending!",r.published AS "published?",r.published_kind AS "published_kind?"
                 FROM ferrex.catalog_review_queue r
                 JOIN ferrex.catalog_assets a ON a.library_id=r.library_id AND a.id=r.asset_id
                 LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=r.library_id AND n.item_id=r.item_id
                 LEFT JOIN ferrex.catalog_review_sources scan ON NOT r.pending
                    AND scan.library_id=r.library_id AND scan.item_id=r.item_id AND scan.verified_with_id IS NOT NULL
                 LEFT JOIN ferrex.catalog_anime_proposals pending ON r.pending AND pending.library_id=r.library_id
                           AND pending.asset_id=r.asset_id AND pending.item_id=r.item_id
                WHERE r.library_id=$1 AND ($2::uuid IS NULL OR r.item_id>$2)
                  AND (cardinality($3::uuid[])=0 OR r.item_id=ANY($3))
                  AND (NOT $4 OR (r.correction<>'{}'::jsonb AND scan.verified_with_id IS NULL))
                   AND (NOT $7 OR r.pending) AND (NOT $8 OR scan.verified_with_id IS NOT NULL)
                  AND ($5::text='' OR strpos(lower(r.title),lower($5))>0
                        OR (r.pending AND strpos(lower(r.evidence->'notes'->'anime'->>'series'),lower($5))>0)
                        OR (r.pending_audio IS NOT NULL AND
                             (strpos(lower(r.pending_audio->>'label'),lower($5))>0 OR lower($5)='changed file'))
                        OR strpos(lower(n.search_text),lower($5))>0 OR strpos(lower(a.relative_path),lower($5))>0)
                ORDER BY r.item_id LIMIT $6"#,
            request.library,after,&ids,edited,filter,REVIEW_LIMIT as i64+1,pending_only,automatic_only
        ).fetch_all(&mut *tx).await?;
        if apply
            && rows.iter().any(|row| row.pending)
            && rows.iter().any(|row| !row.pending)
        {
            // Editing a previously published title must not sweep new files
            // into the library with the same command.
            return Err(conflict());
        }
        if change.is_some() && rows.len() != selected.len() {
            return Err(conflict());
        }
        let next = if rows.len() > REVIEW_LIMIT {
            Some(rows[REVIEW_LIMIT - 1].item_id)
        } else {
            None
        };
        let mut entries = Vec::new();
        for row in rows.into_iter().take(REVIEW_LIMIT) {
            let target = ItemRef {
                library,
                item: ItemId(row.item_id),
            };
            let original =
                ItemKind::from_code(&row.input_kind).ok_or_else(invalid)?;
            let input: LocalFields = serde_json::from_value(row.evidence)?;
            let scanned = summary(original, &input, false);
            let old: LocalCorrection = serde_json::from_value(row.correction)?;
            let mut fields = input.clone();
            let incoming = proposal_base(old.clone(), row.pending);
            let current_kind = project(original, &mut fields, &incoming)?;
            let mut entry = ReviewedLocal {
                target: ReviewVersion {
                    id: row.item_id,
                    revision: row.revision,
                },
                filename: row.relative_path,
                scanned,
                current: summary(
                    current_kind,
                    &fields,
                    old.prefer_cover.unwrap_or_default(),
                ),
                proposed: None,
                corrected: old != LocalCorrection::default(),
                verified_with_id: row.verified_with_id,
                progress_match: row.progress_match,
                joined: row.joined,
                awaiting_review: row.pending,
                lookup_issue: row
                    .issue
                    .map(serde_json::from_value)
                    .transpose()?,
                undo: row.previous.is_some(),
                has_cover: row.has_cover,
                retain_audio: row.incoming.as_ref().map(|_| row.retain_audio),
            };
            if let (Some(value), Some(code)) =
                (row.published, row.published_kind)
            {
                let mut prior: LocalFields = serde_json::from_value(value)?;
                let prior_kind = project(
                    ItemKind::from_code(&code).ok_or_else(invalid)?,
                    &mut prior,
                    &old,
                )?;
                entry.current = format!(
                    "Published · {} · New match awaiting review",
                    summary(
                        prior_kind,
                        &prior,
                        old.prefer_cover.unwrap_or_default()
                    )
                );
            } else if row.pending {
                entry.current = format!("Awaiting review · {}", entry.current);
            }
            if let Some(revision) = change {
                if (row.pending
                    && (!matches!(
                        revision,
                        LocalRevision::Publish
                            | LocalRevision::Change(_)
                            | LocalRevision::Matched(_)
                    ) || family != LibraryFamily::MixedVideo))
                    || (!row.pending
                        && matches!(revision, LocalRevision::Publish))
                {
                    return Err(conflict());
                }
                if selected.get(&row.item_id) != Some(&row.revision) {
                    return Err(conflict());
                }
                if let LocalRevision::Retag { keep } = revision {
                    let incoming = row.incoming.ok_or_else(conflict)?;
                    let description = if *keep {
                        format!(
                            "Use {incoming} on the next scan. This keeps favorites, playlists and listening history. Apply only if it is the same recording."
                        )
                    } else {
                        format!(
                            "Cancel confirmation for {incoming}. Keep the track unavailable."
                        )
                    };
                    if apply {
                        entry.target.revision=sqlx::query_scalar!(
                            "UPDATE ferrex.catalog_review_sources SET retain_audio=$4,revision=revision+1
                              WHERE library_id=$1 AND item_id=$2 AND revision=$3 AND pending_audio IS NOT NULL
                              RETURNING revision",
                            request.library,row.item_id,row.revision,*keep
                        ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
                        entry.retain_audio = Some(*keep);
                    } else {
                        entry.proposed = Some(description);
                    }
                    entries.push(entry);
                    continue;
                }
                let patch = match revision {
                    LocalRevision::Retag { .. }
                    | LocalRevision::Lookup
                    | LocalRevision::CheckTmdb { .. }
                    | LocalRevision::BrowseTmdb { .. }
                    | LocalRevision::DetectScenes => {
                        return Err(invalid());
                    }
                    LocalRevision::Change(_) | LocalRevision::Matched(_) => {
                        let patch = match revision {
                            LocalRevision::Change(patch) => patch.as_ref(),
                            LocalRevision::Matched(items) => {
                                let Some(item) =
                                    items.iter().find(|e| e.id == row.item_id)
                                else {
                                    entry.proposed = Some(
                                        "No verified match. Unchanged.".into(),
                                    );
                                    entries.push(entry);
                                    continue;
                                };
                                &item.fields
                            }
                            _ => return Err(invalid()),
                        };
                        let mut now = incoming.clone();
                        now.merge(patch);
                        if patch.film == Some(true) {
                            now.number = None;
                            now.volume = None;
                            now.absolute = None;
                        } else if patch.number.is_some() {
                            now.film = Some(false);
                        }
                        if patch.optional == Some(true) {
                            now.story = None;
                        }
                        if patch.story.is_some() {
                            now.optional = Some(false);
                        }
                        if patch.recording.is_some()
                            && patch.linked_timing.is_none()
                        {
                            now.linked_timing = Some(false);
                        }
                        now
                    }
                    LocalRevision::Undo => serde_json::from_value(
                        row.previous.ok_or_else(conflict)?,
                    )?,
                    LocalRevision::Reset => LocalCorrection::default(),
                    LocalRevision::Publish => incoming,
                };
                if (patch.catalog_match!=old.catalog_match || patch.episode_key!=old.episode_key
                    || patch.film!=old.film || patch.series_key!=old.series_key)
                    && sqlx::query_scalar!(r#"SELECT EXISTS(SELECT FROM ferrex.reviewed_watch_versions
                       WHERE library_id=$1 AND item_id=$2) AS "merged!""#,request.library,row.item_id)
                       .fetch_one(&mut *tx).await?{
                    return Err(MediaError::Conflict("separate_watch_history_first".into()));
                }
                if patch.scenes != old.scenes
                    && patch.scenes.as_ref().is_some_and(|v| {
                        v.iter().any(|m| {
                            i64::try_from(m.end_ms).map_or(true, |end| {
                                end > row.duration_ms.unwrap_or(0)
                            })
                        })
                    })
                {
                    return Err(invalid());
                }
                if (row.title_pinned && patch.title != old.title)
                    || (patch.prefer_cover == Some(true)
                        && old.prefer_cover != Some(true)
                        && !row.has_cover)
                {
                    return Err(conflict());
                }
                let mut fields = input;
                let kind = project(original, &mut fields, &patch)?;
                if let Some(a) =
                    fields.notes.as_ref().and_then(|n| n.anime.as_ref())
                {
                    if let Some(proof) = a.catalog_match
                        && matches!(proof, ReleaseMatch::TmdbMovie { .. })
                            != (kind == ItemKind::Movie)
                    {
                        return Err(invalid());
                    }
                    // An edited sidecar can change the identity even when
                    // a manual overlay was left untouched.
                    let blocked=sqlx::query_scalar!(r#"SELECT EXISTS(
                        SELECT FROM ferrex.reviewed_watch_versions l
                        LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=l.library_id AND n.item_id=l.item_id
                        WHERE l.library_id=$1 AND (
                            (l.item_id=$2 AND (l.cut_key IS DISTINCT FROM $3::text
                               OR n.notes#>'{anime,catalog_match}' IS DISTINCT FROM $4::jsonb
                               OR $5::boolean))
                            OR (l.cut_key=$3 AND l.primary_item<>$2 AND NOT EXISTS (
                              SELECT FROM ferrex.reviewed_watch_versions own
                               WHERE own.library_id=$1 AND own.item_id=$2 AND own.cut_key=l.cut_key
                            ))
                        )) AS "blocked!""#,request.library,row.item_id,a.episode_key.as_deref(),
                          a.catalog_match.map(serde_json::to_value).transpose()?,row.pending)
                        .fetch_one(&mut *tx).await?;
                    if blocked {
                        return Err(MediaError::Conflict(
                            "separate_watch_history_first".into(),
                        ));
                    }
                }
                let proposed = summary(
                    kind,
                    &fields,
                    patch.prefer_cover.unwrap_or_default(),
                );
                if !apply {
                    entry.proposed = Some(if row.pending {
                        format!("Publish · {proposed}")
                    } else {
                        proposed
                    });
                } else if row.pending || old != patch {
                    if row.pending {
                        Self::publish_proposal(&mut tx, target, row.revision)
                            .await?;
                        entry.awaiting_review = false;
                        entry.lookup_issue = None;
                    }
                    let correction = patch_value(&patch)?;
                    let preferred = patch.prefer_cover == Some(true);
                    let updated = sqlx::query_scalar!(
                        "UPDATE ferrex.catalog_review_sources SET verified_with_id=NULL,previous=CASE WHEN correction<>$4 THEN correction ELSE previous END,correction=$4,revision=revision+1,
                            preferred_at=CASE WHEN $5 THEN coalesce(preferred_at,now()) ELSE NULL END
                          WHERE library_id=$1 AND item_id=$2 AND revision=$3 RETURNING revision",
                        request.library,row.item_id,row.revision,correction,preferred
                    ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
                    sqlx::query!(
                        "UPDATE ferrex.catalog_items SET kind=$3,title=CASE WHEN title_pinned THEN title ELSE $4 END
                          WHERE library_id=$1 AND id=$2",
                        request.library,row.item_id,kind.code(),fields.title.as_deref().unwrap_or("Untitled")
                    ).execute(&mut *tx).await?;
                    let key = format!(
                        "{:x}",
                        Sha256::digest(serde_json::to_vec(&fields)?)
                    );
                    sqlx::query!(
                        "UPDATE ferrex.catalog_local_bindings SET metadata_key=$3,album=$4
                          WHERE library_id=$1 AND item_id=$2",
                        request.library,row.item_id,key,fields.album.as_deref()
                    ).execute(&mut *tx).await?;
                    if family == LibraryFamily::MixedVideo {
                        Self::provider_images(&mut tx, target).await?;
                    }
                    Self::organize(
                        &mut tx,
                        target,
                        kind,
                        &fields,
                        fields.notes.as_ref().ok_or_else(invalid)?,
                    )
                    .await?;
                    entry.target.revision = updated;
                    entry.current = proposed;
                    entry.progress_match = matches!(
                        patch.catalog_match,
                        Some(
                            ReleaseMatch::TmdbEpisode { .. }
                                | ReleaseMatch::TmdbMovie { .. }
                        )
                    );
                    entry.corrected = patch != LocalCorrection::default();
                    entry.verified_with_id = None;
                    entry.undo |= patch != old;
                }
            }
            entries.push(entry);
        }
        if apply {
            while Self::refresh_groups(&mut tx, library).await? {}
            let count = entries.len();
            self.author
                .with_account(Some(corpus.account_id()))
                .record(
                    &mut *tx,
                    Change::new(
                        "library.review",
                        Target::library(library, &name),
                        format!("Reviewed {count} local items in {name}"),
                    )
                    .after(json!({"items":ids})),
                )
                .await?;
        }
        tx.commit().await?;
        Ok(LocalReviewPage {
            has_moves,
            moves: Vec::new(),
            automatic_filter: family == LibraryFamily::MixedVideo,
            has_repairs,
            repairs: Vec::new(),
            library: request.library,
            entries,
            next,
            applied: apply,
            source: None,
            suggestions: Vec::new(),
            choices: Vec::new(),
            tmdb_issue: None,
        })
    }
}

/// Source facts for a single, explicitly requested metadata preview.
/// Relative paths are for configured providers only. Never serialize this row.
pub struct ReviewInput {
    pub target: ReviewVersion,
    pub family: LibraryFamily,
    pub root: String,
    pub relative: String,
    pub bytes: u64,
    pub music: Option<MusicTags>,
    /// Single-episode candidates without existing scene edits.
    pub anime: Option<AnimeTags>,
    /// Projected release details for catalog checks, including films.
    /// Combined files require an explicit mapping instead.
    pub release: Option<AnimeTags>,
    pub duration_ms: u64,
    pub modified_ns: i64,
    pub file_key: Option<String>,
    pub pinned: bool,
}

impl PostgresCatalogRepository {
    /// The transaction is released before any provider I/O. The preview
    /// and subsequent commit independently recheck authority and revision.
    pub async fn review_inputs(
        &self,
        corpus: &AuthorizedCorpus,
        library: Uuid,
        targets: &[ReviewVersion],
    ) -> Result<Vec<ReviewInput>> {
        if !(1..=REVIEW_LIMIT).contains(&targets.len()) {
            return Err(invalid());
        }
        let mut tx = self.authorized(corpus, LibraryId(library)).await?;
        let (_, family) =
            Self::snapshot_on(&mut tx, LibraryId(library)).await?;
        if !matches!(family, LibraryFamily::Music | LibraryFamily::MixedVideo) {
            return Err(invalid());
        }
        let ids = targets.iter().map(|t| t.id).collect::<Vec<_>>();
        let rows=sqlx::query!(
             r#"SELECT r.item_id AS "item_id!",r.revision AS "revision!",r.evidence AS "evidence!",
                       r.correction AS "correction!",r.pending AS "pending!",r.input_kind AS "input_kind!",a.root_path,a.relative_path,
                       a.byte_len,a.duration_ms,a.modified_ns,a.file_key,r.title_pinned AS "title_pinned!"
               FROM ferrex.catalog_review_queue r
               JOIN ferrex.catalog_assets a ON a.library_id=r.library_id AND a.id=r.asset_id AND a.available
               JOIN ferrex.libraries l ON l.id=r.library_id AND l.enabled AND l.private_owner_id IS NULL
              WHERE r.library_id=$1 AND r.item_id=ANY($2)
              ORDER BY r.item_id"#, library, &ids
        ).fetch_all(&mut *tx).await?;
        if rows.len() != targets.len() {
            return Err(conflict());
        }
        let mut result = Vec::new();
        for row in rows {
            let target = ReviewVersion {
                id: row.item_id,
                revision: row.revision,
            };
            if !targets.contains(&target) {
                return Err(conflict());
            }
            let mut values: LocalFields = serde_json::from_value(row.evidence)?;
            let kind =
                ItemKind::from_code(&row.input_kind).ok_or_else(invalid)?;
            let edits = proposal_base(
                serde_json::from_value(row.correction)?,
                row.pending,
            );
            let release = if family == LibraryFamily::MixedVideo
                && values.episodes.is_empty()
            {
                project(kind, &mut values, &edits)?;
                values.notes.as_ref().and_then(|notes| notes.anime.clone())
            } else {
                None
            };
            let anime = release
                .as_ref()
                .filter(|anime| {
                    anime.episode.is_some()
                        && edits.scenes.is_none()
                        && values
                            .notes
                            .as_ref()
                            .is_some_and(|notes| notes.markers.is_empty())
                })
                .cloned();
            result.push(ReviewInput {
                target,
                family,
                root: row.root_path,
                relative: row.relative_path,
                bytes: row.byte_len as u64,
                music: values.notes.and_then(|n| n.music),
                anime,
                release,
                duration_ms: row
                    .duration_ms
                    .and_then(|n| n.try_into().ok())
                    .unwrap_or(0),
                modified_ns: row.modified_ns,
                file_key: row.file_key,
                pinned: row.title_pinned,
            });
        }
        tx.commit().await?;
        Ok(result)
    }
}
