//! What many programs that fetch films or series offer to others.
//!
//! They share an interface: a status with a version, the folders they fill, a
//! list of films or one of series, and webhooks that somebody can set up from
//! elsewhere. Which program it is does not matter. What it has decides what
//! Ferrex can do with it.

use super::folders::{OnDisk, below};
use crate::infra::connections::reach::{self, Answer, Failure, client};
use axum::http::{Method, StatusCode, header::ACCEPT};
use ferrex_console::connections::EVENTS;
use ferrex_core::database::repositories::match_hints::TitleIds;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{fmt, time::Duration};
use url::Url;

const STATUS: &str = "/api/v3/system/status";
const FOLDERS: &str = "/api/v3/rootfolder";
const FILMS: &str = "/api/v3/movie?excludeLocalCovers=true";
const SERIES: &str = "/api/v3/series";
/// The same lists, but at most a single title of them.
const A_FILM: &str = "/api/v3/movie?tmdbId=1";
const A_SERIES: &str = "/api/v3/series?tvdbId=1";
const EPISODES: &str = "/api/v3/episodefile";
const HOOKS: &str = "/api/v3/notification";
/// The header that the key goes into.
const KEY: &str = "X-Api-Key";

/// A list has the story and all pictures of every title, up to 10 KB each.
const LONG: usize = 256 << 20;
/// A small machine takes a while to write that down.
const LIST_PATIENCE: Duration = Duration::from_secs(120);
/// Everything else is short. Somebody may be waiting for it.
const PATIENCE: Duration = Duration::from_secs(8);
/// The files of so many series tell where a folder is.
const ENOUGH: usize = 3;
/// So deep below the program's own address are the pages that it shows.
const DEEPEST: usize = 6;
/// What it calls itself is not longer than that.
const LONGEST: usize = 60;
/// What our webhooks are called there.
pub(super) const HOOK: &str = "Ferrex";
/// Parts of the names of what a program can tell of, such as `onDownload`.
/// These change files.
const EVENTS_OF_FILES: [&str; 5] =
    ["Delete", "Download", "Import", "Rename", "Upgrade"];
/// What helps if a proxy wants a sign-in before it lets anybody through.
const SIGN_IN: &str = "If your browser shows another sign-in before it, \
    enter the address of the program itself, such as http://192.168.1.5:8080";
/// What helps with most of the others.
const BY_HAND: &str = "Connect it by hand instead. That works if the program \
    can send a message about a new file to an address, and the message has \
    the whole path of the file or its folder";

/// A program, at the address where it answers.
#[derive(Clone)]
pub(super) struct Api {
    /// What it calls itself, or what people here call it.
    pub name: String,
    /// Without a slash at the end.
    pub address: String,
    key: String,
}

impl fmt::Debug for Api {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Api")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// What it can list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Lists {
    pub films: bool,
    pub series: bool,
}

/// Why it does not tell this server what it does.
#[derive(Debug)]
pub(super) enum Untold {
    /// It cannot reach the address that it was given. It may say why.
    NoWay(Option<String>),
    /// It only fails. Many do that as well if nothing answers at the address.
    Fails(Failure),
    /// Something else, which no other address would change.
    Other(Failure),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    version: String,
    /// What somebody called it, if they have several.
    instance_name: Option<String>,
    app_name: Option<String>,
}

#[derive(Deserialize)]
struct Folder {
    path: String,
}

