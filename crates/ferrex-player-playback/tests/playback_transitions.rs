//! Real update/task delivery regressions. No decoder, display, persistent auth,
//! or network connection is constructed: ticket futures use TestApiService.
use std::{cell::Cell, sync::Arc, time::Duration};

use ferrex_core::player_prelude::{EpisodeID, LibraryId, MediaFile, MediaID};
use ferrex_player_api::{services::api::FilmReply, testing::TestApiService};
use ferrex_player_playback::{
    channel_mode::{ChannelCommand, ChannelPlaybackTicket, PlaybackContext},
    contract::PlaybackSource,
    messages::PlayerMessage,
    state::PlayerDomainState,
    update::{
        Neighbor, PlaybackEpisodeNavigator, PlaybackUiShell,
        PlaybackUpdateContext, PlaybackUpdatePort, PlaybackWatchProgressPort,
        update_player,
    },
};
use futures::StreamExt;
use iced_runtime::Task;
use uuid::Uuid;

#[derive(Debug)]
enum Message {
    Player(PlayerMessage),
    Channel(ChannelCommand),
    Progress,
    Back,
    Home,
    Play(MediaID),
}

struct Port;
impl PlaybackUpdatePort for Port {
    type AppMessage = Message;
    fn supports_channels() -> bool {
        true
    }
    fn channel_command(command: ChannelCommand) -> Task<Message> {
        Task::done(Message::Channel(command))
    }
    fn playback_message(message: PlayerMessage) -> Message {
        Message::Player(message)
    }
    fn send_progress_update(_: MediaID, _: f64, _: f64) -> Message {
        Message::Progress
    }
    fn navigate_back() -> Message {
        Message::Back
    }
    fn navigate_home() -> Message {
        Message::Home
    }
    fn play_media_with_id(id: MediaID) -> Message {
        Message::Play(id)
    }
}

#[derive(Default)]
struct Ui {
    player: bool,
    error: Option<String>,
    loading: Option<String>,
}
impl PlaybackUiShell for Ui {
    fn is_player_view(&self) -> bool {
        self.player
    }
    fn set_player_view(&mut self) {
        self.player = true;
    }
    fn set_loading_video_view(&mut self, url: String) {
        self.loading = Some(url);
    }
    fn set_video_error(&mut self, message: String) {
        self.error = Some(message);
    }
    fn clear_error(&mut self) {
        self.error = None;
    }
}
struct Watch;
impl PlaybackWatchProgressPort for Watch {
    fn take_pending_resume_position(&mut self) -> Option<f32> {
        None
    }
}
#[derive(Default)]
struct Episodes {
    next_calls: Cell<usize>,
}
impl PlaybackEpisodeNavigator for Episodes {
    fn next_episode(&self, _: EpisodeID) -> Neighbor {
        self.next_calls.set(self.next_calls.get() + 1);
        Neighbor::Episode(EpisodeID::new_uuid())
    }
    fn previous_episode(&self, _: EpisodeID) -> Neighbor {
        Neighbor::End
    }
}
struct Fixture {
    state: PlayerDomainState,
    ui: Ui,
    episodes: Episodes,
    api: Arc<TestApiService>,
}
impl Fixture {
    fn new() -> Self {
        let api = Arc::new(TestApiService::new("http://fixture.invalid"));
        api.set_playback_ticket("synthetic-playback-ticket");
        Self {
            state: PlayerDomainState::default(),
            ui: Ui::default(),
            episodes: Episodes::default(),
            api,
        }
    }
    fn update(&mut self, message: PlayerMessage) -> Task<Message> {
        update_player::<Port>(
            &mut PlaybackUpdateContext {
                playback: &mut self.state,
                watch_progress: &mut Watch,
                ui: &mut self.ui,
                episodes: &self.episodes,
                api_service: self.api.clone(),
                server_url: "http://fixture.invalid",
            },
            message,
        )
        .task
    }
    fn start(&mut self, media: MediaFile) -> Task<Message> {
        let id = media.media_id;
        self.update(PlayerMessage::PlayMediaWithId(media, id))
    }
}
fn media() -> MediaFile {
    MediaFile {
        id: Uuid::new_v4(),
        media_id: MediaID::Episode(EpisodeID::new_uuid()),
        path: "/synthetic/episode.mkv".into(),
        filename: "episode.mkv".into(),
        size: 1,
        discovered_at: "2026-09-26T00:00:00Z".parse().unwrap(),
        created_at: "2026-09-26T00:00:00Z".parse().unwrap(),
        media_file_metadata: None,
        library_id: LibraryId::new(),
    }
}
fn ticket(media_id: MediaID) -> ChannelPlaybackTicket {
    ChannelPlaybackTicket {
        directive_id: Uuid::new_v4(),
        channel_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        occurrence_id: Uuid::new_v4(),
        server_generation: 7,
        lease_epoch: Some(2),
        media_id,
        resume_position_ms: 123_000,
    }
}
async fn outputs(task: Task<Message>) -> Vec<Message> {
    tokio::time::timeout(Duration::from_secs(2), async {
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            return Vec::new();
        };
        let mut messages = Vec::new();
        while let Some(action) = stream.next().await {
            match action {
                iced_runtime::Action::Output(message) => messages.push(message),
                _ => panic!(
                    "transition unexpectedly requested a native runtime action"
                ),
            }
        }
        messages
    })
    .await
    .expect("bounded fake API task must finish")
}
async fn resolved(task: Task<Message>) -> PlayerMessage {
    let mut messages = outputs(task).await;
    assert_eq!(messages.len(), 1);
    match messages.remove(0) {
        Message::Player(
            message @ PlayerMessage::StreamSourceResolved { .. },
        ) => message,
        message => panic!("expected ticket completion, got {message:?}"),
    }
}

