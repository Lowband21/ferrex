//! Who is watching, and the password or the PIN that proves it.

use super::parts::{
    auth, brand, device, elsewhere, forget, kit, onwards, panel, person,
    portrait, shown_name,
};
use crate::{
    common::{focus::ids, messages::DomainMessage},
    domains::auth::{
        UserListItemDto, messages::AuthMessage,
        security::secure_credential::SecureCredential, types::CredentialType,
    },
    state::State,
};
use ferrex_core::player_prelude::User;
use ferrex_player_auth::pin_policy::{
    PIN_LONGEST_ANYWHERE, PIN_MIN_LENGTH, PinPolicyRules,
    pin_pair_satisfies_policy, policy_label_for, validate_pin_with_policy,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, field,
    focus::{Walk, arrows},
    label,
    paint::{Edges, Mark, Paint, Side},
    pin, press, prose, space, surface, switch, tone,
};
use iced::{
    Element,
    widget::{Column, Id, Row},
};

/// The width of a person in the list in units. Three of them fit beside each
/// other.
const PERSON: f32 = 132.0;

/// The people of this server as a wall of squares.
pub(super) fn people<'a>(
    state: &'a State,
    users: &'a [UserListItemDto],
    error: Option<&'a str>,
) -> Element<'a, DomainMessage> {
    let kit = kit(state);
    let first = users.first().map(person_id);
    let wall = Row::with_children(users.iter().map(|user| one(&kit, user)))
        .spacing(kit.px(space::GAP))
        .wrap()
        .vertical_spacing(kit.px(space::GAP));
    let step = panel(&kit, "Who's watching?", brand(&kit))
        .note(state.connection_label())
        .corner(elsewhere(state, &kit, false))
        .push(arrows(Walk::Across, wall))
        .problem(error)
        .action(forget(&kit))
        .action(
            action(&kit, "Look again")
                .id("auth-people-again")
                .on_press(auth(AuthMessage::Retry)),
        );
    let step = if state.connection.player_sign_in_url().is_some() {
        step.action(
            action(&kit, "Use provider")
                .id("people-provider")
                .on_press(auth(AuthMessage::UseProvider)),
        )
    } else {
        step
    };
    match first {
        Some(first) => step.starts_on(first).into(),
        None => step.into(),
    }
}

fn person_id(user: &UserListItemDto) -> String {
    format!("auth-profile-{}", user.id)
}

/// One person: the first letter of the name, the name, and what it takes to
/// get in.
fn one<'a>(kit: &Kit, user: &'a UserListItemDto) -> Element<'a, DomainMessage> {
    let kit = *kit;
    let name = shown_name(&user.display_name, &user.username);
    let way = if user.has_pin { "PIN" } else { "Password" };
    let words = Column::new()
        .push(label(&kit, name).strong().fill())
        .push(label(&kit, way).size(Type::Fine).ink(Ink::Dim));
    let words = surface(Paint::none(), words).padding(kit.pad(8.0, 10.0));
    let tile = Column::new().push(portrait(&kit, name, 104.0)).push(words);
    press(&kit, tile, move |status| {
        let fill = match (status.pressed, status.hovered) {
            (true, _) => tone::pressed(),
            (_, true) => tone::hover(),
            _ => return Paint::none(),
        };
        let mark = Mark::new(Side::Bottom, kit.px(2.0), kit.mark());
        Paint::fill(fill)
            .edges(Edges::all(kit.mark()))
            .mark(Some(mark))
    })
    .named(name)
    .id(person_id(user))
    .width(kit.px(PERSON))
    .padding(1.0)
    .on_press(auth(AuthMessage::SelectUser(user.id)))
    .into()
}

