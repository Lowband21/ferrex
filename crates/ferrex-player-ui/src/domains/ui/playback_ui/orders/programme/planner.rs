//! The draft, the reviewed finite list, and the installed cursor have
//! different lifetimes. A late preview never replaces an edited draft.
use super::*;
use ferrex_core::api::types::{
    channels::CHANNEL_MAX_ENTRIES, collections::CollectionId,
};

#[derive(Clone)]
pub enum Event {
    Directory,
    Guide(Uuid, Result<Vec<ProgrammeSummary>, Failure>),
    Restore(ProgrammeVersion),
    Open(Uuid),
    Plan(ProgrammeSelection),
    Edit,
    Title(String),
    Independent,
    Page(u16),
    Preview,
    Publish(Uuid, bool),
    Start(Uuid),
    Takeover(Uuid),
    Archive(Uuid),
    ConfirmArchive(ProgrammeVersion),
    Retry,
    RetryControl,
    Back,
    Leave,
    Arrived(Uuid, Result<(Box<ProgrammeReply>, Uuid), Failure>),
    Receipt(Uuid, Result<Box<ProgrammeReceipt>, Failure>),
    Display(Uuid, Option<Box<Programme>>),
}

impl Event {
    /// Only guide interactions may outlive the private playback controller.
    /// Reserve all output changes for the normal admission and device guards.
    pub(in super::super) fn guide(&self) -> bool {
        matches!(
            self,
            Self::Guide(..)
                | Self::Directory
                | Self::Open(_)
                | Self::Restore(_)
                | Self::Plan(_)
                | Self::Edit
                | Self::Title(_)
                | Self::Independent
                | Self::Page(_)
                | Self::Preview
                | Self::Publish(..)
                | Self::Archive(_)
                | Self::ConfirmArchive(_)
                | Self::Retry
                | Self::Back
                | Self::Arrived(..)
        )
    }
}

pub(super) struct Query {
    pub key: Uuid,
    pub action: ProgrammeAction,
    pub error: Option<Failure>,
}

