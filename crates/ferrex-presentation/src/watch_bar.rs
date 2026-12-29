//! The watch bar: one row of watch controls, placed alike on every host.
//!
//! `detail_page` decides which actions a page offers, in which order, and
//! whether each can be taken. This module decides where each one goes, so a
//! movie, a series and an episode look and work the same on a phone, on the
//! desktop and across the room:
//!
//! - the primary control is what Play does here, and always comes first;
//! - a few controls sit beside it, each with an icon and a short label;
//! - everything else waits behind `⋯`, always the last control of the row, and
//!   so does whatever the row has no width for ([`WatchBar::fit`]);
//! - a failed read or write is a notice with its retry, never hidden in `⋯`.
//!
//! A host passes its controls in their Rust order and gets positions back, so
//! it keeps its own action type and nothing but kinds crosses the boundary.
//! Every control is placed exactly once.

use crate::core::CopyText;
use crate::detail_page::DetailActionKind;
use serde::{Deserialize, Serialize};

/// One control to place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum BarControl {
    /// One of the page's own actions.
    Action {
        /// Which.
        kind: DetailActionKind,
        /// Whether it can be taken now.
        enabled: bool,
    },
    /// Open the season an episode belongs to, with that episode selected.
    OpenSeason,
    /// Play on another device.
    PlayOn,
    /// Follow the series in a channel, or manage following it.
    Follow,
    /// Browse silent previews without starting the player.
    FindPlace,
    /// Request an earlier reminder in the player.
    CatchUp,
}

/// What the bar's page plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum BarScope {
    /// A movie or an episode: Start over restarts what Resume resumes.
    Title,
    /// A series or a season: Start over goes back to its first episode, which
    /// is not what Resume plays, so it waits behind `⋯`.
    Episodes,
}

/// How much fits beside the primary control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum BarRoom {
    /// A phone: Save and the watched toggle.
    Compact,
    /// A desktop window or a television: Start over and the season as well.
    Wide,
}

/// What a control's icon shows; each host draws it in its own icon set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum BarIcon {
    /// Start or resume.
    Play,
    /// Start again from the beginning.
    Restart,
    /// Save to a collection.
    Save,
    /// Not watched yet: an open check.
    MarkWatched,
    /// Watched: a filled check.
    MarkUnwatched,
    /// Forget the saved position.
    Clear,
    /// Take back the last change.
    Undo,
    /// Try again.
    Retry,
    /// The season's episodes.
    Season,
    /// Other devices.
    Devices,
    /// Channels.
    Follow,
    /// A still from the video.
    Preview,
    /// A replay of earlier moments.
    Reminder,
}

/// A control's place, in the order they are drawn. It names the control when
/// its label or action changes: the toggle stays the toggle once pressed.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum BarPlace {
    /// What Play does here.
    Primary,
    /// A separate group at the top of More, before actions that reset progress.
    Recovery,
    /// Start over.
    StartOver,
    /// Save to a collection.
    Save,
    /// The watched toggle.
    Toggle,
    /// The episode's season.
    Season,
    /// Play on another device.
    PlayOn,
    /// Follow in a channel.
    Follow,
    /// The toggle's other direction, on a partly watched season or series.
    OtherToggle,
    /// Anything else, in Rust order.
    Other,
    /// `⋯` itself, always last in the row. Hosts draw it; no control has it.
    More,
    /// A retry, beside what failed.
    Retry,
}

/// One placed control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct BarSlot {
    /// Its position in the controls the host passed.
    pub index: u32,
    /// Its place.
    pub place: BarPlace,
    /// Its icon.
    pub icon: BarIcon,
    /// A shorter label for the row, where the control's own is long. The full
    /// label stays the accessible name.
    pub short: Option<CopyText>,
}

