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

async fn ask(
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Answer {
    let body = body.map(|body| body.to_string());
    let answer = web::fetch(method, path, body.as_deref()).await;
    answer.ok_or_else(Trouble::unreachable)
}

pub(crate) async fn send<T: for<'a> Deserialize<'a>>(
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<T, Trouble> {
    read(ask(method, path, body).await)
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

async fn enter(
    name: &str,
    password: &str,
    factor: Option<String>,
) -> Result<Person, Trouble> {
    let login = Login {
        username: name.trim().into(),
        password: password.into(),
        two_factor_code: factor,
    };
    let login = serde_json::to_value(login).ok();
    let person = send("POST", LOGIN, login).await?;
    // A browser that throws the cookies away says nothing about it. Then the
    // next request comes from nobody.
    let next = web::fetch("GET", SESSION, None).await;
    if !matches!(next, Some((401, _))) {
        return Ok(person);
    }
    Err(Trouble {
        status: Some(401),
        message: not_kept(web::allows_cookies(), web::is_https()).into(),
        body: String::new(),
    })
}

/// Why the server does not know somebody who has just signed in.
fn not_kept(allows_cookies: bool, over_https: bool) -> &'static str {
    match (allows_cookies, over_https) {
        (false, _) => {
            "Your browser did not keep the sign-in. Allow cookies for this \
             address"
        }
        // Over plain HTTP it refuses those that are meant for HTTPS.
        (true, false) => {
            "Your browser did not keep the sign-in, because the server takes \
             this address for https. Open it with https, or correct the \
             proxy in front of the server"
        }
        (true, true) => {
            "Your browser did not keep the sign-in. An add-on or a proxy may \
             have taken it away"
        }
    }
}

/// Creates the first account. Whoever does it has to be near the server and
/// know the code from its log.
async fn create(code: &str, name: &str, password: &str) -> Result<(), Trouble> {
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
    // Nobody is signed in by that.
    done(ask("POST", setup::CREATE_ADMIN, Some(account)).await)
}

/// Signs in, and creates the account first if the server is `new`. If that
/// does not work, the form that is needed now comes back with the reason.
async fn come_in(
    new: bool,
    code: &str,
    name: &str,
    password: &str,
    factor: Option<String>,
) -> Result<Person, (State, Trouble)> {
    if new && let Err(trouble) = create(code, name, password).await {
        return Err(fitting(new, trouble).await);
    }
    match enter(name, password, factor).await {
        Ok(person) => Ok(person),
        Err(mut trouble) if new => {
            trouble.message =
                format!("Your account is there. {}", trouble.message);
            Err((State::Out, trouble))
        }
        Err(trouble) => Err(fitting(new, trouble).await),
    }
}

/// The form that fits after a refusal. Somebody else may have created the
/// first account since this page was opened, or deleted all of them.
async fn fitting(new: bool, mut trouble: Trouble) -> (State, Trouble) {
    let fits = if new { State::New } else { State::Out };
    // Nobody knows more about a server that does not answer.
    if trouble.status.is_none() {
        return (fits, trouble);
    }
    let now = nobody().await;
    trouble.message = match (&fits, &now) {
        (State::New, State::Out) => {
            "This server has been set up meanwhile. Sign in with your account"
        }
        (State::Out, State::New) => {
            "This server has no account any more. Create the first one"
        }
        _ => return (fits, trouble),
    }
    .into();
    (now, trouble)
}

/// What stands there while nobody is signed in who may look after the server.
#[component]
pub fn SignIn(away: State) -> Element {
    let bench = use_context::<Bench>();
    let mut name = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut code = use_signal(String::new);
    let mut factor = use_signal(String::new);
    let mut challenge = use_signal(|| false);
    let mut wrong = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let new = away == State::New;
    // The keyboard goes to the first field of the form that came.
    use_effect(move || {
        let field = match &*bench.state.read() {
            State::New => "setup-code",
            State::Out => "person",
            _ => return,
        };
        web::offer(field);
    });
    let submit = move |event: FormEvent| async move {
        event.prevent_default();
        if *busy.peek() {
            return;
        }
        busy.set(true);
        wrong.set(None);
        let (name, given) = (name.peek().clone(), password.peek().clone());
        let code = code.peek().clone();
        let second =
            (*challenge.peek()).then(|| factor.peek().trim().to_owned());
        let answer = come_in(new, &code, &name, &given, second).await;
        busy.set(false);
        match answer {
            Ok(person) => {
                // The way to the first film comes first, whatever page the
                // address names.
                if new {
                    web::rename(Page::default().name());
                }
                bench.welcome(State::In(person));
            }
            Err((fits, trouble)) => {
                if fits == State::Out
                    && (trouble.status == Some(428) || *challenge.peek())
                {
                    challenge.set(true);
                    factor.set(String::new());
                    if trouble.status != Some(428) {
                        let why = if trouble.status == Some(401) {
                            "That code was not accepted. Use a fresh code or a recovery code".into()
                        } else {
                            trouble.message
                        };
                        wrong.set(Some(why));
                    }
                    web::focus_soon("auth-code").await;
                    return;
                }
                challenge.set(false);
                // The keyboard goes to what is probably missing.
                let code = fits == State::New && trouble.is_denied();
                let field = if code { "setup-code" } else { "password" };
                wrong.set(Some(trouble.message));
                bench.welcome(fits);
                web::focus_soon(field).await;
            }
        }
    };
    let host = web::host();
    if away == State::Lost {
        return rsx! {
            main { class: "alone",
                div { class: "sheet",
                    h1 { "The server does not answer." }
                    button {
                        class: "action lead", r#type: "button",
                        onclick: move |_| async move { bench.look().await; },
                        "Try again"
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
                if challenge() && !new {
                    h1 { "Two-factor authentication" }
                    p { "Enter the six-digit code for {name} or use a recovery code." }
                    label {
                        "Authenticator or recovery code"
                        input {
                            id: "auth-code", class: "code-field", required: true,
                            autocomplete: "one-time-code", autocapitalize: "none", spellcheck: "false",
                            maxlength: "32", value: "{factor}",
                            oninput: move |event| factor.set(event.value()),
                        }
                    }
                } else {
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
                        id: "person", required: true,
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
                    "aria-disabled": if busy() { "true" },
                    if new { "Create account" } else if challenge() { "Verify and sign in" } else { "Sign in" }
                }
                if !new && challenge() {
                    button {
                        class: "action quiet", r#type: "button", disabled: busy(),
                        onclick: move |_| {
                            challenge.set(false);
                            password.set(String::new());
                            factor.set(String::new());
                            wrong.set(None);
                            spawn(web::focus_soon("password"));
                        },
                        "Back to sign-in"
                    }
                } else if !new {
                    crate::security::ProviderLogin {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::not_kept;

    #[test]
    fn a_sign_in_that_is_not_kept_names_only_a_reason_that_can_be() {
        for https in [false, true] {
            assert!(not_kept(false, https).contains("Allow cookies"));
            assert!(!not_kept(true, https).contains("Allow cookies"));
        }
        assert!(not_kept(true, false).contains("Open it with https"));
        assert!(!not_kept(true, true).contains("https"));
    }
}
