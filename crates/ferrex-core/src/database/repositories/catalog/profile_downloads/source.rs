use super::*;

#[derive(PartialEq, Eq)]
pub(super) struct Source {
    pub(super) root: String,
    pub(super) relative: String,
    pub(super) observation: Observation,
    pub(super) mime: &'static str,
}

pub(super) async fn at(
    tx: &mut PgConnection,
    m: &Manifest,
    p: &Part,
) -> Result<Source> {
    let file=sqlx::query!(
        r#"SELECT paths AS "roots!",file_path AS "path!",file_size AS "bytes!",
                  fingerprint_mtime_ms AS "modified?", fingerprint_inode AS "inode?"
             FROM ferrex.profile_video_parts
            WHERE library_id=$1 AND item_id=$2 AND file_id=$3 AND manifest_revision=$4 AND asset_revision=$5"#,
        m.target.library.0,m.target.item.0,p.id.0,m.revision,p.asset_revision
    ).fetch_optional(tx).await?.ok_or_else(missing)?;
    let path = Path::new(&file.path);
    let mut matches = file
        .roots
        .iter()
        .filter_map(|root| Some((root, path.strip_prefix(root).ok()?)));
    let (root, relative) = matches.next().ok_or_else(missing)?;
    if matches.next().is_some() || !(1..=64i64 << 30).contains(&file.bytes) {
        return Err(missing());
    }
    let mime = match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "mkv" => "video/x-matroska",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mov" => "video/quicktime",
        "ts" | "m2ts" => "video/mp2t",
        "mpg" | "mpeg" => "video/mpeg",
        _ => return Err(missing()),
    };
    let observation = observe(Path::new(root), relative)
        .await
        .map_err(|_| missing())?;
    if file.bytes != observation.byte_len
        || file.modified.is_some_and(|ms| {
            ms != observation.modified_ns.div_euclid(1_000_000)
        })
        || file.inode.filter(|n| *n > 0).is_some_and(|inode| {
            observation.file_key.as_ref().is_some_and(|key| {
                key.rsplit_once(':')
                    .is_none_or(|(_, id)| id != inode.to_string())
            })
        })
    {
        return Err(missing());
    }
    Ok(Source {
        root: root.clone(),
        relative: relative.to_str().ok_or_else(missing)?.into(),
        observation,
        mime,
    })
}

pub(super) async fn transfer(
    tx: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    r: &ResourceRequest,
    issued: bool,
) -> Result<(Resource, Companions)> {
    if r.part.0 != r.rendition.0 || r.edition.0 != r.target.item.0 {
        return Err(missing());
    }
    let row=sqlx::query!(
        r#"SELECT root_path AS "root!",relative_path AS "relative!",byte_len AS "bytes!",
                  modified_ns AS "modified!",file_key AS "file_key?",media_type AS "mime!"
             FROM ferrex.current_profile_transfers
            WHERE id=$1 AND account_id=$2 AND library_id=$3 AND item_id=$4 AND file_id=$5
              AND manifest_revision=$6 AND asset_revision=$7 AND policy_revision=$8 AND corpus_revision=$9
              AND expires_at>clock_timestamp() AND (permit IS NOT NULL)=$10
              AND (offline_until IS NULL OR offline_until>clock_timestamp())"#,
        r.lease_id,corpus.account_id(),r.target.library.0,r.target.item.0,r.part.0,
        r.manifest_revision,r.asset_revision,corpus.policy_revision(),corpus.corpus_revision(),issued
    ).fetch_optional(tx).await?.ok_or_else(missing)?;
    let expected = Observation {
        byte_len: row.bytes,
        modified_ns: row.modified,
        file_key: row.file_key,
    };
    let file =
        open_checked(Path::new(&row.root), Path::new(&row.relative), &expected)
            .await
            .map_err(|_| missing())?;
    Ok((
        Resource {
            file,
            byte_len: row.bytes as u64,
            media_type: row.mime,
            music: false,
            cue: None,
        },
        Companions::new(row.root, row.relative),
    ))
}
