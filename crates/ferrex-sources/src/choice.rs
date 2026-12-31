//! Which source plays an edition.
//!
//! One rule comes before all others: a viewer never gets another cut, a
//! picture that is clearly worse or an unchecked file without being asked.

use crate::edition::Fit;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;

/// Where a source is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// On this server's own disks.
    Here,
    /// On the server of somebody who shares it.
    Peer,
    /// At a provider that an administrator connected.
    Provider,
}

/// Whether a source can play now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// As far as anybody knows.
    Ready,
    /// Every stream that the origin allows is in use.
    Busy,
    /// The disk or the origin does not answer. It may come back.
    Offline,
    /// The origin has withdrawn the title or ended the access.
    Gone,
    /// The origin allows it, but not for this viewer.
    NotAllowed,
}

/// What a viewer sees and hears, for comparing two files.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct Quality {
    /// Height of the picture.
    pub height: Option<u32>,
    /// More than standard brightness and colour.
    pub hdr: bool,
}

impl Quality {
    /// Names that people know. A cropped 4K film has far fewer than 2160
    /// lines, so each step reaches down to where the next one begins.
    fn step(self) -> Option<u8> {
        self.height.map(|height| match height {
            1_300.. => 4,
            800.. => 3,
            600.. => 2,
            440.. => 1,
            _ => 0,
        })
    }

    /// Whether a viewer who expects `usual` would notice that this is less. An
    /// unknown size counts as less than a known one.
    pub fn is_below(self, usual: Self) -> bool {
        let smaller = match (self.step(), usual.step()) {
            (Some(one), Some(usual)) => one < usual,
            (None, Some(_)) => true,
            (_, None) => false,
        };
        smaller || (usual.hdr && !self.hdr)
    }
}

/// One thing that can play an edition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate<Id> {
    /// The source.
    pub id: Id,
    /// Its edition, as the title numbers them.
    pub edition: u32,
    /// How sure it is that the file belongs to that edition.
    pub fit: Fit,
    /// Where it is.
    pub place: Place,
    /// Whether it can play now.
    pub state: State,
    /// What it looks like.
    pub quality: Quality,
    /// Bits per second, to tell two files of one size apart.
    pub bit_rate: Option<u64>,
    /// The administrator's order of origins, the first one lowest.
    pub rank: i32,
}

/// What comes first among sources of the same edition.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Preference {
    /// This server's own files, then the others in the administrator's order.
    #[default]
    Local,
    /// The best picture, wherever it is.
    Quality,
}

/// What a viewer wants to watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wish<Id> {
    /// The edition they chose or began.
    pub edition: u32,
    /// A source they picked by hand.
    pub source: Option<Id>,
    /// What comes first.
    pub preference: Preference,
}

/// What happens when a viewer presses play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice<Id> {
    /// Play this one.
    Play(Id),
    /// Something can play, but it is not what the viewer expects. Say what
    /// is different, and play it if they agree.
    Ask {
        /// The best of what is left.
        id: Id,
        /// How it differs, most important first.
        differs: Vec<Difference>,
    },
    /// Nothing can play now.
    Nothing(Unavailable),
}

/// How a source differs from what a viewer expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Difference {
    /// Another cut, with another running time.
    Edition,
    /// Nobody checked that it is the cut it claims to be.
    Unverified,
    /// A smaller picture, or one without HDR.
    LowerQuality,
}

/// Why no source can play. The kindest reason wins: what may work again in a
/// minute comes before what is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    /// Every stream is in use.
    Busy,
    /// Does not answer.
    Offline,
    /// This viewer may not use it.
    NotAllowed,
    /// No source is left.
    Gone,
}

