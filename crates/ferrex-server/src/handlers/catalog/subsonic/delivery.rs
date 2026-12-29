use super::*;
use crate::handlers::stream::{
    playback_cookie::bounded_body, stream_handlers::FileDelivery,
};
use std::time::Duration;

pub(super) async fn cover(
    state: &AppState,
    grant: &Grant,
    params: &Params,
) -> Reply<Response> {
    let (kind, raw) = params
        .get("id")
        .and_then(|id| id.split_once(':'))
        .ok_or(70_u16)?;
    let kind = match kind {
        "song" => ItemKind::Recording,
        "album" => ItemKind::Release,
        "artist" => ItemKind::Artist,
        _ => return Err(70),
    };
    let row = browse::one(state, grant, kind, raw.parse().map_err(|_| 70_u16)?)
        .await?;
    let request = ArtworkRequest {
        target: grant.target(row.id),
        slot: ArtSlot::Cover,
        revision: row.cover.ok_or(70_u16)?,
    };
    let bytes = repository(state)
        .artwork(&grant.corpus, &request)
        .await
        .map_err(|_| 70_u16)?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response())
}

pub(super) async fn stream(
    state: &AppState,
    grant: &Grant,
    params: &Params,
    headers: &HeaderMap,
    conversions: &crate::handlers::catalog::audio::Conversions,
) -> Reply<Response> {
    let target = grant.target(id(params)?);
    let request = OpenRequest {
        target,
        edition: None,
        rendition: None,
        presentation: Presentation::Audio,
        outputs: Outputs {
            audio: true,
            ..Default::default()
        },
    };
    let repo = repository(state);
    let plan = repo
        .open(&grant.corpus, &request)
        .await
        .map_err(|_| 70_u16)?;
    let manifest = &plan.manifest;
    let [part] = manifest.parts.as_slice() else {
        return Err(70);
    };
    if manifest.kind != ItemKind::Recording
        || manifest.content != Content::Audio
        || manifest.target != target
        || part.extent != Extent::Whole
    {
        return Err(70);
    }
    let lease = plan.lease.ok_or(70_u16)?;
    let resource = ResourceRequest {
        lease_id: lease.id,
        target,
        edition: manifest.edition,
        rendition: manifest.rendition,
        part: part.id,
        manifest_revision: manifest.revision,
        asset_revision: part.asset_revision,
    };
    let raw = repo
        .resource(&grant.corpus, &resource)
        .await
        .map_err(|_| 70_u16)?;
    if !raw.music || !raw.media_type.starts_with("audio/") {
        return Err(70);
    }
    let fmt = params.get("format").map_or("", String::as_str);
    let rate = params
        .get("maxBitRate")
        .map(|v| v.parse::<u32>())
        .transpose()
        .map_err(|_| 10_u16)?
        .unwrap_or_default();
    let bitrate = if fmt != "raw"
        && (matches!(fmt, "aac" | "m4a") || (fmt.is_empty() && rate > 0))
    {
        Some(match rate {
            0 | 256.. => 256,
            128..=255 => 128,
            _ => return Err(0),
        })
    } else if matches!(fmt, "" | "raw") {
        None
    } else {
        return Err(0);
    };
    let converted = raw.cue.is_some() || bitrate.is_some();
    let raw = conversions
        .prepare(state, &resource, bitrate, raw)
        .await
        .map_err(|_| 0_u16)?;
    if converted {
        repo.resource(&grant.corpus, &resource)
            .await
            .map_err(|_| 70_u16)?;
    }
    if !grant.valid(state).await {
        return Err(40);
    }
    let checking = state.clone();
    let grant = grant.clone();
    let deadline = lease.expires_at;
    let guard = move |body| {
        bounded_body(body, deadline, Duration::from_secs(5), move || {
            let (state, grant, resource, repo) = (
                checking.clone(),
                grant.clone(),
                resource.clone(),
                repo.clone(),
            );
            async move {
                if !grant.valid(&state).await {
                    return None;
                }
                repo.resource(&grant.corpus, &resource)
                    .await
                    .ok()
                    .map(|_| deadline)
            }
        })
    };
    FileDelivery {
        media_id: part.id.0,
        file: raw.file,
        content_type: &raw.media_type,
        expected_size: raw.byte_len,
    }
    .respond(state, headers, guard)
    .await
    .map_err(|_| 0)
}
