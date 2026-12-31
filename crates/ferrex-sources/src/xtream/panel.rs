//! Requests to one account.

use super::{login::Login, wire};
use crate::{
    array::Entries,
    error::SourceError,
    fence::Fence,
    offer::Account,
    provider::{Opened, Part},
};
use futures_util::{Stream, StreamExt, TryStreamExt, stream};
use reqwest::{
    Client, Response, StatusCode,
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
/// Longest list.
const ALL: u64 = 512 * 1024 * 1024;
/// Entries of a list that are handed on together.
const BATCH: usize = 500;

/// One account at one provider. Clones share its pace.
#[derive(Clone)]
pub struct Panel {
    login: Login,
    http: Client,
    home: bool,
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
        self.home
    }

    fn within(login: Login, fence: Fence) -> Result<Self, SourceError> {
        let home = fence.is_home();
        let http = Client::builder()
            .no_proxy()
            // It would hand the login to whoever a film comes from.
            .referer(false)
            .redirect(fence.policy())
            .dns_resolver(Arc::new(fence))
            .connect_timeout(CONNECT)
            .read_timeout(SILENCE)
            .user_agent(concat!("Ferrex/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            login,
            http,
            home,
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
        let range = match part.to {
            Some(to) => format!("bytes={}-{to}", part.from),
            None => format!("bytes={}-", part.from),
        };
        let request = self
            .http
            .get(url)
            .header(header::RANGE, range)
            // Counting bytes only works on the file as it is.
            .header(header::ACCEPT_ENCODING, "identity");
        let response = timeout(OPEN, request.send()).await;
        let response = response.map_err(|_| SourceError::Unreachable)??;
        opened(response, part)
    }

    async fn get(
        &self,
        url: Url,
        patience: Duration,
    ) -> Result<Response, SourceError> {
        let answer = timeout(patience, self.http.get(url).send()).await;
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

async fn read<Answer: DeserializeOwned>(
    mut response: Response,
) -> Result<Answer, SourceError> {
    let mut answer = Vec::new();
    while let Some(bytes) = response.chunk().await? {
        if answer.len() + bytes.len() > ONE {
            return Err(SourceError::Unexpected);
        }
        answer.extend_from_slice(&bytes);
    }
    let mark = b"\xEF\xBB\xBF";
    let answer = answer.strip_prefix(mark).unwrap_or(&answer);
    serde_json::from_slice(answer).map_err(|_| SourceError::Unexpected)
}

fn opened(response: Response, part: Part) -> Result<Opened, SourceError> {
    let headers = response.headers();
    let word = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let status = response.status();
    let length = response.content_length();
    let (from, total) = match status {
        StatusCode::PARTIAL_CONTENT => {
            let range = word(header::CONTENT_RANGE).and_then(content_range);
            range.ok_or(SourceError::Unexpected)?
        }
        StatusCode::OK if part.from > 0 => {
            return Err(SourceError::CannotSeek);
        }
        StatusCode::OK => (0, length),
        StatusCode::RANGE_NOT_SATISFIABLE => {
            return Err(SourceError::Unexpected);
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            return Err(SourceError::SignIn);
        }
        StatusCode::NOT_FOUND | StatusCode::GONE => {
            return Err(SourceError::Gone);
        }
        // The last two are words of panels of their own.
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
            return Err(SourceError::Busy);
        }
        status if matches!(status.as_u16(), 458 | 509) => {
            return Err(SourceError::Busy);
        }
        status if status.is_server_error() => {
            return Err(SourceError::Unreachable);
        }
        _ => return Err(SourceError::Unexpected),
    };
    if from != part.from {
        return Err(SourceError::Unexpected);
    }
    // An excuse in place of a film.
    let kind = word(header::CONTENT_TYPE).unwrap_or_default();
    if ["text/", "application/json"]
        .iter()
        .any(|one| kind.starts_with(one))
    {
        return Err(SourceError::Unexpected);
    }
    // A weak one can stay the same while the bytes change.
    let tag = word(header::ETAG).filter(|tag| tag.starts_with('"'));
    let tag = tag.map(str::to_owned);
    let body = response.bytes_stream().map_err(SourceError::from).boxed();
    let seekable = status == StatusCode::PARTIAL_CONTENT;
    Ok(Opened {
        from,
        length,
        total,
        seekable,
        tag,
        body,
    })
}

/// The first byte and the size of the file in `bytes 0-99/1000`.
fn content_range(text: &str) -> Option<(u64, Option<u64>)> {
    let (range, total) = text.strip_prefix("bytes ")?.split_once('/')?;
    let (from, _) = range.split_once('-')?;
    Some((from.trim().parse().ok()?, total.trim().parse().ok()))
}

fn pause(headers: &HeaderMap) -> Option<Duration> {
    let seconds = headers.get(header::RETRY_AFTER)?.to_str().ok()?;
    let seconds: u64 = seconds.trim().parse().ok()?;
    Some(Duration::from_secs(seconds.min(3600)))
}
