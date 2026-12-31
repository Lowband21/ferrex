//! The live side only sees a panel and one stream lease. The source service
//! owns credentials, account state, the origin fence and the shared limit.
use super::{
    Problem, ProviderStation, Reader, Result,
    lineup::MAX_CHANNELS,
    network::{GUIDE_LIMIT, decode},
};
use ferrex_sources::{SourceError, slots::Slot, xtream::Panel};
use futures_util::{StreamExt, TryStreamExt};
use serde_json::Value;
use std::{collections::HashMap, fmt::Debug, hash::Hash};
use tokio_util::io::StreamReader;

use super::{Accounts, Audience, Provider};
use crate::infra::{
    app_state::AppState,
    origins::{Connection, Holder, Origins},
};
use ferrex_core::database::repositories::origins::{self, Kind, Origin};
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;

struct Shared {
    service: Origins,
    pool: PgPool,
}

pub(super) fn accounts(state: &AppState) -> Accounts {
    Arc::new(Shared {
        service: state.origins().clone(),
        pool: state.postgres().pool().clone(),
    })
}

fn authorized(origin: &Origin) -> bool {
    origin.enabled
        && origin.live
        && origin.has_login
        && origin.kind == Kind::Xtream
        && origin.access_ends.is_none_or(|at| at > chrono::Utc::now())
}

// An unspecified limit leaves admission to the shared slot manager.
// Never turn it into an advertised number in the guide.
fn limit(origin: &Origin) -> Option<u16> {
    origin
        .streams()
        .map(|n| u16::try_from(n).unwrap_or(u16::MAX))
}

impl Shared {
    async fn local(&self, id: Uuid) -> Result<Origin> {
        origins::find(&self.pool, id)
            .await
            .map_err(|_| Problem::Access)?
            .filter(authorized)
            .ok_or(Problem::Login)
    }

    async fn account(&self, id: Uuid) -> Result<Arc<Connection>> {
        self.local(id).await?;
        self.service.get(id).await.map_err(|e| match e.code() {
            "source-off" | "source-gone" | "source-sign-in"
            | "source-not-allowed" => Problem::Login,
            "source-busy" => Problem::Busy,
            _ => Problem::Access,
        })
    }
}

#[async_trait::async_trait]
impl Provider for Shared {
    async fn may_watch(&self, id: Uuid, user: Uuid) -> bool {
        self.local(id).await.is_ok()
            && origins::viewers::may_watch(&self.pool, user, id)
                .await
                .unwrap_or(false)
    }

    async fn directory(&self, id: Uuid) -> Result<Vec<ProviderStation>> {
        let account = self.account(id).await?;
        directory(account.panel().ok_or(Problem::Login)?).await
    }

    async fn guide(&self, id: Uuid) -> Result<String> {
        let account = self.account(id).await?;
        guide(account.panel().ok_or(Problem::Login)?).await
    }

    async fn short_guide(
        &self,
        id: Uuid,
        stream: u64,
        channel: Uuid,
    ) -> Result<Vec<super::wire::Programme>> {
        let account = self.account(id).await?;
        short_guide(account.panel().ok_or(Problem::Login)?, stream, channel)
            .await
    }

    async fn limits(&self) -> HashMap<Uuid, u16> {
        origins::all(&self.pool)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|row| {
                (
                    row.id,
                    if authorized(&row) {
                        limit(&row).unwrap_or(u16::MAX)
                    } else {
                        0
                    },
                )
            })
            .collect()
    }

    async fn capacity(&self, id: Uuid) -> Result<(Option<u16>, u16)> {
        let n = limit(&self.local(id).await?);
        let occupied =
            u16::try_from(self.service.in_use(id)).unwrap_or(u16::MAX);
        Ok((n, occupied))
    }

    async fn tune(
        &self,
        id: Uuid,
        stream: u64,
        audience: &Audience,
    ) -> Result<Reader> {
        let account = self.account(id).await?;
        if !audience.permitted(self, id).await {
            return Err(Problem::Login);
        }
        let panel = account.panel().ok_or(Problem::Login)?;
        let slot = account
            .slots()
            .take(Holder::Shared(Uuid::new_v4()))
            .await
            .map_err(problem)?;
        let lifetime = account.clone();
        tune(panel, stream, slot, async move { lifetime.ends().await }).await
    }
}

