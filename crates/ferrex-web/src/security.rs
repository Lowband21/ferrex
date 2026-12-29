//! Self-service is separate from the People desk. Ordinary viewers have
//! the same account controls without receiving any administrative rights.
use crate::{
    bench::Bench,
    controls::sign,
    sign_in::{self, State, send},
    web,
};
use dioxus::prelude::*;
use ferrex_console::{ask::Trouble, browser};
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Deserialize, PartialEq)]
struct Provider {
    name: String,
    origin: String,
    player_url: String,
}

#[derive(Deserialize)]
struct Available {
    provider: Option<Provider>,
}

#[derive(Deserialize)]
struct Redirect {
    url: String,
}

async fn start(path: &str) -> Result<(), Trouble> {
    let redirect: Redirect = send("POST", path, None).await?;
    if web::visit(&redirect.url) {
        Ok(())
    } else {
        Err(Trouble::unreachable())
    }
}

/// Servers with no provider, and older servers, keep a password-only form.
#[component]
pub fn ProviderLogin() -> Element {
    let mut provider = use_signal(|| None::<Provider>);
    let mut wrong = use_signal(String::new);
    let mut busy = use_signal(|| false);
    use_future(move || async move {
        if let Ok(available) =
            send::<Available>("GET", browser::PROVIDER, None).await
        {
            provider.set(available.provider);
        }
    });
    let Some(provider) = provider() else {
        return rsx! {};
    };
    let here = web::origin() == provider.origin;
    rsx! {
        div { class: "methods",
            if here {
                button {
                    class: "action", r#type: "button", disabled: busy(),
                    onclick: move |_| async move {
                        if *busy.peek() { return }
                        busy.set(true);
                        wrong.set(String::new());
                        if let Err(error) = start(browser::OIDC_LOGIN).await {
                            wrong.set(error.message);
                            busy.set(false);
                        }
                    },
                    {sign("key-round")} "Continue with {provider.name}"
                }
            } else {
                a { class: "action", href: "{provider.origin}", "Open {provider.name} sign-in" }
            }
            a { class: "action quiet", href: "{provider.player_url}", "Get a player sign-in code" }
            {crate::controls::guidance((!wrong().is_empty()).then(|| format!("{wrong}.")))}
        }
    }
}

#[derive(Clone, Deserialize)]
struct Status {
    username: String,
    account: Methods,
    provider: Option<Provider>,
    pending_link: Option<String>,
}

#[derive(Clone, Deserialize)]
struct Methods {
    has_password: bool,
    two_factor: bool,
    recovery_codes_left: i32,
    linked_issuer: Option<String>,
}

#[derive(Clone, Deserialize)]
struct Setup {
    secret: String,
    ticket: String,
    qr: String,
}

#[derive(Clone, Deserialize)]
struct Changed {
    recovery_codes: Vec<String>,
    signed_out: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Enable,
    Disable,
    Replace,
    Link,
    Unlink,
}

impl Action {
    fn command(self) -> &'static str {
        match self {
            Self::Enable => "enable",
            Self::Disable => "disable",
            Self::Replace => "replace_codes",
            Self::Link => "link",
            Self::Unlink => "unlink",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Enable => "Set up an authenticator",
            Self::Disable => "Turn off two-factor authentication",
            Self::Replace => "Replace recovery codes",
            Self::Link => "Link this identity",
            Self::Unlink => "Unlink this identity",
        }
    }

    fn leaves(self) -> bool {
        matches!(self, Self::Enable | Self::Disable | Self::Unlink)
    }
}

fn signed_out(bench: Bench) {
    web::rename("");
    bench.welcome(State::Out);
}

