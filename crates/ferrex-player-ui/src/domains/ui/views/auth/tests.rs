//! The steps of signing in, in the hands of somebody without a pointer.
use super::*;
use crate::{
    domains::auth::{
        UserListItemDto,
        server_recovery::message,
        types::{CredentialType, SetupClaimStatus as Claim, SetupStep as Step},
    },
    testing::{connection, tour::Tour},
};
use ferrex_core::player_prelude::User;
use ferrex_player_auth::messages::ServerRecoveryMessage;
use uuid::Uuid;

fn anna() -> User {
    let now = chrono::Utc::now();
    User {
        id: Uuid::from_u128(1),
        username: "anna".into(),
        display_name: "Anna".into(),
        avatar_url: None,
        created_at: now,
        updated_at: now,
        last_login: None,
        is_active: true,
        email: None,
        preferences: Default::default(),
    }
}

fn setup(current_step: Step, claim_status: Claim) -> Flow {
    Flow::FirstRunSetup {
        current_step,
        username: "anna".into(),
        display_name: "Anna".into(),
        password: "Password11".into(),
        confirm_password: "Password11".into(),
        setup_token: "7KQM-X2HD-9TRB".into(),
        show_password: false,
        claim_code: None,
        claim_token: None,
        claim_status,
        claim_loading: false,
        pin: "2580".into(),
        confirm_pin: "2580".into(),
        error: None,
        loading: false,
        setup_token_required: true,
    }
}

fn credentials(input_type: CredentialType, error: Option<&str>) -> Flow {
    Flow::EnteringCredentials {
        user: anna(),
        input_type,
        input: "2580".into(),
        show_password: false,
        remember_device: false,
        error: error.map(Into::into),
        attempts_remaining: error.map(|_| 1),
        loading: false,
    }
}

#[tokio::test]
async fn every_step_can_be_used_with_the_keyboard_alone() {
    let mut state = State::new("http://127.0.0.1:9".into());
    // Only then another server can be chosen.
    connection::signed_out(&mut state);
    let mut tour = Tour::new();
    let person = |name: &str| UserListItemDto {
        id: Uuid::new_v4(),
        username: name.to_lowercase(),
        display_name: name.into(),
        avatar_url: None,
        has_pin: false,
        last_login: None,
    };
    let people = ["Anna", "Ben", "Clara", "Dora", "Emil", "Frieda", "Gustav"];
    let pin = CredentialType::Pin {
        min_length: 4,
        max_length: 8,
    };
    let wrong = Some("That PIN is wrong.");
    let steps = [
        (
            "Who's watching?",
            Flow::SelectingUser {
                users: people.map(person).into(),
                error: Some("The server did not answer in time.".into()),
            },
        ),
        (
            "Sign in to Ferrex",
            Flow::PreAuthLogin {
                username: "anna".into(),
                password: "Password11".into(),
                show_password: false,
                remember_device: false,
                error: Some("The name or the password is wrong.".into()),
                loading: false,
            },
        ),
        (
            "Verify your sign-in",
            Flow::SignInCode {
                kind: ferrex_player_auth::types::CodeKind::Authenticator {
                    username: "anna".into(),
                    password: "hidden".into(),
                },
                input: "".into(),
                show_password: false,
                remember_device: false,
                error: None,
                loading: false,
            },
        ),
        (
            "Sign in with your provider",
            Flow::SignInCode {
                kind: ferrex_player_auth::types::CodeKind::Provider {
                    url: "https://home.example.org/api/v1/auth/oidc/player"
                        .into(),
                },
                input: "".into(),
                show_password: false,
                remember_device: false,
                error: None,
                loading: false,
            },
        ),
        ("Password", credentials(CredentialType::Password, None)),
        ("One attempt is left.", credentials(pin, wrong)),
        (
            "Choose a PIN",
            Flow::SettingUpPin {
                purpose: None,
                loading: false,
                user: anna(),
                pin: "2580".into(),
                confirm_pin: "2580".into(),
                error: None,
            },
        ),
        (
            "Verify your PIN",
            Flow::SettingUpPin {
                purpose: Some(
                    ferrex_player_api::auth::EnrollmentPurpose::VerifyExisting,
                ),
                loading: false,
                user: anna(),
                pin: "2580".into(),
                confirm_pin: "".into(),
                error: None,
            },
        ),
        ("This server is new", setup(Step::Welcome, Claim::Idle)),
        ("The same once more", setup(Step::Account, Claim::Idle)),
        ("Setup code", setup(Step::SetupToken, Claim::Idle)),
        ("Start again", setup(Step::DeviceClaim, Claim::Expired)),
        ("Skip", setup(Step::Pin, Claim::Confirmed)),
        ("Create account", setup(Step::Complete, Claim::Confirmed)),
    ];
    for (words, flow) in steps {
        state.domains.auth.state.auth_flow = flow;
        tour.visit(&mut state, words);
    }
    let epoch = state.connection.epoch();
    let open = message(ServerRecoveryMessage::Open { epoch });
    drop(crate::update::update(&mut state, open));
    tour.visit(&mut state, "Connect to a server");

    let mut state = State::new("http://127.0.0.1:9".into());
    connection::no_server(&mut state);
    tour.visit(&mut state, "No server");
    let mut state = State::new("http://127.0.0.1:9".into());
    connection::unreachable(&mut state);
    tour.visit(&mut state, "Offline");
    tour.end();
}