fn problem(e: SourceError) -> Problem {
    match e {
        SourceError::SignIn | SourceError::Ended => Problem::Login,
        SourceError::Busy
        | SourceError::Replaced
        | SourceError::SlowDown(_) => Problem::Busy,
        SourceError::Gone => Problem::Gone,
        SourceError::Forbidden => Problem::Origin,
        SourceError::Unreachable | SourceError::Waiting => Problem::Access,
        SourceError::CannotSeek | SourceError::Unexpected => Problem::Format,
    }
}

// Only consume provider identifiers and programme metadata. Fields such as
// direct_source and stream_icon can contain private upstream credentials.
fn scalar(row: &Value, key: &str) -> Option<String> {
    match row.get(key)? {
        Value::String(text) if !text.trim().is_empty() => {
            Some(text.trim().to_owned())
        }
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

fn categories(groups: &Value) -> HashMap<String, String> {
    let rows: Box<dyn Iterator<Item = &Value> + '_> = match groups {
        Value::Array(rows) => Box::new(rows.iter()),
        Value::Object(rows) => Box::new(rows.values()),
        _ => return HashMap::new(),
    };
    rows.take(MAX_CHANNELS)
        .filter_map(|g| {
            let name = scalar(g, "category_name")?;
            let id = scalar(g, "category_id")?;
            Some((id, super::guide::label(&name, 120)))
        })
        .collect()
}

fn station(
    row: &Value,
    groups: &HashMap<String, String>,
) -> Option<ProviderStation> {
    if scalar(row, "stream_type")
        .is_some_and(|t| !t.eq_ignore_ascii_case("live"))
        || row.get("drm").is_some_and(|flag| {
            !flag.is_null() && flag != false && flag != 0 && flag != "0"
        })
    {
        return None;
    }
    let stream = scalar(row, "stream_id")?
        .parse::<u64>()
        .ok()
        .filter(|s| *s > 0)?;
    let name = super::guide::label(&scalar(row, "name")?, 160);
    if name.is_empty() {
        return None;
    }
    let number = scalar(row, "channel_num")
        .or_else(|| scalar(row, "num"))
        .unwrap_or_else(|| stream.to_string());
    let group = scalar(row, "category_id")
        .and_then(|s| groups.get(&s).cloned())
        .or_else(|| scalar(row, "category_name"));
    let guide_id = scalar(row, "epg_channel_id").filter(|s| {
        s.len() <= 512 && !s.eq_ignore_ascii_case("null") && s != "0"
    });
    Some(ProviderStation {
        stream,
        name,
        number: super::guide::label(&number, 24),
        group: group.map(|s| super::guide::label(&s, 120)),
        guide_id,
    })
}

/// Category names are optional. Some panels only implement the stream list.
async fn directory(panel: &Panel) -> Result<Vec<ProviderStation>> {
    let groups = match panel.one::<Value>("get_live_categories", &[]).await {
        Ok(value) => categories(&value),
        Err(SourceError::Unexpected | SourceError::Gone) => HashMap::new(),
        Err(error) => return Err(problem(error)),
    };
    let mut rows = panel.rows::<Value>("get_live_streams", &[]).boxed();
    let mut out = Vec::new();
    while let Some(batch) = rows.try_next().await.map_err(problem)? {
        for row in batch.good {
            if let Some(s) = station(&row, &groups) {
                if out.len() >= MAX_CHANNELS {
                    return Err(Problem::Large);
                }
                out.push(s);
            }
        }
    }
    if out.is_empty() {
        return Err(Problem::Empty);
    }
    Ok(out)
}

async fn guide(panel: &Panel) -> Result<String> {
    let xml = panel.xmltv(GUIDE_LIMIT).await.map_err(problem)?;
    tokio::task::spawn_blocking(move || decode(xml, GUIDE_LIMIT))
        .await
        .map_err(|_| Problem::Format)?
}

/// Keep the lease on the same reader as the response body. Cancellation,
/// including during admission or a stalled read, releases it without a pump.
async fn tune<K>(
    panel: &Panel,
    stream: u64,
    slot: Slot<K>,
    disconnected: impl Future<Output = ()> + Send + 'static,
) -> Result<Reader>
where
    K: Clone + Eq + Hash + Debug + Send + Sync + 'static,
{
    let key = stream.to_string();
    let mut disconnected = Box::pin(disconnected);
    let opened = tokio::select! {
        biased;
        _=&mut disconnected=>return Err(Problem::Login),
        _=slot.ends()=>return Err(Problem::Busy),
        result=panel.open("live",&key,"ts",ferrex_sources::provider::Part::default())=>result.map_err(problem)?,
    };
    let bytes = opened
        .body
        .map_err(|e| std::io::Error::other(problem(e)))
        .take_until(async move {
            tokio::select! {
                _=disconnected=>{},
                _=slot.ends()=>{},
            }
        })
        .boxed();
    Ok(Box::new(StreamReader::new(bytes)))
}

// Panels vary between plain text and standard Base64. Keep ordinary words
// intact if decoding fails, including when the result is binary data.
fn programme_text(row: &Value, field: &str, limit: usize) -> Option<String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let raw = scalar(row, field)?;
    let plain = STANDARD
        .decode(&raw)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|s| {
            !s.trim().is_empty()
                && s.chars().all(|c| !c.is_control() || c.is_whitespace())
        });
    let value = super::guide::label(plain.as_deref().unwrap_or(&raw), limit);
    (!value.is_empty()).then_some(value)
}