/// A name and a password, on a device that knows nobody yet.
pub(super) fn by_name<'a>(
    state: &'a State,
    username: &'a str,
    password: &'a SecureCredential,
    shown: bool,
    remembers: bool,
    error: Option<&'a str>,
    loading: bool,
) -> Element<'a, DomainMessage> {
    let kit = kit(state);
    let name = field::text(&kit, username)
        .id(ids::auth_pre_auth_username())
        .on_input(|name| auth(AuthMessage::PreAuthUpdateUsername(name)))
        .on_submit(onwards(ids::auth_pre_auth_password()));
    let show = auth(AuthMessage::PreAuthTogglePasswordVisibility);
    let password = field::secret(&kit, password.as_str(), shown, show)
        .id(ids::auth_pre_auth_password())
        .on_input(|typed| auth(AuthMessage::UpdateCredential(typed)))
        .on_submit(auth(AuthMessage::PreAuthSubmit));
    let stays = stays(
        &kit,
        remembers,
        AuthMessage::PreAuthToggleRememberDevice,
        "login-remember-device",
    );
    let step = panel(&kit, "Sign in to Ferrex", brand(&kit))
        .note(state.connection_label())
        .corner(elsewhere(state, &kit, loading))
        .push(field::named(&kit, "User name", name))
        .push(field::named(&kit, "Password", password))
        .push(device(state, &kit))
        .push(stays)
        .problem(error);
    let step = if state.connection.player_sign_in_url().is_some() {
        step.action(
            action(&kit, "Use provider")
                .id("login-provider")
                .on_press_maybe(
                    (!loading).then(|| auth(AuthMessage::UseProvider)),
                ),
        )
    } else {
        step
    };
    step.action(forget(&kit))
        .action(
            action(&kit, "Sign in")
                .lead()
                .busy(loading)
                .id("login-submit")
                .on_press(auth(AuthMessage::PreAuthSubmit)),
        )
        .starts_on(ids::auth_pre_auth_username())
        .into()
}

pub(super) fn code<'a>(
    state: &'a State,
    kind: &'a ferrex_player_auth::types::CodeKind,
    input: &'a SecureCredential,
    shown: bool,
    remembers: bool,
    error: Option<&'a str>,
    loading: bool,
) -> Element<'a, DomainMessage> {
    use ferrex_player_auth::types::CodeKind;
    let kit = kit(state);
    let (form, label) = match kind {
        CodeKind::Authenticator { username, .. } => (
            panel(&kit, "Verify your sign-in", brand(&kit))
                .say(format!("Enter the six digits from your authenticator for {username}, or a recovery code.")),
            "Authenticator or recovery code",
        ),
        CodeKind::Provider { url } => {
            let links = Row::new()
                .spacing(kit.px(space::GAP))
                .push(
                    action(&kit, "Open browser")
                        .id("open-provider-url")
                        .on_press_maybe(
                            (!loading).then(|| auth(AuthMessage::OpenProviderUrl)),
                        ),
                )
                .push(
                    action(&kit, "Copy address")
                        .id("copy-provider-url")
                        .on_press_maybe(
                            (!loading).then(|| auth(AuthMessage::CopyProviderUrl)),
                        ),
                )
                .wrap()
                .vertical_spacing(kit.px(space::GAP));
            let step = panel(&kit, "Sign in with your provider", brand(&kit))
                .say("Sign in at this address in a browser. Enter the player code here within two minutes.")
                .say(url.as_str())
                .push(links)
                .push(device(state, &kit));
            (step, "Player code")
        }
    };
    let typed = field::secret(
        &kit,
        input.as_str(),
        shown,
        auth(AuthMessage::TogglePasswordVisibility),
    )
    .id(ids::auth_password_entry())
    .on_input(|value| auth(AuthMessage::UpdateCredential(value)))
    .on_submit(auth(AuthMessage::SubmitCredential));
    form.push(field::named(&kit, label, typed))
        .push(stays(
            &kit,
            remembers,
            AuthMessage::ToggleRememberDevice,
            "code-remember-device",
        ))
        .problem(error)
        .action(
            action(&kit, "Back")
                .id("auth-back")
                .on_press_maybe((!loading).then(|| auth(AuthMessage::Back))),
        )
        .action(
            action(&kit, "Sign in")
                .lead()
                .busy(loading)
                .id("auth-submit-credential")
                .on_press_maybe(
                    (!loading && !input.is_empty())
                        .then(|| auth(AuthMessage::SubmitCredential)),
                ),
        )
        .starts_on(ids::auth_password_entry())
        .into()
}

