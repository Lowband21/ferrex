//! The installed desktop's isolated, fixed listening journey. Read the same
//! visit, controls and receipts as the window. All writes go through normal
//! messages. Test media, account and directory come from the loopback server.
use super::super::*;
use crate::domains::{
    player::messages::PlayerMessage,
    ui::{
        collections::{
            self, CollectionsMessage,
            ordered::{Action as List, Change},
        },
        playback_ui::{
            BackgroundAction, PlaybackMessage, background,
            orders::Action as Order,
            picture::{Picture, main_picture},
        },
        shell_ui::{Destination, UiShellMessage, destinations},
    },
};
use ferrex_core::api::types::collections::{
    CollectionTarget, OrderedCollectionEdit,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Music,
    Release,
    Album,
    Play,
    Bar,
    Listening,
    Minimize,
    Animation,
    Episodes,
    Episode,
    Insert,
    Mixed,
    Preview,
    Choose,
    Name,
    Create,
    Save,
    Saved,
    Collection,
    Video,
    Inset,
    Hide,
    Hidden,
    Shown,
    Restored,
    Tail,
    Stopped,
    Recent,
    Resuming,
    Stop,
    End,
}

#[derive(Debug, Default)]
pub struct Journey {
    page: Page,
    queue: Option<Uuid>,
    expected: Vec<CollectionTarget>,
    attempt: u64,
    position: Duration,
}

#[derive(Debug)]
pub enum Advance {
    Send(Box<DomainMessage>),
    Capture(&'static str),
    Complete,
}

fn choose(state: &State, name: &str) -> Option<DomainMessage> {
    let id = destinations::browse_libraries(state)
        .find(|l| l.name == name)?
        .id;
    Some(DomainMessage::Ui(
        UiShellMessage::SelectDestination(Destination::Browse(id)).into(),
    ))
}

fn title<'a>(state: &'a State, name: &str) -> Option<&'a Surface> {
    state
        .catalog
        .output()
        .filter(|s| s.detail.as_ref().is_some_and(|d| d.summary.title == name))
}

fn detail(state: &State, name: &str) -> Option<DomainMessage> {
    let s = active(state).filter(|s| !s.busy)?;
    let row = s.page.as_ref()?.titles.iter().find(|r| r.title == name)?;
    Some(DomainMessage::Ui(
        s.click(Action::Detail(row.target.item.clone())),
    ))
}

fn button(state: &State, name: &str, id: &str) -> Option<DomainMessage> {
    let s = active(state)?;
    if s.detail.as_ref()?.summary.title != name {
        return None;
    }
    let control = super::controls(state, s)
        .into_iter()
        .find(|v| v.id == id && v.enabled(s))?;
    Some(DomainMessage::Ui(s.click(control.action)))
}

fn ordered(action: List) -> DomainMessage {
    DomainMessage::Ui(CollectionsMessage::Ordered(action).into())
}

fn order(action: Order) -> DomainMessage {
    DomainMessage::Ui(PlaybackMessage::Order(Box::new(action)).into())
}

impl Journey {
    /// A null output can check the video clock, identity and handoff. It
    /// has no picture. Only the installed journey can acknowledge an inset.
    #[cfg(test)]
    pub(crate) fn advance_without_display(
        &mut self,
        state: &State,
    ) -> Option<Advance> {
        if self.page != Page::Inset {
            return self.advance(state);
        }
        let player = &state.domains.player.state;
        let snapshot = player.playback_snapshot()?;
        if !background::active(state)
            || !snapshot.is_playing()
            || snapshot.position <= self.position
            || snapshot.video.is_none()
        {
            return None;
        }
        assert_eq!(
            snapshot.target,
            ferrex_player_playback::contract::PlaybackTarget::MPV_NATIVE_WINDOW
        );
        assert_eq!(state.orders.queue_id(), self.queue);
        assert_eq!(player.playback_attempt, self.attempt);
        self.send(Page::Tail, order(Order::Step(true)))
    }

    pub fn stage(&self) -> impl std::fmt::Debug + use<> {
        self.page
    }

    fn to(&mut self, next: Page, result: Advance) -> Option<Advance> {
        self.page = next;
        Some(result)
    }

