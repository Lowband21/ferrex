//! Allowlisted signed records and expiring connection codes. No media forwarding.
use anyhow::{Context, ensure};
use axum::{
    Json, Router,
    extract::{
        ConnectInfo, DefaultBodyLimit, Path as RoutePath, Request, State,
    },
    http::{StatusCode, header},
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use ferrex_connect::{
    EndpointId,
    discovery::{
        CODE_LIFETIME, MAX_RECORD_BYTES, PublicationReceipt,
        SignedAddressRecord, unix_now, valid_code,
    },
    persistence::StateDirectory,
};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, SocketAddr},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Debug)]
struct Code {
    key: String,
    expires_at: u64,
}

/// Durable high water, ephemeral short codes. A restart intentionally retires codes.
#[derive(Debug)]
pub struct Store {
    disk: StateDirectory,
    allowed: HashSet<String>,
    records: HashMap<String, SignedAddressRecord>,
    codes: HashMap<String, Code>,
    failed: bool,
}
impl Store {
    pub fn open(path: &Path, keys: &[String]) -> anyhow::Result<Self> {
        ensure!(
            !keys.is_empty() && keys.len() <= 512,
            "configure one to 512 approved server keys"
        );
        let allowed: HashSet<String> = keys
            .iter()
            .map(|key| key.parse::<EndpointId>().map(|key| key.to_string()))
            .collect::<Result<_, _>>()?;
        let disk = StateDirectory::open(path)?;
        let mut records = HashMap::new();
        for key in &allowed {
            if let Some(record) = disk.read::<SignedAddressRecord>(
                &format!("{key}.json"),
                MAX_RECORD_BYTES,
            )? {
                record
                    .verify_structure()
                    .context("invalid stored high-water record")?;
                ensure!(
                    record.record.endpoint_key == *key,
                    "stored record key mismatch"
                );
                records.insert(key.clone(), record);
            }
        }
        Ok(Self {
            disk,
            allowed,
            records,
            codes: HashMap::new(),
            failed: false,
        })
    }

    pub fn publish(
        &mut self,
        record: SignedAddressRecord,
        now: u64,
    ) -> anyhow::Result<PublicationReceipt> {
        ensure!(
            !self.failed,
            "directory storage is unavailable; repair and restart"
        );
        let key = &record.record.endpoint_key;
        ensure!(
            self.allowed.contains(key),
            "server is not approved for this directory"
        );
        record.verify_at(now)?;
        if let Some(old) = self.records.get(key) {
            ensure!(
                old.record.server_id == record.record.server_id,
                "server UUID cannot change under a directory key"
            );
            ensure!(
                record.record.sequence > old.record.sequence || *old == record,
                "address record replay refused"
            );
        }
        // The response is never acknowledged before the high water is durable.
        if self.records.get(key) != Some(&record) {
            if let Err(error) = self.disk.write(&format!("{key}.json"), &record)
            {
                // Rename may have succeeded before a parent fsync failed. No
                // further response may rely on an uncertain high-water mark.
                self.failed = true;
                return Err(error);
            }
        }
        self.codes.retain(|_, value| value.expires_at > now);
        let existing = self.codes.iter().find(|(_, value)| value.key == *key);
        let receipt = if let Some((code, value)) = existing {
            PublicationReceipt {
                code: code.clone(),
                expires_at: value.expires_at,
            }
        } else {
            // Ten independent 5-bit symbols: 50 bits; rejection budgets apply before lookup.
            let code = loop {
                let candidate: String = (0..10)
                    .map(|_| {
                        b"0123456789ABCDEFGHJKMNPQRSTVWXYZ"
                            [(rand::random::<u8>() & 31) as usize]
                            as char
                    })
                    .collect();
                if !self.codes.contains_key(&candidate) {
                    break candidate;
                }
            };
            let expires_at =
                now.checked_add(CODE_LIFETIME).context("invalid clock")?;
            self.codes.insert(
                code.clone(),
                Code {
                    key: key.clone(),
                    expires_at,
                },
            );
            PublicationReceipt { code, expires_at }
        };
        self.records.insert(key.clone(), record);
        Ok(receipt)
    }
    pub fn lookup(&self, key: &str, now: u64) -> Option<SignedAddressRecord> {
        if self.failed {
            return None;
        }
        self.records
            .get(key)
            .filter(|record| {
                record.record.expires_at > now
                    && record.record.issued_at <= now.saturating_add(30)
            })
            .cloned()
    }
    pub fn join(&self, code: &str, now: u64) -> Option<SignedAddressRecord> {
        if !valid_code(code) {
            return None;
        }
        self.codes
            .get(code)
            .filter(|code| code.expires_at > now)
            .and_then(|code| self.lookup(&code.key, now))
    }
}

