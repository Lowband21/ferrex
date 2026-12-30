//! Resolve the exact approved items before looking up any provider and
//! again under lock. Only an aired, single, reviewed episode may propose
//! a provider coordinate without an explicit catalog episode ID.
use super::*;

const LIMIT: usize = 100;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Selection {
    pub rows: Vec<Source>,
    pub after: Option<ProgressSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Source {
    pub item: Uuid,
    pub subject: Uuid,
    pub version: i64,
    pub name: String,
    pub key: String,
    pub edition: Option<Uuid>,
    pub query: Option<Verify>,
    pub existing: Option<Link>,
    pub cut_key: Option<String>,
    pub cuts: Vec<ReviewVersion>,
}

pub(super) async fn resolve(
    tx: &mut PgConnection,
    request: &ProgressReview,
) -> Result<Selection> {
    let library = request.library;
    let merge = request.change == ProgressChange::Merge;
    let mut after = None;
    let mut rows = match &request.source {
        ProgressSource::Profile {
            place,
            stamp,
            after: cursor,
        } => {
            let title=sqlx::query!(r#"SELECT p.item_id AS "item!",p.subject AS "kind!",
                     p.link->>'tmdb' AS "provider?",v.title AS "title!",w.watch_id AS "number!"
                FROM ferrex.profile_local_titles p JOIN ferrex.match_verdicts v ON v.id=p.id
                JOIN ferrex.local_watch_subjects w ON w.item_id=p.item_id
                WHERE p.library_id=$1 AND p.id=$2 AND p.stamp=$3
                FOR SHARE OF v"#,library,place,stamp).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
            let tmdb = title
                .provider
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|n| (1..=i32::MAX as u64).contains(n));
            if merge && tmdb.is_none() {
                return Err(conflict());
            }
            let subject = title.item;
            if title.kind == "film" {
                if cursor.is_some() {
                    return Err(invalid());
                }
                vec![Source {
                    item: subject,
                    subject,
                    version: *stamp,
                    name: title.title,
                    key: format!("v1:local:movie:{}", title.number),
                    edition: None,
                    query: tmdb.map(|id| Verify::Movie { id }),
                    existing: None,
                    cut_key: None,
                    cuts: Vec::new(),
                }]
            } else {
                let skip = cursor.map(i64::from).unwrap_or(-1);
                let mut eps=sqlx::query!(r#"
                    SELECT e.id,e.file_id,e.season_number,e.episode_number,
                           (extract(epoch FROM v.decided_at)*1000000)::bigint AS "version?",
                           m.source->>'approval' AS "release?",
                           (e.season_number>=0 AND e.episode_number>0
                             AND m.source->>'order'='local' AND m.source#>>'{address,kind}'='numbered'
                             AND m.source#>>'{address,season}'=e.season_number::text
                             AND m.source#>>'{address,first}'=e.episode_number::text
                             AND m.source#>>'{address,last}'=e.episode_number::text
                             AND NOT EXISTS(SELECT FROM ferrex.local_episode_keys x WHERE x.episode_id=e.id)
                             AND f.is_available AND f.tombstoned_at IS NULL
                             AND v.before #>> '{decision,said,local_item}'=m.source->>'approval'
                             AND v.before #>> '{decision,said,local_episode_of}'=$2::uuid::text) IS TRUE AS "exact!"
                      FROM ferrex.episode_references e
                      JOIN ferrex.media_files f ON f.id=e.file_id AND f.library_id=$1
                      LEFT JOIN ferrex.episode_file_memberships m ON m.file_id=f.id AND m.episode_id=e.id
                      LEFT JOIN ferrex.match_verdicts v ON v.library_id=$1 AND v.place=f.file_path AND v.verdict='local'
                     WHERE e.series_id=$2 AND e.tmdb_series_id IS NULL
                       AND e.season_number::bigint*65536+e.episode_number>$3
                     ORDER BY e.season_number,e.episode_number,e.id LIMIT $4 FOR SHARE OF e,f"#,
                     library,subject,skip,LIMIT as i64+1).fetch_all(&mut *tx).await?;
                let count = profile_page(eps.iter().map(|ep| {
                    (merge && ep.exact).then_some(ep.season_number as u16)
                }));
                if eps.len() > count {
                    eps.truncate(count);
                    after = eps.last().map(|ep| ProgressSource::Profile {
                        place: *place,
                        stamp: *stamp,
                        after: Some(
                            ((ep.season_number as u32) << 16)
                                + ep.episode_number as u32,
                        ),
                    });
                }
                eps.into_iter()
                    .map(|ep| {
                        let season = ep.season_number as u16;
                        let number = ep.episode_number as u16;
                        Source {
                            item: ep.id,
                            subject,
                            version: ep.version.unwrap_or_default(),
                            name: format!(
                                "{} S{season:02}E{number:02}",
                                title.title
                            ),
                            key: format!(
                                "v1:local:episode:{}:{season}:{number}",
                                title.number
                            ),
                            edition: ep
                                .release
                                .and_then(|s| s.parse().ok())
                                .or(Some(ep.file_id)),
                            query: tmdb.filter(|_| ep.exact).map(|series| {
                                Verify::Episode {
                                    series,
                                    season,
                                    number,
                                    id: None,
                                }
                            }),
                            existing: None,
                            cut_key: None,
                            cuts: Vec::new(),
                        }
                    })
                    .collect()
            }
        }
        ProgressSource::Links { after: cursor, .. } => {
            if merge {
                return Err(invalid());
            }
            let mut saved=sqlx::query!(r#"SELECT subject_id,item_id,label,source_key,
                     (extract(epoch FROM reviewed_at)*1000000)::bigint AS "stamp!"
                FROM ferrex.reviewed_watch_links WHERE library_id=$1 AND ($2::uuid IS NULL OR item_id>$2)
               ORDER BY item_id LIMIT $3 FOR SHARE"#,library,*cursor,LIMIT as i64+1).fetch_all(&mut *tx).await?;
            if saved.len() > LIMIT {
                saved.truncate(LIMIT);
                after = saved.last().map(|s| ProgressSource::Links {
                    after: Some(s.item_id),
                    selected: vec![],
                });
            }
            saved
                .into_iter()
                .map(|s| Source {
                    item: s.item_id,
                    subject: s.subject_id,
                    name: s.label,
                    version: s.stamp,
                    key: s.source_key,
                    edition: None,
                    query: None,
                    existing: None,
                    cut_key: None,
                    cuts: Vec::new(),
                })
                .collect()
        }
        ProgressSource::Releases { selected } => {
            if !(1..=LIMIT).contains(&selected.len()) {
                return Err(invalid());
            }
            let ids: Vec<_> = selected.iter().map(|r| r.id).collect();
            let records=sqlx::query!(r#"SELECT r.item_id,r.revision,i.title,i.kind,
                           n.notes#>'{anime,catalog_match}' AS "matched?",
                           CASE WHEN i.kind='tv.episode' THEN n.notes#>>'{anime,episode_key}' END AS "work?",
                           a.id AS "asset!",a.available AS "available!",
                           EXISTS(SELECT FROM ferrex.catalog_anime_proposals p
                              WHERE p.library_id=r.library_id AND p.asset_id=a.id) AS "pending!"
                      FROM ferrex.catalog_review_sources r
                      JOIN ferrex.catalog_items i ON i.library_id=r.library_id AND i.id=r.item_id
                      JOIN ferrex.catalog_local_bindings b ON b.library_id=r.library_id AND b.item_id=r.item_id
                      JOIN ferrex.catalog_assets a ON a.library_id=b.library_id AND a.id=b.asset_id
                      LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=r.library_id AND n.item_id=r.item_id
                     WHERE r.library_id=$1 AND r.item_id=ANY($2) AND i.family='mixed_video'
                       AND i.kind IN ('tv.episode','film.movie') ORDER BY r.item_id FOR SHARE OF r,i,a"#,
                     library,&ids).fetch_all(&mut *tx).await?;
            if records.len() != selected.len() {
                return Err(conflict());
            }
            records
                .into_iter()
                .map(|r| {
                    if !selected
                        .iter()
                        .any(|s| s.id == r.item_id && s.revision == r.revision)
                    {
                        return Err(conflict());
                    }
                    let matched = r
                        .matched
                        .map(serde_json::from_value::<ReleaseMatch>)
                        .transpose()?;
                    let query = match matched
                        .filter(|m| m.valid() && r.available && !r.pending)
                    {
                        Some(ReleaseMatch::TmdbMovie { id })
                            if r.kind == "film.movie" =>
                        {
                            Some(Verify::Movie { id })
                        }
                        Some(ReleaseMatch::TmdbEpisode {
                            series,
                            id,
                            season,
                            number,
                        }) if r.kind == "tv.episode" => Some(Verify::Episode {
                            series,
                            id: Some(id),
                            season,
                            number,
                        }),
                        _ => None,
                    };
                    Ok(Source {
                        item: r.item_id,
                        subject: r.item_id,
                        version: r.revision,
                        name: r.title,
                        key: format!("mixed:{}", r.item_id),
                        edition: Some(r.asset),
                        query,
                        existing: None,
                        cut_key: r.work,
                        cuts: Vec::new(),
                    })
                })
                .collect::<Result<Vec<_>>>()?
        }
    };
    if let ProgressSource::Releases { selected } = &request.source {
        grouped(tx, library, &mut rows).await?;
        if merge {
            after = release_page(&mut rows, selected);
        }
    }
    let ids: Vec<_> = rows.iter().map(|row| row.item).collect();
    let joined=sqlx::query_as!(Link,"SELECT library_id,item_id,subject_id,source_key,target_key,episode_id,label,destination,cut_key,additional
        FROM ferrex.reviewed_watch_links WHERE library_id=$1 AND item_id=ANY($2) FOR SHARE",
        library,&ids).fetch_all(&mut *tx).await?;
    for link in joined {
        let source = rows
            .iter_mut()
            .find(|s| {
                s.item == link.item_id
                    && s.subject == link.subject_id
                    && s.key == link.source_key
            })
            .ok_or_else(conflict)?;
        source.existing = Some(link);
    }
    Ok(Selection { rows, after })
}

// Only confirmed, numbered episodes need a season response. The input is
// in aired order. Keep the last included coordinate as the existing cursor.
fn profile_page(seasons: impl Iterator<Item = Option<u16>>) -> usize {
    let mut distinct = BTreeSet::new();
    seasons
        .take(LIMIT)
        .take_while(|season| {
            if let Some(number) = season {
                distinct.insert(*number);
            }
            distinct.len() <= MAX_PROGRESS_LOOKUPS
        })
        .count()
}

fn lookup(query: Verify) -> (u64, Option<u16>) {
    match query {
        Verify::Movie { id } => (id, None),
        Verify::Episode { series, season, .. } => (series, Some(season)),
    }
}

// Limit distinct lookups. Keep every other release at
// those coordinates on this page, even nonadjacent duplicates. Otherwise
// two conflicting assignments could each appear to be unambiguous.
// Page boundaries also stay fixed when a reviewer toggles an exclusion.
fn release_page(
    rows: &mut Vec<Source>,
    selected: &[ReviewVersion],
) -> Option<ProgressSource> {
    let mut included = BTreeSet::new();
    let mut later = BTreeSet::new();
    rows.retain(|row| {
        let Some(key) = row.query.map(lookup) else {
            return true;
        };
        if included.len() < MAX_PROGRESS_LOOKUPS || included.contains(&key) {
            included.insert(key);
            return true;
        }
        // The selection may have named a cut other than the group leader.
        later.insert(row.item);
        later.extend(row.cuts.iter().map(|cut| cut.id));
        false
    });
    (!later.is_empty()).then(|| ProgressSource::Releases {
        selected: selected
            .iter()
            .filter(|r| later.contains(&r.id))
            .cloned()
            .collect(),
    })
}

/// Existing reviewed cuts already share completion. Present a single
/// explicit operation for the actual set, regardless of which member the
/// reviewer picked. Every published release and its revision is bound to
/// the ticket. Additional copies never qualify on title or path alone.
async fn grouped(
    db: &mut PgConnection,
    library: Uuid,
    rows: &mut Vec<Source>,
) -> Result<()> {
    let keys = rows
        .iter()
        .filter_map(|r| r.cut_key.clone())
        .collect::<BTreeSet<_>>();
    if keys.is_empty() {
        return Ok(());
    }
    let keys = keys.into_iter().collect::<Vec<_>>();
    let members=sqlx::query!(r#"
        SELECT n.item_id,n.notes#>>'{anime,episode_key}' AS "work!",
               n.notes#>'{anime,catalog_match}' AS "proof?",r.revision AS "revision?",i.title,
               b.asset_id AS "asset?",(a.available AND NOT EXISTS(SELECT FROM ferrex.catalog_anime_proposals p
                         WHERE p.library_id=n.library_id AND p.asset_id=a.id)) IS TRUE AS "ok!"
          FROM ferrex.catalog_media_notes n
          JOIN ferrex.catalog_items i ON i.library_id=n.library_id AND i.id=n.item_id
          LEFT JOIN ferrex.catalog_review_sources r ON r.library_id=n.library_id AND r.item_id=n.item_id
          LEFT JOIN ferrex.catalog_local_bindings b ON b.library_id=n.library_id AND b.item_id=n.item_id
          LEFT JOIN ferrex.catalog_assets a ON a.library_id=b.library_id AND a.id=b.asset_id
         WHERE n.library_id=$1 AND i.kind='tv.episode' AND n.notes#>>'{anime,episode_key}'=ANY($2)
         ORDER BY n.item_id LIMIT 101 FOR SHARE OF n,i"#,
         library,&keys).fetch_all(db).await?;
    if members.len() > LIMIT {
        return Err(MediaError::InvalidMedia(
            "Too many cuts. Select fewer episodes.".into(),
        ));
    }
    for key in keys {
        let group =
            members.iter().filter(|p| p.work == key).collect::<Vec<_>>();
        let first = group.first().ok_or_else(conflict)?;
        let mut agreed = None;
        let mut eligible = true;
        for m in &group {
            if !m.ok || m.revision.is_none() {
                eligible = false;
            }
            if let Some(proof) = &m.proof {
                let value: ReleaseMatch =
                    serde_json::from_value(proof.clone())?;
                if !value.valid()
                    || value.reference() != key
                    || agreed.is_some_and(|old| value != old)
                {
                    eligible = false;
                }
                agreed = Some(value);
            }
        }
        if !rows
            .iter()
            .filter(|r| r.cut_key.as_ref() == Some(&key))
            .all(|r| {
                group.iter().any(|m| {
                    r.item == m.item_id && Some(r.version) == m.revision
                })
            })
        {
            return Err(conflict());
        }
        rows.retain(|r| r.cut_key.as_ref() != Some(&key));
        let query = match agreed {
            Some(ReleaseMatch::TmdbEpisode {
                series,
                id,
                season,
                number,
            }) if eligible => Some(Verify::Episode {
                series,
                id: Some(id),
                season,
                number,
            }),
            _ => None,
        };
        rows.push(Source {
            item: first.item_id,
            subject: first.item_id,
            version: first.revision.unwrap_or_default(),
            key: format!("mixed:{}", first.item_id),
            name: first.title.clone(),
            edition: first.asset,
            query,
            existing: None,
            cut_key: Some(key),
            cuts: group
                .iter()
                .skip(1)
                .map(|m| ReviewVersion {
                    id: m.item_id,
                    revision: m.revision.unwrap_or_default(),
                })
                .collect(),
        });
    }
    rows.sort_by_key(|r| r.item);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_review_pages_limit_requests_without_splitting_a_destination() {
        let seasons = (0..20).flat_map(|n| [None, Some(n), Some(n)]);
        assert_eq!(profile_page(seasons), 3 * MAX_PROGRESS_LOOKUPS + 1);
        assert_eq!(profile_page(std::iter::repeat(Some(1))), LIMIT);
        assert_eq!(profile_page(std::iter::repeat(None)), LIMIT);

        // A movie and a season can have the same numeric ID. A second
        // episode of this season belongs with the first, even if the page
        // already has as many lookups as it can make.
        let version = |id| ReviewVersion {
            id: Uuid::from_u128(id),
            revision: 3,
        };
        let source = |id, query| Source {
            item: version(id).id,
            subject: version(id).id,
            version: 3,
            name: String::new(),
            key: String::new(),
            edition: None,
            query: Some(query),
            existing: None,
            cut_key: None,
            cuts: vec![],
        };
        let episode = |season, number| Verify::Episode {
            series: 1,
            season,
            number,
            id: None,
        };
        let mut rows = vec![source(1, episode(1, 1))];
        for id in 1..MAX_PROGRESS_LOOKUPS {
            rows.push(source(id as u128 + 1, Verify::Movie { id: id as u64 }));
        }
        let mut selected: Vec<_> = rows
            .iter()
            .map(|r| ReviewVersion {
                id: r.item,
                revision: r.version,
            })
            .collect();
        let mut grouped = source(801, episode(2, 1));
        grouped.cuts.push(version(802));
        rows.extend([
            grouped,
            source(803, episode(1, 2)),
            source(804, Verify::Movie { id: 1 }),
        ]);
        selected.extend([version(802), version(803), version(804)]);
        let after = release_page(&mut rows, &selected);
        assert_eq!(
            after,
            Some(ProgressSource::Releases {
                selected: vec![version(802)]
            })
        );
        assert_eq!(rows.len(), MAX_PROGRESS_LOOKUPS + 2);
        assert!(rows.ends_with(&[
            source(803, episode(1, 2)),
            source(804, Verify::Movie { id: 1 })
        ]));
        assert_eq!(release_page(&mut rows, &selected), None);
    }
}