/// This page has no administration clock. Its toast lives only as long
/// as the account or recovery screen that raised it.
#[component]
fn TimedToast(
    words: String,
    attention: bool,
    dismiss: EventHandler<()>,
) -> Element {
    use_future(move || async move {
        web::sleep(if attention { 8_000 } else { 5_000 }).await;
        dismiss.call(());
    });
    let close = rsx! {
        button {
            class: "action quiet square", r#type: "button", "aria-label": "Dismiss", title: "Dismiss",
            onclick: move |_| dismiss.call(()),
            {sign("x")}
        }
    };
    rsx! {
        div { class: "toast-region", role: "status", "aria-live": "polite",
            {crate::controls::toast(words, attention, close)}
        }
    }
}

/// A one-time display, never saved to browser storage. Use a component so
/// that its copy confirmation is gone as soon as the codes are dismissed.
#[component]
fn Recovery(
    codes: Vec<String>,
    signed_out: bool,
    finished: EventHandler<()>,
) -> Element {
    let mut copied = use_signal(|| None::<bool>);
    let together = codes.join("\n");
    rsx! {
        h1 { "Save your recovery codes" }
        p { "Store these somewhere safe, separate from your authenticator. Each code works once. Ferrex won’t show them again." }
        ul { class: "recovery-list",
            for code in codes {
                li { code { "{code}" } }
            }
        }
        button {
            r#type: "button", class: "action",
            onclick: move |_| {
                let text = together.clone();
                async move { copied.set(Some(web::copy(&text).await)); }
            },
            {sign("copy")} "Copy all codes"
        }
        if let Some(ok) = copied() {
            TimedToast {
                key: "copy-{ok}",
                words: if ok {
                    "Copied. Clear the clipboard once you’ve saved the codes.".to_owned()
                } else {
                    "Select and copy the codes above.".to_owned()
                },
                attention: !ok,
                dismiss: move |_| copied.set(None),
            }
        }
        if signed_out {
            p { "All devices are signed out. Use the next code from your app when you sign in." }
        }
        button {
            r#type: "button", class: "action lead",
            onclick: move |_| finished.call(()),
            "I’ve saved my codes"
        }
    }
}