/// Where the controls go.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct WatchBar {
    /// The main control; none where nothing plays.
    pub primary: Option<BarSlot>,
    /// The controls beside it, in order.
    pub inline: Vec<BarSlot>,
    /// The controls behind `⋯`, in order. The host shows `⋯` when there are any.
    pub more: Vec<BarSlot>,
    /// Retries, each shown with what failed.
    pub retries: Vec<BarSlot>,
}

/// Copy owned by this area (D5).
pub mod copy {
    /// Save, in the row.
    pub const SAVE: (&str, &str) = ("watch_bar.save", "Save");
    /// The watched toggle, in the row, whatever scope the page has.
    pub const MARK_WATCHED: (&str, &str) =
        ("watch_bar.mark_watched", "Mark watched");
    /// The watched toggle once watched.
    pub const MARK_UNWATCHED: (&str, &str) =
        ("watch_bar.mark_unwatched", "Mark unwatched");
    /// The accessible name of `⋯`.
    pub const MORE: (&str, &str) = ("watch_bar.more", "More options");
}

/// The accessible name of `⋯`.
pub fn more_label() -> CopyText {
    CopyText::new(copy::MORE.0, copy::MORE.1)
}

fn icon(control: BarControl) -> BarIcon {
    use DetailActionKind as K;
    match control {
        BarControl::OpenSeason => BarIcon::Season,
        BarControl::FindPlace => BarIcon::Preview,
        BarControl::CatchUp => BarIcon::Reminder,
        BarControl::PlayOn => BarIcon::Devices,
        BarControl::Follow => BarIcon::Follow,
        BarControl::Action { kind, .. } => match kind {
            K::Resume
            | K::Play
            | K::PlayNext
            | K::PlayFromBeginning
            | K::PlayInMpv => BarIcon::Play,
            K::PlayAgain | K::StartOver => BarIcon::Restart,
            K::SaveToCollection => BarIcon::Save,
            K::MarkWatched => BarIcon::MarkWatched,
            K::MarkUnwatched => BarIcon::MarkUnwatched,
            K::ClearProgress => BarIcon::Clear,
            K::UndoWatch => BarIcon::Undo,
            K::RetryWatch | K::RetryWatchWrite | K::Recovery { .. } => {
                BarIcon::Retry
            }
        },
    }
}

/// The row's label for a control whose own label names a scope or a place. A
/// disabled toggle keeps its own, which says what it waits for.
fn short(control: BarControl) -> Option<CopyText> {
    use DetailActionKind as K;
    let (key, en) = match control {
        BarControl::Action {
            kind: K::SaveToCollection,
            ..
        } => copy::SAVE,
        BarControl::Action {
            kind: K::MarkWatched,
            enabled: true,
        } => copy::MARK_WATCHED,
        BarControl::Action {
            kind: K::MarkUnwatched,
            enabled: true,
        } => copy::MARK_UNWATCHED,
        _ => return None,
    };
    Some(CopyText::new(key, en))
}

/// The first to go behind `⋯` when the row is too wide, so what a page is
/// opened for goes last: a title is saved once and watched many times.
const SPILL: [BarPlace; 4] = [
    BarPlace::Save,
    BarPlace::Season,
    BarPlace::StartOver,
    BarPlace::Toggle,
];

/// How wide the row's controls are as the host draws them, in its own units.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct BarWidths {
    /// Each control's, by its position in the controls the host passed. Only
    /// those of the row are read.
    pub controls: Vec<f64>,
    /// `⋯`.
    pub more: f64,
    /// Between two controls.
    pub gap: f64,
    /// The whole row's.
    pub row: f64,
}

impl WatchBar {
    /// The places of the row itself, `⋯` included when anything waits behind it.
    pub fn row(&self) -> Vec<BarPlace> {
        self.primary
            .iter()
            .chain(&self.inline)
            .map(|slot| slot.place)
            .chain((!self.more.is_empty()).then_some(BarPlace::More))
            .collect()
    }

