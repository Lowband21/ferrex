//! One look for all apps of an account.
//!
//! What somebody chooses counts at once and is kept on this device. The server
//! gets it as well, and passes it on to the other apps of the account. What
//! somebody chose on another computer comes here in the same way.

use super::{
    SettingsMessage, persistence,
    sections::theme::{Look, ThemeMessage},
    update::{apply_colors, update_settings},
};
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::{
        auth::types::AuthenticationFlow, ui::settings_ui::SettingsUiMessage,
    },
    state::State,
};
use chrono::Utc;
use ferrex_core::{api::routes::v1::users::LOOK, player_prelude::User};
use ferrex_design::look::{AccountLook, Choice};
use ferrex_player_api::admin::{AdminError, AdminSession};
use iced::{Event, Subscription, Task, event, window};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use std::{mem, time::Duration};
use uuid::Uuid;

/// So much later at most, this app has what somebody chose elsewhere.
const EVERY: Duration = Duration::from_secs(60);

/// Whose look this device has. It is kept with the look.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Belongs {
    /// Nobody's, if somebody chose it before accounts had a look.
    pub account: Option<Uuid>,
    /// The second of Unix time in which somebody chose it here, as long as the
    /// server does not have it.
    pub unsent: Option<i64>,
    /// What the server does not have of others who chose something here.
    pub others: Vec<Unsent>,
}

/// A choice that waits here until its owner signs in again.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Unsent {
    account: Uuid,
    look: Look,
    at: i64,
}

impl Belongs {
    /// This device gets the look of this account. The one that it has waits
    /// for its owner, if the server does not have it.
    fn pass_to(&mut self, account: Uuid, before: Look, unsent: Option<i64>) {
        if let (Some(owner), Some(at)) = (self.account, self.unsent)
            && owner != account
        {
            self.others.retain(|other| other.account != owner);
            self.others.push(Unsent {
                account: owner,
                look: before,
                at,
            });
        }
        self.account = Some(account);
        self.unsent = unsent;
    }
}

/// Why the other apps do not have it yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The server does not answer as it should.
    Unreached,
    /// The server is of a version that knows no looks.
    OlderServer,
}

#[derive(Debug, Default)]
pub struct StateData {
    pub belongs: Belongs,
    /// What was here before somebody began to try something out. Until they
    /// have chosen, nothing else may change it.
    settled: Option<Look>,
    /// What they tried the last time that this was looked at.
    tried: Option<Look>,
    asked: Option<Asked>,
    trouble: Option<Trouble>,
}

/// What the server has not answered yet.
#[derive(Debug)]
struct Asked {
    request: Uuid,
    account: Uuid,
    server: String,
    epoch: u64,
    session: AdminSession,
    /// What it was asked to keep.
    sent: Option<Choice>,
}

impl Asked {
    /// Whether the same person is still signed in to the same server.
    fn is_current(&self, state: &State) -> bool {
        account(state) == Some(self.account)
            && self.server == state.server_url
            && self.epoch == state.connection.epoch()
            && self.session.is_current_for(&state.companion_api)
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    /// Somebody may have chosen something elsewhere.
    Ask,
    Answered {
        request: Uuid,
        answer: Result<Option<Look>, Trouble>,
    },
}

fn message(message: Message) -> DomainMessage {
    DomainMessage::Ui(SettingsUiMessage::Look(message).into())
}

fn account(state: &State) -> Option<Uuid> {
    match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::Authenticated { user, .. } => Some(user.id),
        _ => None,
    }
}

/// Where a change counts, for the page that changes it.
pub fn reach(state: &State) -> &'static str {
    match state.domains.settings.look.trouble {
        None => {
            "Changes count at once. Your other apps get the colors and the \
             background too"
        }
        Some(Trouble::Unreached) => {
            "Changes count at once. Your other apps get colors and background \
             once the server has them"
        }
        Some(Trouble::OlderServer) => {
            "Changes count at once. Your other apps get colors and background \
             once the server is updated"
        }
    }
}

