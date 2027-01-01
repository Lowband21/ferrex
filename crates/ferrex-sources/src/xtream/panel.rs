//! Requests to one account.

mod guide;

use super::{login::Login, wire};
use crate::{
    array::Entries,
    error::SourceError,
    fence::Fence,
    offer::Account,
    provider::{Opened, Part, opened},
};
use futures_util::{Stream, TryStreamExt, stream};
use reqwest::{
    Client, RequestBuilder, Response, StatusCode,
    header::{self, HeaderMap},
};
use serde::de::DeserializeOwned;
use std::{
    fmt,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{sync::Mutex, time::timeout};
use url::Url;

/// Longest wait for a connection.
const CONNECT: Duration = Duration::from_secs(5);
/// Longest wait for the next bytes of an answer.
const SILENCE: Duration = Duration::from_secs(30);
/// Longest wait for a small answer, and for all of one that comes slowly.
const ANSWER: Duration = Duration::from_secs(20);
const WHOLE: Duration = Duration::from_secs(60);
/// Longest wait for the first bytes of a list. Some servers gather all of it
/// before they send any.
const LIST: Duration = Duration::from_secs(120);
/// Longest wait for the first bytes of a film.
const OPEN: Duration = Duration::from_secs(20);
/// Time between two requests about single titles. They make the provider ask
/// somebody else, and too many of them lock an account.
const PACE: Duration = Duration::from_millis(250);
/// Longest answer about one title.
const ONE: usize = 16 * 1024 * 1024;
/// Longest wait for a picture, and the largest one. A list has many of them.
const PICTURE: Duration = Duration::from_secs(10);
const DOTS: usize = 4 * 1024 * 1024;
/// Longest list.
const ALL: u64 = 512 * 1024 * 1024;
/// Entries of a list that are handed on together.
const BATCH: usize = 500;

/// One account at one provider. Clones share its pace.
#[derive(Clone)]
pub struct Panel {
    login: Login,
    http: Client,
    fence: Fence,
    last: Arc<Mutex<Option<Instant>>>,
}

/// Some entries of a list.
#[derive(Debug)]
pub struct Rows<Row> {
    /// In the order of the list.
    pub good: Vec<Row>,
    /// Entries that made no sense.
    pub bad: usize,
}

impl fmt::Debug for Panel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Panel")
            .field("login", &self.login)
            .finish_non_exhaustive()
    }
}

impl Panel {
    /// Gets ready to ask. Nothing goes to the provider yet.
    pub async fn new(login: Login) -> Result<Self, SourceError> {
        let fence = Fence::around(login.address()).await;
        Self::within(login, fence)
    }

    /// The same for an account that somebody connected earlier, at `home` or
    /// outside.
    pub async fn kept(login: Login, home: bool) -> Result<Self, SourceError> {
        let fence = Fence::kept(login.address(), home).await;
        Self::within(login, fence)
    }

    /// Whether the panel is in the same house as this server.
    pub fn is_home(&self) -> bool {
        self.fence.is_home()
    }

    fn within(login: Login, fence: Fence) -> Result<Self, SourceError> {
        let http = Client::builder()
            .no_proxy()
            // It would hand the login to whoever a film comes from.
            .referer(false)
            .redirect(fence.policy())
            .dns_resolver(Arc::new(fence.clone()))
            .connect_timeout(CONNECT)
            .read_timeout(SILENCE)
            .user_agent(concat!("Ferrex/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            login,
            http,
            fence,
            last: Arc::default(),
        })
    }

    /// Whose account it is.
    pub fn login(&self) -> &Login {
        &self.login
    }

    /// Signs in, and says what the account may do.
    pub async fn account(&self) -> Result<Account, SourceError> {
        let url = self.login.question(None, &[]);
        let answer: wire::SignIn = self.ask(url).await?;
        answer.account()
    }

    async fn ask<Answer: DeserializeOwned>(
        &self,
        url: Url,
    ) -> Result<Answer, SourceError> {
        let answer = async { read(self.get(url, ANSWER).await?).await };
        let answer = timeout(WHOLE, answer).await;
        answer.map_err(|_| SourceError::Unreachable)?
    }

