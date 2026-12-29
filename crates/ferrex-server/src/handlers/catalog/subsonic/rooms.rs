//! Outbound room control. The configured MA provider reads back through a
//! separate, revocable OpenSubsonic key. A Ferrex client can only select a
//! granted room and an authorized recording or album, never supply a URI.
use super::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::Duration;

/// Keep address, provider, credential and grants in one replaceable secret.
/// Neither the secret nor the remote response implements application Debug.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    endpoint: String,
    token: String,
    key_id: String,
    provider: String,
    accounts: Vec<Uuid>,
    queues: BTreeMap<String, String>,
    #[serde(default)]
    volume_players: BTreeMap<String, String>,
}

impl Profile {
    fn read(raw: &str, account: Uuid) -> Option<Self> {
        if raw.len() > 32 * 1024 {
            return None;
        }
        let p: Self = serde_json::from_str(raw).ok()?;
        let url = url::Url::parse(&p.endpoint).ok()?;
        let local = match url.host()? {
            url::Host::Ipv4(ip) => ip.is_loopback(),
            url::Host::Ipv6(ip) => ip.is_loopback(),
            url::Host::Domain(_) => false,
        };
        if !(url.scheme() == "https" || local && url.scheme() == "http")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/api"
            || p.provider.is_empty()
            || p.provider.len() > 128
            || !p
                .provider
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || p.key_id.is_empty()
            || p.token.len() < 16
            || p.token.len() > 8192
            || !p.token.bytes().all(|b| b.is_ascii_graphic())
            || p.queues.is_empty()
            || p.queues.len() > 16
            || p.volume_players.iter().any(|(name, id)| {
                !p.queues.contains_key(name)
                    || id.trim().is_empty()
                    || id.len() > 256
                    || id.chars().any(char::is_control)
            })
            || !p.accounts.contains(&account)
            || p.queues.iter().any(|(name, id)| {
                id.trim().is_empty()
                    || id.len() > 256
                    || id.chars().any(char::is_control)
                    || !p.room(name, id).valid()
            })
        {
            return None;
        }
        Some(p)
    }

    fn room(&self, name: &str, destination: &str) -> MusicRoom {
        let mut hash = Sha256::new();
        for field in [
            &*self.endpoint,
            &self.provider,
            &self.key_id,
            name,
            destination,
            self.volume_players.get(name).map_or("", String::as_str),
        ] {
            hash.update(field.as_bytes());
            hash.update([0]);
        }
        MusicRoom {
            key: format!("{:x}", hash.finalize()),
            name: name.to_owned(),
            volume: self.volume_players.contains_key(name),
        }
    }

    fn choices(&self) -> Vec<MusicRoom> {
        self.queues
            .iter()
            .map(|(name, id)| self.room(name, id))
            .collect()
    }

    fn transfer(&self, from: &MusicRoom, to: &MusicRoom) -> Option<Value> {
        let source = self.queues.get(&from.name)?;
        let target = self.queues.get(&to.name)?;
        if source == target
            || &self.room(&from.name, source) != from
            || &self.room(&to.name, target) != to
        {
            return None;
        }
        Some(
            json!({"message_id":Uuid::new_v4(),"command":"player_queues/transfer",
               "args":{"source_queue_id":source,"target_queue_id":target}}),
        )
    }

    fn message(
        &self,
        room: &MusicRoom,
        action: RoomAction,
        kind: ItemKind,
        id: Uuid,
    ) -> Option<Value> {
        let queue = self.queues.get(&room.name)?;
        if &self.room(&room.name, queue) != room {
            return None;
        }
        let media = match kind {
            ItemKind::Recording => "track",
            ItemKind::Release => "album",
            _ => return None,
        };
        let mut args = json!({"queue_id":queue});
        let command = match action {
            RoomAction::Replace | RoomAction::Append => {
                args["media"] =
                    json!(format!("{}://{media}/{id}", self.provider));
                args["option"] = json!(if action == RoomAction::Replace {
                    "replace"
                } else {
                    "add"
                });
                "play_media"
            }
            RoomAction::Pause => "pause",
            RoomAction::Resume => "play",
            RoomAction::Next => "next",
            RoomAction::Stop => "stop",
            RoomAction::Previous => "previous",
            RoomAction::BackTen | RoomAction::ForwardTen => {
                args["seconds"] = json!(if action == RoomAction::BackTen {
                    -10
                } else {
                    10
                });
                "skip"
            }
            RoomAction::Quieter | RoomAction::Louder => {
                let player = self.volume_players.get(&room.name)?;
                let command = if action == RoomAction::Quieter {
                    "volume_down"
                } else {
                    "volume_up"
                };
                return Some(
                    json!({"message_id":Uuid::new_v4(),"command":format!("players/cmd/{command}"),
                    "args":{"player_id":player}}),
                );
            }
            RoomAction::Transfer => return None,
        };
        Some(
            json!({"message_id":Uuid::new_v4(),"command":format!("player_queues/{command}"),"args":args}),
        )
    }