/// The password or the PIN of the person who was chosen.
pub(super) fn credentials<'a>(
    state: &'a State,
    user: &'a User,
    input_type: &'a CredentialType,
    input: &'a SecureCredential,
    shown: bool,
    remembers: bool,
    error: Option<&'a str>,
    attempts: Option<u8>,
    loading: bool,
) -> Element<'a, DomainMessage> {
    let kit = kit(state);
    let name = shown_name(&user.display_name, &user.username);
    let mut step = panel(
        &kit,
        format!("Sign in as {name}"),
        person(&kit, &user.display_name, &user.username),
    )
    .problem(error);
    let mut ready = true;
    match input_type {
        CredentialType::Password => {
            let show = auth(AuthMessage::TogglePasswordVisibility);
            let password = field::secret(&kit, input.as_str(), shown, show)
                .id(ids::auth_password_entry())
                .on_input(|typed| auth(AuthMessage::UpdateCredential(typed)))
                .on_submit(auth(AuthMessage::SubmitCredential));
            let stays = stays(
                &kit,
                remembers,
                AuthMessage::ToggleRememberDevice,
                "credential-remember-device",
            );
            step = step
                .push(field::named(&kit, "Password", password))
                .push(device(state, &kit))
                .push(stays)
                .starts_on(ids::auth_password_entry());
        }
        CredentialType::Pin { min_length, .. } => {
            // The rules of today are for choosing a PIN. This one may be
            // older, and shorter or longer than they allow.
            ready = input.len() >= PIN_MIN_LENGTH;
            let digits = *min_length..=PIN_LONGEST_ANYWHERE;
            let policy = &state.domains.auth.state.pin_policy;
            let cells = pin(&kit, input.as_str(), digits)
                .letters(!policy.require_numeric)
                .id(ids::auth_pin_entry())
                .on_input(|typed| auth(AuthMessage::UpdateCredential(typed)))
                .on_submit(auth(AuthMessage::SubmitCredential));
            step = step
                .push(field::named(&kit, "PIN", cells))
                .starts_on(ids::auth_pin_entry());
        }
    }
    if let Some(left) = attempts.filter(|left| *left < 3) {
        let words = match left {
            0 => "No attempt is left. Use the password.".to_owned(),
            1 => "One attempt is left.".to_owned(),
            left => format!("At most {left} attempts are left."),
        };
        step = step.push(prose(&kit, words, Type::Small, Ink::Attention));
    }
    if error.is_some() {
        let words = "If it keeps failing, what is saved on this device may \
                     be out of date.";
        let help = Column::new()
            .push(prose(&kit, words, Type::Small, Ink::Dim))
            .push(forget(&kit).bare().icon(Icon::UserX))
            .spacing(kit.px(space::SMALL));
        step = step.push(help);
    }
    step = step.action(
        action(&kit, "Back")
            .id("auth-back")
            .on_press(auth(AuthMessage::Back)),
    );
    if matches!(input_type, CredentialType::Pin { .. }) {
        step = step.action(
            action(&kit, "Use password")
                .id("auth-use-password")
                .on_press(auth(AuthMessage::UsePasswordLogin)),
        );
    }
    step.action(
        action(&kit, "Sign in")
            .lead()
            .busy(loading)
            .id("auth-submit-credential")
            .on_press_maybe(ready.then(|| auth(AuthMessage::SubmitCredential))),
    )
    .into()
}