    /// Moves controls behind `⋯` until the row fits, so none is ever cut off
    /// and none wraps onto a second line. The primary control always stays.
    pub fn fit(mut self, widths: &BarWidths) -> Self {
        for place in SPILL {
            if self.width(widths) <= widths.row {
                break;
            }
            if let Some(at) =
                self.inline.iter().position(|slot| slot.place == place)
            {
                self.more.push(self.inline.remove(at));
                self.more.sort_by_key(|slot| (slot.place, slot.index));
            }
        }
        self
    }

    fn width(&self, widths: &BarWidths) -> f64 {
        let more = (!self.more.is_empty()).then_some(widths.more);
        self.primary
            .iter()
            .chain(&self.inline)
            .map(|slot| {
                widths
                    .controls
                    .get(slot.index as usize)
                    .copied()
                    .unwrap_or_default()
            })
            .chain(more)
            .map(|width| width + widths.gap)
            .sum::<f64>()
            - widths.gap
    }

    /// Every control under one another, as a panel of its own lists them: what
    /// plays first, then the rest in the order they are drawn.
    pub fn list(&self) -> Vec<BarSlot> {
        let mut slots = self
            .primary
            .iter()
            .chain(&self.inline)
            .chain(&self.more)
            .cloned()
            .collect::<Vec<_>>();
        slots.sort_by_key(|slot| (slot.place, slot.index));
        slots
    }
}

