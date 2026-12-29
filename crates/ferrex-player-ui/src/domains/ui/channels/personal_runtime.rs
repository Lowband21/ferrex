//! Typed runtime adapter for the existing playback owner. It never reads an
//! engine, resets an attempt, navigates or loads media. Owners supply confirmed
//! samples and consume only a matching acknowledged personal directive.
use super::PlaybackIntent;
use crate::domains::ui::channels::tuning::foreign;
use ferrex_core::api::types::channels::*;
use ferrex_player_api::channels::{
    PersonalChannelApi, PersonalChannelCommandPort, PersonalChannelError,
    PersonalDelivery, PersonalResult, PreparedPersonal,
};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct RuntimeInput {
    /// The negotiated session list proves the active kind even when the
    /// previous renderer is gone or a pause has retired its ticket.
    pub active_personal: Option<Uuid>,
    pub device_id: Uuid,
    pub mode: ChannelMode,
    pub session_revision: Option<u64>,
    pub definition_revision: Option<u64>,
    pub ticket: Option<PersonalChannelPlaybackTicket>,
    /// Capture before suspend_channel_control/reset, from the matching engine
    /// generation/sequence. None preserves the server's last confirmed place.
    pub observation: Option<PersonalChannelPlaybackObservation>,
}
#[derive(Debug)]
pub struct Runtime {
    api: PersonalChannelApi,
    pub commands: PersonalChannelCommandPort,
    pending: Option<(Uuid, PreparedPersonal<NegotiatedChannelCommandResponse>)>,
}
#[derive(Debug, Clone)]
pub struct Acknowledgement {
    pub response: PersonalChannelCommandResponse,
    pub directive: Option<PersonalChannelPlaybackTicket>,
}
impl Runtime {
    pub fn new(api: PersonalChannelApi) -> Self {
        Self {
            api,
            commands: PersonalChannelCommandPort::default(),
            pending: None,
        }
    }
    pub fn prepare(
        &mut self,
        intent_id: Uuid,
        intent: PlaybackIntent,
        input: RuntimeInput,
    ) -> PersonalResult<PreparedPersonal<NegotiatedChannelCommandResponse>>
    {
        if let Some((pending_id, prepared)) = &self.pending {
            if *pending_id == intent_id {
                return Ok(prepared.clone());
            }
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        let command = control_command(intent, &input)?;
        self.prepare_command(intent_id, command, input)
    }
    /// Root-owned generation/sequence admission happens before calling this.
    /// Serialized automatic checkpoints/EOF share the same port as user controls.
    pub fn prepare_observation(
        &mut self,
        command_id: Uuid,
        event: ObservedEvent,
        observation: PersonalChannelPlaybackObservation,
        input: RuntimeInput,
    ) -> PersonalResult<PreparedPersonal<NegotiatedChannelCommandResponse>>
    {
        if let Some((id, prepared)) = &self.pending {
            if *id == command_id {
                return Ok(prepared.clone());
            }
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        if input.ticket.as_ref() != Some(&observation.ticket) {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        self.prepare_command(
            command_id,
            observed_command(event, observation),
            input,
        )
    }
    /// Retained-owner controls captured before suspend/reset. Matching
    /// retries preserve the original command before inspecting newer input.
    pub fn prepare_captured_command(
        &mut self,
        command_id: Uuid,
        command: PersonalChannelCommand,
        input: RuntimeInput,
    ) -> PersonalResult<PreparedPersonal<NegotiatedChannelCommandResponse>>
    {
        if let Some((id, prepared)) = &self.pending {
            if *id == command_id {
                return Ok(prepared.clone());
            }
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        let ticket = match &command {
            PersonalChannelCommand::Pause { observation }
                if input.observation.as_ref() == Some(observation) =>
            {
                &observation.ticket
            }
            PersonalChannelCommand::NextItem {
                ticket,
                observation,
            }
            | PersonalChannelCommand::PreviousItem {
                ticket,
                observation,
            } if input.observation == *observation
                && observation
                    .as_ref()
                    .is_none_or(|sample| &sample.ticket == ticket) =>
            {
                ticket
            }
            PersonalChannelCommand::LoadFailed { ticket } => ticket,
            _ => {
                return Err(PersonalChannelError::protocol(
                    PersonalDelivery::NotDispatched,
                ));
            }
        };
        if input.ticket.as_ref() != Some(ticket) {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        self.prepare_command(command_id, command, input)
    }
    fn prepare_command(
        &mut self,
        command_id: Uuid,
        command: PersonalChannelCommand,
        input: RuntimeInput,
    ) -> PersonalResult<PreparedPersonal<NegotiatedChannelCommandResponse>>
    {
        if input.device_id.is_nil() || command_id.is_nil() {
            return Err(PersonalChannelError::protocol(
                PersonalDelivery::NotDispatched,
            ));
        }
        let request = PersonalChannelCommandRequest {
            command_id,
            device_id: input.device_id,
            expected_mode_revision: input.mode.revision,
            expected_session_revision: input.session_revision,
            expected_definition_revision: input.definition_revision,
            command,
        };
        let prepared = self.api.prepare_command(&request)?;
        self.commands.begin(request)?;
        self.pending = Some((command_id, prepared.clone()));
        Ok(prepared)
    }
    pub fn submit(
        &self,
        prepared: PreparedPersonal<NegotiatedChannelCommandResponse>,
    ) -> impl std::future::Future<
        Output = PersonalResult<PersonalChannelCommandResponse>,
    > + Send
    + 'static {
        let api = self.api.clone();
        let critical = self.commands.pending.as_ref().is_some_and(|request| {
            matches!(
                request.command,
                PersonalChannelCommand::CompleteItem { .. }
                    | PersonalChannelCommand::SkipTurn { .. }
                    | PersonalChannelCommand::PreviousItem { .. }
                    | PersonalChannelCommand::NextItem { .. }
                    | PersonalChannelCommand::Exit { .. }
            )
        });
        async move {
            let mut result = api.execute_personal_command(&prepared).await;
            let mut uncertain = false;
            ferrex_player_api::channels::retain_delivery_history(
                &mut result,
                &mut uncertain,
            );
            if critical {
                for seconds in [1, 2, 4] {
                    if result.is_ok() {
                        break;
                    }
                    if result.as_ref().err().is_some_and(|e| matches!(e.status, Some(401 | 403)) || matches!(e.code,
                        ferrex_player_api::channels::PersonalChannelCode::Authentication | ferrex_player_api::channels::PersonalChannelCode::AccessDenied)) { break; }
                    tokio::time::sleep(std::time::Duration::from_secs(seconds))
                        .await;
                    result = api.execute_personal_command(&prepared).await;
                    ferrex_player_api::channels::retain_delivery_history(
                        &mut result,
                        &mut uncertain,
                    );
                }
            }
            result
        }
    }
    pub fn retained_request(
        &self,
        id: Uuid,
    ) -> Option<(
        PersonalChannelApi,
        PreparedPersonal<NegotiatedChannelCommandResponse>,
    )> {
        self.pending
            .as_ref()
            .filter(|(pending, _)| *pending == id)
            .map(|(_, prepared)| (self.api.clone(), prepared.clone()))
    }
    pub fn discard_pending(&mut self) {
        self.pending = None;
        self.commands.pending = None;
    }
    pub fn failed(&mut self, error: &PersonalChannelError) {
        if !self.commands.observe_failure(error) {
            self.pending = None;
        }
    }
    pub fn acknowledge(
        &mut self,
        response: PersonalChannelCommandResponse,
        current_mode_revision: u64,
    ) -> PersonalResult<Option<Acknowledgement>> {
        if !self
            .commands
            .acknowledge(&response, current_mode_revision)?
        {
            return Ok(None);
        }
        self.pending = None;
        Ok(Some(Acknowledgement {
            directive: self.commands.take_personal_directive(),
            response,
        }))
    }
}
fn control_command(
    intent: PlaybackIntent,
    input: &RuntimeInput,
) -> PersonalResult<PersonalChannelCommand> {
    if input
        .observation
        .as_ref()
        .is_some_and(|o| input.ticket.as_ref() != Some(&o.ticket))
    {
        return Err(PersonalChannelError::protocol(
            PersonalDelivery::NotDispatched,
        ));
    }
    let ticket = |id: Uuid| {
        input
            .ticket
            .as_ref()
            .filter(|t| t.ticket.channel_id == id)
            .cloned()
            .ok_or_else(|| {
                PersonalChannelError::protocol(PersonalDelivery::NotDispatched)
            })
    };
    Ok(match intent {
        PlaybackIntent::Play(channel_id)
        | PlaybackIntent::Resume(channel_id)
            // A different device's selection never contributes an outgoing
            // sample or Exit. A normal request retains the server's ownership
            // conflict. A guarded or confirmed move is a distinct intent.
            if !foreign(&input.mode, input.device_id) && input
                .mode
                .active_channel_id
                .is_some_and(|id| id != channel_id) =>
        {
            let active = input.mode.active_channel_id.expect("active channel");
            if input
                .ticket
                .as_ref()
                .map_or(input.active_personal != Some(active), |ticket| {
                    ticket.ticket.channel_id != active
                })
                || input.session_revision.is_none()
            {
                return Err(PersonalChannelError::protocol(
                    PersonalDelivery::NotDispatched,
                ));
            }
            PersonalChannelCommand::Switch {
                channel_id,
                observation: input.observation.clone(),
            }
        }
        PlaybackIntent::PlayIfIdle(channel_id, resume) => {
            if foreign(&input.mode, input.device_id) {
                PersonalChannelCommand::AcquireIdle { channel_id }
            } else {
                return control_command(if resume {
                    PlaybackIntent::Resume(channel_id)
                } else {
                    PlaybackIntent::Play(channel_id)
                }, input);
            }
        }
        PlaybackIntent::TakeOver(channel_id) => {
            PersonalChannelCommand::TakeOver { channel_id }
        }
        PlaybackIntent::Play(channel_id) => {
            PersonalChannelCommand::Start { channel_id }
        }
        PlaybackIntent::Resume(channel_id) => {
            PersonalChannelCommand::Resume { channel_id }
        }
        PlaybackIntent::NextTurn(id) if input.ticket.is_none() => {
            PersonalChannelCommand::Resume { channel_id: id }
        }
        PlaybackIntent::NextTurn(id) => PersonalChannelCommand::SkipTurn {
            ticket: ticket(id)?,
            observation: input.observation.clone(),
        },
        PlaybackIntent::Exit(id) => {
            if input
                .mode
                .active_channel_id
                .is_some_and(|active| active != id)
                || input
                    .ticket
                    .as_ref()
                    .is_some_and(|t| t.ticket.channel_id != id)
            {
                return Err(PersonalChannelError::protocol(
                    PersonalDelivery::NotDispatched,
                ));
            }
            PersonalChannelCommand::Exit {
                observation: input.observation.clone(),
            }
        }
        PlaybackIntent::Retry(id) => PersonalChannelCommand::RetryCurrent {
            ticket: ticket(id)?,
        },
    })
}
#[derive(Debug, Clone, Copy)]
pub enum ObservedEvent {
    Position,
    Eof,
    LoadFailed,
}
pub fn observed_command(
    event: ObservedEvent,
    observation: PersonalChannelPlaybackObservation,
) -> PersonalChannelCommand {
    match event {
        ObservedEvent::Position => {
            PersonalChannelCommand::Checkpoint { observation }
        }
        ObservedEvent::Eof => PersonalChannelCommand::CompleteItem {
            ticket: observation.ticket.clone(),
            observation,
            reason: PersonalCompletionReason::Eof,
        },
        ObservedEvent::LoadFailed => PersonalChannelCommand::LoadFailed {
            ticket: observation.ticket,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn sample() -> PersonalChannelPlaybackObservation {
        PersonalChannelPlaybackObservation {
            ticket: PersonalChannelPlaybackTicket {
                ticket: ChannelPlaybackTicket {
                    directive_id: Uuid::new_v4(), channel_id: Uuid::new_v4(),
                    session_id: Uuid::new_v4(), occurrence_id: Uuid::new_v4(),
                    server_generation: 1, lease_epoch: None,
                    media_id: ferrex_model::MediaID::default(), resume_position_ms: 0,
                },
                viewing_binding: ferrex_model::channels::ChannelViewingBinding {
                    version: 1, turn_id: Uuid::new_v4(), source_id: Uuid::new_v4(), viewing_id: Uuid::new_v4(),
                    canonical_media_key: CanonicalMediaKey::Movie { provider: ferrex_model::channels::CanonicalProvider::Tmdb, movie_id: 1 },
                    progress_policy: ferrex_model::channels::ChannelProgressPolicy::Independent,
                    cursor_id: Some(Uuid::new_v4()), cursor_cycle: Some(0),
                },
            },
            local_engine_generation: 7, event_sequence: 13, position_ms: 599_000, duration_ms: Some(600_000),
        }
    }
    pub(super) fn input(
        observation: PersonalChannelPlaybackObservation,
    ) -> RuntimeInput {
        RuntimeInput {
            active_personal: None,
            device_id: Uuid::new_v4(),
            mode: ChannelMode {
                revision: 3,
                active_channel_id: Some(observation.ticket.ticket.channel_id),
                ..Default::default()
            },
            session_revision: Some(4),
            definition_revision: Some(1),
            ticket: Some(observation.ticket.clone()),
            observation: Some(observation),
        }
    }
    #[test]
    fn next_turn_is_one_skip_with_original_near_end_observation() {
        let observation = sample();
        let channel = observation.ticket.ticket.channel_id;
        let command = control_command(
            PlaybackIntent::NextTurn(channel),
            &input(observation.clone()),
        )
        .unwrap();
        assert_eq!(
            command,
            PersonalChannelCommand::SkipTurn {
                ticket: observation.ticket.clone(),
                observation: Some(observation.clone())
            }
        );
        assert!(matches!(
            observed_command(ObservedEvent::Position, observation.clone()),
            PersonalChannelCommand::Checkpoint { .. }
        ));
        assert!(matches!(
            observed_command(ObservedEvent::Eof, observation),
            PersonalChannelCommand::CompleteItem {
                reason: PersonalCompletionReason::Eof,
                ..
            }
        ));
    }
    #[test]
    fn opening_another_channel_carries_the_current_observation_in_switch() {
        let observation = sample();
        let next = Uuid::new_v4();
        let command = control_command(
            PlaybackIntent::Resume(next),
            &input(observation.clone()),
        )
        .unwrap();
        assert_eq!(
            command,
            PersonalChannelCommand::Switch {
                channel_id: next,
                observation: Some(observation)
            }
        );
    }
    #[tokio::test]
    async fn personal_source_observation_retry_uses_original_request_after_ticket_changes()
     {
        let client =
            ferrex_player_api::ApiClient::new("http://127.0.0.1:9".into());
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "source-fixture".into(),
                refresh_token: "fixture".into(),
                expires_in: 900,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        let mut runtime = Runtime::new(client.personal_channel_api().unwrap());
        let observation = sample();
        let command_id = Uuid::new_v4();
        runtime
            .prepare_observation(
                command_id,
                ObservedEvent::Position,
                observation.clone(),
                input(observation.clone()),
            )
            .unwrap();
        let original = runtime.commands.pending.clone();
        let mut changed = input(sample());
        changed.ticket = None;
        changed.mode.revision = 99;
        let retry = runtime
            .prepare_observation(
                command_id,
                ObservedEvent::Eof,
                sample(),
                changed,
            )
            .unwrap();
        assert_eq!(retry.command_id(), command_id);
        assert_eq!(runtime.commands.pending, original);
    }
    #[tokio::test]
    async fn personal_runtime_wire_captured_pause_retries_before_new_input_validation()
     {
        let client =
            ferrex_player_api::ApiClient::new("http://127.0.0.1:9".into());
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "captured-fixture".into(),
                refresh_token: "fixture".into(),
                expires_in: 900,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
        let mut runtime = Runtime::new(client.personal_channel_api().unwrap());
        let observation = sample();
        let id = Uuid::new_v4();
        let pause = PersonalChannelCommand::Pause {
            observation: observation.clone(),
        };
        assert!(
            runtime
                .prepare_captured_command(id, pause.clone(), input(sample()))
                .is_err()
        );
        assert!(runtime.commands.pending.is_none());
        runtime
            .prepare_captured_command(id, pause, input(observation))
            .unwrap();
        let original = runtime.commands.pending.clone();
        let mut replacement = input(sample());
        replacement.ticket = None;
        replacement.observation = None;
        let retry = runtime
            .prepare_captured_command(
                id,
                PersonalChannelCommand::LoadFailed {
                    ticket: sample().ticket,
                },
                replacement,
            )
            .unwrap();
        assert_eq!(retry.command_id(), id);
        assert_eq!(runtime.commands.pending, original);
    }
    #[test]
    fn personal_switch_after_pause_or_relaunch_does_not_require_an_executable_ticket()
     {
        let mut paused = input(sample());
        paused.active_personal = paused.mode.active_channel_id;
        paused.ticket = None;
        paused.observation = None;
        let channel_id = Uuid::new_v4();
        assert_eq!(
            control_command(PlaybackIntent::Resume(channel_id), &paused)
                .unwrap(),
            PersonalChannelCommand::Switch {
                channel_id,
                observation: None
            }
        );
        paused.active_personal = Some(channel_id);
        assert!(
            control_command(PlaybackIntent::Play(channel_id), &paused).is_err()
        );
    }
    #[test]
    fn guarded_play_chooses_the_command_after_reading_the_real_owner() {
        let mut paused = input(sample());
        paused.ticket = None;
        paused.observation = None;
        let channel_id = paused.mode.active_channel_id.unwrap();
        let intent = PlaybackIntent::PlayIfIdle(channel_id, true);
        paused.mode.device_id = Some(Uuid::new_v4());
        assert_eq!(
            control_command(intent, &paused).unwrap(),
            PersonalChannelCommand::AcquireIdle { channel_id }
        );
        // Another screen selected a lineup while this one opened a rotation.
        // There is no local source to release and no implicit move.
        let other = Uuid::new_v4();
        assert_eq!(
            control_command(PlaybackIntent::Resume(other), &paused).unwrap(),
            PersonalChannelCommand::Resume { channel_id: other }
        );
        assert_eq!(
            control_command(PlaybackIntent::PlayIfIdle(other, false), &paused)
                .unwrap(),
            PersonalChannelCommand::AcquireIdle { channel_id: other }
        );
        paused.mode.device_id = Some(paused.device_id);
        assert_eq!(
            control_command(intent, &paused).unwrap(),
            PersonalChannelCommand::Resume { channel_id }
        );
    }
    #[test]
    fn personal_runtime_wire_unproven_active_kind_requires_exit_before_start() {
        let mut finite = input(sample());
        finite.ticket = None;
        finite.observation = None;
        let target = Uuid::new_v4();
        assert_eq!(
            control_command(PlaybackIntent::Play(target), &finite)
                .unwrap_err()
                .delivery,
            PersonalDelivery::NotDispatched
        );
        finite.mode.active_channel_id = None;
        assert_eq!(
            control_command(PlaybackIntent::Play(target), &finite).unwrap(),
            PersonalChannelCommand::Start { channel_id: target }
        );
    }
}

#[cfg(test)]
mod retry_history_tests {
    use super::*;
    use ferrex_core::player_prelude::AuthToken;
    use ferrex_player_api::{ApiClient, channels::PersonalChannelCode};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Executes Runtime::submit and the prepared HTTP transport. Every attempt
    /// must carry identical bytes, including the original ID and revisions.
    #[tokio::test]
    async fn automatic_critical_retry_retains_original_delivery_history() {
        for case in [
            "uncertain_rejected",
            "uncertain_accepted",
            "all_rejected",
            "next",
            "previous",
        ] {
            let listener =
                tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let client = ApiClient::new(format!(
                "http://{}",
                listener.local_addr().unwrap()
            ));
            client
                .set_token(Some(AuthToken {
                    access_token: "runtime-fixture".into(),
                    refresh_token: "fixture".into(),
                    expires_in: 900,
                    session_id: None,
                    device_session_id: None,
                    user_id: None,
                    scope: Default::default(),
                }))
                .await;
            let mut runtime =
                Runtime::new(client.personal_channel_api().unwrap());
            let id = Uuid::new_v4();
            let prepared = if matches!(case, "next" | "previous") {
                let sample = super::tests::sample();
                let mut input = super::tests::input(sample.clone());
                input.mode.revision = 13;
                let ticket = sample.ticket.clone();
                let observation = Some(sample);
                let command = if case == "next" {
                    PersonalChannelCommand::NextItem {
                        ticket,
                        observation,
                    }
                } else {
                    PersonalChannelCommand::PreviousItem {
                        ticket,
                        observation,
                    }
                };
                runtime.prepare_captured_command(id, command, input)
            } else {
                runtime.prepare(
                    id,
                    PlaybackIntent::Exit(Uuid::new_v4()),
                    RuntimeInput {
                        active_personal: None,
                        device_id: Uuid::new_v4(),
                        mode: ChannelMode {
                            revision: 13,
                            ..Default::default()
                        },
                        session_revision: Some(7),
                        definition_revision: Some(3),
                        ticket: None,
                        observation: None,
                    },
                )
            }
            .unwrap();
            let original = runtime.commands.pending.clone().unwrap();
            let expected = prepared.body().to_vec();
            let response = NegotiatedChannelCommandResponse {
                mode: ChannelMode {
                    revision: 14,
                    ..Default::default()
                },
                session: None,
                directive: None,
                receipt: ChannelCommandReceipt {
                    command_id: id,
                    mode_revision: 14,
                    session_revision: None,
                    replayed: true,
                    directive_current: false,
                },
            };
            let accepted = serde_json::to_string(
                &ferrex_core::api::types::ApiResponse::success(response),
            )
            .unwrap();
            let server = tokio::spawn(async move {
                let statuses: &[u16] = match case {
                    "uncertain_rejected" | "next" | "previous" => &[500, 401],
                    "uncertain_accepted" => &[500, 200],
                    _ => &[503, 503, 503, 503],
                };
                for status in statuses {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut bytes = vec![];
                    let start = loop {
                        let mut chunk = [0; 4096];
                        let count = stream.read(&mut chunk).await.unwrap();
                        assert!(count > 0 && bytes.len() < 65536);
                        bytes.extend_from_slice(&chunk[..count]);
                        if let Some(end) =
                            bytes.windows(4).position(|v| v == b"\r\n\r\n")
                        {
                            let header = String::from_utf8_lossy(&bytes[..end]);
                            let line = header.lines().next().unwrap();
                            let mut words = line.split_whitespace();
                            assert_eq!(words.next(), Some("POST"));
                            let (path, query) =
                                words.next().unwrap().split_once('?').unwrap();
                            assert_eq!(path, "/api/v1/channel-mode/commands");
                            let query: std::collections::BTreeMap<_, _> = query
                                .split('&')
                                .map(|pair| pair.split_once('=').unwrap())
                                .collect();
                            assert_eq!(
                                query.get("personal_channels_version"),
                                Some(&"1")
                            );
                            assert_eq!(
                                query.get("collection_source_version"),
                                Some(&"1")
                            );
                            let length = header
                                .lines()
                                .find_map(|line| {
                                    line.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .map(|n| {
                                            n.trim().parse::<usize>().unwrap()
                                        })
                                })
                                .unwrap();
                            if bytes.len() >= end + 4 + length {
                                break end + 4;
                            }
                        }
                    };
                    assert_eq!(&bytes[start..], expected.as_slice());
                    let code = if *status == 503 {
                        "channel_retry"
                    } else if *status == 401 {
                        "authentication_required"
                    } else {
                        "unknown_failure"
                    };
                    let body = if *status == 200 {
                        accepted.clone()
                    } else {
                        serde_json::json!({"error":{"code":code,"message":"fixture failure","status":status,"delivery":"rejected"}}).to_string()
                    };
                    stream.write_all(format!("HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
                }
            });
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(15),
                runtime.submit(prepared.clone()),
            )
            .await
            .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(3), server)
                .await
                .expect("each retry must reach the same endpoint")
                .unwrap();
            if case == "uncertain_accepted" {
                assert!(
                    runtime.acknowledge(result.unwrap(), 13).unwrap().is_some()
                );
                assert!(runtime.commands.pending.is_none());
            } else {
                let error = result.unwrap_err();
                assert_eq!(
                    error.delivery,
                    if case == "all_rejected" {
                        PersonalDelivery::Rejected
                    } else {
                        PersonalDelivery::Uncertain
                    }
                );
                runtime.failed(&error);
                if case == "all_rejected" {
                    assert!(runtime.commands.pending.is_none());
                } else {
                    assert_eq!(
                        runtime.commands.pending.as_ref(),
                        Some(&original)
                    );
                    let retained = runtime
                        .prepare(
                            id,
                            PlaybackIntent::Exit(Uuid::new_v4()),
                            RuntimeInput {
                                active_personal: None,
                                device_id: Uuid::new_v4(),
                                mode: ChannelMode::default(),
                                session_revision: None,
                                definition_revision: None,
                                ticket: None,
                                observation: None,
                            },
                        )
                        .unwrap();
                    assert_eq!(retained.command_id(), id);
                    assert_eq!(retained.body(), prepared.body());
                    // A later canonical receipt resolves this original logical command.
                    let receipt = PersonalChannelCommandResponse {
                        mode: ChannelMode {
                            revision: 14,
                            ..Default::default()
                        },
                        session: None,
                        directive: None,
                        receipt: ChannelCommandReceipt {
                            command_id: id,
                            mode_revision: 14,
                            session_revision: None,
                            replayed: true,
                            directive_current: false,
                        },
                    };
                    assert!(
                        runtime.acknowledge(receipt, 13).unwrap().is_some()
                    );
                    assert!(runtime.commands.pending.is_none());
                    assert!(matches!(
                        error.code,
                        PersonalChannelCode::Authentication
                            | PersonalChannelCode::OtherServer(_)
                    ));
                }
            }
        }
    }
}