/// A film or a series that it looks after.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Title {
    id: Option<i64>,
    /// Its folder.
    pub path: String,
    tmdb_id: Option<i64>,
    tvdb_id: Option<i64>,
    imdb_id: Option<String>,
    status: Option<String>,
    movie_file: Option<MovieFile>,
    statistics: Option<Statistics>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MovieFile {
    relative_path: Option<String>,
    size: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Statistics {
    episode_file_count: Option<i64>,
}

impl Title {
    pub fn ids(&self) -> TitleIds {
        // TMDB or TheTVDB has taken it out, so its numbers lead nowhere. Its
        // name may still fit another one.
        if self.status.as_deref() == Some("deleted") {
            return TitleIds::default();
        }
        ids(self.tmdb_id, self.tvdb_id, self.imdb_id.as_deref())
    }

    /// The file of a film.
    fn file(&self) -> Option<OnDisk> {
        let file = self.movie_file.as_ref()?;
        let name = file.relative_path.as_deref()?;
        let slash = if self.path.starts_with('/') {
            '/'
        } else {
            '\\'
        };
        Some(OnDisk {
            path: format!("{}{slash}{name}", self.path),
            size: file.size,
        })
    }

    /// How many files a series has, and its number there. Nothing if it has
    /// none.
    fn series(&self) -> Option<(i64, i64)> {
        let files = self.statistics.as_ref()?.episode_file_count?;
        Some((files, self.id?)).filter(|_| files > 0)
    }
}

/// Programs write 0 or nothing for a number that they do not know.
pub(super) fn ids(
    tmdb: Option<i64>,
    tvdb: Option<i64>,
    imdb: Option<&str>,
) -> TitleIds {
    let real = |id: &i64| *id > 0;
    let imdb = imdb.map(str::trim).filter(|id| {
        let digits = id.strip_prefix("tt").unwrap_or_default();
        !digits.is_empty()
            && digits.len() <= 12
            && digits.bytes().all(|b| b.is_ascii_digit())
    });
    TitleIds {
        tmdb: tmdb.filter(real),
        tvdb: tvdb.filter(real),
        imdb: imdb.map(str::to_owned),
    }
}

/// One of several things that are wrong with what it was sent.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Wrong {
    property_name: Option<String>,
    error_message: String,
}

/// What it says when it fails. Beside that, it tells where in its own code,
/// which helps nobody here.
#[derive(Deserialize)]
struct Fault {
    message: String,
}

impl Api {
    /// Looks for a program at an address that somebody typed or copied.
    /// Returns its version as well.
    pub async fn find(
        address: &str,
        key: &str,
    ) -> Result<(Self, String), Failure> {
        let mut url = reach::web_address(address).map_err(Failure::lasting)?;
        url.set_query(None);
        url.set_fragment(None);
        // The key stands on a page of its settings, and people copy the
        // address of that page. The program itself is somewhere above it.
        for _ in 0..DEEPEST {
            if let Some(found) = Self::look(&url, key).await? {
                return Ok(found);
            }
            if !go_up(&mut url) {
                break;
            }
        }
        Err(Failure::lasting(format!(
            "What answers at this address does not let Ferrex set itself up \
             there. Check the port. {SIGN_IN}. If that is the right one, \
             connect it by hand"
        )))
    }