#[tokio::test]
async fn old_ticket_success_and_failure_cannot_replace_current_selection() {
    for failure in [false, true] {
        let mut f = Fixture::new();
        if failure {
            f.api.set_playback_ticket_error("synthetic ticket failure");
        }
        let old_task = f.start(media());
        // Complete the actual API future, but delay delivery to model a queued response.
        let old_result = resolved(old_task).await;
        match &old_result {
            PlayerMessage::StreamSourceResolved { result, .. } => {
                assert_eq!(result.is_err(), failure)
            }
            _ => unreachable!(),
        }
        let replacement = media();
        let replacement_id = replacement.media_id;
        drop(f.start(replacement));
        let current_attempt = f.state.playback_attempt;
        assert!(outputs(f.update(old_result)).await.is_empty());
        assert_eq!(f.state.current_media_id, Some(replacement_id));
        assert_eq!(f.state.pending_source_attempt, Some(current_attempt));
        assert!(f.state.is_resolving_stream_url);
        assert!(f.state.current_source.is_none());
        assert!(f.state.video_opt.is_none());
        assert!(f.ui.error.is_none());
        assert!(f.ui.loading.is_none());
    }
}

#[tokio::test]
async fn stop_invalidates_success_and_failure_even_before_queued_reset_runs() {
    for failure in [false, true] {
        let mut f = Fixture::new();
        if failure {
            f.api.set_playback_ticket_error("synthetic ticket failure");
        }
        let old_task = f.start(media());
        let old_result = resolved(old_task).await;
        let stop_task = f.update(PlayerMessage::Stop);
        // Reset is still queued: invalidation must happen synchronously at Stop.
        assert!(outputs(f.update(old_result)).await.is_empty());
        assert!(f.state.pending_source_attempt.is_none());
        assert!(f.state.current_source.is_none());
        assert!(f.ui.error.is_none());
        for message in outputs(stop_task).await {
            if let Message::Player(reset) = message {
                assert!(outputs(f.update(reset)).await.is_empty());
            }
        }
        assert!(f.state.current_media_id.is_none());
        assert!(f.state.video_opt.is_none());
    }
}