pub(super) enum Screen {
    Restore(ProgrammeSummary),
    Plan {
        input: ProgrammeSelection,
        replace: Option<ProgrammeVersion>,
        accepted: Option<Box<ProgrammePreview>>,
    },
    Channel {
        info: Box<Programme>,
        device: Uuid,
        confirm: Option<Confirm>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Confirm {
    Takeover,
    Archive,
}

pub(in super::super) fn directory() -> UiMessage {
    ui(Action::Station(Box::new(Event::Directory)))
}

pub(in super::super) fn preview(
    collection: CollectionId,
    revision: u64,
    title: &str,
) -> UiMessage {
    let mut title: String = title
        .chars()
        .filter(|ch| !ch.is_control())
        .take(200)
        .collect();
    while title.len() > 200 {
        title.pop();
    }
    ui(Action::Station(Box::new(Event::Plan(ProgrammeSelection {
        title,
        collection,
        revision,
        offset: 0,
        limit: CHANNEL_MAX_ENTRIES as u16,
        independent: false,
    }))))
}

fn request(state: &mut State, action: ProgrammeAction) -> Task<DomainMessage> {
    let station = &mut state.domains.ui.state.channels.collection_guide;
    if station.query.as_ref().is_some_and(|q| q.error.is_none()) {
        return Task::none();
    }
    let key = Uuid::new_v4();
    station.query = Some(Query {
        key,
        action: action.clone(),
        error: None,
    });
    state.orders.panel = Panel::Closed;
    let Some((connection, grant)) = connection(state) else {
        return arrive(state, key, Err(Failure::Disconnected));
    };
    let auth = state.domains.auth.state.auth_service.clone();
    Task::perform(
        async move {
            let device = auth
                .current_device_id()
                .await
                .map_err(|_| Failure::Disconnected)?;
            if device.is_nil() {
                return Err(Failure::Unavailable);
            }
            let reply = connection
                .channel_programme(&grant, action)
                .await
                .map_err(Failure::from)?;
            Ok((Box::new(reply), device))
        },
        move |result| {
            msg(Action::Station(Box::new(Event::Arrived(key, result))))
        },
    )
}

fn arrive(
    state: &mut State,
    key: Uuid,
    result: Result<(Box<ProgrammeReply>, Uuid), Failure>,
) -> Task<DomainMessage> {
    let station = &mut state.domains.ui.state.channels.collection_guide;
    let Some(query) = station.query.as_mut().filter(|q| q.key == key) else {
        return Task::none();
    };
    let (reply, device) = match result {
        Ok(pair) => pair,
        Err(error) => {
            query.error = Some(error);
            if matches!(error, Failure::Changed | Failure::Unavailable) {
                station.screen = None;
            }
            return Task::none();
        }
    };
    station.query = None;
    match *reply {
        ProgrammeReply::Directory(_) => {}
        ProgrammeReply::Programme(info) => {
            station.screen = Some(Screen::Channel {
                info,
                device,
                confirm: None,
            })
        }
        ProgrammeReply::Preview(p) => {
            if let Some(Screen::Plan {
                input, accepted, ..
            }) = &mut station.screen
                && *input == p.selection
            {
                *accepted = Some(Box::new(p));
            }
        }
        ProgrammeReply::Saved(version) => {
            station.screen = None;
            return Task::batch([
                load_channels(state),
                request(
                    state,
                    ProgrammeAction::Read {
                        channel: version.channel,
                    },
                ),
            ]);
        }
        ProgrammeReply::Archived => {
            station.screen = None;
            return load_channels(state);
        }
        ProgrammeReply::Controlled(_) => {}
    }
    Task::none()
}

pub(in super::super) fn update(
    state: &mut State,
    event: Event,
) -> Task<DomainMessage> {
    use Event::*;
    let station = &mut state.domains.ui.state.channels.collection_guide;
    match event {
        Guide(key, result) => station.receive(key, result),
        Receipt(key, answer) => return received(state, key, answer),
        Display(key, answer) => display_received(state, key, answer),
        RetryControl => {
            if let Some(live) = &mut state.orders.station.live {
                live.failure = None;
            }
            return send(state);
        }
        Arrived(key, result) => return arrive(state, key, result),
        Back => {
            station.screen = None;
            station.query = None;
        }
        Leave if state.orders.station.active() => {
            station.screen = None;
            station.query = None;
            state.orders.panel = Panel::Closed;
            // Release and observe the current position before stopping.
            return drive(state, true);
        }
        _ if station.query.as_ref().is_some_and(|q| q.error.is_none()) => {}
        Retry => {
            let Some(failed) = station.query.take() else {
                return Task::none();
            };
            return request(state, failed.action);
        }
        Directory => {
            station.screen = None;
            station.query = None;
            state.orders.panel = Panel::Closed;
            return Task::done(DomainMessage::Ui(
                crate::domains::ui::channels::ChannelsMessage::Open.into(),
            ));
        }
        Open(channel) => {
            if let Some(summary) = station
                .catalogue
                .iter()
                .find(|row| row.version.channel == channel && row.archived)
            {
                station.screen = Some(Screen::Restore(summary.clone()));
            } else {
                return request(state, ProgrammeAction::Read { channel });
            }
        }
        Restore(expected) => {
            if let Some(Screen::Restore(summary)) = &station.screen
                && summary.version == expected
            {
                return request(
                    state,
                    ProgrammeAction::Archive {
                        change: Uuid::new_v4(),
                        expected,
                        archived: false,
                    },
                );
            }
        }
        Plan(input) => {
            station.query = None;
            station.screen = Some(Screen::Plan {
                input,
                replace: None,
                accepted: None,
            });
            state.orders.panel = Panel::Closed;
        }
        Edit => {
            if let Some(Screen::Channel { info, .. }) = &station.screen {
                station.screen = Some(Screen::Plan {
                    input: info.summary.selection.clone(),
                    replace: Some(info.summary.version),
                    accepted: None,
                });
            }
        }
        Title(_) | Independent | Page(_) | Preview | Publish(..) => {
            let Some(Screen::Plan {
                input,
                replace,
                accepted,
            }) = &mut station.screen
            else {
                return Task::none();
            };
            let action = match event {
                Title(name) => {
                    if name.len() <= 200 && !name.chars().any(char::is_control)
                    {
                        input.title = name;
                        *accepted = None;
                    }
                    return Task::none();
                }
                Independent => {
                    input.independent = !input.independent;
                    *accepted = None;
                    return Task::none();
                }
                Page(offset) => {
                    input.offset = offset;
                    *accepted = None;
                    ProgrammeAction::Preview(input.clone())
                }
                Preview if input.valid() => {
                    ProgrammeAction::Preview(input.clone())
                }
                Publish(id, subset) => {
                    let Some(p) = accepted.as_ref().filter(|p| {
                        p.id == id
                            && p.subset() == subset
                            && p.selection == *input
                    }) else {
                        return Task::none();
                    };
                    ProgrammeAction::Publish {
                        change: Uuid::new_v4(),
                        preview: id,
                        content_hash: p.content_hash.clone(),
                        accept_subset: subset,
                        replace: *replace,
                    }
                }
                _ => return Task::none(),
            };
            return request(state, action);
        }
        ConfirmArchive(expected) => {
            if let Some(Screen::Channel {
                info,
                confirm: Some(Confirm::Archive),
                ..
            }) = &station.screen
                && info.summary.version == expected
            {
                return request(
                    state,
                    ProgrammeAction::Archive {
                        change: Uuid::new_v4(),
                        expected,
                        archived: true,
                    },
                );
            }
        }
        Start(channel) | Takeover(channel) | Archive(channel) => {
            let Some(Screen::Channel {
                info,
                device,
                confirm,
            }) = &mut station.screen
            else {
                return Task::none();
            };
            if info.summary.version.channel != channel {
                return Task::none();
            }
            if matches!(event, Archive(_)) {
                *confirm = Some(Confirm::Archive);
                return Task::none();
            }
            let active = &info.mode;
            let takeover = active.device_id.is_some_and(|id| id != *device)
                || active.active_channel_id.is_some_and(|id| id != channel);
            if takeover
                && (*confirm != Some(Confirm::Takeover)
                    || !matches!(event, Takeover(_)))
            {
                *confirm = Some(Confirm::Takeover);
                return Task::none();
            }
            let title = info.summary.selection.title.clone();
            let admission = Admission {
                info: info.clone(),
                device: *device,
                takeover,
            };
            station.screen = None;
            station.query = None;
            player::request(
                state,
                Launch::Channel(Box::new(admission)),
                format!("“{title}”"),
            );
        }
        _ => {}
    }
    Task::none()
}
