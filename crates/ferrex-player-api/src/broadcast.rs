//! Bounded, login-scoped requests with no automatic replay of recorder writes.
//! Decoder addresses can only be relative tickets from this same server.
use crate::{
    ApiClient,
    api_client::NativeLineage,
    channels::{PersonalChannelError, PersonalDelivery, PersonalResult},
};
use ferrex_core::api::types::broadcast::*;
use reqwest::Method;
use uuid::Uuid;

const MAX_JSON: usize = 24 * 1024 * 1024;

/// The API client is fixed to its server and authenticated session.
#[derive(Clone)]
pub struct BroadcastApi {
    client: ApiClient,
    lineage: NativeLineage,
}

impl std::fmt::Debug for BroadcastApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BroadcastApi").finish_non_exhaustive()
    }
}

fn invalid() -> PersonalChannelError {
    PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
}

fn check_ticket(screen: &Screen) -> PersonalResult<()> {
    let key = screen
        .manifest
        .strip_prefix(&format!("{ROOT}/screens/{}/index.m3u8?key=", screen.id))
        .and_then(|s| Uuid::parse_str(s).ok().filter(|id| id.to_string() == s));
    if key.is_none() || screen.id.is_nil() {
        return Err(invalid());
    }
    Ok(())
}

fn observation(position_ms: Option<u64>) -> Vec<(&'static str, String)> {
    position_ms
        .filter(|at| *at > 0)
        .map(|at| ("position_ms", at.to_string()))
        .into_iter()
        .collect()
}

impl BroadcastApi {
    pub(crate) fn capture(client: &ApiClient) -> Option<Self> {
        Some(Self {
            client: client.clone(),
            lineage: client.capture_personal_lineage().ok()?,
        })
    }

    /// Verify that this login still owns any response before showing it.
    pub fn current(&self) -> bool {
        self.client
            .check_native_lineage(
                &self.lineage,
                crate::history::Delivery::ReadOnly,
            )
            .is_ok()
    }

    /// Load a time window with bounded channel pagination.
    pub async fn guide(&self, query: GuideQuery) -> PersonalResult<Guide> {
        let mut params = vec![
            ("q", query.q),
            ("favourites", query.favourites.to_string()),
            ("show_hidden", query.show_hidden.to_string()),
            ("offset", query.offset.to_string()),
        ];
        if let Some(id) = query.channel {
            params.push(("channel", id.to_string()));
        }
        if let Some(start) = query.start {
            params.push(("start", start.to_string()));
        }
        if let Some(end) = query.end {
            params.push(("end", end.to_string()));
        }
        if let Some(limit) = query.limit {
            params.push(("limit", limit.to_string()));
        }
        let guide: Guide = self
            .client
            .personal_request_bounded(
                &self.lineage,
                Method::GET,
                &format!("{ROOT}/guide"),
                &params,
                None,
                false,
                MAX_JSON,
            )
            .await?;
        if guide.version != 1 {
            return Err(PersonalChannelError::unsupported());
        }
        Ok(guide)
    }

    async fn post<T: serde::de::DeserializeOwned>(
        &self,
        endpoint: &str,
        params: &[(&str, String)],
        body: &impl serde::Serialize,
    ) -> PersonalResult<T> {
        let bytes = serde_json::to_vec(body).map_err(|_| invalid())?;
        self.client
            .personal_request_bounded(
                &self.lineage,
                Method::POST,
                &format!("{ROOT}/{endpoint}"),
                params,
                Some(&bytes),
                true,
                MAX_JSON,
            )
            .await
    }

    /// Fetch the current schedule, recording library and eligible destinations.
    pub async fn recorder(&self) -> PersonalResult<Recorder> {
        self.client
            .personal_request_bounded(
                &self.lineage,
                Method::GET,
                &format!("{ROOT}/recordings"),
                &[],
                None,
                false,
                MAX_JSON,
            )
            .await
    }
    /// Return fresh state after a single change.
    pub async fn command(&self, command: &Command) -> PersonalResult<Recorder> {
        self.post("recordings", &[], command).await
    }
    /// Ask the server to tune, replacing the previous live presentation.
    pub async fn tune(&self, target: Tune) -> PersonalResult<Screen> {
        self.tune_as(target, false).await
    }
    /// Asks for a compatible copy of the live feed for a limited decoder.
    /// This choice belongs to the authenticated tune, never the decoder URL.
    pub async fn tune_as(
        &self,
        target: Tune,
        compatible: bool,
    ) -> PersonalResult<Screen> {
        let params = if compatible {
            vec![("compatible", "true".to_owned())]
        } else {
            vec![]
        };
        let screen = self.post("screens", &params, &target).await?;
        check_ticket(&screen)?;
        Ok(screen)
    }
    /// Private decoder input. Do not display, log or persist this URL.
    pub fn decoder_address(
        &self,
        screen: &Screen,
    ) -> PersonalResult<reqwest::Url> {
        if !self.current() {
            return Err(invalid());
        }
        check_ticket(screen)?;
        reqwest::Url::parse(&self.client.build_url(&screen.manifest))
            .map_err(|_| invalid())
    }
    /// Extend the current screen, including during a pause.
    pub async fn renew(
        &self,
        id: Uuid,
        position_ms: Option<u64>,
    ) -> PersonalResult<Reception> {
        self.client
            .personal_request_bounded(
                &self.lineage,
                Method::POST,
                &format!("{ROOT}/screens/{id}"),
                &observation(position_ms),
                Some(b"null"),
                true,
                MAX_JSON,
            )
            .await
    }
    /// Release this one screen, leaving any recorder using the same feed intact.
    pub async fn close(
        &self,
        id: Uuid,
        position_ms: Option<u64>,
    ) -> PersonalResult<()> {
        self.client
            .personal_optional::<()>(
                &self.lineage,
                Method::DELETE,
                &format!("{ROOT}/screens/{id}"),
                &observation(position_ms),
                None,
                true,
                1024,
            )
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_input_is_from_the_same_server_and_scope() {
        let id = Uuid::new_v4();
        let key = Uuid::new_v4();
        let mut screen = Screen {
            id,
            manifest: format!("{ROOT}/screens/{id}/index.m3u8?key={key}"),
            window_seconds: 90,
            start_at_beginning: false,
        };
        assert!(check_ticket(&screen).is_ok());
        for candidate in [
            format!("https://another.invalid{}", screen.manifest),
            format!("{}&user=someone", screen.manifest),
            screen.manifest.replace(&id.to_string(), &key.to_string()),
            format!("{ROOT}/screens/{id}/../index.m3u8?key={key}"),
        ] {
            screen.manifest = candidate;
            assert!(check_ticket(&screen).is_err());
        }
    }
}