    fn send(&mut self, next: Page, message: DomainMessage) -> Option<Advance> {
        self.to(next, Advance::Send(Box::new(message)))
    }

    /// None waits for asynchronous work. The host independently limits
    /// each transition, total wall time and the number of observations.
    pub fn advance(&mut self, state: &State) -> Option<Advance> {
        use Page::*;
        let player = &state.domains.player.state;
        let attempt = player.playback_attempt;
        let playing = |name: &str, video| {
            title(state, name)?;
            let snapshot = player.playback_snapshot()?;
            (snapshot.is_playing()
                && snapshot.video.is_some() == video
                && snapshot.position >= Duration::from_millis(650)
                && play_order_ui::can_offer_switch(state))
            .then_some(snapshot.position)
        };
        let picture = |action| {
            DomainMessage::Ui(
                PlaybackMessage::Background(attempt, action).into(),
            )
        };
        let transport = |action| {
            Some(msg(Message::Transport(
                state.catalog.output()?.token(),
                action,
            )))
        };
        let owned =
            self.queue.is_some() && self.queue == state.orders.queue_id();
        let stop = DomainMessage::Player(PlayerMessage::Stop);
        match self.page {
            Music => self.send(Release, choose(state, "Records")?),
            Release => self.send(Album, detail(state, "Examples")?),
            Album => {
                button(state, "Examples", "order-play")?;
                self.to(Play, Advance::Capture("01-album.png"))
            }
            Play => self.send(Bar, button(state, "Examples", "order-play")?),
            Bar if minimized(state)
                && active(state)?.detail.as_ref()?.summary.title
                    == "Examples" =>
            {
                self.position = playing("Calibration", false)?;
                self.queue = Some(state.orders.queue_id()?);
                self.attempt = attempt;
                self.send(Listening, transport(Transport::Expand)?)
            }
            Listening
                if owned && self.attempt == attempt && !minimized(state) =>
            {
                if playing("Calibration", false)? <= self.position {
                    return None;
                }
                self.to(Minimize, Advance::Capture("02-listening.png"))
            }
            Minimize => self.send(Animation, transport(Transport::Minimize)?),
            Animation if minimized(state) && owned => {
                self.send(Episodes, choose(state, "Animation")?)
            }
            Episodes => {
                let s = active(state).filter(|s| {
                    !s.busy
                        && s.selected()
                            .is_some_and(|l| l.family == "mixed_video")
                })?;
                let &(key, _) = s
                    .shelves()
                    .iter()
                    .find(|(_, label)| *label == "Episodes")?;
                self.send(
                    Episode,
                    DomainMessage::Ui(s.click(Action::Shelf(key))),
                )
            }
            Episode => self.send(Insert, detail(state, "Tide")?),
            Insert if owned => {
                self.send(Mixed, button(state, "Tide", "play-next")?)
            }
            Mixed if owned && self.attempt == attempt => {
                let (id, _, rows) = state.orders.visible_cards(state)?;
                if self.queue != Some(id)
                    || !rows.iter().map(|r| r.title.as_str()).eq([
                        "Calibration",
                        "Tide",
                        "Quiet",
                    ])
                {
                    return None;
                }
                self.expected =
                    rows.iter().map(|r| r.target).collect::<Option<_>>()?;
                self.send(Preview, order(Order::SaveCollection))
            }
            Preview => self.send(Choose, order(state.orders.trial_save()?)),
            Choose if collections::ordered::trial_picker(state, "") => {
                self.send(Name, ordered(List::Name("Across the water".into())))
            }
            Name if collections::ordered::trial_picker(
                state,
                "Across the water",
            ) =>
            {
                self.send(Create, ordered(List::New))
            }
            Create | Save => {
                let (id, workspace) = collections::collections_tab(state)?
                    .workspaces
                    .iter()
                    .find(|(_, w)| {
                        w.ordered.active
                            && !w.ordered.busy
                            && w.ordered.base.as_ref().is_some_and(|page| {
                                page.title == "Across the water"
                                    && page.editable
                            })
                    })?;
                let editor = &workspace.ordered;
                let page = editor.base.as_ref()?;
                // Append keeps its pending targets separate from the last
                // committed page until the server assigns occurrence IDs.
                if self.page == Create
                    && page.total == 0
                    && matches!(editor.edits.as_slice(),
                    [OrderedCollectionEdit::Append { targets }] if *targets==self.expected)
                {
                    self.send(Save, ordered(List::Change(*id, Change::Save)))
                } else if self.page == Save
                    && editor.edits.is_empty()
                    && page.total == 3
                    && page.entries.iter().map(|entry| entry.target).eq(self
                        .expected
                        .iter()
                        .copied()
                        .map(Some))
                    && editor.rows.iter().map(|r| r.title.as_str()).eq([
                        "Calibration",
                        "Tide",
                        "Quiet",
                    ])
                {
                    self.to(Saved, Advance::Capture("03-collection.png"))
                } else {
                    None
                }
            }
            Saved if self.attempt == attempt && owned => {
                self.send(Collection, order(Order::Step(true)))
            }
            Collection if owned && self.attempt != attempt => {
                self.position = playing("Tide", true)?;
                self.attempt = attempt;
                if background::active(state) {
                    self.send(Video, picture(BackgroundAction::Restore))
                } else {
                    self.send(
                        Inset,
                        DomainMessage::Player(PlayerMessage::NavigateBack),
                    )
                }
            }
            Video
                if self.attempt == attempt
                    && !background::active(state)
                    && main_picture() == Picture::Full =>
            {
                self.send(
                    Inset,
                    DomainMessage::Player(PlayerMessage::NavigateBack),
                )
            }
            Inset | Hide | Hidden | Shown | Restored
                if owned && self.attempt == attempt =>
            {
                let now = playing("Tide", true)?;
                if now < self.position + Duration::from_millis(400) {
                    return None;
                }
                let active = background::active(state);
                let (next, action) = match (self.page, main_picture()) {
                    (Inset, Picture::Inset(r))
                        if active && r.width > 0. && r.height > 0. =>
                    {
                        (Hide, Advance::Capture("04-background.png"))
                    }
                    (Hide, Picture::Inset(_)) if active => (
                        Hidden,
                        Advance::Send(Box::new(picture(
                            BackgroundAction::TogglePicture,
                        ))),
                    ),
                    (Hidden, Picture::Hidden) if active => (
                        Shown,
                        Advance::Send(Box::new(picture(
                            BackgroundAction::TogglePicture,
                        ))),
                    ),
                    (Shown, Picture::Inset(r))
                        if active && r.width > 0. && r.height > 0. =>
                    {
                        (
                            Restored,
                            Advance::Send(Box::new(picture(
                                BackgroundAction::Restore,
                            ))),
                        )
                    }
                    (Restored, Picture::Full) if !active => (
                        Tail,
                        Advance::Send(Box::new(order(Order::Step(true)))),
                    ),
                    _ => return None,
                };
                self.position = now;
                self.to(next, action)
            }
            Tail if owned && self.attempt != attempt => {
                let now = playing("Quiet", false)?;
                if now < Duration::from_secs(3) {
                    return None;
                }
                self.attempt = attempt;
                self.position = now;
                self.send(Stopped, stop)
            }
            Stopped if player.idle() && state.orders.trial_released() => {
                self.send(Recent, order(Order::Recent))
            }
            Recent => {
                let restore =
                    state.orders.trial_resume(self.queue?, self.position)?;
                // An inactive queue still open on this output is opened
                // first. A different queue resumes in a single action.
                let next = if owned && matches!(&restore, Order::Restore(..)) {
                    Recent
                } else {
                    Resuming
                };
                self.send(next, order(restore))
            }
            Resuming if owned && self.attempt != attempt => {
                playing("Quiet", false)?;
                let first = player
                    .playback_snapshot()?
                    .first_playing_position
                    .as_ref()?
                    .position;
                if first.abs_diff(self.position) > Duration::from_millis(1500) {
                    return None;
                }
                self.send(Stop, stop)
            }
            Stop if player.idle() && state.orders.trial_released() => {
                self.to(End, Advance::Complete)
            }
            _ => None,
        }
    }
}