/// Asks from time to time, and when somebody comes back to the app.
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    if account(state).is_none() {
        return Subscription::none();
    }
    Subscription::batch([
        iced::time::every(EVERY).map(|_| message(Message::Ask)),
        event::listen_with(|event, _, _| match event {
            Event::Window(window::Event::Focused) => {
                Some(message(Message::Ask))
            }
            _ => None,
        }),
    ])
}

pub fn update(state: &mut State, message: Message) -> DomainUpdateResult {
    DomainUpdateResult::task(match message {
        Message::Ask if was_left(state) => {
            let keep = SettingsMessage::Theme(ThemeMessage::Keep);
            return update_settings(state, keep);
        }
        Message::Ask => ask(state),
        Message::Answered { request, answer } => {
            answered(state, request, answer)
        }
    })
}

/// Whether somebody tries out the same as the last time. A page that goes away
/// in the middle of a slide never says that it has ended.
fn was_left(state: &mut State) -> bool {
    let settings = &mut state.domains.settings;
    let tries = settings.look.settled.map(|_| settings.theme);
    mem::replace(&mut settings.look.tried, tries) == tries && tries.is_some()
}

/// Somebody tries something out here.
pub(super) fn tried(state: &mut State, before: Look) {
    let settings = &mut state.domains.settings;
    let settled = *settings.look.settled.get_or_insert(before);
    // Nobody has to choose what was there anyway.
    if settings.theme == settled {
        settings.look.settled = None;
    }
}

/// Somebody has chosen something here.
pub(super) fn chosen(state: &mut State, before: Look) -> Task<DomainMessage> {
    let account = account(state);
    let settings = &mut state.domains.settings;
    settings.theme = settings.theme.valid();
    let look = &mut settings.look;
    let before = look.settled.take().unwrap_or(before);
    let now = Some(Utc::now().timestamp());
    match account.or(look.belongs.account) {
        Some(account) => look.belongs.pass_to(account, before, now),
        None => look.belongs.unsent = now,
    }
    ask(state)
}

pub fn signed_in(state: &mut State, user: &User) -> Task<DomainMessage> {
    let look = &mut state.domains.settings.look;
    // Somebody has left in the middle of a slide, so they have not chosen it.
    if let Some(settled) = look.settled.take() {
        state.domains.settings.theme = settled;
        apply_colors(state, settled.colors);
    }
    let look = &mut state.domains.settings.look;
    look.trouble = None;
    look.asked = None;
    // Nobody has to look at what somebody else chose.
    if look.belongs.account != Some(user.id) {
        let others = &mut look.belongs.others;
        let waits = others.iter().position(|other| other.account == user.id);
        if let Some(theirs) = waits.map(|at| others.remove(at)) {
            take(state, user.id, theirs.look, Some(theirs.at));
        } else if let Some(theirs) = user.preferences.look.clone()
            && let Ok(theirs) = serde_json::from_value(theirs)
        {
            take(state, user.id, theirs, None);
        }
    }
    ask(state)
}

/// Tells the server what somebody chose here, or asks what they chose
/// elsewhere.
fn ask(state: &mut State) -> Task<DomainMessage> {
    let Some(account) = account(state) else {
        return Task::none();
    };
    let settings = &state.domains.settings;
    let look = &settings.look;
    // The answer leads to the next question if there is one.
    let waits = look.asked.as_ref().is_some_and(|it| it.is_current(state));
    if waits || look.settled.is_some() {
        return Task::none();
    }
    let Ok(session) = state.companion_api.admin_session() else {
        return Task::none();
    };
    let Belongs {
        account: owner,
        unsent,
        ..
    } = look.belongs;
    let unsent = unsent.filter(|_| owner == Some(account));
    let sent = unsent.map(|at| Choice {
        chosen: settings.theme,
        // The clock may have been set back since.
        seconds_ago: (Utc::now().timestamp() - at).max(0).unsigned_abs(),
    });
    let request = Uuid::new_v4();
    state.domains.settings.look.asked = Some(Asked {
        request,
        account,
        server: state.server_url.clone(),
        epoch: state.connection.epoch(),
        session: session.clone(),
        sent,
    });
    Task::perform(asks(session, sent), move |answer| {
        message(Message::Answered { request, answer })
    })
}

