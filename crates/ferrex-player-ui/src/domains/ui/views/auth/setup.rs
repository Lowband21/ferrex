//! The first account of a server that has none, step by step.

use super::{
    parts::{auth, elsewhere, kit, mark, onwards, panel},
    sign_in::twice,
};
use crate::{
    common::{focus::ids, messages::DomainMessage},
    domains::auth::{
        messages::{AuthMessage, SetupField},
        types::{AuthenticationFlow as Flow, SetupClaimStatus, SetupStep},
    },
    state::State,
};
use ferrex_player_auth::pin_policy::pin_pair_satisfies_policy;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action,
    action::Action,
    dialog::Dialog,
    facts, field, height, icon, keyed, label,
    notice::working,
    paint::{Mark, Paint, Side},
    prose, space, surface, tone,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, Space},
};

/// The part that scrolls.
const BODY_ID: &str = "auth-setup-step-body";

/// The open step of the first account.
pub(super) fn view<'a>(
    state: &'a State,
    flow: &'a Flow,
) -> Element<'a, DomainMessage> {
    let Flow::FirstRunSetup {
        current_step,
        username,
        display_name,
        password,
        confirm_password,
        setup_token,
        show_password,
        claim_status,
        claim_loading,
        pin,
        confirm_pin,
        error,
        loading,
        setup_token_required,
        ..
    } = flow
    else {
        return Space::new().into();
    };
    let kit = &kit(state);
    let (step, code) = (*current_step, *setup_token_required);
    let title = match step {
        SetupStep::Welcome => "This server is new",
        step => step.label(),
    };
    let count = SetupStep::total_steps(code);
    let page = panel(kit, title, steps(kit, step, code))
        .scrolls(BODY_ID)
        .note(format!("Step {} of {count}", step.index(code) + 1))
        .problem(error.as_deref());
    let page = if step == SetupStep::Welcome {
        page
    } else {
        page.action(action(kit, "Back").id("setup-back").on_press_maybe(
            (!loading).then(|| auth(AuthMessage::SetupPreviousStep)),
        ))
    };
    // On television OK presses what is marked in the row below. The keyboard
    // on a button here would look as if it pressed that one.
    let button = |page: Dialog<'a, DomainMessage>, id: &'static str| {
        if state.interface_mode.is_tenfoot() {
            page
        } else {
            page.starts_on(id)
        }
    };
    let page = match step {
        SetupStep::Welcome => {
            let page = page
                .corner(elsewhere(state, kit, *loading))
                .say(
                    "It has no account yet. Create the one that looks after \
                     it: it may change every setting and let others in.",
                )
                .say("Libraries, people and settings come afterwards.")
                .push(facts(kit, [("Server", state.connection_label().into())]))
                .action(forward(kit, "Get started").id("setup-start"));
            button(page, "setup-start")
        }
        SetupStep::Account => account(
            kit,
            page,
            [username, display_name],
            [password.as_str(), confirm_password.as_str()],
            *show_password,
        ),
        SetupStep::SetupToken => setup_code(kit, page, setup_token),
        SetupStep::DeviceClaim => {
            let (page, id) =
                this_device(kit, page, *claim_status, *claim_loading);
            button(page, id)
        }
        SetupStep::Pin => {
            let rules = (&state.domains.auth.state.pin_policy).into();
            let ready = pin_pair_satisfies_policy(
                pin.as_str(),
                confirm_pin.as_str(),
                rules,
            );
            let first = ids::auth_first_run_pin();
            let inputs = twice(
                kit,
                rules,
                [pin, confirm_pin],
                [first.clone(), ids::auth_first_run_confirm_pin()],
                auth(AuthMessage::SetupNextStep),
            );
            page.say(
                "You can do without one. With a PIN you sign in on this \
                 device without your password. Setting one also keeps you \
                 signed in here.",
            )
            .push(inputs)
            .action(
                action(kit, "Skip")
                    .id("setup-skip-pin")
                    .on_press(auth(AuthMessage::SkipPinSetup)),
            )
            .action(
                action(kit, "Set PIN")
                    .lead()
                    .id("setup-pin")
                    .on_press_maybe(
                        ready.then(|| auth(AuthMessage::SetupNextStep)),
                    ),
            )
            .starts_on(first)
        }
        SetupStep::Complete => {
            let has_pin = if pin.is_empty() { "None" } else { "Set" };
            let page = page
                .say(
                    "Ferrex creates the account now and signs you in on this \
                     device.",
                )
                .push(facts(
                    kit,
                    [
                        ("Name", display_name.into()),
                        ("User name", username.into()),
                        ("PIN", has_pin.into()),
                        ("Server", state.connection_label().into()),
                    ],
                ));
            let page = if error.is_some() {
                page.push(prose(
                    kit,
                    "Back leads to what you entered. If the server no longer \
                     knows this device, start again at \u{201c}This \
                     device\u{201d}.",
                    Type::Small,
                    Ink::Dim,
                ))
            } else {
                page
            };
            let page = page.action(
                action(kit, "Create account")
                    .lead()
                    .busy(*loading)
                    .id("setup-submit")
                    .on_press(auth(AuthMessage::SubmitSetup)),
            );
            button(page, "setup-submit")
        }
    };
    // Every step starts at its top, with the keyboard on its first input.
    keyed(format!("{step:?}"), page)
}