fn programme(
    row: &Value,
    channel: uuid::Uuid,
) -> Option<super::wire::Programme> {
    use super::{
        guide::{airing_id, classify},
        wire::{Genre, Programme},
    };
    let instant = |key| {
        let unix = scalar(row, key)?.parse::<i64>().ok()?;
        (0..=253402300799).contains(&unix).then_some(unix)
    };
    let start = instant("start_timestamp")?;
    let end = instant("stop_timestamp").or_else(|| instant("end_timestamp"))?;
    if end <= start || end - start > 7 * 86400 {
        return None;
    }
    let number = |key| {
        scalar(row, key)?
            .parse::<u16>()
            .ok()
            .filter(|v| *v <= i16::MAX as u16)
    };
    let season = number("season");
    let episode = number("episode");
    let categories = scalar(row, "category_name")
        .or_else(|| scalar(row, "category"))
        .into_iter()
        .map(|s| super::guide::label(&s, 80))
        .collect::<Vec<_>>();
    let genre = classify(&categories, season, episode);
    let marker = |key| {
        row.get(key).and_then(|v| match v {
            Value::Bool(b) => Some(*b),
            _ if v == "1" || v == 1 => Some(true),
            _ if v == "0" || v == 0 => Some(false),
            _ => None,
        })
    };
    let new = if marker("previously_shown") == Some(true) {
        Some(false)
    } else {
        marker("is_new").or_else(|| marker("new"))
    };
    Some(Programme {
        id: airing_id(channel, start),
        end_inferred: false,
        start,
        end,
        title: programme_text(row, "title", 256)?,
        subtitle: programme_text(row, "sub_title", 256),
        description: programme_text(row, "description", 2048),
        genre,
        season: season.filter(|_| genre != Genre::Film),
        episode: episode.filter(|_| genre != Genre::Film),
        new,
        categories,
        date: None,
    })
}