    /// Asks about one title. Requests of this kind wait for each other.
    pub async fn one<Answer: DeserializeOwned>(
        &self,
        action: &str,
        more: &[(&'static str, String)],
    ) -> Result<Answer, SourceError> {
        let mut last = self.last.lock().await;
        if let Some(rest) =
            last.and_then(|last| PACE.checked_sub(last.elapsed()))
        {
            tokio::time::sleep(rest).await;
        }
        let url = self.login.question(Some(action), more);
        let answer = self.ask(url).await;
        *last = Some(Instant::now());
        answer
    }

    /// Asks for a list, however long it is.
    pub fn rows<Row: DeserializeOwned + Send + 'static>(
        &self,
        action: &str,
        more: &[(&'static str, String)],
    ) -> impl Stream<Item = Result<Rows<Row>, SourceError>> + Send + use<Row>
    {
        let url = self.login.question(Some(action), more);
        let panel = self.clone();
        let start = async move {
            let response = panel.get(url, LIST).await?;
            Ok::<_, SourceError>(List {
                panel,
                response,
                read: 0,
                entries: Entries::new(),
            })
        };
        let rows = |mut list: List| async move {
            let rows = list.next().await?;
            Ok::<_, SourceError>(rows.map(|rows| (rows, list)))
        };
        stream::once(start)
            .map_ok(move |list| stream::try_unfold(list, rows))
            .try_flatten()
    }

    /// Opens a part of something to play: `folder` is `movie`, `series` or
    /// `live`. It counts as one of the account's streams until the body is
    /// dropped.
    pub async fn open(
        &self,
        folder: &str,
        key: &str,
        container: &str,
        part: Part,
    ) -> Result<Opened, SourceError> {
        let url = self.login.media(folder, key, container);
        let url = url.ok_or(SourceError::Unexpected)?;
        let request = self
            .http
            .get(url)
            .header(header::ACCEPT_ENCODING, "identity");
        // Some tuners reject even an open-ended byte range on live TV.
        let request = if folder == "live" && part == Part::default() {
            request
        } else {
            request.header(header::RANGE, part.range())
        };
        let response = timeout(OPEN, send(request)).await;
        let response = response.map_err(|_| SourceError::Unreachable)??;
        opened(response, part)
    }

    /// Gets a picture from where the provider says that it is. That can be
    /// anywhere on the Internet, and the login does not go along.
    pub async fn picture(&self, address: &str) -> Result<Vec<u8>, SourceError> {
        let url = Url::parse(address).map_err(|_| SourceError::Unexpected)?;
        if !self.fence.allows_url(&url) {
            return Err(SourceError::Forbidden);
        }
        let answer = async { whole(self.get(url, PICTURE).await?, DOTS).await };
        let answer = timeout(PICTURE, answer).await;
        answer.map_err(|_| SourceError::Unreachable)?
    }

    async fn get(
        &self,
        url: Url,
        patience: Duration,
    ) -> Result<Response, SourceError> {
        let answer = timeout(patience, send(self.http.get(url))).await;
        let answer = answer.map_err(|_| SourceError::Unreachable)??;
        match answer.status() {
            status if status.is_success() => Ok(answer),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                Err(SourceError::SignIn)
            }
            StatusCode::NOT_FOUND | StatusCode::GONE => Err(SourceError::Gone),
            StatusCode::TOO_MANY_REQUESTS => {
                Err(SourceError::SlowDown(pause(answer.headers())))
            }
            status if status.is_server_error() => Err(SourceError::Unreachable),
            _ => Err(SourceError::Unexpected),
        }
    }
}

/// Sends a request that changes nothing. A connection that was kept for the
/// next one can be gone by then, which says nothing about the panel.
async fn send(request: RequestBuilder) -> Result<Response, reqwest::Error> {
    let again = request.try_clone();
    let broke = |error: &reqwest::Error| {
        error.is_request() && !error.is_connect() && !error.is_timeout()
    };
    match (request.send().await, again) {
        (Err(error), Some(again)) if broke(&error) => again.send().await,
        (answer, _) => answer,
    }
}

struct List {
    panel: Panel,
    response: Response,
    read: u64,
    entries: Entries,
}

impl List {
    /// The next entries. `None` after the last one.
    async fn next<Row: DeserializeOwned>(
        &mut self,
    ) -> Result<Option<Rows<Row>>, SourceError> {
        let mut rows = Rows {
            good: Vec::new(),
            bad: 0,
        };
        while rows.good.len() + rows.bad < BATCH {
            let Some(bytes) = self.response.chunk().await? else {
                if !self.entries.is_complete() {
                    return Err(self.what_it_was().await);
                }
                break;
            };
            self.read += bytes.len() as u64;
            let taken =
                self.entries.feed(
                    &bytes,
                    |entry| match serde_json::from_slice(entry) {
                        Ok(row) => rows.good.push(row),
                        Err(_) => rows.bad += 1,
                    },
                );
            if taken.is_err() || self.read > ALL {
                return Err(self.what_it_was().await);
            }
        }
        let any = !rows.good.is_empty() || rows.bad > 0;
        Ok(any.then_some(rows))
    }

    /// Some servers answer every question with the state of the account once
    /// the login no longer works. A new sign-in says what is wrong.
    async fn what_it_was(&self) -> SourceError {
        match self.panel.account().await {
            Ok(_) => SourceError::Unexpected,
            Err(error) => error,
        }
    }
}

async fn whole(
    mut response: Response,
    most: usize,
) -> Result<Vec<u8>, SourceError> {
    let mut answer = Vec::new();
    while let Some(bytes) = response.chunk().await? {
        if answer.len() + bytes.len() > most {
            return Err(SourceError::Unexpected);
        }
        answer.extend_from_slice(&bytes);
    }
    Ok(answer)
}

async fn read<Answer: DeserializeOwned>(
    response: Response,
) -> Result<Answer, SourceError> {
    let answer = whole(response, ONE).await?;
    let mark = b"\xEF\xBB\xBF";
    let answer = answer.strip_prefix(mark).unwrap_or(&answer);
    serde_json::from_slice(answer).map_err(|_| SourceError::Unexpected)
}

fn pause(headers: &HeaderMap) -> Option<Duration> {
    let seconds = headers.get(header::RETRY_AFTER)?.to_str().ok()?;
    let seconds: u64 = seconds.trim().parse().ok()?;
    Some(Duration::from_secs(seconds.min(3600)))
}
