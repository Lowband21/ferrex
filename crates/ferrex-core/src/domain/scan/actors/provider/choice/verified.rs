//! Automatic anime imports use the complete title and the catalog's
//! own details. Votes, prefix matches and a nearby year are good hints
//! for a reviewer but cannot decide the initial watch identity.
use super::*;

fn folded(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl Found {
    fn verified_id(
        &self,
        name: &str,
        year: Option<u16>,
    ) -> std::result::Result<u64, Refusal> {
        let name = folded(name);
        if name.is_empty() {
            return Err(Refusal::NoTitle);
        }
        if self.more {
            return Err(Refusal::Tie);
        }
        let mut id = None;
        for title in &self.titles {
            if ![&title.name, &title.original_name]
                .iter()
                .any(|value| folded(value) == name)
            {
                continue;
            }
            if year.zip(title.year).is_some_and(|(a, b)| a != b) {
                continue;
            }
            if title.tmdb_id == 0
                || title.tmdb_id > i32::MAX as u64
                || year.is_some() && title.year.is_none()
            {
                return Err(Refusal::NothingFits);
            }
            if id.replace(title.tmdb_id).is_some() {
                return Err(Refusal::Tie);
            }
        }
        id.ok_or(if self.titles.is_empty() {
            Refusal::NothingFound
        } else {
            Refusal::NothingFits
        })
    }

    pub fn unique_title(&self, name: &str, year: Option<u16>) -> Option<u64> {
        self.verified_id(name, year).ok()
    }
}

impl About {
    pub fn confirms(&self, id: u64, name: &str, year: Option<u16>) -> bool {
        let name = folded(name);
        !name.is_empty()
            && id != 0
            && id <= i32::MAX as u64
            && self.title.tmdb_id == id
            && year.is_none_or(|v| self.title.year == Some(v))
            && [&self.title.name, &self.title.original_name]
                .into_iter()
                .chain(&self.other_names)
                .any(|other| folded(other) == name)
    }
}

// Only used for a new, unreviewed profile title. Explicit corrections
// and existing provider or local decisions are handled by the caller.
pub(in crate::domain::scan::actors::provider) async fn anime_title(
    catalog: &dyn Catalog,
    subject: Subject,
    said: &Said,
    region: Option<&str>,
) -> Choice {
    let Some(name) = said
        .title()
        .filter(|v| !is_no_title(subject, v) && !v.trim().is_empty())
    else {
        return Choice::refused(Refusal::NoTitle);
    };
    let year = said.year();
    let mut seen = LookedUp::new();
    let mut identifier = None;
    for id in &said.ids {
        if seen.iter().any(|(known, _)| *known == id.value) {
            continue;
        }
        if seen.len() >= 8 {
            return Choice::refused(Refusal::IdsConflict);
        }
        let number = match &id.value {
            ProviderId::Tmdb(number) => Some(*number),
            other => catalog.number_of(subject, other).await.ok().flatten(),
        };
        seen.push((id.value.clone(), number));
        let Some(id) = number.filter(|&n| n > 0 && n <= i32::MAX as u64) else {
            return Choice {
                looked_up: seen,
                ..Choice::refused(Refusal::UnknownId)
            };
        };
        if identifier
            .replace(id)
            .is_some_and(|previous| previous != id)
        {
            return Choice {
                looked_up: seen,
                ..Choice::refused(Refusal::IdsConflict)
            };
        }
    }

    let mut choice = if let Some(id) = identifier {
        Choice {
            looked_up: seen,
            ..Choice::known(id, How::Id)
        }
    } else {
        let Ok(found) = catalog.search(subject, name, year, region).await
        else {
            return Choice::refused(Refusal::NothingFound);
        };
        let ranked = rank_titles(name, year, &found.titles);
        let outcome = found.verified_id(name, year).and_then(|id| {
            match (subject, year) {
                (Subject::Film, None) => Err(Refusal::NothingFits),
                (_, None) => Ok((id, How::TitleOnly)),
                (_, Some(_)) => Ok((id, How::TitleAndYear)),
            }
        });
        Choice::of(outcome, possible(&ranked))
    };
    let Ok((id, _)) = choice.outcome else {
        return choice;
    };
    let Ok(about) = catalog.about(subject, id).await else {
        choice.outcome = Err(if identifier.is_some() {
            Refusal::UnknownId
        } else {
            Refusal::NothingFound
        });
        return choice;
    };
    if choice.possible.is_empty() {
        choice.possible.push(Possible {
            title: about.title.clone(),
            name: title_fit(Some(name), &about),
        });
    }
    if !about.confirms(id, name, year)
        || !said.also.is_empty()
            && !said
                .also
                .iter()
                .any(|other| about.confirms(id, &other.title, other.year))
    {
        choice.outcome = Err(Refusal::NamesDiffer);
    }
    choice
}

#[cfg(test)]
mod tests {
    use super::{
        super::tests::{Shelf, said},
        *,
    };
    use crate::domain::scan::actors::provider::evidence::Told;

    #[tokio::test]
    async fn catalog_review_profile_catalog_rejects_guesses_and_conflicting_hints()
     {
        use Subject::{Film, Series};
        let archive = Shelf::prepared();
        let exact =
            anime_title(&archive, Film, &said("The Fall", Some(2006)), None)
                .await;
        assert_eq!(exact.outcome, Ok((14784, How::TitleAndYear)));
        for year in [None, Some(2007)] {
            assert!(
                anime_title(&archive, Film, &said("The Fall", year), None)
                    .await
                    .outcome
                    .is_err()
            );
        }
        let both =
            anime_title(&archive, Series, &said("The Office", None), None)
                .await;
        assert_eq!(both.outcome, Err(Refusal::Tie));
        assert_eq!(both.possible.len(), 2);
        let original = anime_title(
            &archive,
            Series,
            &said("La casa de papel", None),
            None,
        )
        .await;
        assert_eq!(original.outcome, Ok((71446, How::TitleOnly)));
        let mut alias = said("Haus des Geldes", Some(2017));
        alias.add_hint(vec![ProviderId::Tmdb(71446)]);
        let known = anime_title(&archive, Series, &alias, None).await;
        assert_eq!(known.outcome, Ok((71446, How::Id)));
        alias.also.push(Reading {
            title: "A different series".into(),
            year: None,
            from: Source::Folder,
        });
        assert_eq!(
            anime_title(&archive, Series, &alias, None).await.outcome,
            Err(Refusal::NamesDiffer)
        );

        let mut hinted = said("The Fall", None);
        hinted.add_hint(vec![ProviderId::Imdb("tt0460791".into())]);
        assert_eq!(
            anime_title(&archive, Film, &hinted, None).await.outcome,
            Ok((14784, How::Id))
        );
        hinted.ids.push(Told {
            value: ProviderId::Tmdb(621191),
            from: Source::Nfo,
        });
        assert_eq!(
            anime_title(&archive, Film, &hinted, None).await.outcome,
            Err(Refusal::IdsConflict)
        );
        hinted.ids.pop();
        hinted.add_hint(vec![ProviderId::Tmdb(4400000)]);
        assert_eq!(
            anime_title(&archive, Film, &hinted, None).await.outcome,
            Err(Refusal::IdsConflict)
        );
    }

    #[test]
    fn catalog_review_provider_must_return_a_complete_title() {
        let mut title = Title {
            tmdb_id: 42,
            name: "The Quay".into(),
            year: Some(2021),
            ..Default::default()
        };
        let mut found = Found {
            titles: vec![title.clone()],
            more: true,
        };
        assert_eq!(found.unique_title("THE QUAY", Some(2021)), None);
        found.more = false;
        assert_eq!(found.unique_title("THE  QUAY", Some(2021)), Some(42));
        assert_eq!(found.unique_title("The", Some(2021)), None);
        title.year = None;
        title.tmdb_id = 41;
        found.titles.push(title);
        assert_eq!(found.unique_title("The Quay", Some(2021)), None);
        let about = About {
            title: found.titles[0].clone(),
            ..Default::default()
        };
        assert!(!about.confirms(41, "The Quay", Some(2021)));
        assert!(!about.confirms(42, "The Quay", Some(2020)));
        assert!(!about.confirms(42, "The Quay II", Some(2021)));
    }
}