fn forward<'a>(kit: &Kit, word: &'static str) -> Action<'a, DomainMessage> {
    action(kit, word)
        .lead()
        .id("setup-next")
        .on_press(auth(AuthMessage::SetupNextStep))
}

fn edit(message: SetupField) -> DomainMessage {
    auth(AuthMessage::UpdateSetupField(message))
}

fn account<'a>(
    kit: &Kit,
    page: Dialog<'a, DomainMessage>,
    [username, display_name]: [&'a String; 2],
    [password, again]: [&'a str; 2],
    shown: bool,
) -> Dialog<'a, DomainMessage> {
    let name = field::text(kit, username)
        .id(ids::auth_first_run_username())
        .on_input(|name| edit(SetupField::Username(name)))
        .on_submit(onwards(ids::auth_first_run_display_name()));
    let others = field::text(kit, display_name)
        .id(ids::auth_first_run_display_name())
        .on_input(|name| edit(SetupField::DisplayName(name)))
        .on_submit(onwards(ids::auth_first_run_password()));
    let secret = |value: &'a str| {
        let show = auth(AuthMessage::ToggleSetupPasswordVisibility);
        field::secret(kit, value, shown, show)
    };
    let password = secret(password)
        .id(ids::auth_first_run_password())
        .on_input(|typed| edit(SetupField::Password(typed)))
        .on_submit(onwards(ids::auth_first_run_confirm_password()));
    let again = secret(again)
        .id(ids::auth_first_run_confirm_password())
        .on_input(|typed| edit(SetupField::ConfirmPassword(typed)))
        .on_submit(auth(AuthMessage::SetupNextStep));
    page.push(field::named(kit, "User name, to sign in with", name))
        .push(field::named(kit, "Name that others see", others))
        .push(field::named(kit, "Password", password))
        .push(field::named(kit, "The same once more", again))
        .action(forward(kit, "Continue"))
        .starts_on(ids::auth_first_run_username())
}

fn setup_code<'a>(
    kit: &Kit,
    page: Dialog<'a, DomainMessage>,
    code: &'a str,
) -> Dialog<'a, DomainMessage> {
    let input = field::text(kit, code)
        .id(ids::auth_first_run_setup_token())
        .on_input(|code| edit(SetupField::SetupToken(code)))
        .on_submit(auth(AuthMessage::SetupNextStep));
    let places = facts(
        kit,
        [
            ("On a NAS", "the log view of the Ferrex app".into()),
            ("Docker", "docker compose logs ferrex".into()),
            (
                "NixOS",
                "sudo grep FERREX_SETUP_TOKEN /var/lib/ferrex/secrets.env"
                    .into(),
            ),
            ("ferrexctl", "ferrexctl show-token".into()),
        ],
    );
    page.say(
        "The code proves that the server is yours. You find it where you \
         installed the server.",
    )
    .push(field::named(kit, "Setup code", input))
    .push(places)
    .push(prose(
        kit,
        "If a setup token was chosen for the server, enter that one. Its log \
         holds no code then.",
        Type::Small,
        Ink::Dim,
    ))
    .action(forward(kit, "Continue"))
    .starts_on(ids::auth_first_run_setup_token())
}