#[tokio::test]
async fn a_trailer_gets_a_ticket_for_its_own_file() {
    let mut f = Fixture::new();
    drop(f.start(media()));
    let file = Uuid::new_v4();
    let started = f.update(PlayerMessage::PlayTrailer {
        file,
        words: "Dune (2021) · Trailer".into(),
        length: None,
    });
    let PlayerMessage::StreamSourceResolved {
        result: Ok(source), ..
    } = resolved(started).await
    else {
        panic!("a trailer asks for a ticket like a film");
    };
    assert!(source.uri().path().ends_with(&file.to_string()));
    assert!(f.state.current_media_id.is_none());
}

const REFUSAL: &str = "The file on this server is not there. Aunt Olive has it \
                       in 720p.";

/// Nothing plays unless the viewer agrees to this file.
fn offers(file: Uuid) -> FilmReply {
    let refusal = serde_json::json!({
        "status": "error",
        "error": REFUSAL,
        "data": {"offer": file, "sources": [{
            "file": file, "name": "Aunt Olive", "about": "720p · HEVC",
            "plays": false,
        }]},
    });
    FilmReply {
        status: 422,
        body: refusal.to_string().into_bytes(),
        ..Default::default()
    }
}

/// What the server was asked about films, in that order.
fn film_requests(f: &Fixture) -> Vec<serde_json::Value> {
    let requests = f.api.film_requests().into_iter();
    let bodies = requests.filter_map(|request| request.body);
    bodies
        .map(|body| serde_json::from_slice(&body).unwrap())
        .collect()
}

#[tokio::test]
async fn an_offered_source_is_picked_with_the_next_request() {
    let mut f = Fixture::new();
    let offered = Uuid::new_v4();
    f.api.answer_film_requests([offers(offered)]);
    let result = resolved(f.start(media())).await;
    // As if the viewer had wanted to go on after ten minutes.
    f.state.pending_resume_position = Some(600.0);
    assert!(outputs(f.update(result)).await.is_empty());
    assert_eq!(f.ui.error.as_deref(), Some(REFUSAL));
    let offer = f.state.offer().expect("somebody else has it");
    assert_eq!(offer.label(), "Play from Aunt Olive");

    let again = f.update(PlayerMessage::PlayOffer);
    assert!(f.ui.error.is_none() && f.ui.loading.is_some());
    assert!(f.state.offer().is_none());
    assert!(matches!(
        resolved(again).await,
        PlayerMessage::StreamSourceResolved { result: Ok(_), .. }
    ));
    let asked = film_requests(&f);
    assert_eq!(asked[0].get("pick"), None);
    assert_eq!(asked[0]["position"], 0.0);
    assert_eq!(asked[1]["pick"], offered.to_string());
    assert_eq!(asked[1]["position"], 600.0);
}

#[tokio::test]
async fn a_party_and_a_channel_ask_for_the_cut_that_all_of_them_see() {
    for (in_party, on_channel) in [(false, false), (true, false), (false, true)]
    {
        let mut f = Fixture::new();
        f.state.in_party = in_party;
        f.api.answer_film_requests([offers(Uuid::new_v4())]);
        let title = media();
        let opens = if on_channel {
            let ticket = ticket(title.media_id);
            let media = title;
            f.update(PlayerMessage::PlayChannelDirective { ticket, media })
        } else {
            f.start(title)
        };
        let result = resolved(opens).await;
        drop(outputs(f.update(result)).await);
        let together = in_party || on_channel;
        let asked = film_requests(&f).remove(0);
        assert_eq!(asked.get("together").is_some(), together);
        assert_eq!(asked["position"], if on_channel { 123.0 } else { 0.0 });
        assert_eq!(f.ui.error.as_deref(), Some(REFUSAL));
        // The others would not see what Aunt Olive has.
        assert_eq!(f.state.offer().is_none(), together);
    }
}