    async fn send(&self, message: &Value) -> Result<(), StatusCode> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(8))
            .connect_timeout(Duration::from_secs(3))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let mut response = client
            .post(&self.endpoint)
            .bearer_auth(&self.token)
            .json(message)
            .send()
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        if !response.status().is_success() {
            return Err(StatusCode::BAD_GATEWAY);
        }
        // MA 2.10 returns the command result directly, or a non-2xx error.
        // Accept null/empty success too. Never relay external error content.
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?
        {
            if bytes.len() + chunk.len() > 16384 {
                return Err(StatusCode::BAD_GATEWAY);
            }
            bytes.extend_from_slice(&chunk);
        }
        if !bytes.is_empty() {
            let value: Value = serde_json::from_slice(&bytes)
                .map_err(|_| StatusCode::BAD_GATEWAY)?;
            if value.get("error").is_some_and(|v| !v.is_null())
                || value.get("error_code").is_some()
                || value == false
            {
                return Err(StatusCode::BAD_GATEWAY);
            }
        }
        Ok(())
    }
}

async fn profile(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    session: SessionScope,
    permissions: &UserPermissions,
    detail: &Detail,
) -> Option<Profile> {
    let library = detail.summary.target.library;
    if session != SessionScope::Full
        || !enabled(state)
        || !detail.summary.available
        || !matches!(
            detail.summary.known_kind(),
            Some(ItemKind::Recording | ItemKind::Release)
        )
        || detail.media.as_ref()?.music.as_ref()?.video
        || !corpus.permits_library(library)
    {
        return None;
    }
    require(permissions, permissions::MEDIA_STREAM).ok()?;
    let raw = state
        .config()
        .settings
        .get(&ferrex_settings::catalog::experimental::MUSIC_ROOMS)?;
    let profile = Profile::read(&raw, corpus.account_id())?;
    let key = state
        .connections()
        .now()
        .keys
        .get(&profile.key_id)
        .cloned()?;
    if key.may != May::Music(library.0) {
        return None;
    }
    Grant::authorize(state, profile.key_id.clone(), key)
        .await
        .ok()?;
    // Do not offer an album whose only presentation is video.
    if detail.summary.known_kind() == Some(ItemKind::Release)
        && !detail.orderings.iter().any(|s| s == "album")
    {
        return None;
    }
    Some(profile)
}

pub(in crate::handlers::catalog) async fn offer(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    session: SessionScope,
    permissions: &UserPermissions,
    detail: &mut Detail,
) {
    let choices = profile(state, corpus, session, permissions, detail)
        .await
        .map(|profile| profile.choices())
        .unwrap_or_default();
    if let Some(notes) = &mut detail.media {
        notes.rooms = choices;
    }
}