/// A viewer comes straight here. An administrator opens the lock in the header.
#[component]
pub fn Account(name: String, console: bool) -> Element {
    let bench = use_context::<Bench>();
    let mut keeping_codes = bench.keeping_codes;
    let mut status = use_signal(|| None::<Status>);
    let mut setup = use_signal(|| None::<Setup>);
    let mut action = use_signal(|| None::<Action>);
    let mut password = use_signal(String::new);
    let mut code = use_signal(String::new);
    let mut wrong = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut saved = use_signal(|| None::<Changed>);
    let mut notice = use_signal(String::new);
    let mut load = use_resource(move || async move {
        match send::<Status>("GET", browser::SECURITY, None).await {
            Ok(info) => {
                if info.pending_link.is_some() {
                    action.set(Some(Action::Link));
                }
                status.set(Some(info));
            }
            Err(err) if err.status == Some(401) => signed_out(bench),
            Err(err) => wrong.set(err.message),
        }
    });
    let mut clear = move || {
        setup.set(None);
        action.set(None);
        password.set(String::new());
        code.set(String::new());
        wrong.set(String::new());
        notice.set(String::new());
    };
    let submit = move |event: FormEvent| async move {
        event.prevent_default();
        let Some(change) = *action.peek() else { return };
        if *busy.peek() {
            return;
        }
        busy.set(true);
        wrong.set(String::new());
        let body = json!({
            "action": change.command(),
            "password": password.peek().as_str(),
            "two_factor_code": code.peek().trim(),
            "ticket": setup.peek().as_ref().map(|s| &s.ticket),
        });
        keeping_codes.set(matches!(change, Action::Enable | Action::Replace));
        let answer =
            send::<Changed>("POST", browser::SECURITY, Some(body)).await;
        busy.set(false);
        code.set(String::new());
        password.set(String::new());
        match answer {
            Ok(changed) => {
                clear();
                keeping_codes.set(!changed.recovery_codes.is_empty());
                if !changed.recovery_codes.is_empty() {
                    saved.set(Some(changed));
                } else if changed.signed_out {
                    signed_out(bench);
                } else {
                    notice.set("Identity linked. You can now use either sign-in method.".into());
                    load.restart();
                }
            }
            Err(error) => {
                keeping_codes.set(false);
                if change == Action::Link {
                    action.set(None);
                    wrong.set("The link could not be confirmed. Check your credentials and start linking again".into());
                    load.restart();
                } else if error.status == Some(401) {
                    wrong.set("Check your password and use a fresh code. If setup expired, start again".into());
                } else {
                    wrong.set(error.message);
                }
            }
        }
    };

    rsx! {
        main { class: "alone",
            div { class: "sheet security",
                header { b { "Ferrex" } span { "{name}" } }
                if let Some(done) = saved() {
                    Recovery {
                        codes: done.recovery_codes,
                        signed_out: done.signed_out,
                        finished: move |_| {
                            keeping_codes.set(false);
                            if done.signed_out { signed_out(bench); }
                            else {
                                saved.set(None);
                                load.restart();
                            }
                        },
                    }
                } else {
                    if let Some(info) = status() {
                        if info.username != name {
                            p { "Ferrex username " b { "{info.username}" } }
                        }
                        if let Some(change) = action() {
                            h1 { "{change.title()}" }
                            if let Some(seed) = setup() {
                                p { "Scan this QR code in your authenticator app, or enter the key below. Setup expires in ten minutes." }
                                img { class: "auth-qr", src: "{seed.qr}", alt: "Authenticator setup QR code" }
                                code { class: "auth-secret", "{seed.secret}" }
                            }
                            if change == Action::Link {
                                if let Some(person) = info.pending_link {
                                    p { "Link " b { "{person}" } " to " b { "{info.username}" } "? Only link an identity you control. Its provider will handle verification when you sign in through it." }
                                }
                            }
                            if change == Action::Disable {
                                p { "Your password alone will allow local sign-in. The current recovery codes will stop working." }
                            }
                            if change == Action::Replace {
                                p { "All old recovery codes will stop working immediately." }
                            }
                            if change == Action::Unlink {
                                p { "You’ll use your Ferrex password for future sign-ins." }
                            }
                            if change.leaves() {
                                p { class: "warn", "This signs you out everywhere and clears trust on all devices." }
                            }
                            form { class: "security-fields", onsubmit: submit,
                                label {
                                    "Ferrex password"
                                    input {
                                        required: true, r#type: "password", autocomplete: "current-password",
                                        value: "{password}", oninput: move |e| password.set(e.value()),
                                    }
                                }
                                if info.account.two_factor || change == Action::Enable {
                                    label {
                                        if change == Action::Enable { "Six-digit authenticator code" }
                                        else { "Authenticator or recovery code" }
                                        input {
                                            required: true, class: "code-field", autocomplete: "one-time-code",
                                            autocapitalize: "none", spellcheck: "false",
                                            maxlength: if change == Action::Enable { "6" } else { "32" },
                                            value: "{code}", oninput: move |e| code.set(e.value()),
                                        }
                                    }
                                }
                                button {
                                    class: "action lead", r#type: "submit", disabled: busy(),
                                    if change == Action::Enable { "Verify and turn on" }
                                    else { "{change.title()}" }
                                }
                                button { class: "action quiet", r#type: "button", disabled: busy(),
                                    onclick: move |_| clear(), "Cancel"
                                }
                            }
                        } else {
                            h1 { "Account security" }
                            if !notice().is_empty() {
                                TimedToast { words: notice(), attention: false, dismiss: move |_| notice.set(String::new()) }
                            }
                            if info.account.has_password {
                                div { class: "methods",
                                    h2 { "Two-factor authentication" }
                                    if info.account.two_factor {
                                        p { "On for password sign-in. {info.account.recovery_codes_left} recovery codes left." }
                                        button { class: "action", onclick: move |_| { clear(); action.set(Some(Action::Replace)); }, "Replace recovery codes" }
                                        button { class: "action quiet", onclick: move |_| { clear(); action.set(Some(Action::Disable)); }, "Turn off" }
                                    } else {
                                        p { "Require a code from an authenticator app after your password." }
                                        button { class: "action lead", disabled: busy(),
                                            onclick: move |_| async move {
                                                if *busy.peek() { return }
                                                clear();
                                                busy.set(true);
                                                let answer = send::<Setup>("POST", browser::ENROLL, None).await;
                                                busy.set(false);
                                                match answer {
                                                    Ok(seed) => { setup.set(Some(seed)); action.set(Some(Action::Enable)); }
                                                    Err(err) => wrong.set(err.message),
                                                }
                                            },
                                            {sign("lock")} "Set up two-factor authentication"
                                        }
                                    }
                                }
                            }
                            if info.provider.is_some() || info.account.linked_issuer.is_some() {
                                div { class: "methods",
                                    h2 { "OpenID Connect" }
                                    if let Some(issuer) = info.account.linked_issuer {
                                        p { "Linked to {issuer}. Your provider handles multi-factor authentication for this sign-in." }
                                        if info.account.has_password {
                                            button { class: "action", onclick: move |_| { clear(); action.set(Some(Action::Unlink)); }, "Unlink identity" }
                                        } else {
                                            p { "This account uses the provider only. An administrator can set a local password." }
                                        }
                                    } else if let Some(provider) = &info.provider {
                                        p { "Sign in with {provider.name} and keep your Ferrex password. The provider handles multi-factor authentication for its own sign-ins." }
                                        if web::origin() == provider.origin {
                                            button { class: "action", disabled: busy(),
                                                onclick: move |_| async move {
                                                    if *busy.peek() { return }
                                                    busy.set(true);
                                                    if let Err(error) = start(browser::OIDC_LINK).await {
                                                        busy.set(false);
                                                        wrong.set(error.message);
                                                    }
                                                },
                                                "Link {provider.name}"
                                            }
                                        } else {
                                            a { class: "action", href: "{provider.origin}/#security", "Open the public address to link" }
                                        }
                                    }
                                    if let Some(provider) = &info.provider {
                                        a { class: "action", href: "{provider.player_url}", "Get a player sign-in code" }
                                    }
                                }
                            }
                        }
                    } else if wrong().is_empty() {
                        p { role: "status", "Loading sign-in methods…" }
                    }
                    {crate::controls::guidance((!wrong().is_empty()).then(|| format!("{wrong}.")))}
                    if status().is_none() && !wrong().is_empty() {
                        button { class: "action", onclick: move |_| { wrong.set(String::new()); load.restart(); }, "Try again" }
                    }
                    if action().is_none() {
                        div { class: "security-actions",
                            if console {
                                button { class: "action", disabled: busy(), onclick: move |_| web::go(""), "Back to console" }
                            }
                            button { class: "action quiet", disabled: busy(),
                                onclick: move |_| async move {
                                    match sign_in::leave().await {
                                        Ok(()) => signed_out(bench),
                                        Err(err) => wrong.set(err.message),
                                    }
                                },
                                {sign("log-out")} "Sign out"
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_enrollment_tells_somebody_to_sign_in_after_storing_the_codes() {
        fn screen() -> Element {
            let signed_out: bool = consume_context();
            rsx! {
                Recovery {
                    codes: vec!["FIRST-CODE".to_owned(), "SECOND-CODE".to_owned()],
                    signed_out,
                    finished: |_| {},
                }
            }
        }
        for leaves in [true, false] {
            let mut dom = VirtualDom::new(screen).with_root_context(leaves);
            dom.rebuild_in_place();
            let page = dioxus_ssr::render(&dom);
            for code in ["FIRST-CODE", "SECOND-CODE"] {
                assert_eq!(page.matches(code).count(), 1);
            }
            assert_eq!(page.contains("All devices are signed out"), leaves);
            assert!(page.contains("Copy all codes"));
            assert!(!page.contains("<input"));
        }
    }
}