    /// Asks what is right below this address. Nothing, if it does not offer
    /// this interface, or not at this place.
    async fn look(
        url: &Url,
        key: &str,
    ) -> Result<Option<(Self, String)>, Failure> {
        let mut address = plain(url);
        let mut answer = ask(Method::GET, &address, STATUS, key).await?;
        if answer.status.is_redirection()
            && let Some(better) =
                answer.elsewhere.as_ref().and_then(|to| moved(url, to))
        {
            address = plain(&better);
            answer = ask(Method::GET, &address, STATUS, key).await?;
        }
        match answer.status {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err(wrong_key());
            }
            status if status.is_redirection() && leaves(url, &answer) => {
                return Err(sent_away(&answer));
            }
            status if status.is_server_error() => {
                return Err(answer.unexpected());
            }
            _ => return Ok(None),
        }
        let Some(status) = answer.read::<Status>() else {
            return Ok(None);
        };
        let names = [status.instance_name, status.app_name];
        let mut names = names.iter().flatten().filter_map(|name| short(name));
        let name = names.next().unwrap_or_else(|| "Program".into());
        let version = short(&status.version).unwrap_or_default();
        let key = key.to_owned();
        Ok(Some((Self { name, address, key }, version)))
    }

    /// One that was found earlier.
    pub fn known(name: &str, address: &str, key: &str) -> Self {
        Self {
            name: name.to_owned(),
            address: address.trim_end_matches('/').to_owned(),
            key: key.to_owned(),
        }
    }

    /// The same program by the name that people here know.
    pub fn called(self, name: &str) -> Self {
        let name = name.to_owned();
        Self { name, ..self }
    }

    /// Finds out which titles it can list.
    pub async fn lists(&self) -> Result<Lists, Failure> {
        let (films, series) =
            tokio::join!(self.has(A_FILM), self.has(A_SERIES));
        let lists = Lists {
            films: films?,
            series: series?,
        };
        if lists.films || lists.series {
            return Ok(lists);
        }
        Err(Failure::lasting(format!(
            "{} has no list of films or series that Ferrex can read. {BY_HAND}",
            self.name
        )))
    }

    /// Whether there is a list. The rest of it may be thousands of titles.
    async fn has(&self, path: &str) -> Result<bool, Failure> {
        let request = client()
            .get(format!("{}{path}", self.address))
            .header(ACCEPT, "application/json")
            .header(KEY, &self.key);
        let (status, first) = reach::peek(request.timeout(PATIENCE)).await?;
        match status {
            StatusCode::OK => Ok(first == Some(b'[')),
            StatusCode::UNAUTHORIZED => Err(wrong_key()),
            status if status.is_server_error() => {
                Err(Failure::of(&self.name, status))
            }
            _ => Ok(false),
        }
    }

    /// The folders that it puts titles into.
    pub async fn folders(&self) -> Result<Vec<String>, Failure> {
        let all: Vec<Folder> = self.list(FOLDERS, PATIENCE).await?;
        let mut all: Vec<String> =
            all.into_iter().map(|folder| folder.path).collect();
        all.sort();
        Ok(all)
    }

    /// Everything that it looks after.
    pub async fn titles(&self, lists: Lists) -> Result<Vec<Title>, Failure> {
        let mut all = Vec::new();
        for (has, path) in [(lists.films, FILMS), (lists.series, SERIES)] {
            if has {
                all.extend(self.list::<Title>(path, LIST_PATIENCE).await?);
            }
        }
        Ok(all)
    }

    /// Files that lie in one of its folders. Two programs can have the same
    /// series, each in a folder of its own, and only the files differ then.
    pub async fn files_in(
        &self,
        folder: &str,
        titles: &[Title],
    ) -> Result<Vec<OnDisk>, Failure> {
        let inside = |title: &&Title| below(&title.path, folder).is_some();
        let titles: Vec<_> = titles.iter().filter(inside).collect();
        let films = titles.iter().filter_map(|title| title.file());
        let mut files: Vec<OnDisk> = films.collect();
        if !files.is_empty() {
            return Ok(files);
        }
        // It tells them one series at a time, and a short one the quickest.
        let series = titles.iter().filter_map(|title| title.series());
        let mut series: Vec<_> = series.collect();
        series.sort_unstable();
        for (_, id) in series.into_iter().take(ENOUGH) {
            let path = format!("{EPISODES}?seriesId={id}");
            files.extend(self.list::<OnDisk>(&path, PATIENCE).await?);
        }
        Ok(files)
    }

    async fn list<T: DeserializeOwned>(
        &self,
        path: &str,
        patience: Duration,
    ) -> Result<Vec<T>, Failure> {
        let request = client()
            .get(format!("{}{path}", self.address))
            .timeout(patience);
        let answer = send(request, &self.key, LONG).await?;
        match answer.status {
            StatusCode::OK => answer.read().ok_or_else(|| {
                Failure::lasting(format!(
                    "{} answers in a way that Ferrex does not know. One of \
                     the two may be too old for the other. {BY_HAND}",
                    self.name
                ))
            }),
            StatusCode::NOT_FOUND => Err(Failure::lasting(format!(
                "{} does not offer everything that Ferrex needs to set \
                 itself up there. {BY_HAND}",
                self.name
            ))),
            StatusCode::UNAUTHORIZED => Err(wrong_key()),
            _ => Err(self.unexpected(&answer)),
        }
    }

    /// Why an answer that nobody expects is of no use. If the program failed,
    /// it often says itself why.
    fn unexpected(&self, answer: &Answer) -> Failure {
        if !answer.status.is_server_error() {
            return answer.unexpected();
        }
        let failure = Failure::of(&self.name, answer.status);
        match answer.read::<Fault>() {
            Some(fault) => failure.with(&fault.message),
            None => failure,
        }
    }

    /// The webhooks there that lead to a connection of ours.
    pub async fn hooks(&self, id: &str) -> Result<Vec<Value>, Failure> {
        let all: Vec<Value> = self.list(HOOKS, PATIENCE).await?;
        Ok(all.into_iter().filter(|hook| leads_to(hook, id)).collect())
    }

    /// Has it tell this server about everything that it does to a file.
    ///
    /// It tries the address at once and waits for the answer, so whoever
    /// calls this has to let the key in already, and has only so much
    /// `patience` for an address that does not answer.
    pub async fn tell(
        &self,
        id: &str,
        here: &str,
        key: &str,
        patience: Duration,
    ) -> Result<(), Untold> {
        let all = self.list(HOOKS, PATIENCE).await;
        let all: Vec<Value> = all.map_err(Untold::Other)?;
        let (ours, others): (Vec<_>, Vec<_>) =
            all.into_iter().partition(|hook| leads_to(hook, id));
        let mut ours = ours.into_iter();
        let (method, path, mut hook) = match ours.next() {
            Some(hook) => (Method::PUT, one(&hook), hook),
            None => {
                let mut new = self.template().await.map_err(Untold::Other)?;
                new["name"] = free_name(&others).into();
                (Method::POST, HOOKS.to_owned(), new)
            }
        };
        self.fill(&mut hook, id, here, key).map_err(Untold::Other)?;
        let request = client()
            .request(method, format!("{}{path}", self.address))
            .timeout(patience)
            .json(&hook);
        let sent = send(request, &self.key, LONG).await;
        // It answered a moment ago. Now it waits itself, for an address that
        // does not answer.
        let answer = sent.map_err(|why| {
            if why.passes {
                Untold::NoWay(None)
            } else {
                Untold::Other(why)
            }
        })?;
        match answer.status {
            status if status.is_success() => {}
            StatusCode::BAD_REQUEST => return Err(self.refused(&answer)),
            status if status.is_server_error() => {
                return Err(Untold::Fails(self.unexpected(&answer)));
            }
            _ => return Err(Untold::Other(self.unexpected(&answer))),
        }
        // A second one would tell everything twice.
        for hook in ours {
            self.remove(&hook).await.map_err(Untold::Other)?;
        }
        Ok(())
    }

    /// Whether it can tell this server what happens to a file.
    pub async fn can_tell(&self) -> Result<(), Failure> {
        let mut hook = self.template().await?;
        self.fill(&mut hook, "", "", "")
    }

    /// What it wants to know about a webhook, with its own words for it.
    async fn template(&self) -> Result<Value, Failure> {
        let path = format!("{HOOKS}/schema");
        let all: Vec<Value> = self.list(&path, PATIENCE).await?;
        let mut all = all.into_iter();
        let hook = all.find(|one| one["implementation"] == "Webhook");
        hook.filter(Value::is_object)
            .ok_or_else(|| self.tells_nothing())
    }

    fn tells_nothing(&self) -> Failure {
        Failure::lasting(format!(
            "{} has no webhooks that tell what happens to a file. {BY_HAND}",
            self.name
        ))
    }

    fn fill(
        &self,
        hook: &mut Value,
        id: &str,
        here: &str,
        key: &str,
    ) -> Result<(), Failure> {
        let hook = hook.as_object_mut().ok_or_else(|| self.tells_nothing())?;
        let offers = |event: &str| {
            let mut letters = event.chars();
            let first = letters.next().map(|o| o.to_ascii_uppercase());
            let name = first.into_iter().chain(letters).collect::<String>();
            hook.get(&format!("supports{name}")) != Some(&Value::Bool(false))
        };
        // `onDownload` and its like say what it tells of.
        let events = hook.iter().filter(|(name, value)| {
            name.starts_with("on") && value.is_boolean()
        });
        let events = events.map(|(name, _)| {
            let of_files =
                EVENTS_OF_FILES.iter().any(|word| name.contains(word));
            // What takes the place of a file is told anyway.
            let replaced = name.ends_with("ForUpgrade");
            (name.clone(), of_files && !replaced && offers(name))
        });
        let events: Vec<_> = events.collect();
        if !events.iter().any(|(_, matters)| *matters) {
            return Err(self.tells_nothing());
        }
        for (name, matters) in events {
            hook.insert(name, matters.into());
        }
        let fields = hook.entry("fields").or_insert_with(|| json!([]));
        let fields = fields.as_array_mut();
        let fields = fields.ok_or_else(|| self.tells_nothing())?;
        for (name, value) in [
            (
                "url",
                json!(format!("{here}{}", EVENTS.replace("{id}", id))),
            ),
            // It counts from POST.
            ("method", json!(1)),
            ("username", json!("ferrex")),
            ("password", json!(key)),
        ] {
            match fields.iter_mut().find(|field| field["name"] == name) {
                Some(field) => field["value"] = value,
                None => fields.push(json!({"name": name, "value": value})),
            }
        }
        Ok(())
    }

    /// Has it send something to this server, to see whether it arrives.
    pub async fn test(&self, hook: &Value) -> Result<(), Failure> {
        let request = client()
            .post(format!("{}{HOOKS}/test", self.address))
            .timeout(PATIENCE)
            .json(hook);
        let answer = send(request, &self.key, LONG).await?;
        if answer.status.is_success() {
            return Ok(());
        }
        Err(self.unexpected(&answer))
    }

    /// Takes away the webhooks that lead to a connection of ours.
    pub async fn stop_telling(&self, id: &str) -> Result<(), Failure> {
        for hook in self.hooks(id).await? {
            self.remove(&hook).await?;
        }
        Ok(())
    }

    async fn remove(&self, hook: &Value) -> Result<(), Failure> {
        let path = one(hook);
        let answer =
            ask(Method::DELETE, &self.address, &path, &self.key).await?;
        match answer.status {
            StatusCode::NOT_FOUND => Ok(()),
            status if status.is_success() => Ok(()),
            _ => Err(self.unexpected(&answer)),
        }
    }

    /// What it says about a webhook that it does not take.
    fn refused(&self, answer: &Answer) -> Untold {
        let wrong = answer.read::<Vec<Wrong>>().unwrap_or_default();
        let Some(wrong) = wrong.into_iter().next() else {
            return Untold::Other(self.unexpected(answer));
        };
        let url = wrong
            .property_name
            .is_some_and(|property| property.eq_ignore_ascii_case("url"));
        if url {
            return Untold::NoWay(reach::one_line(&wrong.error_message));
        }
        let name = &self.name;
        let why = format!(
            "{name} does not accept a webhook to this server. {BY_HAND}"
        );
        Untold::Other(Failure::lasting(why).with(&wrong.error_message))
    }
}

