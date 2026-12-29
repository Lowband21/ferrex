//! Collection references let the finite scheduler use mixed video in the
//! same programme as films and TV. A directive still needs a fresh lease.
use super::*;
use crate::database::repositories::collections::channel_source::media_id;
use sqlx::PgConnection;

pub(super) async fn expand(
    connection: &mut PgConnection,
    owner: Uuid,
    series: &[Uuid],
    libraries: &[Uuid],
    maximum: usize,
) -> Result<Vec<(Uuid, MediaID)>> {
    if series.is_empty() || maximum == 0 {
        return Ok(vec![]);
    }
    sqlx::query!(
        r#"SELECT parent AS "parent!",media AS "media!",kind AS "kind!"
             FROM ferrex.catalog_channel_series($1,$2,$3,$4)"#,
        owner,
        series,
        libraries,
        i32::try_from(maximum)
            .map_err(|_| invalid("channel_source_too_large"))?
    )
    .fetch_all(connection)
    .await?
    .into_iter()
    .map(|row| Ok((row.parent, media_id(&row.kind, row.media)?)))
    .collect()
}

pub(super) async fn permits(
    connection: &mut PgConnection,
    media: MediaID,
    libraries: &[Uuid],
) -> Result<bool> {
    let kind = match media {
        MediaID::Movie(_) => "movie",
        MediaID::Episode(_) => "episode",
        MediaID::Series(_) => "series",
        MediaID::Season(_) => return Ok(false),
    };
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS(SELECT FROM ferrex.catalog_collection_media
              WHERE enabled AND id=$1 AND kind=$2 AND library_id=ANY($3)) AS "allowed!""#,
        media.as_uuid(),kind,libraries
    ).fetch_one(connection).await?)
}

pub(super) async fn catalog_delivery(
    connection: &mut PgConnection,
    owner: Uuid,
    media: MediaID,
) -> Result<bool> {
    let Some(row)=sqlx::query!(
        r#"SELECT kind AS "kind!",(enabled AND ferrex.content_account_can_read_library($2,library_id)) AS "visible!"
           FROM ferrex.catalog_collection_media WHERE id=$1"#,
        media.as_uuid(),owner
    ).fetch_optional(connection).await? else {return Ok(false);};
    if !row.visible
        || media_id(&row.kind, *media.as_uuid())? != media
        || !matches!(media, MediaID::Episode(_) | MediaID::Movie(_))
    {
        return Err(not_found());
    }
    Ok(true)
}
