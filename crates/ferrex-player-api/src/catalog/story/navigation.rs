//! A point or a JPEG is valid only for the login that requested it.
//! Never put stills in the public artwork cache.
use super::*;

impl StoryConnection {
    pub async fn exchange(
        &self,
        request: &StoryExchange,
    ) -> Result<StoryResult> {
        if !request.valid() {
            return Err(invalid());
        }
        let result: StoryResult = self
            .json(Method::POST, route::EXCHANGE, Some(encode(request)?))
            .await?;
        if result.suggestions.is_some()
            || result.reel.as_ref().is_some_and(|r| {
                result.reason.is_some() || !valid_reel(r) || !request.accepts(r)
            })
        {
            return Err(invalid());
        }
        Ok(result)
    }

    pub async fn places(
        &self,
        request: &StoryPlacesRequest,
    ) -> Result<StoryPlaces> {
        let places: StoryPlaces = self
            .json(Method::POST, route::PLACES, Some(encode(request)?))
            .await?;
        places
            .valid_for(request)
            .then_some(places)
            .ok_or_else(invalid)
    }

    pub async fn anchor(&self, file: Uuid) -> Result<Option<StoryPoint>> {
        let path =
            replace_param(route::READ_ANCHOR, "{file_id}", file.to_string());
        let hint: StoryAnchor = self.json(Method::GET, &path, None).await?;
        if hint.anchor.as_ref().is_some_and(|p| {
            p.file_id.is_nil()
                || p.file_revision.is_empty()
                || p.file_revision.len() > 128
                || p.position_ms >= MAX_PLACE_MS
        }) {
            return Err(invalid());
        }
        Ok(hint.anchor)
    }

    pub async fn remember_input(&self, point: &StoryInput) -> Result<()> {
        let saved: StoryAnchor = self
            .json(Method::POST, route::ANCHOR, Some(encode(point)?))
            .await?;
        if !saved.anchor.is_some_and(|p| {
            p.file_id == point.file_id && p.position_ms == point.position_ms
        }) {
            return Err(invalid());
        }
        Ok(())
    }

    pub async fn recover(&self, point: &StoryPoint) -> Result<()> {
        let saved: StoryPoint = self
            .json(Method::POST, route::RECOVER, Some(encode(point)?))
            .await?;
        (saved == *point).then_some(()).ok_or_else(invalid)
    }

    pub async fn still(&self, point: &StoryPoint) -> Result<Vec<u8>> {
        self.check(Delivery::NotDispatched)?;
        let unavailable = || HistoryError::read(HistoryFailure::Unavailable);
        let mut response = self
            .transport
            .client
            .catalog_request(
                &self.transport.lineage,
                Method::POST,
                route::STILL,
            )
            .await?
            .header("Accept", "image/jpeg")
            .header("Content-Type", "application/json")
            .header("Accept-Encoding", "identity")
            .body(encode(point)?)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|_| unavailable())?;
        self.check(Delivery::ReadOnly)?;
        if response.status() != StatusCode::OK {
            return Err(HistoryError::http(
                response.status().as_u16(),
                false,
                &[],
            ));
        }
        if response
            .headers()
            .get("Content-Type")
            .is_none_or(|h| h != "image/jpeg")
            || response
                .headers()
                .get("Content-Encoding")
                .is_some_and(|h| h != "identity")
        {
            return Err(invalid());
        }
        let length = response
            .content_length()
            .filter(|n| (4..=MAX_STILL_BYTES as u64).contains(n))
            .ok_or_else(invalid)? as usize;
        let mut bytes = Vec::with_capacity(length);
        while let Some(chunk) =
            response.chunk().await.map_err(|_| unavailable())?
        {
            if bytes.len() + chunk.len() > length {
                return Err(invalid());
            }
            bytes.extend_from_slice(&chunk);
        }
        self.check(Delivery::ReadOnly)?;
        if bytes.len() != length
            || !bytes.starts_with(&[0xff, 0xd8])
            || !bytes.ends_with(&[0xff, 0xd9])
        {
            return Err(invalid());
        }
        Ok(bytes)
    }
}