async fn ask(
    method: Method,
    address: &str,
    path: &str,
    key: &str,
) -> Result<Answer, Failure> {
    let request = client().request(method, format!("{address}{path}"));
    send(request.timeout(PATIENCE), key, reach::SHORT).await
}

async fn send(
    request: reqwest::RequestBuilder,
    key: &str,
    most: usize,
) -> Result<Answer, Failure> {
    let request = request.header(ACCEPT, "application/json");
    reach::send(request.header(KEY, key), most).await
}

fn wrong_key() -> Failure {
    Failure::lasting(format!(
        "It does not accept the key. Copy it again from its settings. It is \
         often under General. {SIGN_IN}"
    ))
}

/// What to do when something sends us to another machine or port.
fn sent_away(answer: &Answer) -> Failure {
    let why = answer.unexpected();
    let to = answer.elsewhere.as_ref();
    if to.is_some_and(|to| to.path().ends_with(STATUS)) {
        return why;
    }
    // Only a program that moved wants to be asked the same thing there.
    Failure {
        why: "It sends us on to another address, as for a sign-in. Enter the \
              address of the program itself, such as http://192.168.1.5:8080"
            .into(),
        ..why
    }
}

/// An address without a slash at the end, so that a path can follow.
fn plain(url: &Url) -> String {
    url.as_str().trim_end_matches('/').to_owned()
}

