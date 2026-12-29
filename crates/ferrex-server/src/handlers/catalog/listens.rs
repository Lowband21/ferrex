//! Explicit account-by-library ListenBrainz consent. Only songs already
//! counted by Ferrex may be submitted. A client cannot supply metadata,
//! credentials or an endpoint for a submission.
use super::*;
use ferrex_core::database::repositories::catalog::listens::{
    Delivery, Link, Listen,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, time::Duration};
use std::{
    collections::HashSet,
    sync::{LazyLock, Mutex},
};

const API: &str = "https://api.listenbrainz.org/1";
static SENDERS: LazyLock<Mutex<HashSet<Uuid>>> =
    LazyLock::new(Default::default);

// A batch of offline receipts may arrive on several connections. Pace
// requests from one account together without ever queuing playback itself.
struct Sending(Uuid);

impl Sending {
    fn start(account: Uuid) -> Option<Self> {
        let mut active = SENDERS.lock().ok()?;
        if active.len() < 6 && active.insert(account) {
            Some(Self(account))
        } else {
            None
        }
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        if let Ok(mut active) = SENDERS.lock() {
            active.remove(&self.0);
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Account {
    user: String,
    token: String,
}

struct Destination {
    user: String,
    credential: HeaderValue,
    fingerprint: [u8; 32],
}

impl Destination {
    fn read(raw: &str, user: Uuid) -> Option<Self> {
        let mut identities: HashMap<Uuid, Account> =
            serde_json::from_str(raw).ok()?;
        let account = identities.remove(&user)?;
        let name = account.user.trim();
        if name.is_empty()
            || name.len() > 128
            || name.chars().any(char::is_control)
            || !(16..=256).contains(&account.token.len())
            || !account.token.bytes().all(|b| b.is_ascii_graphic())
        {
            return None;
        }
        let mut credential =
            HeaderValue::from_str(&format!("Token {}", account.token)).ok()?;
        credential.set_sensitive(true);
        let mut hash = Sha256::new();
        hash.update(user.as_bytes());
        hash.update(name.as_bytes());
        hash.update([0u8]);
        hash.update(account.token.as_bytes());
        Some(Self {
            user: name.to_owned(),
            credential,
            fingerprint: hash.finalize().into(),
        })
    }

    fn get(state: &AppState, user: Uuid) -> Option<Self> {
        if !catalog_features(state.config()).music {
            return None;
        }
        let raw = state
            .config()
            .settings
            .get(&ferrex_settings::catalog::experimental::LISTENBRAINZ)?;
        Self::read(&raw, user)
    }

    async fn verify(&self, http: &reqwest::Client, base: &str) -> bool {
        let Ok(response) = http
            .get(format!("{base}/validate-token"))
            .header(header::AUTHORIZATION, self.credential.clone())
            .send()
            .await
        else {
            return false;
        };
        if response.status() != StatusCode::OK {
            return false;
        }
        limited_json(response).await.is_some_and(|reply| {
            reply["valid"] == true
                && reply["user_name"].as_str() == Some(self.user.as_str())
        })
    }

    async fn send(
        &self,
        http: &reqwest::Client,
        base: &str,
        listen: &Listen,
    ) -> Delivery {
        let Some(body) = submission(listen) else {
            return Delivery::Missing;
        };
        let Ok(response) = http
            .post(format!("{base}/submit-listens"))
            .header(header::AUTHORIZATION, self.credential.clone())
            .json(&body)
            .send()
            .await
        else {
            return Delivery::Unknown;
        };
        match response.status() {
            StatusCode::OK => {
                if limited_json(response)
                    .await
                    .is_some_and(|v| v["status"] == "ok")
                {
                    Delivery::Sent
                } else {
                    Delivery::Unknown
                }
            }
            StatusCode::TOO_MANY_REQUESTS => Delivery::Limited,
            value if value.is_client_error() => Delivery::Rejected,
            _ => Delivery::Unknown,
        }
    }
}

fn client() -> Result<reqwest::Client, StatusCode> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(8))
        .user_agent(concat!("Ferrex/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

async fn limited_json(mut response: reqwest::Response) -> Option<Value> {
    let mut data = Vec::new();
    while let Some(part) = response.chunk().await.ok()? {
        if data.len() + part.len() > 16_384 {
            return None;
        }
        data.extend_from_slice(&part);
    }
    serde_json::from_slice(&data).ok()
}

fn field(text: &str) -> Option<&str> {
    let name = text.trim();
    (!name.is_empty()
        && name.len() <= 512
        && !name.chars().any(char::is_control)
        && !name.starts_with(['/', '\\'])
        && !name.contains("://")
        && !name.contains(":\\")
        && !name.split(['/', '\\']).any(|part| part == ".."))
    .then_some(name)
}

fn submission(listen: &Listen) -> Option<Value> {
    let artist = field(listen.artist.as_deref()?)?;
    let title = field(&listen.title)?;
    let mut extra = json!({"media_player": "Ferrex", "submission_client": "Ferrex",
        "submission_client_version": env!("CARGO_PKG_VERSION")});
    if let Some(id) = listen.recording {
        extra["recording_mbid"] = json!(id);
    }
    if let Some(id) = listen.release {
        extra["release_mbid"] = json!(id);
    }
    let mut track = json!({"artist_name": artist, "track_name": title, "additional_info": extra});
    if let Some(album) = listen.album.as_deref().and_then(field) {
        track["release_name"] = json!(album);
    }
    Some(
        json!({"listen_type":"single", "payload":[{"listened_at":listen.at, "track_metadata":track}]}),
    )
}

pub(super) async fn control(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    library: LibraryId,
    request: ListenRequest,
) -> Result<ListeningResult, StatusCode> {
    let profile = Destination::get(state, corpus.account_id());
    let fingerprint = profile.as_ref().map(|p| p.fingerprint.as_slice());
    let repo = repository(state);
    let mut result = repo
        .listening_link(corpus, library, fingerprint, Link::Inspect)
        .await
        .map_err(status)?;
    match request {
        ListenRequest::Status => {}
        ListenRequest::Enable { user } => {
            let selected = profile
                .as_ref()
                .filter(|p| p.user == user)
                .ok_or(StatusCode::CONFLICT)?;
            if !selected.verify(&client()?, API).await {
                return Err(StatusCode::BAD_GATEWAY);
            }
            result = repo
                .listening_link(corpus, library, fingerprint, Link::Connect)
                .await
                .map_err(status)?;
        }
        ListenRequest::Disable => {
            result = repo
                .listening_link(corpus, library, fingerprint, Link::Remove)
                .await
                .map_err(status)?;
        }
        ListenRequest::Flush => {
            if !result.enabled {
                return Err(StatusCode::CONFLICT);
            }
            dispatch(state, corpus, library, None);
        }
    }
    result.user = profile.map(|p| p.user);
    Ok(ListeningResult::ListenBrainz { status: result })
}

pub(super) fn dispatch(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    library: LibraryId,
    event: Option<(ItemRef, Uuid, bool)>,
) {
    let Some(profile) = Destination::get(state, corpus.account_id()) else {
        return;
    };
    let repo = repository(state);
    let corpus = corpus.clone();
    let stop = state.context().shutdown_token();
    tokio::spawn(async move {
        let fingerprint = profile.fingerprint.as_slice();
        if let Some((target, id, offline)) = event {
            if target.library != library
                || !repo
                    .queue_listen(&corpus, target, fingerprint, id, offline)
                    .await
                    .unwrap_or(false)
            {
                return;
            }
        }
        let Some(_sender) = Sending::start(corpus.account_id()) else {
            return;
        };
        let Ok(http) = client() else { return };
        for _ in 0..8 {
            if stop.is_cancelled() {
                break;
            }
            let Ok(Some(song)) =
                repo.next_listen(&corpus, library, fingerprint).await
            else {
                break;
            };
            let result = profile.send(&http, API, &song).await;
            if repo
                .listen_result(&corpus, library, fingerprint, song.id, result)
                .await
                .is_err()
                || !matches!(result, Delivery::Sent | Delivery::Missing)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1050)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderMap;

    #[tokio::test]
    async fn catalog_listen_destination_checks_owner_and_discloses_only_musical_metadata()
     {
        let member = Uuid::new_v4();
        let config = json!({(member.to_string()): {"user":"Listener", "token":"token-for-unit-test-only"}});
        let raw = config.to_string();
        assert!(Destination::read(&raw, Uuid::new_v4()).is_none());
        let mut selected = Destination::read(&raw, member).unwrap();
        assert!(selected.credential.is_sensitive());
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}/1", listener.local_addr().unwrap());
        let app = Router::new()
            .route("/1/validate-token", get(|headers: HeaderMap| async move {
                assert_eq!(headers[header::AUTHORIZATION], "Token token-for-unit-test-only");
                Json(json!({"user_name": "Listener", "valid":true, "code":200}))
            }))
            .route("/1/submit-listens", post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                assert_eq!(headers[header::AUTHORIZATION], "Token token-for-unit-test-only");
                assert_eq!(body["listen_type"], "single");
                assert_eq!(body["payload"][0]["listened_at"], 1725000000);
                let track = &body["payload"][0]["track_metadata"];
                assert_eq!(track["artist_name"], "Artists");
                assert_eq!(track["track_name"], "Signal");
                assert!(track.get("release_name").is_none());
                assert!(!body.to_string().contains("token-for-unit-test"));
                Json(json!({"status":"ok"}))
            }));
        let handle =
            tokio::spawn(
                async move { axum::serve(listener, app).await.unwrap() },
            );
        let http = client().unwrap();
        assert!(selected.verify(&http, &root).await);
        selected.user = "Someone Else".to_owned();
        assert!(!selected.verify(&http, &root).await);
        selected.user = "Listener".to_owned();
        let mut song = Listen {
            id: Uuid::new_v4(),
            at: 1725000000,
            title: "Signal".to_owned(),
            artist: Some("Artists".to_owned()),
            album: Some("/home/listener".to_owned()),
            release: None,
            recording: None,
        };
        assert!(matches!(
            selected.send(&http, &root, &song).await,
            Delivery::Sent
        ));
        song.artist = None;
        assert!(matches!(
            selected.send(&http, &root, &song).await,
            Delivery::Missing
        ));
        handle.abort();
    }
}
