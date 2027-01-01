use super::*;
use crate::domains::ui::{
    playback_ui::update_playback_ui, shell_ui::navigation,
    views::tenfoot::detail::tests::story_movie_details,
};
use ferrex_player_api::testing::{TestApiService, stubs::api::edit_receipt};
use ferrex_player_playback::contract::{
    EndReason, EventSequence, PlaybackCapabilities, PlaybackSnapshot,
    PlaybackSource, PlaybackState, PlaybackTarget, SessionGeneration,
};
use ferrex_presentation::navigation::BackSource;
use futures::StreamExt;

/// One is called `Trailer`, several have numbers. The first takes 1:31 and
/// each further one a minute more.
fn several(count: u32) -> Vec<Trailer> {
    (1..=count)
        .map(|n| Trailer {
            id: Uuid::from_u128(0x7a11_0000 + u128::from(n)),
            name: match count {
                1 => "Trailer".into(),
                _ => format!("Trailer {n}"),
            },
            seconds: Some(31 + 60 * n),
        })
        .collect()
}

/// As if the server had just named `count` of them for the page on screen.
pub(crate) fn known(state: &mut State, count: u32) -> Vec<Trailer> {
    let files = several(count);
    let media = shown(state).expect("the page of a film or a series");
    let ui = &mut state.domains.ui.state;
    let caller = ui.navigation.caller();
    ui.trailers.begin(caller, media);
    ui.trailers.take(caller, files.clone());
    files
}

/// A server that lets the account see the film on screen, and keeps `files`
/// beside it.
pub(crate) fn serve(
    state: &mut State,
    files: &[Trailer],
) -> Arc<TestApiService> {
    let media = shown(state).unwrap();
    let Ok(Media::Movie(film)) =
        state.domains.ui.state.repo_accessor.get(&media)
    else {
        panic!("the page of a film");
    };
    edit_receipt(state.content_access.as_mut().unwrap(), |access| {
        access.permitted_library_ids = vec![film.library_id];
    });
    crate::connection::testing::bind(state);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    api.set_trailers(*media.as_uuid(), files.to_vec());
    state.api_service = api.clone();
    api
}

/// The messages a task sends, once it has run.
pub(crate) async fn said(task: Task<DomainMessage>) -> Vec<DomainMessage> {
    let mut messages = Vec::new();
    if let Some(mut stream) = iced_runtime::task::into_stream(task) {
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(message) = action {
                messages.push(message);
            }
        }
    }
    messages
}

/// Lets a question's answer arrive.
pub(crate) async fn answered(state: &mut State, question: Task<DomainMessage>) {
    for message in said(question).await {
        match message {
            DomainMessage::Ui(UiMessage::Playback(message)) => {
                drop(update_playback_ui(state, message));
            }
            other => panic!("{other:?}"),
        }
    }
}

fn pressed(state: &mut State, file: &Trailer) -> Task<DomainMessage> {
    match press(file) {
        UiMessage::Playback(message) => update_playback_ui(state, message).task,
        other => panic!("{other:?}"),
    }
}

/// As if the file were on screen: in its middle, or at its end.
fn on_screen(state: &mut State, ended: bool) {
    let player = &mut state.domains.player.state;
    player.is_resolving_stream_url = false;
    player.pending_source_attempt = None;
    player.set_playback_source(PlaybackSource::new(
        "http://127.0.0.1:9/trailer".parse().unwrap(),
    ));
    player.playback_generation = SessionGeneration::INITIAL;
    let mut snapshot = PlaybackSnapshot::new(
        player.playback_generation,
        PlaybackTarget::MPV_VULKAN_COMPOSITED,
        PlaybackCapabilities::default(),
    );
    snapshot.state = PlaybackState::Playing;
    if ended {
        snapshot.state = PlaybackState::Ended;
        snapshot.end_reason = Some(EndReason::Eof);
    }
    snapshot.position = Duration::from_secs(50);
    snapshot.duration = Some(Duration::from_secs(91));
    snapshot.last_position_sequence = Some(EventSequence::new(1));
    player.test_snapshot = Some(snapshot);
    state.domains.ui.state.view = ViewState::Player;
}

/// Runs a message and everything that follows from it. Only the player and
/// the page behind it may hear of a trailer.
async fn settle(state: &mut State, message: PlayerMessage) {
    let mut tasks = vec![update_player(state, message).task];
    while let Some(task) = tasks.pop() {
        for message in said(task).await {
            let next = match message {
                DomainMessage::Player(message) => update_player(state, message),
                DomainMessage::Ui(UiMessage::Playback(
                    message @ PlaybackMessage::NavigateAfterPlayback { .. },
                )) => update_playback_ui(state, message),
                other => panic!("a trailer told somebody: {other:?}"),
            };
            tasks.push(next.task);
        }
    }
}

