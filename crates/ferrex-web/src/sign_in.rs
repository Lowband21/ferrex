//! Signing in, and creating the first account of a new server.

use crate::{bench::Bench, controls::sign, web};
use dioxus::prelude::*;
use ferrex_api_types::api::routes::v1::setup;
use ferrex_console::{
    ask::{Answer, Ask, Method, Request, Trouble, done, read},
    browser::{LOGIN, Login, Person, SESSION},
    page::Page,
};
use serde::Deserialize;
use serde_json::json;

/// Who is here.
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    /// Nobody has asked yet.
    Unknown,
    /// Somebody is signed in.
    In(Person),
    /// Nobody is.
    Out,
    /// This server has no account yet.
    New,
    /// There is no answer.
    Lost,
}

#[derive(Debug, Deserialize)]
struct Status {
    needs_setup: bool,
}

#[derive(Debug, Deserialize)]
struct Claim {
    claim_code: String,
}

#[derive(Debug, Deserialize)]
struct Confirmed {
    claim_token: String,
}

async fn send<T: for<'a> Deserialize<'a>>(
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<T, Trouble> {
    let body = body.map(|body| body.to_string());
    let answer = web::fetch(method, path, body.as_deref()).await;
    let answer: Answer = answer.ok_or_else(Trouble::unreachable);
    read(answer)
}

/// Asks for the sign-in of this browser, or ends it.
async fn session(method: Method) -> Answer {
    let request = Request {
        ask: Ask::Health,
        method,
        path: SESSION.into(),
        body: None,
    };
    web::ask(&request).await
}

/// Asks who is signed in here.
pub async fn look() -> State {
    let answer = session(Method::Get).await;
    if answer.is_err() {
        return State::Lost;
    }
    match read::<Person>(answer) {
        Ok(person) => State::In(person),
        Err(_) => nobody().await,
    }
}

/// Signs out of this browser.
pub async fn leave() -> Result<(), Trouble> {
    match session(Method::Delete).await {
        // Nobody was signed in any more.
        Ok((401, _)) => Ok(()),
        answer => done(answer),
    }
}

/// What nobody being signed in means: the server may have no account at all.
pub async fn nobody() -> State {
    match send::<Status>("GET", setup::STATUS, None).await {
        Ok(status) if status.needs_setup => State::New,
        Ok(_) => State::Out,
        Err(_) => State::Lost,
    }
}

async fn enter(name: &str, password: &str) -> Result<Person, Trouble> {
    let login = Login {
        username: name.into(),
        password: password.into(),
    };
    send("POST", LOGIN, serde_json::to_value(login).ok()).await
}

/// Creates the first account. Whoever does it has to be near the server and
/// know the code from its log.
async fn create(
    code: &str,
    name: &str,
    password: &str,
) -> Result<Person, Trouble> {
    // Every attempt has a claim of its own, because one ends after ten minutes.
    let device = Some(json!({"device_name": "Browser"}));
    let claim: Claim = send("POST", setup::CLAIM_START, device).await?;
    let given = Some(json!({"claim_code": claim.claim_code}));
    let claim: Confirmed = send("POST", setup::CLAIM_CONFIRM, given).await?;
    let account = json!({
        "username": name.trim().to_lowercase(),
        "display_name": name.trim(),
        "password": password,
        "setup_token": code.trim(),
        "claim_token": claim.claim_token,
    });
    let path = setup::CREATE_ADMIN;
    let _: serde_json::Value = send("POST", path, Some(account)).await?;
    enter(&name.trim().to_lowercase(), password).await
}

/// What stands there while nobody is signed in who may look after the server.
#[component]
pub fn SignIn(away: State) -> Element {
    let bench = use_context::<Bench>();
    let mut name = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut code = use_signal(String::new);
    let mut wrong = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let new = away == State::New;
    let submit = move |event: FormEvent| async move {
        event.prevent_default();
        busy.set(true);
        wrong.set(None);
        let (name, given) = (name.peek().clone(), password.peek().clone());
        let code = code.peek().clone();
        let answer = if new {
            create(&code, &name, &given).await
        } else {
            enter(&name, &given).await
        };
        busy.set(false);
        match answer {
            Ok(person) => {
                // The way to the first film comes first, whatever page the
                // address names.
                if new {
                    web::go(Page::default().name());
                }
                bench.welcome(State::In(person));
            }
            Err(trouble) => {
                // The keyboard goes back to what was probably wrong.
                let code = new && trouble.is_denied();
                web::focus(if code { "setup-code" } else { "password" });
                wrong.set(Some(trouble.message));
            }
        }
    };
    let host = web::host();
    let words = match &away {
        State::In(person) => Some(format!(
            "{} may watch here, but not look after the server.",
            person.name
        )),
        State::Lost => Some("The server does not answer.".into()),
        _ => None,
    };
    if let Some(words) = words {
        let lost = away == State::Lost;
        return rsx! {
            main { class: "alone",
                div { class: "sheet",
                    h1 { "{words}" }
                    button {
                        class: "action lead",
                        r#type: "button",
                        onclick: move |_| async move {
                            if !lost {
                                // What did not work shows in the next look.
                                let _ = leave().await;
                            }
                            bench.look().await;
                        },
                        if lost { "Try again" } else { "Sign in as somebody else" }
                    }
                }
            }
        };
    }
    rsx! {
        main { class: "alone",
            form { class: "sheet", onsubmit: submit,
                header {
                    b { "Ferrex" }
                    span { "{host}" }
                }
                if new {
                    h1 { "This server is new" }
                    p {
                        "Create the account that looks after it. The code \
                         is in the server's log."
                    }
                    label {
                        "Setup code"
                        input {
                            id: "setup-code",
                            class: "code-field", required: true,
                            autofocus: true,
                            autocomplete: "one-time-code",
                            spellcheck: "false", value: "{code}",
                            oninput: move |event| code.set(event.value()),
                        }
                    }
                } else {
                    h1 { "Sign in" }
                }
                label {
                    "Name"
                    input {
                        required: true, autofocus: !new,
                        autocomplete: "username",
                        autocapitalize: "none", spellcheck: "false",
                        value: "{name}",
                        oninput: move |event| name.set(event.value()),
                    }
                }
                label {
                    "Password"
                    input {
                        id: "password",
                        r#type: "password", required: true,
                        autocomplete: if new { "new-password" }
                            else { "current-password" },
                        value: "{password}",
                        oninput: move |event| password.set(event.value()),
                    }
                }
                if let Some(wrong) = wrong() {
                    p { class: "problem", role: "alert",
                        {sign("triangle-alert")}
                        "{wrong}."
                    }
                }
                button {
                    class: "action lead",
                    class: if busy() { "busy" },
                    r#type: "submit",
                    disabled: busy(),
                    if new { "Create account" } else { "Sign in" }
                }
            }
        }
    }
}
