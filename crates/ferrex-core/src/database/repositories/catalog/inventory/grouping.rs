//! Publish grouping, credits and viewer metadata with the asset binding.
//! No provider, file stat or controller is consulted while the lock is held.
use super::*;
use crate::domain::scan::catalog::LocalFields;
use serde_json::json;
use sha2::{Digest, Sha256};

fn key(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn episode_sort(label: &str) -> String {
    let first = label.split('-').next().unwrap_or_default();
    let digits = first.trim_start_matches(|c: char| !c.is_ascii_digit());
    let (number, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let number = number.parse::<u32>().unwrap_or(u32::MAX);
    format!("{number:010}.{fraction:0<3} {label}")
}

fn searchable(notes: &MediaNotes) -> String {
    let mut fields = Vec::new();
    if let Some(m) = &notes.music {
        for track in &m.cue_tracks {
            fields.push(track.title.as_str());
            fields.extend(track.performer.as_deref());
        }
        for names in [
            &m.artists,
            &m.album_artists,
            &m.composers,
            &m.performers,
            &m.conductors,
            &m.genres,
        ] {
            fields.extend(names.iter().map(String::as_str));
        }
        for tag in [
            &m.album,
            &m.work,
            &m.movement,
            &m.label,
            &m.catalog_number,
            &m.edition,
        ] {
            fields.extend(tag.as_deref());
        }
    }
    if let Some(a) = &notes.anime {
        fields.extend(a.series.as_deref());
        fields.extend(a.franchise.as_deref());
        fields.extend(a.episode.as_deref());
        fields.extend(a.absolute.as_deref());
        fields.extend(a.format.as_deref());
        for names in [
            &a.aliases,
            &a.studios,
            &a.languages,
            &a.subtitles,
            &a.cast,
            &a.directors,
            &a.writers,
            &a.genres,
        ] {
            fields.extend(names.iter().map(String::as_str));
        }
    }
    let mut terms = fields.join(" ");
    if let Some(a) = &notes.anime {
        if let (Some(date), Some(season)) = (a.released, a.release_season()) {
            terms.push_str(&format!(" {season} {date}"));
        }
        if let Some(year) = a.year {
            terms.push_str(&format!(" {year}"));
        }
    }
    terms
}

impl PostgresCatalogRepository {
    async fn group(
        tx: &mut PgConnection,
        library: LibraryId,
        kind: ItemKind,
        identity: &str,
        title: &str,
    ) -> Result<ItemRef> {
        let group = key(&format!("{}:{identity}", kind.code()));
        let known = sqlx::query_scalar!(
            "SELECT item_id FROM ferrex.catalog_groups WHERE library_id=$1 AND group_key=$2",
            library.0, &group
        ).fetch_optional(&mut *tx).await?;
        let item = if let Some(id) = known {
            // The deterministic summary chooses the album/show title.
            // A differently cased file discovered last must not rename it.
            if !matches!(
                kind,
                ItemKind::Release | ItemKind::Series | ItemKind::Franchise
            ) {
                sqlx::query!(
                    "UPDATE ferrex.catalog_items SET title=$3
                     WHERE library_id=$1 AND id=$2 AND NOT title_pinned AND title<>$3",
                    library.0, id, title
                ).execute(&mut *tx).await?;
            }
            ItemId(id)
        } else {
            let family = if kind.family() == LibraryFamily::Music {
                LibraryFamily::Music
            } else {
                LibraryFamily::MixedVideo
            };
            let item = ItemId::generate();
            sqlx::query!(
                "INSERT INTO ferrex.catalog_items(library_id,id,kind,family,title)
                 VALUES ($1,$2,$3,$4,$5)",
                library.0,item.0,kind.code(),family.code(),title
            ).execute(&mut *tx).await?;
            sqlx::query!(
                "INSERT INTO ferrex.catalog_groups(library_id,item_id,group_key) VALUES ($1,$2,$3)",
                library.0,item.0,group
            ).execute(&mut *tx).await?;
            item
        };
        Ok(ItemRef { library, item })
    }

    async fn place(
        tx: &mut PgConnection,
        parent: ItemRef,
        child: ItemRef,
        scheme: &str,
        sort: &str,
    ) -> Result<()> {
        if parent.library != child.library {
            return Err(invalid());
        }
        sqlx::query_scalar!(
            "SELECT ferrex.catalog_order_child($1,$2,$3,$4,$5)",
            parent.library.0,
            parent.item.0,
            child.item.0,
            scheme,
            sort
        )
        .fetch_one(&mut *tx)
        .await?;
        Ok(())
    }

    pub(super) async fn save_notes(
        tx: &mut PgConnection,
        item: ItemRef,
        notes: &MediaNotes,
        link: Option<String>,
        verified: bool,
    ) -> Result<bool> {
        let value = serde_json::to_value(notes)?;
        let terms = searchable(notes);
        let saved = sqlx::query!(
            "INSERT INTO ferrex.catalog_media_notes AS n
                  (library_id,item_id,notes,search_text,link_key,verified_timeline)
             VALUES ($1,$2,$3,$4,$5,$6)
             ON CONFLICT(library_id,item_id) DO UPDATE SET notes=excluded.notes,
                search_text=excluded.search_text,link_key=excluded.link_key,
                verified_timeline=excluded.verified_timeline
             WHERE (n.notes,n.search_text,n.link_key,n.verified_timeline)
                IS DISTINCT FROM (excluded.notes,excluded.search_text,excluded.link_key,excluded.verified_timeline)",
            item.library.0,item.item.0,value,terms,link,verified
        ).execute(&mut *tx).await?;
        Ok(saved.rows_affected() > 0)
    }

    pub(super) async fn local_credits(
        tx: &mut PgConnection,
        item: ItemRef,
        credits: Vec<serde_json::Value>,
    ) -> Result<()> {
        let values = serde_json::Value::Array(credits);
        sqlx::query!(
            "DELETE FROM ferrex.catalog_credits AS c
              WHERE c.library_id=$1 AND c.item_id=$2 AND c.provenance='local'
                AND c.role<>'creator' AND NOT EXISTS (
                    SELECT FROM jsonb_to_recordset($3) AS s(role text,position integer)
                     WHERE s.role=c.role AND s.position=c.position)",
            item.library.0,item.item.0,&values
        ).execute(&mut *tx).await?;
        sqlx::query!(
            "INSERT INTO ferrex.catalog_credits AS c
                (library_id,item_id,role,position,credited_as,contributor_key,provenance)
             SELECT $1,$2,s.role,s.position,s.name,s.identity,'local'
             FROM jsonb_to_recordset($3) AS s(role text,position integer,name text,identity text)
             ON CONFLICT(library_id,item_id,role,position) DO UPDATE SET
               credited_as=excluded.credited_as,contributor_key=excluded.contributor_key
             WHERE c.provenance='local' AND (c.credited_as,c.contributor_key)
                   IS DISTINCT FROM (excluded.credited_as,excluded.contributor_key)",
            item.library.0,item.item.0,values
        ).execute(&mut *tx).await?;
        Ok(())
    }

    pub(super) async fn song_credits(
        tx: &mut PgConnection,
        item: ItemRef,
        music: &MusicTags,
        album: bool,
    ) -> Result<()> {
        let mut credits = Vec::new();
        for (role, names, ids) in [
            (
                "album_artist",
                &music.album_artists,
                Some(&music.album_artist_ids),
            ),
            ("artist", &music.artists, Some(&music.artist_ids)),
            ("composer", &music.composers, None),
            ("conductor", &music.conductors, None),
            ("performer", &music.performers, None),
        ] {
            if album
                && !matches!(role, "album_artist" | "composer" | "conductor")
            {
                continue;
            }
            for (n, name) in names.iter().enumerate() {
                let id = ids
                    .filter(|ids| ids.len() == names.len())
                    .and_then(|ids| ids.get(n));
                credits.push(
                    json!({"role":role,"position":n,"name":name,"identity":id}),
                );
            }
        }
        Self::local_credits(tx, item, credits).await?;
        let mut aliases = Vec::new();
        for (entity, id) in [
            ("release", music.release_id),
            ("release_group", music.release_group_id),
            ("recording", music.recording_id.filter(|_| !album)),
            ("track", music.release_track_id.filter(|_| !album)),
        ] {
            if let Some(id) = id {
                aliases.push(json!({"entity":entity,"identifier":id}));
            }
        }
        let aliases = serde_json::Value::Array(aliases);
        sqlx::query!(
            "DELETE FROM ferrex.catalog_aliases WHERE library_id=$1 AND item_id=$2
             AND provenance='tags' AND provider='musicbrainz' AND NOT EXISTS
               (SELECT FROM jsonb_to_recordset($3) AS t(entity text,identifier text)
                WHERE t.entity=catalog_aliases.entity AND t.identifier=catalog_aliases.external_id)",
            item.library.0,item.item.0,&aliases
        ).execute(&mut *tx).await?;
        sqlx::query!(
            "INSERT INTO ferrex.catalog_aliases(library_id,item_id,provider,entity,external_id,provenance)
             SELECT $1,$2,'musicbrainz',s.entity,s.identifier,'tags'
               FROM jsonb_to_recordset($3) AS s(entity text, identifier text) ON CONFLICT DO NOTHING",
            item.library.0,item.item.0,aliases
        ).execute(&mut *tx).await?;
        Ok(())
    }

    async fn inherit_cover(
        tx: &mut PgConnection,
        parent: ItemRef,
    ) -> Result<()> {
        sqlx::query!(
            "INSERT INTO ferrex.catalog_artwork AS cover
                (library_id,item_id,slot,revision,provenance,fingerprint,jpeg,width,height,picture)
             SELECT i.library_id,i.id,'cover',i.revision,'local:member',a.fingerprint,a.jpeg,a.width,a.height,a.picture
               FROM ferrex.catalog_items i JOIN ferrex.catalog_placements p
                 ON p.library_id=i.library_id AND p.parent_id=i.id
               JOIN ferrex.catalog_artwork a ON a.library_id=p.library_id AND a.item_id=p.child_id AND a.slot='cover'
               LEFT JOIN ferrex.catalog_review_sources r ON r.library_id=p.library_id AND r.item_id=p.child_id
              WHERE i.library_id=$1 AND i.id=$2 AND p.local_sort IS NOT NULL
              ORDER BY r.preferred_at DESC NULLS LAST,(a.provenance='tmdb:catalog'),p.scheme,p.position,p.id LIMIT 1
             ON CONFLICT(library_id,item_id,slot) DO UPDATE SET
                fingerprint=excluded.fingerprint,jpeg=excluded.jpeg,picture=excluded.picture,width=excluded.width,height=excluded.height,
                revision=greatest(cover.revision+1,excluded.revision)
             WHERE NOT cover.pinned AND cover.provenance='local:member' AND cover.fingerprint<>excluded.fingerprint",
            parent.library.0,parent.item.0
        ).execute(&mut *tx).await?;
        sqlx::query!(
            "DELETE FROM ferrex.catalog_artwork c
              WHERE c.library_id=$1 AND c.item_id=$2 AND c.slot='cover'
                AND NOT c.pinned AND c.provenance='local:member'
                AND NOT EXISTS (
                    SELECT FROM ferrex.catalog_placements p JOIN ferrex.catalog_artwork a
                      ON a.library_id=p.library_id AND a.item_id=p.child_id AND a.slot='cover'
                     WHERE p.library_id=c.library_id AND p.parent_id=c.item_id AND p.local_sort IS NOT NULL)",
            parent.library.0,parent.item.0
        ).execute(&mut *tx).await?;
        Ok(())
    }

    pub(super) async fn organize_one(
        tx: &mut PgConnection,
        item: ItemRef,
        kind: ItemKind,
        fields: &LocalFields,
        notes: &MediaNotes,
    ) -> Result<()> {
        let link = fields
            .video_link
            .as_ref()
            .map(|v| key(&format!("local:{}", v.recording)))
            .or_else(|| {
                notes
                    .music
                    .as_ref()?
                    .recording_id
                    .map(|id| key(&format!("recording:{id}")))
            });
        Self::save_notes(
            tx,
            item,
            notes,
            link,
            fields.video_link.as_ref().is_some_and(|v| v.same_timeline),
        )
        .await?;
        if matches!(kind, ItemKind::Movie | ItemKind::Episode) {
            sqlx::query!("DELETE FROM ferrex.catalog_soundtracks WHERE library_id=$1 AND item_id=$2",
                item.library.0,item.item.0).execute(&mut *tx).await?;
            for (ordinal, theme) in fields.themes.iter().enumerate() {
                let recording = key(&format!("local:{}", theme.recording));
                sqlx::query!(
                    "INSERT INTO ferrex.catalog_soundtracks(library_id,item_id,ordinal,role,recording,release_track_id)
                        VALUES ($1,$2,$3,$4,$5,$6)",
                    item.library.0,item.item.0,ordinal as i16,theme.role,recording,theme.release_track_id
                ).execute(&mut *tx).await?;
            }
        }
        let title = fields.title.as_deref().unwrap_or_default();
        let mut parents = Vec::new();
        let mut summaries = Vec::new();
        if let Some(music) = &notes.music {
            Self::song_credits(tx, item, music, false).await?;
            if !fields.folders.is_empty() {
                let prefixes = serde_json::to_value(&fields.folders)?;
                let folder = sqlx::query_scalar!(
                    r#"SELECT ferrex.catalog_music_folder($1,$2) AS "id!""#,
                    item.library.0,
                    prefixes
                )
                .fetch_one(&mut *tx)
                .await?;
                let parent = ItemRef {
                    library: item.library,
                    item: ItemId(folder),
                };
                let scheme = if music.video { "music_videos" } else { "songs" };
                let sort = format!(
                    "{:05}:{:05}:{}",
                    music.disc.unwrap_or(1),
                    music.track.unwrap_or(u16::MAX),
                    title.to_lowercase()
                );
                Self::place(tx, parent, item, scheme, &sort).await?;
                parents.push((parent, scheme));
            }
            let mut release_item = None;
            if let (Some(album), Some(identity)) =
                (&music.album, &fields.album_key)
            {
                let parent = Self::group(
                    tx,
                    item.library,
                    ItemKind::Release,
                    identity,
                    album,
                )
                .await?;
                summaries.push(parent.item.0);
                let scheme = if music.video { "videos" } else { "album" };
                let sort = format!(
                    "{:05}:{:05}:{}",
                    music.disc.unwrap_or(1),
                    music.track.unwrap_or(u16::MAX),
                    title.to_lowercase()
                );
                Self::place(tx, parent, item, scheme, &sort).await?;
                parents.push((parent, scheme));
                // Album and artist artwork is published by the summary batch.
                release_item = Some((parent, album));
            }
            let mut facets = std::collections::BTreeSet::new();
            let mut artists = music.album_artists.clone();
            if music.compilation && artists.is_empty() {
                artists.push("Various Artists".into());
            }
            for (kind, names, ids) in [
                (ItemKind::Artist, &artists, Some(&music.album_artist_ids)),
                (ItemKind::Artist, &music.artists, Some(&music.artist_ids)),
                (ItemKind::Genre, &music.genres, None),
            ] {
                for (index, name) in names.iter().enumerate() {
                    let identity = ids
                        .filter(|keys| keys.len() == names.len())
                        .and_then(|keys| keys.get(index))
                        .map_or_else(
                            || format!("name:{}", name.to_lowercase()),
                            |id| format!("mb:{id}"),
                        );
                    if !facets.insert((kind.code(), identity.clone())) {
                        continue;
                    }
                    let group =
                        Self::group(tx, item.library, kind, &identity, name)
                            .await?;
                    let scheme =
                        if music.video { "music_videos" } else { "songs" };
                    Self::place(tx, group, item, scheme, &title.to_lowercase())
                        .await?;
                    parents.push((group, scheme));
                    if let Some((release, album)) = release_item {
                        Self::place(
                            tx,
                            group,
                            release,
                            "albums",
                            &album.to_lowercase(),
                        )
                        .await?;
                    }
                }
            }
        }
        if let Some(tags) = &notes.anime {
            Self::anime_credits(tx, item, tags).await?;
            // A series still owns its seasons when its episodes also
            // belong to a wider franchise. The same item is placed twice,
            // with independent parent orders and a single watched identity.
            for (category, name) in [
                (ItemKind::Series, tags.series.as_ref()),
                (ItemKind::Franchise, tags.franchise.as_ref()),
            ] {
                let franchise = category == ItemKind::Franchise;
                let Some(name) = name else { continue };
                let ranked = tags.order.is_some()
                    || tags.released.is_some()
                    || tags.broadcast.is_some()
                    || tags.chronological.is_some()
                    || tags.disc_order.is_some();
                if !franchise && kind == ItemKind::Movie && !ranked {
                    continue;
                }
                let identity = tags
                    .series_key
                    .as_ref()
                    .filter(|_| !franchise)
                    .map_or_else(
                        || name.to_lowercase(),
                        |id| format!("show-id:{id}"),
                    );
                let parent =
                    Self::group(tx, item.library, category, &identity, name)
                        .await?;
                summaries.push(parent.item.0);
                let season = tags.season.unwrap_or(1);
                let ep = episode_sort(tags.episode.as_deref().unwrap_or("0"));
                if !franchise && kind == ItemKind::Episode {
                    let season_title = if season == 0 {
                        "Specials".into()
                    } else {
                        format!("Season {season}")
                    };
                    let container = Self::group(
                        tx,
                        item.library,
                        ItemKind::Season,
                        &format!("{identity}:{season}"),
                        &season_title,
                    )
                    .await?;
                    Self::place(
                        tx,
                        parent,
                        container,
                        "season",
                        &format!("{season:05}"),
                    )
                    .await?;
                    Self::place(tx, container, item, "episode", &ep).await?;
                    parents.push((container, "episode"));
                    if let Some(absolute) = &tags.absolute {
                        Self::place(
                            tx,
                            parent,
                            item,
                            "absolute",
                            &episode_sort(absolute),
                        )
                        .await?;
                        parents.push((parent, "absolute"));
                    }
                    Self::inherit_cover(tx, container).await?;
                }
                let unranked_film =
                    franchise && kind == ItemKind::Movie && !ranked;
                let fallback = if franchise {
                    let date = tags
                        .released
                        .map(|d| d.to_string())
                        .unwrap_or_else(|| "9999-12-31".into());
                    let show =
                        tags.series.as_deref().unwrap_or("").to_lowercase();
                    format!("{date}:{show}:{season:05}:{ep}")
                } else {
                    format!("{season:05}:{ep}")
                };
                let broadcast = tags
                    .broadcast
                    .map(|n| format!("0:{n:010}"))
                    .or_else(|| {
                        (kind == ItemKind::Episode && !tags.optional)
                            .then(|| format!("1:{fallback}"))
                    });
                for (scheme, sort) in [
                    ("broadcast", broadcast),
                    ("disc", tags.disc_order.map(|n| format!("{n:010}"))),
                    (
                        "chronological",
                        tags.chronological.map(|n| format!("{n:010}")),
                    ),
                    (
                        "release",
                        tags.released
                            .map(|date| format!("{date}:{season:05}:{ep}")),
                    ),
                ] {
                    if let Some(sort) = sort {
                        Self::place(tx, parent, item, scheme, &sort).await?;
                        parents.push((parent, scheme));
                    }
                }
                if tags.optional || unranked_film {
                    Self::place(tx, parent, item, "extras", &fallback).await?;
                    parents.push((parent, "extras"));
                }
                if tags.order.is_some() || (!tags.optional && !unranked_film) {
                    let sort = tags.order.map_or_else(
                        || format!("1:{fallback}"),
                        |n| format!("0:{n:010}"),
                    );
                    Self::place(tx, parent, item, "story", &sort).await?;
                    parents.push((parent, "story"));
                }
                Self::inherit_cover(tx, parent).await?;
            }
        }
        // A corrected label may move an occurrence. Do not remove any
        // editor-created order, even one which also contains this item.
        let keep: Vec<_> = parents
            .iter()
            .map(|(p, scheme)| format!("{}:{scheme}", p.item.0))
            .collect();
        Self::prune_placements(tx, item, keep, summaries, kind.family()).await
    }

    pub(super) async fn prune_placements(
        tx: &mut PgConnection,
        item: ItemRef,
        keep: Vec<String>,
        mut summaries: Vec<Uuid>,
        family: LibraryFamily,
    ) -> Result<()> {
        let removed = sqlx::query_scalar!(
            "DELETE FROM ferrex.catalog_placements
             WHERE library_id=$1 AND child_id=$2 AND local_sort IS NOT NULL
               AND NOT ((parent_id::text || ':' || scheme) = ANY($3::text[]))
             RETURNING parent_id",
            item.library.0,
            item.item.0,
            &keep
        )
        .fetch_all(&mut *tx)
        .await?;
        summaries.extend(removed.iter().copied());
        if !summaries.is_empty() {
            sqlx::query!(
                "UPDATE ferrex.catalog_groups g SET needs_summary=true
                   FROM ferrex.catalog_items i
                  WHERE g.library_id=$1 AND g.item_id=ANY($2)
                    AND i.library_id=g.library_id AND i.id=g.item_id AND i.kind IN ('tv.series','tv.franchise','music.release')",
                item.library.0,&summaries
            ).execute(&mut *tx).await?;
        }
        if !removed.is_empty() {
            // Retain the empty group's identity for a later re-import. Remove
            // only derived links that no longer have a supporting occurrence.
            sqlx::query!(
                "DELETE FROM ferrex.catalog_placements link
                  WHERE link.library_id=$1 AND link.local_sort IS NOT NULL
                    AND ((link.scheme='season' AND link.child_id=ANY($2)
                          AND NOT EXISTS (
                             SELECT FROM ferrex.catalog_placements p
                             WHERE p.library_id=link.library_id AND p.parent_id=link.child_id))
                      OR (link.scheme='albums'
                          AND (link.parent_id=ANY($2) OR link.child_id=ANY($2))
                          AND NOT EXISTS (
                             SELECT FROM ferrex.catalog_placements p JOIN ferrex.catalog_placements c
                               ON c.library_id=p.library_id AND c.child_id=p.child_id
                              WHERE p.library_id=link.library_id AND p.parent_id=link.parent_id
                                AND c.parent_id=link.child_id
                                AND p.scheme IN ('songs','music_videos')
                                AND c.scheme IN ('album','videos'))))",
                item.library.0,&removed
            ).execute(&mut *tx).await?;
            if family == LibraryFamily::Music {
                return Ok(());
            }
            for id in removed {
                Self::inherit_cover(
                    tx,
                    ItemRef {
                        library: item.library,
                        item: ItemId(id),
                    },
                )
                .await?;
            }
        }
        Ok(())
    }
}