/// Decides what plays.
pub fn choose<Id: Clone + PartialEq>(
    candidates: &[Candidate<Id>],
    wish: &Wish<Id>,
) -> Choice<Id> {
    // Whoever picked a source by hand knows what it is.
    let picked = wish.source.as_ref().and_then(|id| {
        let mut all = candidates.iter();
        all.find(|one| one.id == *id && one.state == State::Ready)
    });
    if let Some(picked) = picked {
        return Choice::Play(picked.id.clone());
    }
    let ready = candidates.iter().filter(|one| one.state == State::Ready);
    let same = |one: &&Candidate<Id>| one.edition == wish.edition;
    let trusted = |one: &&Candidate<Id>| one.fit != Fit::Unverified;
    let best = ready
        .clone()
        .filter(same)
        .filter(trusted)
        .min_by_key(|one| order(one, wish.preference));
    let usual = usual(candidates, wish);
    let differs = |one: &Candidate<Id>| {
        let mut differs = Vec::new();
        if one.edition != wish.edition {
            differs.push(Difference::Edition);
        }
        if one.fit == Fit::Unverified {
            differs.push(Difference::Unverified);
        }
        if usual.is_some_and(|usual| one.quality.is_below(usual)) {
            differs.push(Difference::LowerQuality);
        }
        differs
    };
    // Unchecked files of the right cut come before a cut nobody asked for.
    let best = best.or_else(|| {
        ready.min_by_key(|one| {
            (one.edition != wish.edition, order(one, wish.preference))
        })
    });
    match best {
        Some(best) => {
            let differs = differs(best);
            let id = best.id.clone();
            if differs.is_empty() {
                Choice::Play(id)
            } else {
                Choice::Ask { id, differs }
            }
        }
        None => Choice::Nothing(why_not(candidates)),
    }
}

/// What a viewer gets on an ordinary day: what they picked, or the first
/// source by preference that is not gone for good. Only that makes a smaller
/// picture a surprise.
fn usual<Id: PartialEq>(
    candidates: &[Candidate<Id>],
    wish: &Wish<Id>,
) -> Option<Quality> {
    let picked = candidates.iter().find(|one| {
        wish.source.as_ref() == Some(&one.id) && one.state != State::Gone
    });
    if let Some(picked) = picked {
        return Some(picked.quality);
    }
    let expected = candidates.iter().filter(|one| {
        one.edition == wish.edition
            && one.fit != Fit::Unverified
            && !matches!(one.state, State::Gone | State::NotAllowed)
    });
    expected
        .min_by_key(|one| order(one, wish.preference))
        .map(|one| one.quality)
}

type Order = (Reverse<u8>, u8, i32, Reverse<bool>, Reverse<u64>);

fn order<Id>(one: &Candidate<Id>, preference: Preference) -> Order {
    let place = match one.place {
        Place::Here => 0,
        Place::Peer | Place::Provider => 1,
    };
    let step = Reverse(one.quality.step().unwrap_or(0));
    let hdr = Reverse(one.quality.hdr);
    let rate = Reverse(one.bit_rate.unwrap_or(0));
    match preference {
        // Several files of its own go by their picture as well.
        Preference::Local if place == 0 => {
            (Reverse(u8::MAX), 0, 0, hdr, Reverse(rank_of(one)))
        }
        Preference::Local => (Reverse(0), place, one.rank, hdr, rate),
        Preference::Quality => (step, place, one.rank, hdr, rate),
    }
}

/// Size before bit rate, in one number.
fn rank_of<Id>(one: &Candidate<Id>) -> u64 {
    let step = u64::from(one.quality.step().unwrap_or(0));
    step << 56 | one.bit_rate.unwrap_or(0).min((1 << 56) - 1)
}

