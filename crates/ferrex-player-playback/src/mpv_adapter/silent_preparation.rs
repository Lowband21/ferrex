//! Read-only media preparation on the receiver's serialized background task.
//! The temporary decoder has null outputs and pause set before load. It creates
//! no player/viewing binding, progress producer, or execution authority.
use super::*;
use crate::companion_receiver::NativeStartPreferences;
use std::time::Instant;
use uuid::Uuid;

#[derive(Debug)]
pub struct SilentMediaReadiness {
    preparation_id: Uuid,
    deadline: Instant,
    position: Duration,
}
impl SilentMediaReadiness {
    pub fn preparation_id(&self) -> Uuid {
        self.preparation_id
    }
    pub fn is_current(&self) -> bool {
        Instant::now() < self.deadline
    }
    pub fn position(&self) -> Duration {
        self.position
    }
}

/// Invoke from spawn_blocking; construction, decoder IO and shutdown never run
/// on Iced. A returned witness means media loaded, first output readiness was
/// observed, actual pause/path/position getters matched, and that decoder joined.
pub fn prepare_silent_media_blocking(
    source: PlaybackSource,
    preparation_id: Uuid,
    mut preferences: NativeStartPreferences,
    deadline: Instant,
) -> Result<SilentMediaReadiness, ReceiverRejection> {
    if preparation_id.is_nil() || Instant::now() >= deadline {
        return Err(ReceiverRejection::Expired);
    }
    preferences.paused = true;
    let command = build_load_command_with_preferences(
        &source,
        Duration::ZERO,
        &preferences,
    )
    .map_err(|_| ReceiverRejection::Unsupported)?;
    let config = MpvSessionConfig::native_window()
        .with_option("idle", "yes")
        .with_option("pause", "yes")
        .with_option("vo", "null")
        .with_option("ao", "null")
        .with_option("force-window", "no")
        .with_option("terminal", "no")
        .with_option("osc", "no")
        .with_option("input-default-bindings", "no")
        .with_option("save-position-on-quit", "no");
    let mut worker = MpvWorker::spawn(
        MpvFunctionTable::linked(),
        config,
        MpvWorkerConfig {
            request_timeout: Duration::from_millis(500),
            shutdown_timeout: Duration::from_secs(1),
            ..Default::default()
        },
    )
    .map_err(|_| ReceiverRejection::Unavailable)?;
    let result = (|| {
        let load = worker
            .command_node_async(command)
            .map_err(|_| ReceiverRejection::SubmissionFailed)?;
        let mut accepted = false;
        let mut loaded = false;
        let mut ready = false;
        let mut getters = None;
        let mut paused = false;
        let mut same_path = false;
        let mut position = None;
        while Instant::now() < deadline {
            for event in worker.drain_events() {
                match event {
                    MpvEvent::FileLoaded => loaded = true,
                    MpvEvent::PlaybackRestart => ready = true,
                    MpvEvent::EndFile(_) | MpvEvent::Shutdown => {
                        return Err(ReceiverRejection::Unavailable);
                    }
                    MpvEvent::AsyncReply(reply) if reply.id == load => {
                        if reply.result.is_err() {
                            return Err(ReceiverRejection::Unavailable);
                        }
                        accepted = true;
                    }
                    MpvEvent::AsyncReply(reply) => {
                        if let Some((pause, path, time)) = getters {
                            if reply.id == pause {
                                paused = matches!(
                                    reply.result,
                                    Ok(Some(MpvNode::Bool(true)))
                                );
                            }
                            if reply.id == path {
                                same_path = matches!(&reply.result, Ok(Some(MpvNode::String(path))) if super::companion_start::same_source(source.uri().as_str(), path));
                            }
                            if reply.id == time {
                                if let Ok(Some(MpvNode::Double(seconds))) =
                                    reply.result
                                {
                                    position =
                                        Duration::try_from_secs_f64(seconds)
                                            .ok();
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if loaded && ready && accepted && getters.is_none() {
                getters = Some((
                    worker
                        .get_property_async("pause", MpvFormat::Flag)
                        .map_err(|_| ReceiverRejection::Unavailable)?,
                    worker
                        .get_property_async("path", MpvFormat::String)
                        .map_err(|_| ReceiverRejection::Unavailable)?,
                    worker
                        .get_property_async("time-pos", MpvFormat::Double)
                        .map_err(|_| ReceiverRejection::Unavailable)?,
                ));
            }
            if paused
                && same_path
                && let Some(position) = position
            {
                return Ok(position);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Err(ReceiverRejection::Expired)
    })();
    // No readiness survives an unproved decoder shutdown, even with null outputs.
    worker
        .shutdown()
        .map_err(|_| ReceiverRejection::Unavailable)?;
    let position = result?;
    if Instant::now() >= deadline {
        return Err(ReceiverRejection::Expired);
    }
    Ok(SilentMediaReadiness {
        preparation_id,
        deadline,
        position,
    })
}
