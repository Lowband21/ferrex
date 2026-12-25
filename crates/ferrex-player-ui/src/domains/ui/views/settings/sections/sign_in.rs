//! How the account signs in: password, PIN, and whether this device asks at
//! all.

use super::{account, below, said};
use crate::{
    domains::{
        auth::{
            pin_policy::{PIN_LONGEST_ANYWHERE, PinPolicyRules},
            security::secure_credential::SecureCredential,
        },
        settings::workspace::{Message, field_id},
        ui::{messages::UiMessage, settings_ui::SettingsUiMessage},
    },
    state::State,
};
use ferrex_player_kit::{
    Ink, Kit, Type, action, field,
    paint::{Paint, Side},
    pin, prose, setting, space, statement, surface, switch, tone,
};
use iced::{
    Element, Length, Padding,
    widget::{Column, Id, Row, Space},
};

/// The inputs for a new PIN.
const NEW_PIN: &str = "settings.security.pin.new";
const NEW_PIN_AGAIN: &str = "settings.security.pin.confirm";

pub(in super::super) fn sign_in<'a>(
    state: &'a State,
    kit: &Kit,
) -> Element<'a, UiMessage> {
    let settings = &state.domains.settings;
    let security = &settings.security;
    let send = |message: SettingsUiMessage| UiMessage::from(message);

    let password = action(kit, "Change password")
        .id("settings-change-password")
        .on_press_maybe(
            (!security.showing_password_change)
                .then(|| send(SettingsUiMessage::ShowChangePassword)),
        );
    let password = setting(kit, "Password", password)
        .help("Changing it signs you out everywhere, here too.")
        .plain();

    let (word, open) = if security.has_pin {
        ("Change or remove", SettingsUiMessage::ShowChangePin)
    } else {
        ("Set a PIN", SettingsUiMessage::ShowSetPin)
    };
    let pin = action(kit, word).id("settings-pin").on_press_maybe(
        (!security.showing_pin_change && !security.checking_pin_status)
            .then(|| send(open)),
    );
    let pin = setting(kit, "PIN", pin)
        .help("A few digits in place of the password, on devices you trust.")
        .plain();

    let by_itself =
        switch(kit, settings.preferences.auto_login_enabled, move |on| {
            SettingsUiMessage::ToggleAutoLogin(on).into()
        })
        .id("settings-auto-login");
    let by_itself = setting(kit, "Stay signed in", by_itself)
        .help("Ferrex opens on this device without asking who you are.")
        .plain();

    let forget = action(kit, "Forget saved sign-ins")
        .danger()
        .id("settings-forget-device")
        .on_press(send(SettingsUiMessage::ResetLocalAuthState));
    let forget = setting(kit, "Start over on this device", forget)
        .help(
            "Signs you out and removes saved people and keys from it. You \
             need your password to sign in again.",
        )
        .plain();

    let password_form = security
        .showing_password_change
        .then(|| password_form(state, kit));
    let pin_form = security.showing_pin_change.then(|| pin_form(state, kit));
    // A closed form keeps its place, so that the rows below it stay the same.
    let rows = Column::new()
        .push(statement(kit, "Sign-in").note("Password and PIN", Ink::Dim))
        .push(password)
        .push(Column::new().push(password_form))
        .push(pin)
        .push(Column::new().push(pin_form))
        .push(by_itself)
        .push(forget);
    let page = super::super::scrolls(state, kit, rows);
    // The form for the password says itself what went wrong.
    let notice = if security.showing_password_change {
        None
    } else {
        said(kit, &settings.workspace)
    };
    below(notice, page)
}

/// Enter in an input goes on to the next one.
fn onwards(input: impl Into<Id>) -> UiMessage {
    SettingsUiMessage::Onwards(input.into()).into()
}

/// The inputs that opened below a setting, on a darker ground.
///
/// The first of them may turn up while somebody types into the next one. So
/// its place is kept, and the next one stays the same input.
fn form<'a>(
    kit: &Kit,
    first: Option<Element<'a, UiMessage>>,
    others: impl IntoIterator<Item = Element<'a, UiMessage>>,
    error: Option<&'a str>,
    actions: impl IntoIterator<Item = Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    let below = if first.is_some() { space::GAP } else { 0.0 };
    let first = first.unwrap_or_else(|| Space::new().into());
    let first = surface(Paint::none(), first)
        .padding(Padding::ZERO.bottom(kit.px(below)));
    let error = error.map(|error| prose(kit, error, Type::Small, Ink::Danger));
    let actions = Row::with_children(actions)
        .spacing(kit.px(space::SMALL))
        .wrap();
    let others = Column::with_children(others)
        .push(error)
        .push(actions)
        .spacing(kit.px(space::GAP));
    let content = Column::new().push(first).push(others);
    surface(Paint::fill(tone::CANVAS), content)
        .width(Length::Fill)
        .padding(kit.pad(18.0, space::EDGE))
        .edge(Side::Top, tone::SEAM)
        .into()
}