/// Whether the server lets this device set it up. Nobody has to do anything
/// for it, as long as the device is in the home network. Another one may get
/// the same answer, so nothing here says that this one is alone. With it
/// comes the button that leads on.
fn this_device<'a>(
    kit: &Kit,
    page: Dialog<'a, DomainMessage>,
    status: SetupClaimStatus,
    asks: bool,
) -> (Dialog<'a, DomainMessage>, &'static str) {
    let page = page
        .say("A new server lets only devices in the home network set it up.");
    let again = action(kit, "Start again")
        .id("setup-restart")
        .on_press(auth(AuthMessage::StartSetupClaim));
    let says = |sign: Element<'a, DomainMessage>, words: &'static str, ink| {
        Row::new()
            .push(sign)
            .push(label(kit, words).ink(ink).fill())
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center)
    };
    if status == SetupClaimStatus::Confirmed {
        let sign = icon(kit, Icon::Check).ink(Ink::Good).into();
        let words = "This device may set the server up now.";
        let page = page
            .push(says(sign, words, Ink::Text))
            .action(again)
            .action(forward(kit, "Continue"));
        return (page, "setup-next");
    }
    if asks {
        let words = "Asking the server…";
        let page = page
            .push(says(working(kit), words, Ink::Soft))
            .action(forward(kit, "Continue").busy(true));
        return (page, "setup-next");
    }
    let sign = icon(kit, Icon::CircleAlert).ink(Ink::Dim).into();
    let words = "This device may not set the server up yet.";
    let page = page.push(says(sign, words, Ink::Soft));
    (page.action(again.lead()), "setup-restart")
}

/// The steps below each other, with the open one marked.
fn steps<'a>(
    kit: &Kit,
    open: SetupStep,
    code: bool,
) -> Element<'a, DomainMessage> {
    let brand = Row::new()
        .push(mark(kit, 28.0))
        .push(label(kit, "Ferrex").size(Type::Heading).strong())
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    let brand = surface(Paint::none(), brand)
        .padding(kit.pad(16.0, space::EDGE))
        .width(Length::Fill);
    let all =
        std::iter::successors(Some(SetupStep::Welcome), |step| step.next(code));
    let at = open.index(code);
    let rows = all.enumerate().map(|(index, step)| {
        let sign: Element<'a, DomainMessage> = if index < at {
            icon(kit, Icon::Check).size(15.0).ink(Ink::Dim).into()
        } else {
            label(kit, (index + 1).to_string())
                .size(Type::Fine)
                .ink(Ink::Dim)
                .into()
        };
        let sign = surface(Paint::none(), sign).width(kit.px(18.0)).center();
        let name = label(kit, step.label());
        let (paint, name) = if index == at {
            let line = Mark::new(Side::Left, kit.px(3.0), kit.mark());
            let paint = Paint::fill(tone::selected()).mark(Some(line));
            (paint, name.strong())
        } else if index < at {
            (Paint::none(), name.ink(Ink::Soft))
        } else {
            (Paint::none(), name.ink(Ink::Dim))
        };
        let row = Row::new()
            .push(sign)
            .push(name.fill())
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center);
        surface(paint, row)
            .padding(kit.pad(0.0, space::EDGE))
            .width(Length::Fill)
            .height(kit.px(height::SECTION))
            .align_y(Alignment::Center)
            .into()
    });
    Column::new()
        .push(brand)
        .push(Column::with_children(rows))
        .into()
}