async fn short_guide(
    panel: &Panel,
    stream: u64,
    channel: uuid::Uuid,
) -> Result<Vec<super::wire::Programme>> {
    let params = [
        ("stream_id", stream.to_string()),
        ("limit", "256".to_owned()),
    ];
    for (action, args) in [
        ("get_short_epg", &params[..]),
        ("get_simple_data_table", &params[..1]),
    ] {
        let data = match panel.one::<Value>(action, args).await {
            Ok(body) => body,
            Err(SourceError::Gone | SourceError::Unexpected) => continue,
            Err(error) => return Err(problem(error)),
        };
        let Some(rows) = data.get("epg_listings").unwrap_or(&data).as_array()
        else {
            continue;
        };
        let mut programmes = rows
            .iter()
            .take(4096)
            .filter_map(|row| programme(row, channel))
            .collect::<Vec<_>>();
        programmes.sort_by_key(|entry| entry.start);
        programmes.dedup_by_key(|entry| entry.start);
        programmes.truncate(512);
        if !programmes.is_empty() {
            return Ok(programmes);
        }
    }
    Ok(vec![])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::broadcast::{
        Accounts, Provider, Settings, feed::Feed, tests::serve,
    };
    use async_trait::async_trait;
    use axum::{
        Router,
        body::{Body, Bytes},
        extract::Query,
        http::{HeaderMap, StatusCode},
        routing::get,
    };
    use ferrex_sources::{slots::Slots, xtream::Login};
    use std::{convert::Infallible, sync::Arc, time::Duration};
    use tokio::io::AsyncReadExt;
    use uuid::Uuid;

    struct Fixture {
        panel: Panel,
        slots: Arc<Slots<Uuid>>,
    }

    #[async_trait]
    impl Provider for Fixture {
        async fn may_watch(&self, _: Uuid, user: Uuid) -> bool {
            !user.is_nil()
        }
        async fn directory(&self, _: Uuid) -> Result<Vec<ProviderStation>> {
            directory(&self.panel).await
        }
        async fn guide(&self, _: Uuid) -> Result<String> {
            guide(&self.panel).await
        }
        async fn short_guide(
            &self,
            _: Uuid,
            stream: u64,
            channel: Uuid,
        ) -> Result<Vec<super::super::wire::Programme>> {
            short_guide(&self.panel, stream, channel).await
        }
        async fn capacity(&self, _: Uuid) -> Result<(Option<u16>, u16)> {
            Ok((Some(1), self.slots.in_use() as u16))
        }
        async fn tune(
            &self,
            id: Uuid,
            stream: u64,
            audience: &Audience,
        ) -> Result<Reader> {
            if !audience.permitted(self, id).await {
                return Err(Problem::Login);
            }
            let slot =
                self.slots.take(Uuid::new_v4()).await.map_err(problem)?;
            tune(&self.panel, stream, slot, std::future::pending()).await
        }
    }

    fn valid(args: &HashMap<String, String>) -> bool {
        args.get("username").is_some_and(|v| v == "viewer one")
            && args.get("password").is_some_and(|v| v == "fixture&key")
    }

    async fn catalogue(
        Query(args): Query<HashMap<String, String>>,
    ) -> std::result::Result<&'static str, StatusCode> {
        if !valid(&args) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        match args.get("action").map(String::as_str) {
            Some("get_short_epg")
                if args.get("stream_id").is_some_and(|v| v == "54") =>
            {
                Ok(r#"{"epg_listings":[
                    {"start_timestamp":"1800000350","stop_timestamp":1800000650,"title":"Local evening news","category":"News","now_playing":1},
                    {"start_timestamp":1800000050,"stop_timestamp":"1800000350","title":"RGF3bg==","description":"THVtaW5vc2l0eQ==","is_new":1},
                    {"start_timestamp":"invalid","title":"No"},
                    {"start_timestamp":1800000350,"stop_timestamp":1800000650,"title":"duplicate"}
                ]}"#)
            }
            Some("get_live_categories") => {
                Ok(r#"[{"category_id":8,"category_name":"Documentary"}]"#)
            }
            Some("get_live_streams") => Ok(r#"[
                {"stream_id":"54","stream_type":"live","num":7,"epg_channel_id":"field",
                 "category_id":"8","name":"Field Notes","direct_source":"https://other.invalid/ignored","stream_icon":"private-icon"},
                {"stream_id":55,"name":"Local 2","category_id":"8","channel_num":"7.2"},
                {"stream_id":56,"name":"Protected","drm":1},
                {"stream_id":57,"name":"Feature","stream_type":"movie"},
                {"stream_id":"unlisted","name":"Ignore"}
            ]"#),
            _ => Err(StatusCode::BAD_REQUEST),
        }
    }

    #[tokio::test]
    async fn one_xtream_login_handles_the_guide_and_a_continuous_channel_with_one_shared_slot()
     {
        let address=serve(Router::new()
            .route("/tv/player_api.php",get(catalogue))
            .route("/tv/xmltv.php",get(|Query(args):Query<HashMap<String,String>>|async move{
                if !valid(&args) || args.len()!=2 {return Err(StatusCode::FORBIDDEN)}
                Ok(r#"<tv><channel id="field"><display-name>Field Notes</display-name></channel>
                    <programme channel="field" start="20261201091500 +0000" stop="20261201094500 +0000"><title>Night migration</title><new/></programme></tv>"#)
            }))
            .route("/tv/live/viewer%20one/fixture&key/54.ts",get(|headers:HeaderMap|async move{
                if headers.contains_key("range") || headers.contains_key("referer") {return Err(StatusCode::BAD_REQUEST)}
                let data=futures_util::stream::once(async {Ok::<Bytes,Infallible>(Bytes::from_static(b"on air"))})
                    .chain(futures_util::stream::pending());
                Ok(Body::from_stream(data))
            }))
            .route("/tv/live/viewer%20one/fixture&key/55.ts",get(||async{StatusCode::SERVICE_UNAVAILABLE}))
        ).await;
        let login = Login::new(
            &format!("{address}/tv/get.php"),
            "viewer one",
            "fixture&key",
        )
        .unwrap();
        let panel = Panel::new(login).await.unwrap();
        assert!(panel.xmltv(10).await.is_err());
        let slots = Slots::<Uuid>::new(Some(1));
        let accounts: Accounts = Arc::new(Fixture {
            panel: panel.clone(),
            slots: slots.clone(),
        });
        let id = Uuid::new_v4();
        let setup=Settings::parse(&format!("[storage]\ndirectory='/dvr'\n[[sources]]\nkind='xtream'\nname='Fixture'\nid='{id}'\nall_users=true")).unwrap();
        let source = &setup.sources[0];
        let data = source.refresh(&accounts).await.unwrap();
        assert_eq!(data.channels.len(), 2);
        let first = data
            .channels
            .iter()
            .find(|c| c.station.number == "7")
            .unwrap();
        assert_eq!(first.station.group.as_deref(), Some("Documentary"));
        assert_eq!(first.station.programmes[0].title, "Night migration");
        let short = accounts
            .short_guide(id, 54, first.station.id)
            .await
            .unwrap();
        assert_eq!(short.len(), 2);
        assert_eq!(short[0].title, "Dawn");
        assert_eq!(short[0].description.as_deref(), Some("Luminosity"));
        assert_eq!(short[0].new, Some(true));
        assert_eq!(short[1].new, None);
        assert_eq!(short[1].genre, super::super::wire::Genre::News);
        let view = format!(
            "{panel:?} {data:?} {}",
            serde_json::to_string(&first.station).unwrap()
        );
        for secret in
            ["fixture&key", "viewer one", "other.invalid", "private-icon"]
        {
            assert!(!view.contains(secret));
        }
        let audience = Audience::default();
        let _denied = audience.join(Uuid::nil());
        assert!(matches!(
            accounts.tune(id, 54, &audience).await,
            Err(Problem::Login)
        ));
        let viewer = Uuid::new_v4();
        let first_view = audience.join(viewer);
        let second_view = audience.join(viewer);
        drop(first_view);
        let vod = slots.take(Uuid::new_v4()).await.unwrap();
        assert!(matches!(
            Feed::open(source, first, &accounts, &audience).await,
            Err(Problem::Busy)
        ));
        drop(vod);
        assert!(matches!(
            accounts.tune(id, 55, &audience).await,
            Err(Problem::Busy)
        ));
        assert_eq!(slots.in_use(), 0);
        let mut live = Feed::open(source, first, &accounts, &audience)
            .await
            .unwrap();
        let part = tokio::time::timeout(Duration::from_secs(3), live.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(&part.data[..], b"on air");
        drop(second_view);
        assert!(matches!(
            accounts.tune(id, 54, &audience).await,
            Err(Problem::Login)
        ));
        assert_eq!(slots.in_use(), 1);
        assert_eq!(
            slots.take(Uuid::new_v4()).await.unwrap_err(),
            SourceError::Busy
        );
        drop(live);
        assert_eq!(slots.in_use(), 0);
        // Even a stalled channel can be retired by its own holder.
        let key = Uuid::new_v4();
        let old = slots.take(key).await.unwrap();
        let mut input =
            tune(&panel, 54, old, std::future::pending()).await.unwrap();
        let mut first = [0; 6];
        input.read_exact(&mut first).await.unwrap();
        let replacement = async { slots.take(key).await.unwrap() };
        let finish = async {
            let n = input.read(&mut first).await.unwrap();
            drop(input);
            n
        };
        let (n, new) = tokio::join!(finish, replacement);
        assert_eq!(n, 0);
        drop(new);
        assert_eq!(slots.in_use(), 0);
        // Turning off an origin must also stop a blocked reader, even when
        // no other consumer tries to claim its slot.
        let stop = tokio_util::sync::CancellationToken::new();
        let slot = slots.take(key).await.unwrap();
        let mut input = tune(&panel, 54, slot, stop.clone().cancelled_owned())
            .await
            .unwrap();
        input.read_exact(&mut first).await.unwrap();
        stop.cancel();
        let eof = tokio::time::timeout(
            Duration::from_secs(1),
            input.read(&mut first),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(eof, 0);
        drop(input);
        let slot = slots.take(key).await.unwrap();
        assert!(matches!(
            tune(&panel, 54, slot, stop.cancelled_owned()).await,
            Err(Problem::Login)
        ));
        assert_eq!(slots.in_use(), 0);
    }
}