#[tokio::test]
async fn failed_completion_is_consumed_once_and_duplicate_success_cannot_load()
{
    let mut f = Fixture::new();
    f.api.set_playback_ticket_error("synthetic ticket failure");
    let task = f.start(media());
    let result = resolved(task).await;
    let attempt = f.state.playback_attempt;
    assert!(outputs(f.update(result)).await.is_empty());
    let error =
        f.ui.error
            .clone()
            .expect("current failure must be displayed");
    assert!(f.state.pending_source_attempt.is_none());
    for result in [
        Err("duplicate must not replace displayed error".into()),
        Ok(PlaybackSource::new(
            "file:///synthetic/duplicate.mkv".parse().unwrap(),
        )),
    ] {
        assert!(
            outputs(f.update(PlayerMessage::StreamSourceResolved {
                attempt,
                result
            }))
            .await
            .is_empty()
        );
        assert_eq!(f.ui.error.as_deref(), Some(error.as_str()));
        assert!(f.state.current_source.is_none());
        assert!(f.state.video_opt.is_none());
    }
}

#[tokio::test]
async fn queued_old_eof_and_stop_reset_cannot_advance_or_clear_replacement() {
    let mut f = Fixture::new();
    drop(f.start(media()));
    let old_attempt = f.state.playback_attempt;
    let old_generation = f.state.playback_generation;
    let stop = f.update(PlayerMessage::Stop);
    let replacement = media();
    let replacement_id = replacement.media_id;
    drop(f.start(replacement));
    assert!(
        outputs(f.update(PlayerMessage::PlaybackEnded {
            attempt: old_attempt,
            generation: old_generation,
            sequence: 99,
        }))
        .await
        .is_empty()
    );
    for message in outputs(stop).await {
        if let Message::Player(reset) = message {
            assert!(outputs(f.update(reset)).await.is_empty());
        }
    }
    assert_eq!(f.episodes.next_calls.get(), 0);
    assert_eq!(f.state.current_media_id, Some(replacement_id));
    assert!(f.state.is_resolving_stream_url);
}

#[tokio::test]
async fn duplicate_channel_directive_preserves_pending_ticket_and_resume_cursor()
 {
    let mut f = Fixture::new();
    let media = media();
    let ticket = ticket(media.media_id);
    let task = f.update(PlayerMessage::PlayChannelDirective {
        ticket: ticket.clone(),
        media: media.clone(),
    });
    let attempt = f.state.playback_attempt;
    assert_eq!(f.state.pending_resume_position, Some(123.0));
    assert_eq!(
        f.state.playback_context,
        PlaybackContext::Channel(ticket.clone())
    );
    let completion = resolved(task).await;
    assert!(
        outputs(
            f.update(PlayerMessage::PlayChannelDirective { ticket, media })
        )
        .await
        .is_empty()
    );
    assert_eq!(f.state.playback_attempt, attempt);
    assert_eq!(f.state.pending_source_attempt, Some(attempt));
    assert!(f.state.video_opt.is_none());
    // The sole original completion remains valid; don't invoke a real decoder.
    assert!(
        matches!(completion, PlayerMessage::StreamSourceResolved { attempt: a, result: Ok(_) } if a == attempt)
    );
}

#[tokio::test]
async fn channel_skip_uses_controller_and_ordinary_eof_cannot_select_series_next()
 {
    let mut f = Fixture::new();
    let media = media();
    let ticket = ticket(media.media_id);
    drop(f.update(PlayerMessage::PlayChannelDirective {
        ticket: ticket.clone(),
        media,
    }));
    assert!(
        outputs(f.update(PlayerMessage::EndOfStream))
            .await
            .is_empty()
    );
    let messages = outputs(f.update(PlayerMessage::NextEpisode)).await;
    assert_eq!(messages.len(), 1);
    assert!(
        matches!(&messages[0], Message::Channel(ChannelCommand::Skip { ticket: actual, observation: None }) if actual == &ticket)
    );
    assert_eq!(f.episodes.next_calls.get(), 0);
    assert!(f.state.pending_source_attempt.is_none());
}