/// Goes from `/films/settings/general` to `/films/settings`. Says whether
/// there was anywhere to go.
fn go_up(url: &mut Url) -> bool {
    let path = url.path().trim_end_matches('/');
    let Some((above, _)) = path.rsplit_once('/') else {
        return false;
    };
    let above = above.to_owned();
    url.set_path(&above);
    true
}

/// Where the program is, if it only sends us to its own base path or to its
/// secure address. The key goes to no other machine than the one that
/// somebody typed.
fn moved(from: &Url, to: &Url) -> Option<Url> {
    let safe = reach::same_place(from, to) || to.scheme() == "https";
    let path = to.path().strip_suffix(STATUS)?.to_owned();
    if from.host() != to.host() || !safe {
        return None;
    }
    let mut better = to.clone();
    better.set_path(&path);
    better.set_query(None);
    better.set_fragment(None);
    Some(better)
}

fn leaves(from: &Url, answer: &Answer) -> bool {
    let to = answer.elsewhere.as_ref();
    to.is_none_or(|to| !reach::same_place(from, to))
}

/// A name or a version, if it is one.
fn short(text: &str) -> Option<String> {
    let text = text.trim();
    let fine = !text.is_empty()
        && text.chars().count() <= LONGEST
        && !text.chars().any(char::is_control);
    fine.then(|| text.to_owned())
}

