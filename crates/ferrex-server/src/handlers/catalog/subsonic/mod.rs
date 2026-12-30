//! Read-only OpenSubsonic surface for Music Assistant. The connection key
//! selects one normal Music library. It grants no Ferrex account session.
use super::*;
use crate::infra::{connections::keys, errors::AppResult};
use axum::{body::to_bytes, http::HeaderMap};
use ferrex_console::connections::May;
use ferrex_core::database::repositories::catalog::{MusicIndexQuery, MusicRow};
use serde_json::{Value, json};
use std::collections::BTreeMap;

mod browse;
mod delivery;
pub(super) mod rooms;
mod wire;

type Reply<T> = Result<T, u16>;
type Params = BTreeMap<String, String>;

pub(crate) fn enabled(state: &AppState) -> bool {
    catalog_features(state.config()).music
        && !demo_mode::is_demo_mode(state)
        && state
            .config()
            .settings
            .get(&ferrex_settings::catalog::experimental::MUSIC_BRIDGE)
}

pub(crate) fn routes(state: &AppState) -> Router<AppState> {
    if !enabled(state) {
        return Router::new();
    }
    Router::new()
        .route("/rest/{endpoint}", get(call).post(call))
        .layer(Extension(state.music_audio.clone()))
}

pub(crate) async fn sources(
    state: &AppState,
    corpus: &AuthorizedCorpus,
) -> AppResult<Vec<(Uuid, String)>> {
    if !enabled(state) {
        return Ok(Vec::new());
    }
    Ok(repository(state)
        .library_settings(corpus.account_id())
        .await?
        .into_iter()
        .filter(|s| {
            s.family == LibraryFamily::Music
                && s.schedule.enabled
                && corpus.permits_library(s.id)
        })
        .map(|s| (s.id.0, s.name))
        .collect())
}

#[derive(Clone)]
struct Grant {
    key_id: String,
    digest: String,
    library: LibraryId,
    name: String,
    corpus: AuthorizedCorpus,
}

impl Grant {
    async fn authorize(
        state: &AppState,
        id: String,
        key: keys::Key,
    ) -> Reply<Self> {
        let May::Music(library) = key.may else {
            return Err(50);
        };
        let by = key.made_by.as_ref().and_then(|a| a.id).ok_or(40_u16)?;
        let pool = state.postgres();
        let admins =
            keys::administrators(pool.pool()).await.map_err(|_| 0_u16)?;
        if !admins.contains(&by) {
            return Err(40);
        }
        let corpus = state
            .unit_of_work()
            .content_access
            .resolve_corpus(by)
            .await
            .map_err(|_| 50_u16)?;
        let (_, name) = sources(state, &corpus)
            .await
            .map_err(|_| 0_u16)?
            .into_iter()
            .find(|(current, _)| *current == library)
            .ok_or(50_u16)?;
        Ok(Self {
            key_id: id,
            digest: key.hash,
            library: LibraryId(library),
            name,
            corpus,
        })
    }

    async fn valid(&self, state: &AppState) -> bool {
        let Some(key) =
            state.connections().now().keys.get(&self.key_id).cloned()
        else {
            return false;
        };
        if key.hash != self.digest || key.may != May::Music(self.library.0) {
            return false;
        }
        Self::authorize(state, self.key_id.clone(), key)
            .await
            .is_ok_and(|g| scope(&g.corpus) == scope(&self.corpus))
    }

    fn target(&self, item: Uuid) -> ItemRef {
        ItemRef {
            library: self.library,
            item: ItemId(item),
        }
    }
}

fn fields(
    data: &[u8],
    params: &mut Params,
    key: &mut Option<keys::Given>,
) -> Reply<()> {
    if data.len() > 16 * 1024 {
        return Err(10);
    }
    for (name, value) in url::form_urlencoded::parse(data) {
        if name.eq_ignore_ascii_case("apiKey") {
            if key.is_some() {
                return Err(43);
            }
            *key = Some(keys::Given(value.into_owned()));
        } else if params.len() >= 64
            || params
                .insert(name.into_owned(), value.into_owned())
                .is_some()
        {
            return Err(10);
        }
    }
    Ok(())
}