pub(in crate::handlers::catalog) async fn control(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    Extension(permissions): Extension<UserPermissions>,
    Json(request): Json<RoomRequest>,
) -> Result<Response, StatusCode> {
    if session != SessionScope::Full {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let mut detail = repository(&state)
        .detail(&corpus, request.target)
        .await
        .map_err(status)?;
    let p = profile(&state, &corpus, session, &permissions, &detail)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    let kind = detail.summary.known_kind().ok_or(StatusCode::NOT_FOUND)?;
    let message = match (request.action, request.destination.as_ref()) {
        (RoomAction::Transfer, Some(dest)) => p.transfer(&request.room, dest),
        (_, None) => p.message(
            &request.room,
            request.action,
            kind,
            request.target.item.0,
        ),
        _ => None,
    }
    .ok_or(StatusCode::CONFLICT)?;
    // Construct the bounded response before changing a speaker. There is no
    // automatic retry following an ambiguous transport failure.
    if let Some(notes) = &mut detail.media {
        notes.rooms = p.choices();
    }
    let reply = success(&corpus, detail, MAX_PAGE_BYTES)?;
    p.send(&message).await?;
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_room_commands_are_scoped_by_account_and_configuration() {
        let account = Uuid::new_v4();
        let mut config = json!({"endpoint":"http://127.0.0.1:8095/api",
            "provider":"opensubsonic_demo","token":"unit-test-token-only","key_id":"key",
            "accounts":[account],"queues":{"Kitchen":"player-k"}});
        let p = Profile::read(&config.to_string(), account).unwrap();
        assert!(Profile::read(&config.to_string(), Uuid::new_v4()).is_none());
        let room = p.choices().remove(0);
        let target = Uuid::new_v4();
        let value = p
            .message(&room, RoomAction::Append, ItemKind::Recording, target)
            .unwrap();
        assert_eq!(value["command"], "player_queues/play_media");
        assert_eq!(
            value["args"]["media"],
            format!("opensubsonic_demo://track/{target}")
        );
        assert_eq!(value["args"]["option"], "add");
        assert_eq!(value["args"]["queue_id"], "player-k");
        assert!(!value.to_string().contains(&p.token));
        assert!(
            p.message(&room, RoomAction::Next, ItemKind::Episode, target)
                .is_none()
        );
        assert_eq!(
            p.message(&room, RoomAction::BackTen, ItemKind::Recording, target)
                .unwrap()["args"]["seconds"],
            -10
        );
        assert!(
            p.message(&room, RoomAction::Louder, ItemKind::Recording, target)
                .is_none()
        );
        let mut two = config.clone();
        two["queues"]["Study"] = json!("queue-two");
        two["volume_players"] = json!({"Study":"player-volume"});
        let both = Profile::read(&two.to_string(), account).unwrap();
        let study = both.choices().pop().unwrap();
        let shift = both.transfer(&room, &study).unwrap();
        assert_eq!(shift["command"], "player_queues/transfer");
        assert_eq!(
            shift["args"],
            json!({"source_queue_id":"player-k","target_queue_id":"queue-two"})
        );
        assert!(both.transfer(&room, &room).is_none());
        assert!(p.transfer(&room, &study).is_none());
        assert_eq!(
            both.message(
                &study,
                RoomAction::Quieter,
                ItemKind::Release,
                target
            )
            .unwrap()["args"],
            json!({"player_id":"player-volume"})
        );
        config["queues"]["Kitchen"] = json!("player-b");
        let changed = Profile::read(&config.to_string(), account).unwrap();
        assert!(
            changed
                .message(&room, RoomAction::Stop, ItemKind::Release, target)
                .is_none()
        );
        config["endpoint"] = json!("http://example.invalid/api");
        assert!(Profile::read(&config.to_string(), account).is_none());
    }

    #[tokio::test]
    async fn catalog_room_delivery_sends_a_bearer_and_does_not_retry_or_disclose_failures()
     {
        let account = Uuid::new_v4();
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = json!({"endpoint":format!("http://{}/api",listener.local_addr().unwrap()),
            "provider":"opensubsonic_demo","token":"unit-test-token-only","key_id":"key",
            "accounts":[account],"queues":{"Kitchen":"player-k"}});
        let profile = Profile::read(&config.to_string(), account).unwrap();
        let room = profile.choices().remove(0);
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls = count.clone();
        let app = Router::new().route(
            "/api",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let calls = calls.clone();
                async move {
                    assert_eq!(
                        headers[header::AUTHORIZATION],
                        "Bearer unit-test-token-only"
                    );
                    assert_eq!(body["args"]["queue_id"], "player-k");
                    calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    match body["command"].as_str().unwrap() {
                        "player_queues/play_media" => {
                            assert_eq!(body["args"]["option"], "replace");
                            assert!(
                                body["args"]["media"]
                                    .as_str()
                                    .unwrap()
                                    .starts_with("opensubsonic_demo://album/")
                            );
                            (StatusCode::OK, "null")
                        }
                        "player_queues/next" => (
                            StatusCode::OK,
                            r#"{"error":"speaker unavailable"}"#,
                        ),
                        _ => (StatusCode::FORBIDDEN, "private diagnostic"),
                    }
                }
            }),
        );
        let worker = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let request = |action| {
            profile
                .message(&room, action, ItemKind::Release, Uuid::new_v4())
                .unwrap()
        };
        assert_eq!(profile.send(&request(RoomAction::Replace)).await, Ok(()));
        for action in [RoomAction::Next, RoomAction::Stop] {
            assert_eq!(
                profile.send(&request(action)).await,
                Err(StatusCode::BAD_GATEWAY)
            );
        }
        assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), 3);
        worker.abort();
    }
}