fn password_form<'a>(state: &'a State, kit: &Kit) -> Element<'a, UiMessage> {
    let workspace = &state.domains.settings.workspace;
    let shown = state.domains.settings.security.password_show;
    let secret = |value: &'a str, id: &str, typed: fn(String) -> Message| {
        let show = SettingsUiMessage::TogglePasswordVisibility.into();
        field::secret(kit, value, shown, show)
            .width(kit.px(300.0))
            .id(field_id(id))
            .on_input(move |value| account(typed(value)))
    };
    let now = secret(
        &workspace.current_password,
        "current_password",
        Message::CurrentPassword,
    )
    .on_submit(onwards(field_id("password")));
    let new = secret(&workspace.password, "password", Message::Password)
        .on_submit(onwards(field_id("confirm_password")));
    let again = secret(
        &workspace.confirm_password,
        "confirm_password",
        Message::ConfirmPassword,
    )
    .on_submit(account(Message::ChangePassword));
    let change = action(kit, "Change it and sign out")
        .lead()
        .id("settings-password-save")
        .busy(workspace.is_changing())
        .on_press(account(Message::ChangePassword));
    let cancel = action(kit, "Cancel")
        .on_press(SettingsUiMessage::CancelPasswordChange.into());
    form(
        kit,
        Some(field::named(kit, "Password now", now)),
        [
            field::named(kit, "New password", new),
            field::named(kit, "New password again", again),
        ],
        workspace.error.as_deref(),
        [change.into(), cancel.into()],
    )
}

fn pin_form<'a>(state: &'a State, kit: &Kit) -> Element<'a, UiMessage> {
    let security = &state.domains.settings.security;
    let rules: PinPolicyRules = (&state.domains.auth.state.pin_policy).into();
    let cells = |value: &'a SecureCredential,
                 longest: usize,
                 id: &'static str,
                 typed: fn(String) -> SettingsUiMessage| {
        pin(kit, value.as_str(), rules.min_length..=longest)
            .letters(!rules.require_numeric)
            .id(id)
            .on_input(move |value| typed(value).into())
    };
    let now = security.has_pin.then(|| {
        // It may be from a time when longer ones were allowed.
        let now = cells(
            &security.pin_current,
            PIN_LONGEST_ANYWHERE,
            "settings.security.pin.current",
            SettingsUiMessage::UpdatePinCurrent,
        )
        .on_submit(onwards(NEW_PIN));
        field::named(kit, "PIN now", now)
    });
    let new = cells(
        &security.pin_new,
        rules.max_length,
        NEW_PIN,
        SettingsUiMessage::UpdatePinNew,
    )
    .on_submit(onwards(NEW_PIN_AGAIN));
    let again = cells(
        &security.pin_confirm,
        rules.max_length,
        NEW_PIN_AGAIN,
        SettingsUiMessage::UpdatePinConfirm,
    )
    .on_submit(SettingsUiMessage::SubmitPinChange.into());
    let save = action(kit, "Save PIN")
        .lead()
        .id("settings-pin-save")
        .busy(security.pin_loading)
        .on_press(SettingsUiMessage::SubmitPinChange.into());
    let remove = security.has_pin.then(|| {
        action(kit, "Remove PIN").danger().on_press_maybe(
            (!security.pin_loading)
                .then(|| SettingsUiMessage::SubmitPinRemoval.into()),
        )
    });
    let cancel = action(kit, "Cancel")
        .on_press(SettingsUiMessage::CancelPinChange.into());
    let actions = [Some(save), remove, Some(cancel)];
    form(
        kit,
        now,
        [
            field::named(kit, "New PIN", new),
            field::named(kit, "New PIN again", again),
        ],
        security.pin_error.as_deref(),
        actions.into_iter().flatten().map(Element::from),
    )
}