fn authenticate(
    params: &Params,
    key: Option<keys::Given>,
) -> Reply<keys::Given> {
    if ["u", "p", "t", "s"].iter().any(|k| params.contains_key(*k)) {
        return Err(if key.is_some() {
            43
        } else if params.contains_key("t") {
            41
        } else {
            42
        });
    }
    key.filter(|k| {
        k.0.starts_with(keys::BEGIN)
            && k.0.len() == keys::BEGIN.len() + keys::LENGTH
    })
    .ok_or(40)
}

async fn call(
    State(state): State<AppState>,
    Path(endpoint): Path<String>,
    Extension(conversions): Extension<super::audio::Conversions>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let mut key = parts.extensions.get::<keys::Given>().cloned();
    let mut params = Params::new();
    let mut parsed = fields(
        parts.uri.query().unwrap_or_default().as_bytes(),
        &mut params,
        &mut key,
    );
    if parts.method == axum::http::Method::POST && parsed.is_ok() {
        parsed = match to_bytes(body, 16 * 1024).await {
            Ok(bytes) if bytes.is_empty() => Ok(()),
            Ok(bytes)
                if parts
                    .headers
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|mime| {
                        mime.split(';').next()
                            == Some("application/x-www-form-urlencoded")
                    }) =>
            {
                fields(&bytes, &mut params, &mut key)
            }
            _ => Err(10),
        };
    }
    let format = params.get("f").map_or("xml", String::as_str);
    let endpoint = endpoint.strip_suffix(".view").unwrap_or(&endpoint);
    let result: Reply<Response> = async {
        parsed?;
        if parts.extensions.get::<keys::ConflictingKeys>().is_some() {
            return Err(43);
        }
        let key = authenticate(&params, key)?;
        let (key_id, entry) =
            state.connections().find_key(&key.0).ok_or(40_u16)?;
        let grant = Grant::authorize(&state, key_id, entry).await?;
        state.connections().key_was_used(
            &grant.key_id,
            keys::Use {
                at: chrono::Utc::now(),
                from: None,
                by: keys::program(&parts.headers),
            },
        );
        if !matches!(format, "json" | "xml") {
            return Err(0);
        }
        if params
            .get("musicFolderId")
            .is_some_and(|v| v.parse::<Uuid>().ok() != Some(grant.library.0))
        {
            return Err(70);
        }
        match endpoint {
            "stream" => {
                delivery::stream(
                    &state,
                    &grant,
                    &params,
                    &parts.headers,
                    &conversions,
                )
                .await
            }
            "getPlaylist" => {
                browse::playlist(&state, &grant, id(&params)?, format == "json")
                    .await
            }
            "getCoverArt" => delivery::cover(&state, &grant, &params).await,
            _ => {
                let data =
                    browse::read(&state, &grant, endpoint, &params).await?;
                if endpoint == "getPlaylists" && !grant.valid(&state).await {
                    return Err(40);
                }
                Ok(wire::metadata(format, Ok(data)))
            }
        }
    }
    .await;
    let mut response =
        result.unwrap_or_else(|code| wire::metadata(format, Err(code)));
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

fn id(params: &Params) -> Reply<Uuid> {
    params.get("id").ok_or(10_u16)?.parse().map_err(|_| 70)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_bridge_rejects_ambiguous_and_legacy_credentials() {
        let mut key = None;
        let mut params = Params::new();
        fields(b"f=json&apiKey=one", &mut params, &mut key).unwrap();
        assert_eq!(fields(b"apiKey=two", &mut params, &mut key), Err(43));
        params.insert("u".into(), "somebody".into());
        assert_eq!(authenticate(&params, key).unwrap_err(), 43);
        assert_eq!(authenticate(&params, None).unwrap_err(), 42);
        params.insert("t".into(), "no".into());
        assert_eq!(authenticate(&params, None).unwrap_err(), 41);
    }
}