#[derive(Default, Debug)]
struct Limits {
    global: Option<Bucket>,
    peers: HashMap<IpAddr, Bucket>,
    publishers: HashMap<String, Bucket>,
}
#[derive(Debug)]
struct Bucket {
    since: Instant,
    count: u32,
}
impl Bucket {
    fn take(&mut self, now: Instant, max: u32) -> bool {
        if now.duration_since(self.since) >= Duration::from_secs(60) {
            self.since = now;
            self.count = 0;
        }
        if self.count >= max {
            return false;
        }
        self.count += 1;
        true
    }
}
impl Limits {
    fn request(&mut self, peer: IpAddr, code: bool, now: Instant) -> bool {
        if !self
            .global
            .get_or_insert(Bucket {
                since: now,
                count: 0,
            })
            .take(now, 600)
        {
            return false;
        }
        self.peers.retain(|_, bucket| {
            now.duration_since(bucket.since) < Duration::from_secs(60)
        });
        if self.peers.len() >= 4096 && !self.peers.contains_key(&peer) {
            return false;
        }
        self.peers
            .entry(peer)
            .or_insert(Bucket {
                since: now,
                count: 0,
            })
            .take(now, if code { 20 } else { 60 })
    }
    fn publication(&mut self, key: &str, now: Instant) -> bool {
        self.publishers.retain(|_, bucket| {
            now.duration_since(bucket.since) < Duration::from_secs(60)
        });
        if self.publishers.len() >= 512 && !self.publishers.contains_key(key) {
            return false;
        }
        self.publishers
            .entry(key.to_owned())
            .or_insert(Bucket {
                since: now,
                count: 0,
            })
            .take(now, 6)
    }
}

#[derive(Clone, Debug)]
struct App {
    store: Arc<tokio::sync::Mutex<Store>>,
    allowed: Arc<HashSet<String>>,
    limits: Arc<Mutex<Limits>>,
}

pub fn router(store: Store) -> Router {
    let state = App {
        allowed: Arc::new(store.allowed.clone()),
        store: Arc::new(tokio::sync::Mutex::new(store)),
        limits: Arc::new(Mutex::new(Limits::default())),
    };
    Router::new()
        .route("/v1/records", post(publish))
        .route("/v1/servers/{key}", get(lookup))
        .route("/v1/join/{code}", get(join))
        .route("/health", get(health))
        .layer(DefaultBodyLimit::max(MAX_RECORD_BYTES))
        .layer(from_fn_with_state(state.clone(), limit))
        .with_state(state)
}

async fn limit(
    State(state): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    let allowed = state.limits.lock().is_ok_and(|mut limits| {
        limits.request(
            peer.ip(),
            request.uri().path().starts_with("/v1/join/"),
            Instant::now(),
        )
    });
    if !allowed {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    let mut response =
        match tokio::time::timeout(Duration::from_secs(5), next.run(request))
            .await
        {
            Ok(response) => response,
            Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
        };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}
async fn publish(
    State(state): State<App>,
    Json(record): Json<SignedAddressRecord>,
) -> Result<Json<PublicationReceipt>, StatusCode> {
    let key = &record.record.endpoint_key;
    if !state.allowed.contains(key) {
        return Err(StatusCode::FORBIDDEN);
    }
    if !state
        .limits
        .lock()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .publication(key, Instant::now())
    {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    let now = unix_now().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    // Isolate fsync from the HTTP executor. Request limits bound pending writes.
    tokio::task::spawn_blocking(move || {
        let mut store = state.store.blocking_lock();
        store.publish(record, now).map(Json).map_err(|_| {
            if store.failed {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::BAD_REQUEST
            }
        })
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
}
async fn lookup(
    State(state): State<App>,
    RoutePath(key): RoutePath<String>,
) -> Result<Json<SignedAddressRecord>, StatusCode> {
    let now = unix_now().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    state
        .store
        .lock()
        .await
        .lookup(&key, now)
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}
async fn join(
    State(state): State<App>,
    RoutePath(code): RoutePath<String>,
) -> Result<Json<SignedAddressRecord>, StatusCode> {
    let now = unix_now().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    state
        .store
        .lock()
        .await
        .join(&code, now)
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

async fn health(State(state): State<App>) -> StatusCode {
    if state.store.lock().await.failed {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::OK
    }
}