async fn asks(
    session: AdminSession,
    sent: Option<Choice>,
) -> Result<Option<Look>, Trouble> {
    let method = if sent.is_some() {
        Method::PUT
    } else {
        Method::GET
    };
    let sent = sent.and_then(|choice| serde_json::to_value(choice).ok());
    let answer = session.request::<AccountLook>(method, LOOK, sent).await;
    let trouble = |error: AdminError| match error.status {
        Some(404 | 405) => Trouble::OlderServer,
        _ => Trouble::Unreached,
    };
    Ok(answer.map_err(trouble)?.chosen)
}

fn answered(
    state: &mut State,
    request: Uuid,
    answer: Result<Option<Look>, Trouble>,
) -> Task<DomainMessage> {
    let look = &mut state.domains.settings.look;
    let Some(asked) = look.asked.take_if(|asked| asked.request == request)
    else {
        return Task::none();
    };
    if !asked.is_current(state) {
        return Task::none();
    }
    let settings = &mut state.domains.settings;
    let belongs = &mut settings.look.belongs;
    let mine = belongs.account == Some(asked.account);
    let sent = asked.sent.map(|choice| choice.chosen);
    let here = settings.look.settled.unwrap_or(settings.theme);
    // Somebody has chosen something here since.
    let newer = mine && belongs.unsent.is_some() && sent != Some(here);
    if newer && sent.is_some() {
        // The server may have taken the one before only a moment ago.
        belongs.unsent = Some(Utc::now().timestamp());
    }
    let theirs = match answer {
        Ok(theirs) => theirs,
        // Everything stays as it is until the next time.
        Err(trouble) => {
            settings.look.trouble = Some(trouble);
            return Task::none();
        }
    };
    settings.look.trouble = None;
    if settings.look.settled.is_some() {
        return Task::none();
    }
    if newer {
        return ask(state);
    }
    let theirs = match theirs {
        Some(theirs) => theirs,
        None if belongs.account.is_some() && !mine => Look::default(),
        // The account gets what is here, unless nobody ever chose that. What
        // somebody chooses elsewhere at the same time counts more. A server
        // that was just told and still has none cannot read the one it has.
        None if sent.is_none() && settings.theme != Look::default() => {
            let at = belongs.unsent.unwrap_or_default();
            belongs.pass_to(asked.account, settings.theme, Some(at));
            save(state);
            return ask(state);
        }
        None => settings.theme,
    };
    take(state, asked.account, theirs, None);
    Task::none()
}

/// From now on, this device has the look of the account.
fn take(state: &mut State, account: Uuid, look: Look, unsent: Option<i64>) {
    let look = look.valid();
    let settings = &mut state.domains.settings;
    let had = (settings.look.belongs.clone(), settings.theme);
    let (belongs, theme) = (&mut settings.look.belongs, &mut settings.theme);
    belongs.pass_to(account, *theme, unsent);
    *theme = look;
    if had == (belongs.clone(), look) {
        return;
    }
    apply_colors(state, look.colors);
    save(state);
}

