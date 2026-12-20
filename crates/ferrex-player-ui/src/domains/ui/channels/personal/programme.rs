//! Keep detail opens attached to the exact programme the user saw. A refreshed
//! forecast can reuse a slot for a different episode between down and up.
use super::{Effect, PersonalState, activity, model::*};
use ferrex_model::MediaID;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    Programme,
    Schedule,
    Activity,
}

#[derive(Debug, Clone)]
pub enum Action {
    Switch {
        scene: Uuid,
        section: Section,
    },
    Details {
        scene: Uuid,
        turn: String,
        position: usize,
        media: MediaID,
        occurrence: Option<Uuid>,
    },
}

pub(super) fn update(state: &mut PersonalState, action: Action) -> Vec<Effect> {
    let Route::Board(channel) = state.presentation.route else {
        return vec![];
    };
    if !state.visible || state.authority.is_none() {
        return vec![];
    }
    match action {
        Action::Switch { scene, section } if scene == state.scene => {
            if section == Section::Activity && !activity::advertised(state) {
                return vec![];
            }
            state.section = section;
            if section == Section::Activity {
                return activity::update(
                    state,
                    activity::Message::Load(channel),
                );
            }
        }
        Action::Details {
            scene,
            turn,
            position,
            media,
            occurrence,
        } if scene == state.scene && state.section == Section::Programme => {
            let Some(board) = state.boards.get(&channel) else {
                return vec![];
            };
            let source = if occurrence.is_some() {
                board.current.as_ref().filter(|t| t.key == turn)
            } else if !board.future.is_stale() && state.forecast_error.is_none()
            {
                board.future.turns.iter().find(|t| t.key == turn)
            } else {
                None
            };
            let Some(row) = source.and_then(|t| t.items.get(position)) else {
                return vec![];
            };
            if media == row.media_id
                && occurrence == row.occurrence_id
                && matches!(media, MediaID::Movie(_) | MediaID::Episode(_))
            {
                return vec![Effect::Details(media)];
            }
        }
        _ => {}
    }
    vec![]
}

#[cfg(test)]
mod tests {
    use super::super::tests::{board, ready};
    use super::*;
    use ferrex_model::MovieID;

    #[test]
    fn a_replaced_slot_or_stale_turn_does_not_open_another_title() {
        let channel = Uuid::new_v4();
        let mut s = ready();
        let mut b = board(channel, 2);
        let media = MediaID::Movie(MovieID(Uuid::new_v4()));
        b.future.turns.push(TurnView {
            key: "next".into(),
            source_id: b.sources[0].id,
            source_title: "Movies".into(),
            progress: Progress::Ordinary,
            partial: false,
            items: vec![ItemView {
                media_id: media,
                title: "Evening".into(),
                subtitle: None,
                position_ms: 0,
                duration_ms: None,
                occurrence_id: None,
            }],
        });
        s.presentation.route = Route::Board(channel);
        s.boards.insert(channel, b);
        let open = Action::Details {
            scene: s.scene,
            turn: "next".into(),
            position: 0,
            media,
            occurrence: None,
        };
        assert!(
            matches!(&update(&mut s,open.clone())[..],[Effect::Details(id)] if *id==media)
        );
        s.boards.get_mut(&channel).unwrap().future.valid_until =
            Some(std::time::Instant::now());
        assert!(update(&mut s, open.clone()).is_empty());
        s.boards.get_mut(&channel).unwrap().future.valid_until = None;
        s.boards.get_mut(&channel).unwrap().future.stale = true;
        assert!(update(&mut s, open.clone()).is_empty());
        let future = &mut s.boards.get_mut(&channel).unwrap().future;
        future.stale = false;
        future.turns[0].items[0].media_id =
            MediaID::Movie(MovieID(Uuid::new_v4()));
        assert!(update(&mut s, open).is_empty());
        assert!(s.playback_pending.is_none() && s.writes.is_empty());
    }
}
