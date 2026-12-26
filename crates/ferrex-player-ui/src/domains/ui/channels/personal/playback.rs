//! Playback actions for the turn board in both layouts. A published
//! programme is chosen by Sync Play, independently of a saved local turn.
use super::{
    Message, PersonalState,
    model::{Board, PlaybackStatus},
};
use ferrex_core::api::types::sharing::ChannelProgress;

pub struct Choice {
    pub label: &'static str,
    pub message: Message,
    pub enabled: bool,
}

fn available(state: &PersonalState) -> bool {
    state.limits.is_some()
        && state.authority.is_some()
        && state.playback_pending.is_none()
}

fn has_turn(board: &Board) -> bool {
    board
        .current
        .as_ref()
        .is_some_and(|turn| !turn.items.is_empty())
}

pub fn primary(state: &PersonalState, board: &Board, retained: bool) -> Choice {
    let id = board.channel_id;
    let enabled = available(state);
    let choice = |label, message| Choice {
        label,
        message,
        enabled,
    };
    if state.guide.shared(id) {
        return choice("Play together", Message::Play(id));
    }
    if state.takeover_offered(id) {
        return if state.guide.progress(id) == Some(ChannelProgress::Individual)
        {
            choice("Join playback", Message::Resume(id))
        } else {
            choice("Move playback here", Message::TakeOver(id))
        };
    }
    if board.status == PlaybackStatus::NeedsAttention {
        return choice(
            "Retry programme",
            if retained {
                Message::RetryCurrent(id)
            } else {
                Message::Resume(id)
            },
        );
    }
    let (label, message) =
        if !has_turn(board) && board.status == PlaybackStatus::Waiting {
            ("Check for episodes", Message::Resume(id))
        } else if board.has_started {
            ("Resume", Message::Resume(id))
        } else {
            ("Play channel", Message::Play(id))
        };
    Choice {
        label,
        message,
        enabled: enabled && (has_turn(board) || !board.sources.is_empty()),
    }
}

pub fn separate(state: &PersonalState, board: &Board) -> Option<Choice> {
    let id = board.channel_id;
    if state.guide.progress(id) != Some(ChannelProgress::Individual) {
        return None;
    }
    let (label, message) = if state.takeover_offered(id) {
        ("Move playback here", Message::TakeOver(id))
    } else if has_turn(board) || !board.sources.is_empty() {
        ("Play on my own", Message::PlayAlone(id))
    } else {
        return None;
    };
    Some(Choice {
        label,
        message,
        enabled: available(state),
    })
}

pub fn next_turn(
    state: &PersonalState,
    board: &Board,
    retained: bool,
) -> Option<Message> {
    (retained
        && available(state)
        && !state.guide.shared(board.channel_id)
        && (!board.replaying || state.item_navigation)
        && !state.takeover_offered(board.channel_id)
        && has_turn(board))
    .then_some(Message::NextTurn(board.channel_id))
}