/// The path of a webhook there.
fn one(hook: &Value) -> String {
    format!("{HOOKS}/{}", hook["id"].as_i64().unwrap_or_default())
}

/// Where a webhook leads.
fn urls(hook: &Value) -> impl Iterator<Item = &str> {
    let fields = hook["fields"].as_array().into_iter().flatten();
    let urls = fields.filter(|field| field["name"] == "url");
    urls.filter_map(|field| field["value"].as_str())
}

fn leads_to(hook: &Value, id: &str) -> bool {
    let end = EVENTS.replace("{id}", id);
    // One that somebody entered by hand has its key behind the path.
    let mut paths = urls(hook).filter_map(|url| url.split('?').next());
    paths.any(|path| path.trim_end_matches('/').ends_with(&end))
}

/// Whether a webhook goes to this server by the address that a connection
/// has for it. Without one, any address will do.
pub(super) fn goes_by(hook: &Value, reach: &str) -> bool {
    let Ok(reach) = reach::web_address(reach) else {
        return true;
    };
    let reach = plain(&reach);
    let mut rest = urls(hook).filter_map(|url| url.strip_prefix(&reach));
    rest.any(|rest| rest.starts_with('/'))
}

/// No two of them may have the same name there.
fn free_name(others: &[Value]) -> String {
    let taken = |name: &str| {
        others
            .iter()
            .filter_map(|one| one["name"].as_str())
            .any(|other| other.trim().eq_ignore_ascii_case(name))
    };
    let numbered = (2..).map(|number| format!("{HOOK} {number}"));
    let mut names = std::iter::once(HOOK.to_owned()).chain(numbered);
    names
        .find(|name| !taken(name))
        .expect("there is always a next number")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        text.parse().unwrap()
    }

    #[test]
    fn the_address_of_a_page_leads_to_the_program() {
        let mut at = url("http://nas:8080/films/settings/general");
        let mut seen = vec![plain(&at)];
        while go_up(&mut at) {
            seen.push(plain(&at));
        }
        let ways = [
            "http://nas:8080/films/settings/general",
            "http://nas:8080/films/settings",
            "http://nas:8080/films",
            "http://nas:8080",
        ];
        assert_eq!(seen, ways);
    }

    #[test]
    fn a_key_goes_to_no_other_machine() {
        let from = url("http://nas:8080/");
        let to = |place: &str| {
            let to = url(&format!("{place}{STATUS}"));
            moved(&from, &to).map(|url| plain(&url))
        };
        let base = to("http://nas:8080/films");
        assert_eq!(base.as_deref(), Some("http://nas:8080/films"));
        let secure = to("https://nas:8443");
        assert_eq!(secure.as_deref(), Some("https://nas:8443"));
        assert_eq!(to("http://nas:80"), None, "another program");
        assert_eq!(to("https://evil.test"), None);
        assert_eq!(moved(&from, &url("http://nas:8080/login?a=b")), None);
    }

    #[test]
    fn a_program_that_moved_is_told_from_a_sign_in() {
        let told = |to: &str| {
            let answer = Answer {
                status: StatusCode::FOUND,
                elsewhere: Some(url(to)),
                pause: None,
                body: Vec::new(),
            };
            sent_away(&answer).told()
        };
        let moved = told(&format!("https://films.test{STATUS}"));
        assert!(moved.contains("Enter that one instead"), "{moved}");
        let sign_in = told("https://login.test/?back=films.test");
        assert!(sign_in.contains("the program itself"), "{sign_in}");
        assert!(sign_in.ends_with("go to https://login.test/"), "{sign_in}");
    }

    #[test]
    fn a_number_that_says_nothing_is_none() {
        assert!(ids(Some(0), None, Some("")).is_empty());
        assert!(ids(Some(-1), Some(0), Some("tt")).is_empty());
        let heat = ids(Some(949), None, Some("tt0113277"));
        assert_eq!(heat.tmdb, Some(949));
        assert_eq!(heat.imdb.as_deref(), Some("tt0113277"));
    }

    #[test]
    fn a_webhook_there_keeps_what_others_chose() {
        let hook = |id, name: &str, url: &str| {
            json!({
                "id": id, "name": name, "onGrab": true, "onDownload": false,
                "fields": [{"name": "url", "value": url}, {"name": "headers"}],
            })
        };
        let others = [
            hook(1, "ferrex", "http://other:3000/api"),
            hook(2, "Ferrex 2", "http://a/api/v1/connections/x/events"),
        ];
        assert_eq!(free_name(&others), "Ferrex 3");
        assert!(leads_to(&others[1], "x") && !leads_to(&others[1], "y"));
        let by_hand = "http://a/api/v1/connections/y/events?apikey=ferrex_1";
        assert!(leads_to(&hook(4, "Mine", by_hand), "y"));
        for (reach, same) in [
            ("http://a", true),
            // Somebody wrote it into the file, in one way or another.
            ("http://a/", true),
            ("A", true),
            ("", true),
            ("http://a:3000", false),
            ("https://a", false),
            ("http://ab", false),
        ] {
            assert_eq!(goes_by(&others[1], reach), same, "{reach}");
        }

        let mut ours =
            hook(3, "Mine", "http://old/api/v1/connections/x/events");
        let api = Api::known("Film finder", "http://nas:8080/", "k");
        api.fill(&mut ours, "x", "http://new:3000", "ferrex_1")
            .unwrap();
        assert_eq!(ours["name"], "Mine");
        let fields = json!([
            {"name": "url",
             "value": "http://new:3000/api/v1/connections/x/events"},
            {"name": "headers"},
            {"name": "method", "value": 1},
            {"name": "username", "value": "ferrex"},
            {"name": "password", "value": "ferrex_1"},
        ]);
        assert_eq!(ours["fields"], fields);
    }

    #[test]
    fn a_program_tells_of_what_changes_files_by_whatever_name() {
        let events = |offers: Value| {
            let api = Api::known("Film finder", "http://nas:8080", "k");
            let mut hook = offers;
            let done = api.fill(&mut hook, "x", "http://new:3000", "k");
            done.map(|()| {
                let all = hook.as_object().unwrap().iter();
                let on = all.filter(|(_, value)| **value == json!(true));
                on.map(|(name, _)| name.clone()).collect::<Vec<_>>()
            })
        };
        let on = events(json!({
            "name": "Ferrex", "onGrab": true, "onDownload": false,
            "onImportComplete": false, "onUpgrade": false, "onRename": false,
            "onEpisodeFileDelete": false, "onShortDelete": false,
            "onEpisodeFileDeleteForUpgrade": true, "onHealthIssue": true,
            "supportsOnShortDelete": false,
        }));
        let mut on = on.unwrap();
        on.sort();
        let expected = [
            "onDownload",
            "onEpisodeFileDelete",
            "onImportComplete",
            "onRename",
            "onUpgrade",
        ];
        assert_eq!(on, expected);

        // It has webhooks, but none of them is about files.
        let why = events(json!({"onGrab": false})).unwrap_err().why;
        assert!(why.contains("Connect it by hand"), "{why}");
    }
}