#[test]
fn a_list_names_each_with_its_length() {
    let mut second = several(2).remove(1);
    assert_eq!(line(&second), "Trailer 2 · 2:31");
    second.seconds = None;
    assert_eq!(line(&second), "Trailer 2");
}

#[tokio::test]
async fn each_opening_of_a_page_asks_once_and_takes_its_own_answer() {
    let (mut state, film) = story_movie_details().await;
    let api = serve(&mut state, &several(1));
    let media = MediaID::Movie(film);
    let page = ViewState::MovieDetail { movie_id: film };

    // The first answer takes its time. Nothing is offered, nothing asks again.
    let first = reconcile(&mut state);
    assert_eq!(first.units(), 1);
    assert_eq!(reconcile(&mut state).units(), 0);
    assert!(offered(&state, media).is_empty());

    drop(navigation::back(&mut state, BackSource::Explicit));
    assert_eq!(reconcile(&mut state).units(), 0);
    drop(navigation::open(&mut state, page.clone(), None));
    let second = reconcile(&mut state);
    assert_eq!(second.units(), 1);
    answered(&mut state, second).await;
    assert_eq!(offered(&state, media), several(1));

    // The file is deleted. An answer to an earlier opening says nothing about
    // this one, and a new one keeps the button until its own answer.
    api.set_trailers(film.0, Vec::new());
    answered(&mut state, first).await;
    assert_eq!(offered(&state, media), several(1));
    drop(navigation::back(&mut state, BackSource::Explicit));
    drop(navigation::open(&mut state, page, None));
    let third = reconcile(&mut state);
    assert_eq!(offered(&state, media), several(1));
    answered(&mut state, third).await;
    assert!(offered(&state, media).is_empty());
}

#[tokio::test]
async fn a_server_that_gives_no_answer_has_none_and_nobody_is_told() {
    let (mut state, film) = story_movie_details().await;
    serve(&mut state, &several(1));
    // The app's own client, with nobody at the other end.
    let alone = State::new("http://127.0.0.1:9".into());
    state.api_service = alone.api_service.clone();
    let question = reconcile(&mut state);
    assert_eq!(question.units(), 1);
    answered(&mut state, question).await;
    assert!(offered(&state, MediaID::Movie(film)).is_empty());
    let ui = &state.domains.ui.state;
    assert!(ui.error_message.is_none());
    assert!(!ui.toast_manager.has_toasts());
}

#[tokio::test]
async fn a_press_plays_that_file_and_says_what_it_is() {
    let (mut state, _) = story_movie_details().await;
    let api = serve(&mut state, &[]);
    api.set_playback_ticket("ticket");
    let files = known(&mut state, 3);
    let start = pressed(&mut state, &files[1]);
    let player = &state.domains.player.state;
    assert_eq!(player.display_title(), Some("Movie 043 · Trailer 2"));
    assert_eq!(player.current_media_id, None);
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::LoadingVideo { .. }
    ));
    let mut source = None;
    for message in said(start).await {
        if let DomainMessage::Player(message) = message
            && let PlayerMessage::StreamSourceResolved { result, .. } = message
        {
            source = result.ok();
        }
    }
    let file = files[1].id.to_string();
    assert!(source.unwrap().uri().path().ends_with(&file));
}

#[tokio::test]
async fn the_page_is_back_after_a_trailer_and_nobody_learns_of_it() {
    for ended in [true, false] {
        let (mut state, film) = story_movie_details().await;
        let files = known(&mut state, 1);
        drop(pressed(&mut state, &files[0]));
        on_screen(&mut state, ended);
        settle(&mut state, PlayerMessage::ProgressHeartbeat).await;
        if !ended {
            assert!(!state.domains.player.state.idle());
            settle(&mut state, PlayerMessage::NavigateBack).await;
        }
        assert!(matches!(
            state.domains.ui.state.view,
            ViewState::MovieDetail { movie_id } if movie_id == film
        ));
        assert!(state.domains.player.state.idle());
        assert!(state.domains.player.state.untitled.is_none());
        assert_eq!(offered(&state, MediaID::Movie(film)), files);
    }
}

#[tokio::test]
async fn what_plays_already_goes_on() {
    let (mut state, film) = story_movie_details().await;
    let files = known(&mut state, 1);
    let player = &mut state.domains.player.state;
    player.set_playback_source(PlaybackSource::new(
        "http://127.0.0.1:9/film".parse().unwrap(),
    ));
    let attempt = player.playback_attempt;
    assert_eq!(pressed(&mut state, &files[0]).units(), 0);
    let player = &state.domains.player.state;
    assert_eq!(player.playback_attempt, attempt);
    assert!(player.untitled.is_none());
    let ui = &state.domains.ui.state;
    assert!(matches!(
        ui.view,
        ViewState::MovieDetail { movie_id } if movie_id == film
    ));
    assert_eq!(
        ui.toast_manager.toasts[0].message,
        "End playback on this device first."
    );
}