/// Only a first PIN needs confirmation and the current creation policy.
pub(super) fn enrollment<'a>(
    state: &'a State,
    user: &'a User,
    chosen: &'a SecureCredential,
    again: &'a SecureCredential,
    error: Option<&'a str>,
    loading: bool,
    verify: bool,
) -> Element<'a, DomainMessage> {
    let kit = kit(state);
    let rules = (&state.domains.auth.state.pin_policy).into();
    let (first, inputs, ready) = if verify {
        let first = ids::auth_pin_entry();
        let cells =
            pin(&kit, chosen.as_str(), PIN_MIN_LENGTH..=PIN_LONGEST_ANYWHERE)
                .letters(true)
                .id(first.clone())
                .on_input(|typed| auth(AuthMessage::UpdatePin(typed)))
                .on_submit(auth(AuthMessage::SubmitPin));
        (
            first,
            field::named(&kit, "PIN", cells),
            chosen.len() >= PIN_MIN_LENGTH,
        )
    } else {
        let first = ids::auth_pin_setup_pin();
        let inputs = twice(
            &kit,
            rules,
            [chosen, again],
            [first.clone(), ids::auth_pin_setup_confirm_pin()],
            auth(AuthMessage::SubmitPin),
        );
        (
            first,
            inputs,
            pin_pair_satisfies_policy(chosen.as_str(), again.as_str(), rules),
        )
    };
    panel(
        &kit,
        if verify {
            "Verify your PIN"
        } else {
            "Choose a PIN"
        },
        person(&kit, &user.display_name, &user.username),
    )
    .say(if verify {
        "Enter your existing PIN to use it for playback on this device."
    } else {
        "With a PIN you sign in on this device without your password."
    })
    .push(inputs)
    .problem(error)
    .action(
        action(&kit, "Not now")
            .id("pin-skip")
            .on_press_maybe((!loading).then(|| auth(AuthMessage::Back))),
    )
    .action(
        action(&kit, if verify { "Verify PIN" } else { "Set PIN" })
            .lead()
            .busy(loading)
            .id("pin-submit")
            .on_press_maybe(
                (ready && !loading).then(|| auth(AuthMessage::SubmitPin)),
            ),
    )
    .starts_on(first)
    .into()
}

/// The inputs for a new PIN and for the same once more, with the rules for it
/// or what breaks them.
pub(super) fn twice<'a>(
    kit: &Kit,
    rules: PinPolicyRules,
    [chosen, again]: [&'a SecureCredential; 2],
    [first, second]: [Id; 2],
    submit: DomainMessage,
) -> Element<'a, DomainMessage> {
    let cells = |value: &'a SecureCredential| {
        pin(kit, value.as_str(), rules.min_length..=rules.max_length)
            .letters(!rules.require_numeric)
    };
    let remark = match wrong_so_far(chosen.as_str(), again.as_str(), rules) {
        Some(words) => prose(kit, words, Type::Small, Ink::Attention),
        None => prose(kit, policy_label_for(rules), Type::Small, Ink::Dim),
    };
    let chosen = cells(chosen)
        .id(first)
        .on_input(|typed| auth(AuthMessage::UpdatePin(typed)))
        .on_submit(onwards(second.clone()));
    let again = cells(again)
        .id(second)
        .on_input(|typed| auth(AuthMessage::UpdateConfirmPin(typed)))
        .on_submit(submit);
    Column::new()
        .push(field::named(kit, "PIN", chosen))
        .push(field::named(kit, "The same once more", again))
        .push(remark)
        .spacing(kit.px(space::GAP))
        .into()
}

/// What is wrong with a new PIN. As long as it is too short it is being
/// typed, and nothing is wrong yet.
fn wrong_so_far(
    chosen: &str,
    again: &str,
    rules: PinPolicyRules,
) -> Option<String> {
    let long = |pin: &str| pin.chars().count();
    if long(chosen) < rules.min_length {
        return None;
    }
    if let Err(words) = validate_pin_with_policy(chosen, rules) {
        return Some(words);
    }
    (long(again) >= long(chosen) && again != chosen)
        .then(|| "The two are not the same.".to_owned())
}

/// Whether the device may sign in by itself from now on.
fn stays<'a>(
    kit: &Kit,
    on: bool,
    turn: AuthMessage,
    id: &'static str,
) -> Element<'a, DomainMessage> {
    switch(kit, on, move |_| auth(turn.clone()))
        .named("Stay signed in on this device")
        .id(id)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_pin_is_not_wrong_before_it_is_typed() {
        let wrong = |chosen, again| {
            wrong_so_far(chosen, again, PinPolicyRules::default())
        };
        assert_eq!(wrong("", ""), None);
        assert_eq!(wrong("111", ""), None);
        assert!(wrong("1234", "").is_some(), "the rules forbid it");
        assert_eq!(wrong("2580", ""), None);
        assert_eq!(wrong("2580", "258"), None);
        assert_eq!(wrong("2580", "2580"), None);
        assert!(wrong("2580", "2581").is_some());
    }
}