fn save(state: &State) {
    if let Err(error) = persistence::save(state) {
        log::warn!("The look of the account could not be saved: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::settings::subtitles::tests::server;
    use ferrex_core::player_prelude::AuthToken;
    use ferrex_design::palette::Seed;
    use ferrex_player_api::{
        services::api::ApiService, testing::TestApiService,
    };
    use ferrex_player_auth::types::AuthenticationMode;
    use serde_json::{Value, json};

    /// They all have the usual colors, because every test of this process is
    /// drawn with the same ones.
    fn look(wallpaper: u32) -> Look {
        Look {
            wallpaper,
            ..Look::default()
        }
    }

    fn start() -> State {
        State::new("http://127.0.0.1:9".into())
    }

    /// Another person each time, as the server tells of them.
    async fn person(look: Option<Look>) -> User {
        let service = TestApiService::new("http://127.0.0.1:9");
        let mut user = service.fetch_current_user().await.unwrap();
        user.id = Uuid::new_v4();
        user.preferences.look =
            look.map(|look| serde_json::to_value(look).unwrap());
        user
    }

    async fn sign_in(state: &mut State, user: &User) {
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user: user.clone(),
                mode: AuthenticationMode::Online,
            };
        let token = AuthToken {
            access_token: "fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        };
        state.companion_api.set_token(Some(token)).await;
        drop(signed_in(state, user));
    }

    fn change(state: &mut State, message: ThemeMessage) {
        drop(update_settings(state, SettingsMessage::Theme(message)));
    }

    fn time_goes_by(state: &mut State) {
        drop(update(state, Message::Ask));
    }

    fn answer(state: &mut State, answer: Result<Option<Look>, Trouble>) {
        let asked = &state.domains.settings.look.asked;
        let request = asked.as_ref().expect("the server was asked").request;
        drop(update(state, Message::Answered { request, answer }));
    }

    /// Whether there is a question, and what the server has to keep with it.
    fn asked(state: &State) -> Option<Option<Look>> {
        let asked = state.domains.settings.look.asked.as_ref()?;
        Some(asked.sent.map(|choice| choice.chosen))
    }

    #[tokio::test]
    async fn what_somebody_chose_before_goes_to_their_account() {
        let mut state = start();
        state.domains.settings.theme = look(30);
        let me = person(None).await;
        sign_in(&mut state, &me).await;
        assert_eq!(asked(&state), Some(None));
        // The account has none so far.
        answer(&mut state, Ok(None));
        assert_eq!(asked(&state), Some(Some(look(30))));
        answer(&mut state, Ok(Some(look(30))));
        assert_eq!(asked(&state), None);

        // The next start knows whose it is.
        let folder = state.domains.settings.folder.clone().unwrap();
        let mut next = start();
        persistence::open(&mut next, Some(folder.clone()));
        let settings = &next.domains.settings;
        assert_eq!(settings.theme, look(30));
        let belongs = Belongs {
            account: Some(me.id),
            ..Belongs::default()
        };
        assert_eq!(settings.look.belongs, belongs);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[tokio::test]
    async fn a_look_from_another_computer_comes_here() {
        let mut state = start();
        sign_in(&mut state, &person(None).await).await;
        // The usual look is nothing that anybody chose.
        answer(&mut state, Ok(None));
        assert_eq!(asked(&state), None);
        time_goes_by(&mut state);
        assert_eq!(asked(&state), Some(None));
        answer(&mut state, Ok(Some(look(2))));
        assert_eq!(state.domains.settings.theme, look(2));
        assert_eq!(asked(&state), None);
    }

    #[tokio::test]
    async fn nobody_gets_the_look_of_somebody_else() {
        let mut state = start();
        let first = person(None).await;
        sign_in(&mut state, &first).await;
        answer(&mut state, Ok(Some(look(30))));
        // This is there before the server is asked again.
        sign_in(&mut state, &person(Some(look(9))).await).await;
        assert_eq!(state.domains.settings.theme, look(9));
        // This one has never chosen any.
        sign_in(&mut state, &person(None).await).await;
        answer(&mut state, Ok(None));
        assert_eq!(state.domains.settings.theme, Look::default());
        assert_eq!(asked(&state), None);
        sign_in(&mut state, &first).await;
        answer(&mut state, Ok(Some(look(30))));
        assert_eq!(state.domains.settings.theme, look(30));
    }

    #[tokio::test]
    async fn a_choice_counts_more_than_an_answer_on_its_way() {
        let mut state = start();
        sign_in(&mut state, &person(None).await).await;
        change(&mut state, ThemeMessage::Wallpaper(3));
        let third = state.domains.settings.theme;
        answer(&mut state, Ok(Some(look(9))));
        assert_eq!(state.domains.settings.theme, third);
        assert_eq!(asked(&state), Some(Some(third)));
        // Again, while the server takes this one. That lasts longer than
        // somebody needs to choose the next.
        change(&mut state, ThemeMessage::Wallpaper(4));
        let fourth = state.domains.settings.theme;
        let belongs = &mut state.domains.settings.look.belongs;
        belongs.unsent = belongs.unsent.map(|at| at - 30);
        answer(&mut state, Ok(Some(third)));
        assert_eq!(asked(&state), Some(Some(fourth)));
        let now = &state.domains.settings.look;
        let sent = now.asked.as_ref().unwrap().sent.unwrap();
        assert!(sent.seconds_ago < 30);
        answer(&mut state, Ok(Some(fourth)));
        assert_eq!(state.domains.settings.theme, fourth);
        assert_eq!(asked(&state), None);

        // Nothing moves away from under the hand.
        time_goes_by(&mut state);
        change(&mut state, ThemeMessage::WallpaperShows(80.0));
        let tried = state.domains.settings.theme;
        answer(&mut state, Ok(Some(look(9))));
        time_goes_by(&mut state);
        assert_eq!(state.domains.settings.theme, tried);
        assert_eq!(asked(&state), None);
        change(&mut state, ThemeMessage::Keep);
        assert_eq!(asked(&state), Some(Some(tried)));
    }

    #[tokio::test]
    async fn a_slide_that_nobody_ends_keeps_nothing_away() {
        let mut state = start();
        sign_in(&mut state, &person(None).await).await;
        answer(&mut state, Ok(Some(look(2))));
        // It is back where it began, so nobody has chosen anything.
        for shows in [70.0, look(2).wallpaper_shows] {
            change(&mut state, ThemeMessage::WallpaperShows(shows));
        }
        time_goes_by(&mut state);
        assert_eq!(asked(&state), Some(None));
        answer(&mut state, Ok(Some(look(9))));
        assert_eq!(state.domains.settings.theme, look(9));
        // The page has gone away in the middle of this one.
        change(&mut state, ThemeMessage::WallpaperShows(70.0));
        let tried = state.domains.settings.theme;
        time_goes_by(&mut state);
        assert_eq!(asked(&state), None);
        time_goes_by(&mut state);
        assert_eq!(asked(&state), Some(Some(tried)));
    }

    #[tokio::test]
    async fn a_slide_of_somebody_who_left_is_no_choice() {
        let mut state = start();
        let me = person(None).await;
        sign_in(&mut state, &me).await;
        change(&mut state, ThemeMessage::Wallpaper(3));
        let mine = state.domains.settings.theme;
        change(&mut state, ThemeMessage::WallpaperShows(70.0));
        assert_ne!(state.domains.settings.theme, mine);
        sign_in(&mut state, &person(Some(look(9))).await).await;
        assert_eq!(state.domains.settings.theme, look(9));
        sign_in(&mut state, &me).await;
        assert_eq!(asked(&state), Some(Some(mine)));
    }

    #[tokio::test]
    async fn a_server_that_cannot_read_a_look_is_not_told_again_at_once() {
        let mut state = start();
        state.domains.settings.theme = look(30);
        sign_in(&mut state, &person(None).await).await;
        answer(&mut state, Ok(None));
        assert_eq!(asked(&state), Some(Some(look(30))));
        // A newer version has kept something there.
        answer(&mut state, Ok(None));
        assert_eq!(asked(&state), None);
        assert_eq!(state.domains.settings.theme, look(30));
    }

    #[tokio::test]
    async fn a_choice_waits_for_its_owner() {
        let mut state = start();
        let me = person(None).await;
        sign_in(&mut state, &me).await;
        answer(&mut state, Ok(None));
        change(&mut state, ThemeMessage::Wallpaper(3));
        let mine = state.domains.settings.theme;
        answer(&mut state, Err(Trouble::Unreached));
        // Somebody else is here when the server is back, and chooses as well.
        sign_in(&mut state, &person(Some(look(9))).await).await;
        assert_eq!(state.domains.settings.theme, look(9));
        change(&mut state, ThemeMessage::Wallpaper(4));

        // After the next start, the server hears how old the first one is.
        let folder = state.domains.settings.folder.clone().unwrap();
        let mut next = start();
        persistence::open(&mut next, Some(folder.clone()));
        let others = &mut next.domains.settings.look.belongs.others;
        assert_eq!(others.len(), 1);
        others[0].at -= 3600;
        sign_in(&mut next, &me).await;
        assert_eq!(next.domains.settings.theme, mine);
        let now = &next.domains.settings.look;
        let sent = now.asked.as_ref().unwrap().sent.unwrap();
        assert_eq!(sent.chosen, mine);
        assert!((3600..3660).contains(&sent.seconds_ago));
        // The second one waits now.
        assert_eq!(now.belongs.others.len(), 1);
        // The first person has chosen something elsewhere since.
        answer(&mut next, Ok(Some(look(5))));
        assert_eq!(next.domains.settings.theme, look(5));
        assert_eq!(next.domains.settings.look.belongs.unsent, None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[tokio::test]
    async fn a_choice_waits_for_the_server() {
        let mut state = start();
        let usual = reach(&state);
        sign_in(&mut state, &person(None).await).await;
        answer(&mut state, Ok(None));
        change(&mut state, ThemeMessage::Wallpaper(3));
        let chosen = state.domains.settings.theme;
        for trouble in [Trouble::Unreached, Trouble::OlderServer] {
            assert_eq!(asked(&state), Some(Some(chosen)));
            answer(&mut state, Err(trouble));
            assert_eq!(asked(&state), None);
            assert_ne!(reach(&state), usual);
            time_goes_by(&mut state);
        }
        // An older server cannot say what somebody else has. So this device
        // looks the same for everybody, as it always did.
        sign_in(&mut state, &person(None).await).await;
        answer(&mut state, Err(Trouble::OlderServer));
        assert_eq!(state.domains.settings.theme, chosen);
        sign_in(&mut state, &person(None).await).await;
        answer(&mut state, Ok(None));
        assert_eq!(state.domains.settings.theme, Look::default());
        assert_eq!(reach(&state), usual);
    }

    #[tokio::test]
    async fn an_answer_to_somebody_who_left_counts_for_nobody() {
        let mut state = start();
        sign_in(&mut state, &person(None).await).await;
        let old = state.domains.settings.look.asked.as_ref().unwrap().request;
        let late = Message::Answered {
            request: old,
            answer: Ok(Some(look(9))),
        };
        sign_in(&mut state, &person(None).await).await;
        drop(update(&mut state, late.clone()));
        assert_eq!(state.domains.settings.theme, Look::default());
        assert_eq!(asked(&state), Some(None));
        // The same when the server has another address by now.
        state.server_url = "http://127.0.0.1:10".into();
        answer(&mut state, Ok(Some(look(9))));
        assert_eq!(state.domains.settings.theme, Look::default());
        time_goes_by(&mut state);
        assert_eq!(asked(&state), Some(None));
    }

    #[tokio::test]
    async fn the_server_hears_and_tells_the_whole_look() {
        let mut look = look(2);
        look.colors.seed = Seed {
            hue: 300.0,
            ..Seed::SEA
        };
        let told = AccountLook::from(Some(look));
        let told = json!({"status": "success", "data": told});
        let (session, server) = server(vec![
            (200, told.clone()),
            (200, told),
            (404, Value::Null),
            (500, Value::Null),
        ])
        .await;
        let same = Ok(Some(look));
        assert_eq!(asks(session.clone(), None).await, same);
        let choice = Choice {
            chosen: look,
            seconds_ago: 90,
        };
        assert_eq!(asks(session.clone(), Some(choice)).await, same);
        let older = Err(Trouble::OlderServer);
        assert_eq!(asks(session.clone(), None).await, older);
        assert_eq!(asks(session, None).await, Err(Trouble::Unreached));
        let requests = server.join().unwrap();
        for (request, method) in requests.iter().zip(["GET", "PUT"]) {
            let line = format!("{method} /api/v1/users/me/look HTTP/1.1");
            assert!(request.starts_with(&line));
        }
        let kept = requests[1].split("\r\n\r\n").nth(1).unwrap();
        assert_eq!(serde_json::from_str::<Choice>(kept).unwrap(), choice);
    }
}
