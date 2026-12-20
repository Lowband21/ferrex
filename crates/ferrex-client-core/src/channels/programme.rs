//! The retained session can have a different order and revision from the
//! saved channel. Display it without issuing or copying a playback ticket.
use super::*;

/// Current and remaining items in a finite lineup or a committed personal
/// turn. The personal forecast starts *after* this list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelSessionProgramme {
    /// Saved position, including the session and definition revisions.
    pub session: ChannelSessionView,
    /// Current occurrence. A notice or an exhausted session has no open.
    pub current: Option<ChannelProgramme>,
    /// Titles after the current occurrence, in actual session order.
    pub remaining: Vec<ChannelProgramme>,
    /// Number of earlier occurrences.
    pub offset: u16,
    /// The first title may be edited only before a finite session starts.
    pub can_move_first: bool,
    /// Some committed items no longer have an authorized open.
    pub incomplete: bool,
    /// The committed turn advances separately from ordinary viewing.
    pub independent: bool,
}

impl ChannelClient {
    pub(super) fn session_document(
        &self,
        channel: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<(ChannelSessionDocument, ChannelSessionView), Refusal> {
        let document = if self.support().personal {
            response::decode(status, retry_after, body, MAX_BYTES)?
        } else {
            ChannelSessionDocument::Finite(response::decode(
                status,
                retry_after,
                body,
                MAX_BYTES,
            )?)
        };
        let view = state::project_session(document.clone())?;
        if view.channel_id != channel {
            return Err(Refusal::Malformed);
        }
        Ok((document, view))
    }

    /// Read only the claimed session's programme. Never use a GET ticket to
    /// launch an engine or infer watched state.
    pub fn decode_session_programme(
        &self,
        channel: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ChannelSessionProgramme, Refusal> {
        let (document, session) =
            self.session_document(channel, status, retry_after, body)?;
        let mut view = ChannelSessionProgramme {
            session,
            current: None,
            remaining: Vec::new(),
            offset: 0,
            can_move_first: false,
            incomplete: false,
            independent: false,
        };
        match document {
            ChannelSessionDocument::Finite(s) => {
                view.offset =
                    u16::try_from(s.cursor).map_err(|_| Refusal::Malformed)?;
                view.can_move_first = !s.has_started
                    && s.cursor == 0
                    && s.ticket.is_none()
                    && s.status == ChannelSessionStatus::Paused;
                if s.status != ChannelSessionStatus::Exhausted {
                    let mut rows =
                        project(&s.lineup.entries[s.cursor..])?.into_iter();
                    view.current = rows.next();
                    view.remaining = rows.collect();
                }
            }
            ChannelSessionDocument::Personal(s) => {
                view.offset = s.item_index;
                if let Some(turn) = s.current_turn {
                    view.independent = turn.progress_policy
                        == ChannelProgressPolicy::Independent;
                    for (index, row) in turn
                        .items
                        .into_iter()
                        .skip(usize::from(s.item_index))
                        .enumerate()
                    {
                        if row.notice.is_some() {
                            view.incomplete = true;
                            continue;
                        }
                        if !present(&row.title, 4096)
                            || row.duration_ms == Some(0)
                        {
                            return Err(Refusal::Malformed);
                        }
                        let item = ChannelProgramme {
                            item: row.media_id.into(),
                            key: row.occurrence_id.to_string(),
                            title: row.title,
                            duration_ms: row.duration_ms,
                            resume_ms: row.initial_position_ms,
                            locked: false,
                        };
                        if index == 0 {
                            view.current = Some(item);
                        } else {
                            view.remaining.push(item);
                        }
                    }
                }
            }
        }
        if let Some(item) = &mut view.current {
            item.resume_ms = view.session.position_ms;
            item.duration_ms = view.session.duration_ms.or(item.duration_ms);
        }
        Ok(view)
    }
}