/// Places `controls` in one watch bar for `scope`, with `room` beside the
/// primary.
pub fn watch_bar(
    controls: &[BarControl],
    scope: BarScope,
    room: BarRoom,
) -> WatchBar {
    use DetailActionKind as K;
    let kinds = |wanted: fn(K) -> bool| {
        controls
            .iter()
            .enumerate()
            .filter_map(move |(index, control)| match control {
                BarControl::Action { kind, enabled } if wanted(*kind) => {
                    Some((index, *enabled))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let primary = kinds(|kind| {
        matches!(
            kind,
            K::Resume
                | K::Play
                | K::PlayAgain
                | K::PlayNext
                | K::PlayFromBeginning
        )
    })
    .first()
    .map(|(index, _)| *index);
    // A partly watched season or series offers both directions. The row shows
    // the first that can be taken; the other waits behind `⋯`.
    let marks = kinds(|kind| matches!(kind, K::MarkWatched | K::MarkUnwatched));
    let toggle = marks
        .iter()
        .find(|(_, enabled)| *enabled)
        .or(marks.first())
        .map(|(index, _)| *index);

    let mut placed = controls
        .iter()
        .enumerate()
        .map(|(index, control)| {
            let place = match control {
                _ if primary == Some(index) => BarPlace::Primary,
                _ if toggle == Some(index) => BarPlace::Toggle,
                BarControl::OpenSeason => BarPlace::Season,
                BarControl::PlayOn => BarPlace::PlayOn,
                BarControl::Follow => BarPlace::Follow,
                BarControl::FindPlace | BarControl::CatchUp => {
                    BarPlace::Recovery
                }
                BarControl::Action { kind, .. } => match kind {
                    K::StartOver => BarPlace::StartOver,
                    K::SaveToCollection => BarPlace::Save,
                    K::MarkWatched | K::MarkUnwatched => BarPlace::OtherToggle,
                    K::RetryWatch | K::RetryWatchWrite => BarPlace::Retry,
                    _ => BarPlace::Other,
                },
            };
            (place, index, *control)
        })
        .collect::<Vec<_>>();
    placed.sort_by_key(|(place, index, _)| (*place, *index));

    let mut bar = WatchBar::default();
    for (place, index, control) in placed {
        let slot = |short| BarSlot {
            index: index as u32,
            place,
            icon: icon(control),
            short,
        };
        let inline = match place {
            BarPlace::Save | BarPlace::Toggle => true,
            BarPlace::StartOver => {
                room == BarRoom::Wide && scope == BarScope::Title
            }
            BarPlace::Season => room == BarRoom::Wide,
            _ => false,
        };
        match place {
            BarPlace::Primary => bar.primary = Some(slot(None)),
            BarPlace::Retry => bar.retries.push(slot(None)),
            _ if inline => bar.inline.push(slot(short(control))),
            _ => bar.more.push(slot(None)),
        }
    }
    bar
}

#[cfg(test)]
mod tests {
    use super::*;
    use DetailActionKind as K;

    const SCOPE: BarScope = BarScope::Title;

    fn action(kind: K) -> BarControl {
        BarControl::Action {
            kind,
            enabled: true,
        }
    }

    fn indices(slots: &[BarSlot]) -> Vec<u32> {
        slots.iter().map(|slot| slot.index).collect()
    }

    #[test]
    fn silent_previews_and_reminders_share_the_existing_overflow() {
        let bar = watch_bar(
            &[
                action(K::Resume),
                action(K::SaveToCollection),
                action(K::MarkWatched),
                BarControl::FindPlace,
                BarControl::CatchUp,
                action(K::StartOver),
            ],
            SCOPE,
            BarRoom::Compact,
        );
        assert_eq!(indices(&bar.more), [3, 4, 5]);
        assert_eq!(bar.more[0].place, BarPlace::Recovery);
        assert_eq!(bar.more[0].icon, BarIcon::Preview);
        assert_eq!(bar.more[1].icon, BarIcon::Reminder);
        assert_eq!(bar.row().last(), Some(&BarPlace::More));
        let narrow = bar.fit(&BarWidths {
            controls: vec![180., 48., 48., 0., 0., 0.],
            more: 48.,
            gap: 6.,
            row: 300.,
        });
        assert_eq!(indices(&narrow.inline), [2]);
        assert_eq!(indices(&narrow.more), [3, 4, 5, 1]);
        assert_eq!(
            narrow.row(),
            [BarPlace::Primary, BarPlace::Toggle, BarPlace::More]
        );
    }

    /// A resumable episode with everything on offer reads the same way
    /// everywhere: a phone keeps two controls beside Play and moves the rest
    /// behind `⋯` without changing their order.
    #[test]
    fn a_phone_and_a_television_differ_only_in_what_waits_behind_more() {
        let controls = [
            action(K::Resume),
            action(K::StartOver),
            action(K::ClearProgress),
            action(K::MarkWatched),
            action(K::UndoWatch),
            BarControl::PlayOn,
            BarControl::OpenSeason,
        ];
        let wide = watch_bar(&controls, SCOPE, BarRoom::Wide);
        assert_eq!(wide.primary.as_ref().unwrap().index, 0);
        assert_eq!(indices(&wide.inline), [1, 3, 6]);
        assert_eq!(indices(&wide.more), [5, 2, 4]);

        let compact = watch_bar(&controls, SCOPE, BarRoom::Compact);
        assert_eq!(compact.primary, wide.primary);
        assert_eq!(indices(&compact.inline), [3]);
        assert_eq!(indices(&compact.more), [1, 6, 5, 2, 4]);

        // On a series, Start over would play its first episode, beside a
        // Resume that names another.
        let series = watch_bar(&controls, BarScope::Episodes, BarRoom::Wide);
        assert_eq!(indices(&series.inline), [3, 6]);
        assert_eq!(indices(&series.more), [1, 5, 2, 4]);
    }

    /// A partly watched series offers both directions; the row shows the one
    /// that can be taken, under a short name, and keeps the other reachable.
    #[test]
    fn one_watched_toggle_shows_and_the_other_direction_stays_reachable() {
        let mut controls = [
            action(K::PlayNext),
            action(K::SaveToCollection),
            action(K::MarkWatched),
            action(K::MarkUnwatched),
            BarControl::Follow,
        ];
        let bar = watch_bar(&controls, BarScope::Episodes, BarRoom::Wide);
        assert_eq!(indices(&bar.inline), [1, 2]);
        assert_eq!(bar.inline[1].short.as_ref().unwrap().en, "Mark watched");
        assert_eq!(indices(&bar.more), [4, 3]);

        controls[2] = BarControl::Action {
            kind: K::MarkWatched,
            enabled: false,
        };
        let bar = watch_bar(&controls, SCOPE, BarRoom::Wide);
        assert_eq!(indices(&bar.inline), [1, 3]);
        assert_eq!(indices(&bar.more), [4, 2]);
    }

    /// An episode's row holds every control where there is room. With less, it
    /// gives up saving first and the watched toggle last; each stays reachable
    /// behind `⋯`, and the row is never wider than the screen.
    #[test]
    fn a_row_too_wide_for_the_screen_spills_behind_more() {
        let controls = [
            action(K::Resume),
            action(K::StartOver),
            action(K::SaveToCollection),
            action(K::MarkWatched),
            BarControl::OpenSeason,
            BarControl::PlayOn,
        ];
        let mut widths = BarWidths {
            controls: vec![180.0, 100.0, 70.0, 130.0, 100.0, 9_000.0],
            more: 36.0,
            gap: 8.0,
            row: 0.0,
        };
        let mut rows = Vec::new();
        for row in (0..=660).rev() {
            widths.row = row as f64;
            let bar = watch_bar(&controls, SCOPE, BarRoom::Wide).fit(&widths);
            assert!(bar.width(&widths) <= widths.row || bar.inline.is_empty());
            let mut kept = indices(&bar.list());
            kept.sort_unstable();
            assert_eq!(kept, [0, 1, 2, 3, 4, 5]);
            let places = bar.row();
            if rows.last() != Some(&places) {
                rows.push(places);
            }
        }
        use BarPlace as P;
        assert_eq!(
            rows,
            [
                vec![
                    P::Primary,
                    P::StartOver,
                    P::Save,
                    P::Toggle,
                    P::Season,
                    P::More
                ],
                vec![P::Primary, P::StartOver, P::Toggle, P::Season, P::More],
                vec![P::Primary, P::StartOver, P::Toggle, P::More],
                vec![P::Primary, P::Toggle, P::More],
                vec![P::Primary, P::More],
            ]
        );
    }

    /// Whatever a page offers, each control is placed once, a retry is never
    /// hidden behind `⋯`, and a page that cannot play keeps its other controls.
    #[test]
    fn every_control_is_placed_exactly_once() {
        let all = [
            action(K::RetryWatch),
            action(K::PlayFromBeginning),
            action(K::StartOver),
            action(K::PlayInMpv),
            action(K::SaveToCollection),
            action(K::RetryWatchWrite),
            action(K::ClearProgress),
            action(K::MarkWatched),
            action(K::MarkUnwatched),
            action(K::UndoWatch),
            BarControl::OpenSeason,
            BarControl::PlayOn,
            BarControl::Follow,
        ];
        for (scope, room) in [
            (BarScope::Title, BarRoom::Compact),
            (BarScope::Title, BarRoom::Wide),
            (BarScope::Episodes, BarRoom::Wide),
        ] {
            for left_out in 0..=all.len() {
                let controls = all
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| *index != left_out)
                    .map(|(_, control)| *control)
                    .collect::<Vec<_>>();
                let bar = watch_bar(&controls, scope, room);
                let mut placed = bar
                    .primary
                    .iter()
                    .chain(&bar.inline)
                    .chain(&bar.more)
                    .chain(&bar.retries)
                    .map(|slot| slot.index)
                    .collect::<Vec<_>>();
                placed.sort_unstable();
                assert_eq!(
                    placed,
                    (0..controls.len() as u32).collect::<Vec<_>>()
                );
                assert_eq!(
                    bar.primary.is_some(),
                    controls.contains(&action(K::PlayFromBeginning))
                );
                assert!(bar.retries.iter().all(|slot| matches!(
                    controls[slot.index as usize],
                    BarControl::Action {
                        kind: K::RetryWatch | K::RetryWatchWrite,
                        ..
                    }
                )));
                assert!(
                    !bar.more.iter().any(|slot| slot.icon == BarIcon::Retry)
                );
            }
        }
    }
}
