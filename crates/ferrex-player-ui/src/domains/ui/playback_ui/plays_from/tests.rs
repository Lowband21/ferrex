use super::*;
use crate::domains::ui::{
    playback_ui::trailers::tests::{answered, serve},
    views::tenfoot::detail::tests::story_movie_details,
};

fn from(words: &str, is_away: bool) -> PlaysFrom {
    PlaysFrom {
        words: Some(words.into()),
        is_away,
    }
}

/// As if the server had just said this about the title on screen.
pub(crate) fn known(
    state: &mut State,
    media: MediaID,
    words: &str,
    is_away: bool,
) {
    let ui = &mut state.domains.ui.state;
    let caller = ui.navigation.caller();
    ui.plays_from.begin(caller, media);
    ui.plays_from.take(caller, from(words, is_away));
}

#[tokio::test]
async fn a_page_asks_when_it_opens_and_again_after_the_player() {
    let (mut state, film) = story_movie_details().await;
    let api = serve(&mut state, &[]);
    let media = MediaID::Movie(film);
    let plays = ("From North TV", false);
    api.set_plays_from(film.0, from(plays.0, plays.1));
    let question = reconcile(&mut state);
    assert_eq!(question.units(), 1);
    assert_eq!(reconcile(&mut state).units(), 0);
    assert_eq!(words(&state, media), None);
    answered(&mut state, question).await;
    assert_eq!(words(&state, media), Some(plays));
    assert_eq!(reconcile(&mut state).units(), 0);

    // Somebody wanted to watch, and nothing came. The words stay until the
    // server has new ones.
    let away = ("North TV does not answer", true);
    api.set_plays_from(film.0, from(away.0, away.1));
    let error = ViewState::VideoError {
        message: "Nothing comes from North TV right now.".into(),
        leaves: false,
    };
    let page = std::mem::replace(&mut state.domains.ui.state.view, error);
    assert_eq!(reconcile(&mut state).units(), 0);
    state.domains.ui.state.view = page;
    let question = reconcile(&mut state);
    assert_eq!(question.units(), 1);
    assert_eq!(words(&state, media), Some(plays));
    answered(&mut state, question).await;
    assert_eq!(words(&state, media), Some(away));

    // A title that is here now needs no words.
    api.set_plays_from(film.0, PlaysFrom::default());
    state.domains.ui.state.plays_from.outdate();
    let question = reconcile(&mut state);
    answered(&mut state, question).await;
    assert_eq!(words(&state, media), None);
}

#[tokio::test]
async fn a_server_that_does_not_know_is_no_trouble() {
    let (mut state, film) = story_movie_details().await;
    serve(&mut state, &[]);
    // The app's own client, with nobody at the other end.
    let alone = State::new("http://127.0.0.1:9".into());
    state.api_service = alone.api_service.clone();
    let question = reconcile(&mut state);
    assert_eq!(question.units(), 1);
    answered(&mut state, question).await;
    assert_eq!(words(&state, MediaID::Movie(film)), None);
    let ui = &state.domains.ui.state;
    assert!(ui.error_message.is_none());
    assert!(!ui.toast_manager.has_toasts());
}
