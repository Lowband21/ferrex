//! A program that fetches films or series, as far as a test needs one. It has
//! the interface that many of them share: it tries a webhook before it takes
//! it, and hides its password later.

use axum::{
    Json, Router,
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::{net::TcpListener, task::AbortHandle};

/// The key that opens it.
pub const KEY: &str = "2d0f4b6c8a1e4f3b9d7c5a6e8f0b1c2d";
const HIDDEN: &str = "********";

#[derive(Clone)]
pub struct Finder {
    pub address: String,
    inner: Arc<Inner>,
    runs: AbortHandle,
}

struct Inner {
    name: &'static str,
    /// What it lists: `movie`, `series` or nothing.
    list: &'static str,
    /// What its own address has after the port.
    base: &'static str,
    folders: Vec<&'static str>,
    /// A series has its files with it, for whoever asks for them.
    titles: Value,
    key: Mutex<String>,
    hooks: Mutex<BTreeMap<i64, Value>>,
}

impl Finder {
    pub async fn films(folders: &[&'static str], titles: Value) -> Self {
        Self::start("Film finder", "movie", "", folders, titles).await
    }

    pub async fn series(folders: &[&'static str], titles: Value) -> Self {
        Self::start("Series finder", "series", "", folders, titles).await
    }

    pub async fn start(
        name: &'static str,
        list: &'static str,
        base: &'static str,
        folders: &[&'static str],
        titles: Value,
    ) -> Self {
        let other = json!({
            "id": 1, "name": "Ferrex", "implementation": "Discord",
            "onGrab": true, "onDownload": true,
            "fields": [{"name": "webHookUrl", "value": "https://a.test/1"}],
        });
        let inner = Arc::new(Inner {
            name,
            list,
            base,
            folders: folders.to_vec(),
            titles,
            key: Mutex::new(KEY.into()),
            hooks: Mutex::new(BTreeMap::from([(1, other)])),
        });
        let (address, runs) = Arc::clone(&inner).answer_all().await;
        Self {
            address,
            inner,
            runs,
        }
    }

    /// Another address of the same program, as if a proxy was in front of it.
    pub async fn other_address(&self) -> String {
        Arc::clone(&self.inner).answer_all().await.0
    }

    /// The webhooks that lead to other programs than its own.
    pub fn hooks(&self) -> Vec<Value> {
        let hooks = self.inner.hooks.lock().unwrap();
        let hooks = hooks.values();
        hooks
            .filter(|one| one["implementation"] == "Webhook")
            .cloned()
            .collect()
    }

    pub fn lose_hooks(&self) {
        self.inner.hooks.lock().unwrap().clear();
    }

    /// Its webhook has something from an earlier time again, as when somebody
    /// brings back a backup.
    pub fn bring_back(&self, name: &str, value: &str) {
        let mut hooks = self.inner.hooks.lock().unwrap();
        let mut all = hooks.values_mut();
        let ours = all.find(|one| one["implementation"] == "Webhook");
        set(ours.unwrap(), name, value);
    }

    pub fn change_key(&self) {
        *self.inner.key.lock().unwrap() = "another".into();
    }

    /// Ends it, as if its machine was gone.
    pub fn stop(&self) {
        self.runs.abort();
    }

    /// Tells everybody with a webhook, as when something happened to a file.
    pub async fn tell(&self, message: &Value) {
        for hook in self.hooks() {
            send(&hook, message).await.unwrap();
        }
    }
}

impl Inner {
    /// Answers at an address of its own.
    async fn answer_all(self: Arc<Self>) -> (String, AbortHandle) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new().fallback(
            move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
                let inner = Arc::clone(&self);
                async move { inner.answer(&method, &uri, &headers, &body).await }
            },
        );
        let runs = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        (address, runs.abort_handle())
    }

    async fn answer(
        &self,
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Response {
        let path = uri.path();
        let Some(path) = path.strip_prefix(self.base) else {
            // It only sends you to where it is.
            let to = format!("{}{path}", self.base);
            let to = [("location", to)];
            return (StatusCode::TEMPORARY_REDIRECT, to).into_response();
        };
        let Some(path) = path.strip_prefix("/api/v3/") else {
            // The page that a browser gets, whatever the path is.
            let page = "<!doctype html><title>a page</title>";
            return ([("content-type", "text/html")], page).into_response();
        };
        let key = headers.get("x-api-key").map(|key| key.as_bytes());
        if key != Some(self.key.lock().unwrap().as_bytes()) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let body: Value = serde_json::from_slice(body).unwrap_or_default();
        let id = path.strip_prefix("notification/");
        let id: Option<i64> = id.and_then(|id| id.parse().ok());
        let get = method == Method::GET;
        let asked = uri.query().unwrap_or_default();
        match (path, id) {
            ("system/status", _) if get => Json(json!({
                "appName": "Finder", "instanceName": self.name,
                "version": "3.14.2", "urlBase": self.base,
            }))
            .into_response(),
            ("rootfolder", _) if get => {
                let folders = self.folders.iter().zip(1..);
                let folders = folders.map(|(path, id)| {
                    json!({
                        "id": id, "path": path, "accessible": true,
                        "freeSpace": 1_000_000, "unmappedFolders": [],
                    })
                });
                Json(folders.collect::<Value>()).into_response()
            }
            // Somebody only wants to know whether there is a list.
            (list, _)
                if get && list == self.list && asked.ends_with("Id=1") =>
            {
                Json(json!([])).into_response()
            }
            (list, _) if get && list == self.list => {
                Json(self.titles.clone()).into_response()
            }
            ("episodefile", _) if get => {
                let mut titles = self.titles.as_array().unwrap().iter();
                let title = titles
                    .find(|one| asked == format!("seriesId={}", one["id"]));
                Json(title.map(|title| &title["files"])).into_response()
            }
            ("notification/schema", _) if get => Json(json!([
                {"implementation": "Discord", "fields": []},
                template(self.list),
            ]))
            .into_response(),
            ("notification", _) if get => {
                let hooks = self.hooks.lock().unwrap().clone();
                Json(hooks.into_values().map(hidden).collect::<Value>())
                    .into_response()
            }
            ("notification", _) if method == Method::POST => {
                self.keep(None, body).await
            }
            ("notification/test", _) if method == Method::POST => {
                let known = body["id"].as_i64();
                match self.test(known, body).await {
                    Ok(_) => StatusCode::NO_CONTENT.into_response(),
                    Err(why) => refuse("Url", &why),
                }
            }
            (_, Some(id)) if method == Method::PUT => {
                self.keep(Some(id), body).await
            }
            (_, Some(id)) if method == Method::DELETE => {
                match self.hooks.lock().unwrap().remove(&id) {
                    Some(_) => Json(json!({})).into_response(),
                    None => StatusCode::NOT_FOUND.into_response(),
                }
            }
            _ => StatusCode::NOT_FOUND.into_response(),
        }
    }

    /// Takes a webhook, once it got through to where it leads.
    async fn keep(&self, id: Option<i64>, hook: Value) -> Response {
        let same = |(other, one): (&i64, &Value)| {
            let name =
                |hook: &Value| hook["name"].as_str().map(str::to_lowercase);
            Some(*other) != id && name(one) == name(&hook)
        };
        if self.hooks.lock().unwrap().iter().any(same) {
            return refuse("Name", "Should be unique");
        }
        let mut hook = match self.test(id, hook).await {
            Ok(hook) => hook,
            Err(why) => return refuse("Url", &why),
        };
        let mut hooks = self.hooks.lock().unwrap();
        let id = id.unwrap_or_else(|| {
            hooks.keys().last().copied().unwrap_or_default() + 1
        });
        hook["id"] = id.into();
        hooks.insert(id, hook.clone());
        (StatusCode::CREATED, Json(hidden(hook))).into_response()
    }

    async fn test(
        &self,
        id: Option<i64>,
        mut hook: Value,
    ) -> Result<Value, String> {
        // It gets a password back that it has hidden itself.
        let known =
            id.and_then(|id| self.hooks.lock().unwrap().get(&id).cloned());
        if field(&hook, "password") == HIDDEN {
            let known = known.map(|known| field(&known, "password").to_owned());
            set(&mut hook, "password", &known.unwrap_or_default());
        }
        let message = match self.list {
            "series" => json!({
                "eventType": "Test", "instanceName": self.name,
                "series": {
                    "id": 1, "title": "Test Title", "path": "C:\\testpath",
                    "tvdbId": 1234, "tags": ["test-tag"],
                },
                "episodes": [{
                    "id": 123, "episodeNumber": 1, "seasonNumber": 1,
                    "title": "Test title",
                }],
            }),
            _ => json!({
                "eventType": "Test", "instanceName": self.name,
                "movie": {
                    "id": 1, "title": "Test Title", "year": 1970,
                    "folderPath": "C:\\testpath", "tags": ["test-tag"],
                },
                "remoteMovie": {
                    "tmdbId": 1234, "imdbId": "5678", "title": "Test title",
                    "year": 1970,
                },
            }),
        };
        let sent = send(&hook, &message).await;
        sent.map(|()| hook)
            .map_err(|why| format!("The test message does not arrive: {why}"))
    }
}

fn refuse(property: &str, why: &str) -> Response {
    let wrong = json!([{
        "isWarning": false, "propertyName": property, "errorMessage": why,
        "severity": "error",
    }]);
    (StatusCode::BAD_REQUEST, Json(wrong)).into_response()
}

/// Sends a message to a webhook as it says.
async fn send(hook: &Value, message: &Value) -> Result<(), String> {
    let request = reqwest::Client::new()
        .post(field(hook, "url"))
        .basic_auth(field(hook, "username"), Some(field(hook, "password")))
        .json(message);
    let answer = request.send().await.map_err(|error| {
        // Of a failure, it only says what the network said.
        format!("Connection refused ({})", error.is_connect())
    })?;
    if !answer.status().is_success() {
        return Err(format!("HTTP request failed: [{}]", answer.status()));
    }
    Ok(())
}

pub fn field<'a>(hook: &'a Value, name: &str) -> &'a str {
    let mut fields = hook["fields"].as_array().unwrap().iter();
    let field = fields.find(|field| field["name"] == name);
    field
        .and_then(|field| field["value"].as_str())
        .unwrap_or_default()
}

fn set(hook: &mut Value, name: &str, value: &str) {
    let mut fields = hook["fields"].as_array_mut().unwrap().iter_mut();
    let field = fields.find(|field| field["name"] == name);
    field.unwrap()["value"] = value.into();
}

fn hidden(mut hook: Value) -> Value {
    if hook["implementation"] == "Webhook" {
        set(&mut hook, "password", HIDDEN);
    }
    hook
}

fn template(list: &str) -> Value {
    let mut template = json!({
        "name": "", "implementationName": "Webhook",
        "implementation": "Webhook", "configContract": "WebhookSettings",
        "tags": [], "presets": [],
        "onGrab": false, "onDownload": false, "onUpgrade": false,
        "onRename": false, "onHealthIssue": false,
        "supportsOnGrab": true, "supportsOnDownload": true,
        "includeHealthWarnings": false,
        "fields": [
            {"order": 0, "name": "url", "label": "URL", "type": "url"},
            {"order": 1, "name": "method", "label": "Method", "value": 1,
             "type": "select"},
            {"order": 2, "name": "username", "label": "Username",
             "type": "textbox", "privacy": "userName"},
            {"order": 3, "name": "password", "label": "Password",
             "type": "password", "privacy": "password"},
            {"order": 4, "name": "headers", "label": "Headers", "value": [],
             "type": "keyValueList", "advanced": true},
        ],
    });
    let own: &[&str] = match list {
        "series" => &["onSeriesAdd", "onSeriesDelete", "onEpisodeFileDelete"],
        _ => &["onMovieAdded", "onMovieDelete", "onMovieFileDelete"],
    };
    for on in own {
        template[*on] = false.into();
    }
    template
}
