//! What helps people to say which title another system means, when nobody can
//! be sure.

use super::{
    choice::{Catalog, Refusal, claimed},
    evidence::{About, Fit, ProviderId, Said, Subject, length_fit},
};
use crate::error::{MediaError, Result};
use crate::infra::media::providers::ProviderError;
use ferrex_sources::provider::Details;
use serde::{Deserialize, Serialize};

/// Looking for lengths takes a request for each title.
const MOST_COMPARED: usize = 6;

/// Why nobody can be sure which title something is.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// Several titles have its name.
    Several,
    /// No title has its name.
    #[default]
    Nothing,
    /// Titles go on where its name ends.
    CutShort,
    /// Titles have its name, and none has its length.
    Length,
    /// A newer server knows.
    #[serde(other)]
    Unknown,
}

/// What is known about something that could be several titles or none.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    pub why: Why,
    /// So many titles have its very name.
    #[serde(default)]
    pub namesakes: usize,
    /// How long it is, as the other system says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    /// What happens in it, in the same words as there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<String>,
    /// Who made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// The only title of its length among those that it could be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub likely: Option<Likely>,
    /// How long the title of its name is, if that is not its length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<u32>,
}

/// A title that something probably is. Only people decide that.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Likely {
    pub tmdb_id: u64,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u16>,
}

/// Looks for a title once more, now that the other system was asked about it
/// alone. `Ok` within is the title, if that has settled it.
pub(super) async fn look_closer(
    catalog: &dyn Catalog,
    subject: Subject,
    said: &Said,
    claims: &[ProviderId],
    details: Details,
) -> Result<std::result::Result<u64, Evidence>> {
    let choice = claimed(catalog, subject, said, claims).await?;
    let refusal = match choice.outcome {
        Ok((tmdb_id, _)) => return Ok(Ok(tmdb_id)),
        Err(refusal) => refusal,
    };
    let mut why = match refusal {
        Refusal::Tie | Refusal::NamesDiffer => Why::Several,
        Refusal::CutShort => Why::CutShort,
        _ => Why::Nothing,
    };
    let minutes = details.release.duration_ms;
    let minutes = minutes.and_then(|ms| u32::try_from(ms / 60_000).ok());
    let minutes = minutes.filter(|long| *long > 0 && subject == Subject::Film);
    let is_named_so = |one: &Fit| *one == Fit::Same;
    let names = choice.possible.iter().map(|one| one.name);
    let namesakes = names.filter(is_named_so).count();
    let mut possible: Vec<(Fit, About)> = Vec::new();
    // Nobody can compare a length that is not known.
    let compared = minutes.map_or(0, |_| MOST_COMPARED);
    for one in choice.possible.iter().take(compared) {
        match catalog.about(subject, one.title.tmdb_id).await {
            Ok(about) => possible.push((one.name, about)),
            Err(ProviderError::NotFound) => {}
            Err(error) => {
                return Err(MediaError::Internal(format!(
                    "TMDB lookup of a possible title failed: {error}"
                )));
            }
        }
    }
    let fit = |one: &About| length_fit(minutes, one.minutes);
    let mut same = possible.iter().filter(|(_, one)| fit(one) == Fit::Same);
    let likely = match (same.next(), same.next()) {
        (Some((_, one)), None) => Some(Likely {
            tmdb_id: one.title.tmdb_id,
            title: one.title.name.clone(),
            year: one.title.year,
        }),
        _ => None,
    };
    // The likeliest one of its name comes first.
    let named = possible.iter().find(|(name, _)| is_named_so(name));
    let expected = named.and_then(|(_, one)| one.minutes);
    let no_edition = expected.is_some()
        && possible.iter().all(|(_, one)| fit(one) == Fit::Different);
    if no_edition {
        why = Why::Length;
    }
    Ok(Err(Evidence {
        why,
        namesakes,
        minutes,
        story: details.story,
        by: details.by,
        likely,
        expected: expected.filter(|_| no_edition),
    }))
}

#[cfg(test)]
mod tests {
    use super::{super::choice::tests::Shelf, *};
    use ferrex_sources::offer::Release;

    fn long(minutes: Option<u64>) -> Details {
        Details {
            release: Release {
                duration_ms: minutes.map(|long| long * 60_000 + 40_000),
                ..Release::default()
            },
            story: Some("It ends well.".into()),
            ..Details::default()
        }
    }

    async fn known(name: &str, minutes: Option<u64>) -> Evidence {
        let said = Said::of_names(&[(name.to_owned(), None)]);
        let shelf = Shelf::prepared();
        let film = Subject::Film;
        let found = look_closer(&shelf, film, &said, &[], long(minutes));
        found.await.unwrap().unwrap_err()
    }

    #[tokio::test]
    async fn the_length_tells_people_which_one_it_probably_is() {
        let fall = known("The Fall", Some(117)).await;
        assert_eq!((fall.why, fall.namesakes), (Why::Several, 2));
        let likely = fall.likely.expect("one is as long");
        assert_eq!((likely.tmdb_id, likely.year), (14784, Some(2006)));
        assert_eq!(fall.story.as_deref(), Some("It ends well."));

        let unknown = known("The Fall", None).await;
        assert_eq!((unknown.why, unknown.likely), (Why::Several, None));

        let other = known("The Fall", Some(82)).await;
        assert_eq!((other.why, other.likely), (Why::Length, None));
        assert_eq!((other.minutes, other.expected), (Some(82), Some(117)));
    }

    #[tokio::test]
    async fn a_name_that_nothing_has_is_told_from_one_that_ends_early() {
        let short = known("Der Himmel ueber", Some(128)).await;
        assert_eq!(short.why, Why::CutShort);
        assert_eq!(short.likely.and_then(|one| one.year), Some(1987));
        let nothing = known("Qwertz", Some(100)).await;
        assert_eq!((nothing.why, nothing.namesakes), (Why::Nothing, 0));
        assert_eq!((nothing.likely, nothing.expected), (None, None));
    }

    #[tokio::test]
    async fn a_number_that_came_later_settles_it() {
        let said = Said::of_names(&[("The Fall".to_owned(), None)]);
        let shelf = Shelf::prepared();
        let claims = [ProviderId::Tmdb(14784)];
        let film = Subject::Film;
        let found = look_closer(&shelf, film, &said, &claims, long(None));
        assert_eq!(found.await.unwrap(), Ok(14784));
    }

    #[test]
    fn a_reason_from_a_newer_server_costs_nothing() {
        let known = r#"{"why": "by_the_moon", "minutes": 90}"#;
        let known: Evidence = serde_json::from_str(known).unwrap();
        assert_eq!((known.why, known.minutes), (Why::Unknown, Some(90)));
    }
}
