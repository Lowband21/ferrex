//! The console in one window: what the shared desk does not know, which is how
//! large the panes are, and what the artwork looks like.

use ferrex_api_types::api::types::playback::Watching;
use ferrex_console::{
    access::Access,
    activity,
    ask::Ask,
    day,
    desk::{self, Desk, Place},
    machine::Samples,
};
use ferrex_player_kit::{Change, Kit, Panes, action::Action, workbench::STRIP};
use iced::{Element, widget::image::Handle};
use std::{collections::BTreeMap, ops::Deref};

/// A desk that Iced draws.
#[derive(Debug, Default)]
pub struct Window {
    desk: Desk,
    pub(crate) panes: Panes,
    /// The machine's measurements, ready to draw.
    pub(crate) lanes: Vec<Samples>,
    /// The times below the last day.
    pub(crate) times: [String; 5],
    /// Artwork by its address.
    pictures: BTreeMap<String, Handle>,
    /// Temporary stills for the open filmstrip only.
    pub(crate) frames: Vec<Handle>,
    #[cfg(feature = "mpv")]
    pub(crate) audition: Option<crate::audition::Audition>,
}

/// Something happened in the window.
#[derive(Clone)]
pub enum Message {
    /// Something happened on the desk.
    Desk(desk::Message),
    /// The artwork at this address arrived.
    Picture(String, Handle),
    /// A seam was moved.
    Moved(Change),
    /// Opens or closes the log below every page.
    Strip,
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A response can contain account details or a private filmstrip.
        match self {
            Self::Desk(desk::Message::Answered(ask, _)) => {
                f.debug_tuple("Answered").field(ask).finish()
            }
            Self::Desk(event) => f.debug_tuple("Desk").field(event).finish(),
            Self::Picture(_, _) => f.write_str("Picture"),
            Self::Moved(change) => {
                f.debug_tuple("Moved").field(change).finish()
            }
            Self::Strip => f.write_str("Strip"),
        }
    }
}

/// Something that the app around the window has to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// What the desk asks for.
    Desk(desk::Effect),
    /// Remember the sizes of the panes on this device.
    KeepPanes(Panes),
}

/// Pages read the desk, and only the frame around them has to know more.
impl Deref for Window {
    type Target = Desk;

    fn deref(&self) -> &Desk {
        &self.desk
    }
}

impl Window {
    /// A window for somebody who may do this, with the panes as this device
    /// remembers them.
    pub fn new(place: Place, access: Access, panes: Panes) -> Self {
        Self {
            desk: Desk::new(place, access),
            panes,
            ..Self::default()
        }
    }

    /// Something happened. Returns what to do about it.
    pub fn update(&mut self, message: Message) -> Vec<Effect> {
        match message {
            Message::Desk(message) => {
                #[cfg(feature = "mpv")]
                if let desk::Message::MarkerReview(event) = &message {
                    use ferrex_console::review::markers::Action;
                    match event {
                        Action::Listen if self.desk.may(&message) => {
                            if let Some(sample) = self
                                .desk
                                .console
                                .review
                                .markers
                                .edge()
                                .and_then(crate::audition::Audition::start)
                            {
                                self.audition = Some(sample);
                            }
                            return Vec::new();
                        }
                        Action::StopListening => {
                            self.audition = None;
                            return Vec::new();
                        }
                        _ => {}
                    }
                }
                let news = match &message {
                    desk::Message::Answered(ask, _) => Some(ask.clone()),
                    _ => None,
                };
                let open = !self.panes.is_collapsed(&STRIP);
                self.desk.console.open_log(open);
                let effects = self.desk.update(message);
                let copies = |one: &_| matches!(one, desk::Effect::Copy(_));
                if effects.iter().any(copies) {
                    // The clipboard itself says nothing.
                    self.desk.console.tell("Copied".into(), false);
                }
                let console = &self.desk.console;
                if let Some(edge) = console.review.markers.edge() {
                    if self.frames.is_empty() {
                        self.frames = edge
                            .frames
                            .iter()
                            .map(|frame| {
                                Handle::from_bytes(frame.jpeg().to_vec())
                            })
                            .collect();
                    }
                } else {
                    self.frames.clear();
                }
                #[cfg(feature = "mpv")]
                if console.review.markers.edge().is_none()
                    || !console.access.has("media:stream")
                {
                    self.audition = None;
                }
                match news {
                    Some(Ask::Machine) => {
                        self.lanes = console.machine.samples()
                    }
                    Some(Ask::Day) => self.times = day::times(console.clock()),
                    _ => {}
                }
                effects.into_iter().map(Effect::Desk).collect()
            }
            Message::Picture(address, picture) => {
                self.pictures.insert(address, picture);
                Vec::new()
            }
            Message::Moved(change) => {
                let Change { settled, shut, .. } = change;
                self.panes.apply(change);
                let close = shut.then_some(desk::Message::Shut);
                let close = close.map(|close| self.desk.update(close));
                let close = close.into_iter().flatten().map(Effect::Desk);
                close.chain(settled.then(|| self.keep())).collect()
            }
            Message::Strip => {
                self.panes.toggle(&STRIP);
                vec![self.keep()]
            }
        }
    }

    fn keep(&self) -> Effect {
        Effect::KeepPanes(self.panes.clone())
    }

    /// A button for what the account may do. There is none for anything else.
    pub(crate) fn offer<'a>(
        &self,
        button: Action<'a, desk::Message>,
        message: desk::Message,
    ) -> Option<Action<'a, desk::Message>> {
        self.desk.may(&message).then(|| button.on_press(message))
    }

    /// Draws all of it.
    pub fn view(&self, kit: &Kit) -> Element<'_, Message> {
        crate::frame::view(self, kit)
    }

    /// The wide picture behind a stream, if it is here.
    pub(crate) fn still(&self, one: &Watching) -> Option<Handle> {
        self.picture(Some(&activity::picture(one.backdrop?)))
    }

    /// The artwork at an address, if it is here.
    pub(crate) fn picture(&self, address: Option<&str>) -> Option<Handle> {
        self.pictures.get(address?).cloned()
    }
}