fn why_not<Id>(candidates: &[Candidate<Id>]) -> Unavailable {
    let any = |state| candidates.iter().any(|one| one.state == state);
    if any(State::Busy) {
        Unavailable::Busy
    } else if any(State::Offline) {
        Unavailable::Offline
    } else if any(State::NotAllowed) {
        Unavailable::NotAllowed
    } else {
        Unavailable::Gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UHD: Quality = Quality {
        height: Some(2160),
        hdr: true,
    };
    const FHD: Quality = Quality {
        height: Some(1080),
        hdr: false,
    };
    const HD: Quality = Quality {
        height: Some(720),
        hdr: false,
    };

    fn source(
        id: &'static str,
        place: Place,
        quality: Quality,
    ) -> Candidate<&'static str> {
        Candidate {
            id,
            edition: 0,
            fit: Fit::Same,
            place,
            state: State::Ready,
            quality,
            bit_rate: None,
            rank: 0,
        }
    }

    const WISH: Wish<&str> = Wish {
        edition: 0,
        source: None,
        preference: Preference::Local,
    };

    #[test]
    fn a_file_on_this_server_comes_first() {
        let all = [
            source("provider", Place::Provider, UHD),
            source("own", Place::Here, FHD),
            source("friend", Place::Peer, UHD),
        ];
        assert_eq!(choose(&all, &WISH), Choice::Play("own"));
        let best = Wish {
            preference: Preference::Quality,
            ..WISH
        };
        assert_eq!(choose(&all, &best), Choice::Play("provider"));
        let picked = Wish {
            source: Some("friend"),
            ..WISH
        };
        assert_eq!(choose(&all, &picked), Choice::Play("friend"));
    }

    #[test]
    fn the_best_of_its_own_files_plays() {
        let small = source("small", Place::Here, HD);
        let big = source("big", Place::Here, FHD);
        assert_eq!(choose(&[small, big], &WISH), Choice::Play("big"));
    }

    #[test]
    fn an_equal_source_steps_in_without_a_question() {
        let mut own = source("own", Place::Here, FHD);
        own.state = State::Offline;
        let friend = source("friend", Place::Peer, FHD);
        assert_eq!(choose(&[own, friend], &WISH), Choice::Play("friend"));
    }

    #[test]
    fn a_worse_picture_is_a_question() {
        let mut own = source("own", Place::Here, UHD);
        own.state = State::Offline;
        let provider = source("provider", Place::Provider, HD);
        let asked = Choice::Ask {
            id: "provider",
            differs: vec![Difference::LowerQuality],
        };
        assert_eq!(choose(&[own.clone(), provider.clone()], &WISH), asked);
        // Once the good file is gone for good, this is what there is.
        own.state = State::Gone;
        assert_eq!(choose(&[own, provider], &WISH), Choice::Play("provider"));
    }

    #[test]
    fn what_a_viewer_picked_is_what_they_expect() {
        let own = source("own", Place::Here, FHD);
        let mut picked = source("picked", Place::Provider, UHD);
        picked.state = State::Offline;
        let wish = Wish {
            source: Some("picked"),
            ..WISH
        };
        let asked = Choice::Ask {
            id: "own",
            differs: vec![Difference::LowerQuality],
        };
        assert_eq!(choose(&[own.clone(), picked.clone()], &wish), asked);
        // Nobody can have it any more, so nobody is asked about it.
        picked.state = State::Gone;
        assert_eq!(choose(&[own, picked], &wish), Choice::Play("own"));
    }

    #[test]
    fn another_cut_or_an_unchecked_file_is_a_question() {
        let mut own = source("own", Place::Here, FHD);
        own.state = State::Offline;
        let mut unchecked = source("unchecked", Place::Provider, FHD);
        unchecked.fit = Fit::Unverified;
        let mut longer = source("longer", Place::Peer, FHD);
        longer.edition = 1;
        let all = [own.clone(), longer.clone(), unchecked];
        let asked = Choice::Ask {
            id: "unchecked",
            differs: vec![Difference::Unverified],
        };
        assert_eq!(choose(&all, &WISH), asked);
        let asked = Choice::Ask {
            id: "longer",
            differs: vec![Difference::Edition],
        };
        assert_eq!(choose(&[own, longer], &WISH), asked);
    }

    #[test]
    fn a_source_picked_by_hand_is_not_replaced_by_another_cut() {
        let mut picked = source("picked", Place::Provider, FHD);
        picked.edition = 1;
        picked.state = State::Busy;
        let own = source("own", Place::Here, FHD);
        let wish = Wish {
            edition: 1,
            source: Some("picked"),
            ..WISH
        };
        let asked = Choice::Ask {
            id: "own",
            differs: vec![Difference::Edition],
        };
        assert_eq!(choose(&[picked, own], &wish), asked);
    }

    #[test]
    fn the_reason_with_hope_is_the_one_shown() {
        let with = |state| Candidate {
            state,
            ..source("one", Place::Peer, FHD)
        };
        let cases = [
            (
                vec![State::Gone, State::Offline, State::Busy],
                Unavailable::Busy,
            ),
            (vec![State::Gone, State::Offline], Unavailable::Offline),
            (
                vec![State::Gone, State::NotAllowed],
                Unavailable::NotAllowed,
            ),
            (vec![State::Gone], Unavailable::Gone),
            (vec![], Unavailable::Gone),
        ];
        for (states, reason) in cases {
            let all: Vec<_> = states.into_iter().map(with).collect();
            assert_eq!(choose(&all, &WISH), Choice::Nothing(reason));
        }
    }

    #[test]
    fn a_cropped_film_keeps_its_name() {
        let cropped = Quality {
            height: Some(1600),
            hdr: true,
        };
        assert!(!cropped.is_below(UHD));
        let cropped = Quality {
            height: Some(800),
            hdr: false,
        };
        assert!(!cropped.is_below(FHD));
        assert!(HD.is_below(FHD));
        assert!(FHD.is_below(UHD));
        assert!(Quality::default().is_below(HD));
        assert!(!HD.is_below(Quality::default()));
    }
}