#[tokio::test]
async fn old_load_completions_cannot_change_ui_after_replacement_stop_or_logout()
 {
    for transition in ["replacement", "stop", "logout"] {
        for success in [false, true] {
            let mut f = Fixture::new();
            drop(f.start(media()));
            let attempt = f.state.playback_attempt;
            let generation = f.state.playback_generation;
            match transition {
                "replacement" => {
                    drop(f.start(media()));
                }
                "stop" => {
                    drop(f.update(PlayerMessage::Stop));
                }
                "logout" => {
                    // CrossDomainEvent::UserLoggedOut resets the domain
                    // synchronously before queuing other auth cleanup.
                    f.state.reset();
                }
                _ => unreachable!(),
            }
            let selected = f.state.current_media_id;
            let pending = f.state.pending_source_attempt;
            assert!(
                outputs(f.update(PlayerMessage::VideoLoadCompleted {
                    attempt,
                    generation,
                    success,
                }))
                .await
                .is_empty()
            );
            assert!(!f.ui.player, "old load changed UI after {transition}");
            assert!(
                f.ui.error.is_none(),
                "old failure surfaced after {transition}"
            );
            assert!(f.ui.loading.is_none());
            assert_eq!(f.state.current_media_id, selected);
            assert_eq!(f.state.pending_source_attempt, pending);
            assert_eq!(f.episodes.next_calls.get(), 0);
        }
    }
}

#[tokio::test]
async fn queued_completion_cannot_advance_replacement_or_reset_session() {
    for transition in ["replacement", "stop", "logout"] {
        let mut f = Fixture::new();
        drop(f.start(media()));
        let attempt = f.state.playback_attempt;
        let generation = f.state.playback_generation;
        match transition {
            "replacement" => {
                drop(f.start(media()));
            }
            "stop" => {
                drop(f.update(PlayerMessage::Stop));
            }
            "logout" => {
                f.state.reset();
            }
            _ => unreachable!(),
        }
        let selected = f.state.current_media_id;
        assert!(
            outputs(f.update(PlayerMessage::PlaybackEnded {
                sequence: 1,
                attempt,
                generation,
            }))
            .await
            .is_empty()
        );
        assert_eq!(
            f.episodes.next_calls.get(),
            0,
            "queued EOF advanced after {transition}"
        );
        assert_eq!(f.state.current_media_id, selected);
        assert!(!f.ui.player);
        assert!(f.ui.error.is_none());
    }
}

#[test]
fn replacement_does_not_carry_old_session_seek_sequence_watermark() {
    use ferrex_player_playback::contract::EventSequence;
    let mut f = Fixture::new();
    let old_media = media();
    drop(f.update(PlayerMessage::PlayChannelDirective {
        ticket: ticket(old_media.media_id),
        media: old_media,
    }));
    f.state.channel_seek_after = Some(EventSequence::new(100));
    let next_media = media();
    drop(f.update(PlayerMessage::PlayChannelDirective {
        ticket: ticket(next_media.media_id),
        media: next_media,
    }));
    assert_eq!(
        f.state.channel_seek_after, None,
        "new session observations start at sequence one and must not wait for the old seek watermark"
    );
}

#[tokio::test]
async fn queued_series_continuation_cannot_override_replacement_stop_or_logout()
{
    for transition in ["replacement", "stop", "logout"] {
        let mut f = Fixture::new();
        drop(f.start(media()));
        let attempt = f.state.playback_attempt;
        let next = media();
        let queued = PlayerMessage::ContinueMediaIfCurrent {
            media_id: next.media_id,
            media: next,
            attempt,
        };
        match transition {
            "replacement" => {
                drop(f.start(media()));
            }
            "stop" => {
                drop(f.update(PlayerMessage::Stop));
            }
            "logout" => f.state.reset(),
            _ => unreachable!(),
        }
        let selected = f.state.current_media_id;
        let current_attempt = f.state.playback_attempt;
        let pending = f.state.pending_source_attempt;
        assert!(outputs(f.update(queued)).await.is_empty());
        assert_eq!(f.state.current_media_id, selected, "after {transition}");
        assert_eq!(f.state.playback_attempt, current_attempt);
        assert_eq!(f.state.pending_source_attempt, pending);
    }
}
