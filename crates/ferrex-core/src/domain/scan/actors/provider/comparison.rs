//! Finds out what tells the titles apart that something could have.

use std::time::Duration;

use tokio::time::{Instant, sleep_until};

use super::{
    choice::Catalog,
    decision::{Decision, Grade},
    evidence::{Household, Title},
    tmdb_match::rank_titles,
};
use crate::infra::media::providers::ProviderError;

/// Keeps questions to the catalog apart, so that a scan gets answers too.
#[derive(Debug)]
pub struct Pace {
    every: Duration,
    next: Instant,
}

impl Pace {
    pub fn new(every: Duration) -> Self {
        Self {
            every,
            next: Instant::now(),
        }
    }

    async fn wait(&mut self) {
        sleep_until(self.next).await;
        self.next = Instant::now() + self.every;
    }
}

/// Asks the catalog about every title that something could have, and judges
/// again. Another title is never chosen here.
pub async fn compare(
    catalog: &dyn Catalog,
    decision: &mut Decision,
    household: &Household,
    pace: &mut Pace,
) -> Result<(), ProviderError> {
    if let Some(chosen) = decision.chosen {
        // It may be called like the file in another country, or be as long.
        ask(catalog, chosen, decision, household, pace).await?;
        decision.judge();
        if decision.grade != Grade::Doubtful {
            decision.compared = true;
            return Ok(());
        }
    }
    if let Some(name) = decision.said.title().map(str::to_owned) {
        let year = decision.said.year();
        let mut titles: Vec<Title> = Vec::new();
        let once = usize::from(year.is_none());
        for asked in [year, None].into_iter().skip(once) {
            pace.wait().await;
            let found =
                catalog.search(decision.subject, &name, asked, None).await?;
            titles.extend(found.titles);
        }
        for entry in rank_titles(&name, year, &titles) {
            decision.offer(entry.title);
        }
    }
    let others: Vec<u64> = decision
        .candidates
        .iter()
        .map(|candidate| candidate.tmdb_id)
        .filter(|id| Some(*id) != decision.chosen)
        .collect();
    for tmdb_id in others {
        ask(catalog, tmdb_id, decision, household, pace).await?;
    }
    decision.judge();
    decision.compared = true;
    Ok(())
}

async fn ask(
    catalog: &dyn Catalog,
    tmdb_id: u64,
    decision: &mut Decision,
    household: &Household,
    pace: &mut Pace,
) -> Result<(), ProviderError> {
    pace.wait().await;
    match catalog.about(decision.subject, tmdb_id).await {
        Ok(about) => decision.learn(&about, household),
        // The catalog has no such title any more, or does not make sense.
        Err(ProviderError::NotFound | ProviderError::ParseError(_)) => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            choice::{
                choose,
                tests::{Shelf, said},
            },
            decision::{Measured, Reason},
            evidence::{Fit, Subject},
        },
        *,
    };
    use crate::types::LibraryId;
    use uuid::Uuid;

    async fn compared(decision: &mut Decision) {
        let mut pace = Pace::new(Duration::ZERO);
        let household = Household::new();
        compare(&Shelf::prepared(), decision, &household, &mut pace)
            .await
            .unwrap();
        assert!(decision.compared);
    }

    fn about(name: &str, year: Option<u16>, known: u64) -> Decision {
        let shelf = Shelf::prepared();
        Decision::of_known(
            LibraryId::new(),
            Subject::Film,
            "/film.mkv",
            Uuid::now_v7(),
            said(name, year),
            shelf.get(known),
        )
    }

    #[tokio::test]
    async fn a_wrong_title_is_shown_beside_the_right_one() {
        let mut wrong = about("Dune", Some(1984), 438631);
        assert_eq!(wrong.reasons, [Reason::YearDiffers]);
        compared(&mut wrong).await;
        assert_eq!(wrong.grade, Grade::Doubtful);
        assert_eq!(wrong.chosen, Some(438631), "nobody asked to change it");
        let [now, better] = &wrong.candidates[..] else {
            panic!("two titles");
        };
        assert_eq!((now.tmdb_id, better.tmdb_id), (438631, 841));
        assert_eq!((better.fits.year, better.minutes), (Fit::Same, Some(137)));
    }

    #[tokio::test]
    async fn a_name_from_elsewhere_settles_the_doubt() {
        let mut fine = about("Ziemlich beste Freunde", Some(2011), 77338);
        // The library knows only some of the names of a title.
        fine.candidates[0].fits.title = Fit::Different;
        fine.judge();
        assert_eq!(fine.reasons, [Reason::TitleDiffers]);
        compared(&mut fine).await;
        assert_eq!(fine.reasons, [Reason::OtherTitle]);
        assert_eq!((fine.grade, fine.candidates.len()), (Grade::Likely, 1));
    }

    #[tokio::test]
    async fn a_doubt_that_comes_later_needs_other_titles_too() {
        let mut fine = about("Dune: Part One", Some(2021), 438631);
        compared(&mut fine).await;
        assert_eq!((fine.grade, fine.candidates.len()), (Grade::Likely, 1));
        let found = Measured {
            minutes: Some(60),
            ..Measured::default()
        };
        fine.measure(found, &Household::new());
        assert_eq!(fine.grade, Grade::Doubtful);
        assert!(!fine.compared);
    }

    #[tokio::test]
    async fn a_tie_can_be_told_apart_by_the_length() {
        let (shelf, said) = (Shelf::prepared(), said("The Fall", None));
        let choice = choose(&shelf, Subject::Film, &said, None, None).await;
        let mut tie = Decision::new(
            LibraryId::new(),
            Subject::Film,
            "/film.mkv",
            said,
            &choice.unwrap(),
        );
        let found = Measured {
            minutes: Some(117),
            ..Measured::default()
        };
        tie.measure(found, &Household::new());
        compared(&mut tie).await;
        let lengths = tie.candidates.iter();
        let lengths: Vec<_> =
            lengths.map(|one| (one.tmdb_id, one.fits.length)).collect();
        assert_eq!(lengths.len(), 2);
        assert!(lengths.contains(&(14784, Fit::Same)));
        assert!(lengths.contains(&(621191, Fit::Different)));
        // It is for people to say so.
        assert_eq!((tie.grade, tie.chosen), (Grade::Unmatched, None));
        assert_eq!(tie.reasons, [Reason::SeveralFit]);
    }
}
