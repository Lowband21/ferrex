//! Work out what follows without treating a partial series as its end.
use super::*;
use ferrex_model::EpisodeReference;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Following {
    Unknown,
    Standalone,
    Last,
    Episode { id: EpisodeID, wait: bool },
}

#[derive(Clone, Copy)]
struct Entry {
    id: EpisodeID,
    file: Uuid,
    season: u16,
    number: u16,
}

impl From<&EpisodeReference> for Entry {
    fn from(value: &EpisodeReference) -> Self {
        Self {
            id: value.id,
            file: value.file.id,
            season: value.season_number.value(),
            number: value.episode_number.value(),
        }
    }
}

/// A combined file has already played all its parts. Skip consecutive
/// references to that file without skipping a server stop on any of them.
fn after(
    mut previous: Entry,
    rest: impl Iterator<Item = Option<Entry>>,
    stops: Option<&[Uuid]>,
) -> Following {
    let mut wait = false;
    for next in rest {
        let Some(next) = next else {
            return Following::Unknown;
        };
        wait |= match stops {
            Some(explicit) => explicit.contains(&previous.id.0),
            None => {
                previous.season == next.season
                    && next.number > previous.number.saturating_add(1)
            }
        };
        if previous.file != next.file || previous.file.is_nil() {
            return Following::Episode { id: next.id, wait };
        }
        previous = next;
    }
    Following::Last
}

impl Ending {
    pub(super) fn check(&self, state: &State) -> Following {
        let MediaID::Episode(episode) = self.previous.key.media else {
            return Following::Standalone;
        };
        if self.refresh.is_some() || series::unknown_end(state) == Some(episode)
        {
            return Following::Unknown;
        }
        let repo = &state.domains.ui.state.repo_accessor;
        let Ok(Media::Episode(here)) = repo.get(&self.previous.key.media)
        else {
            return Following::Unknown;
        };
        let mut current = Entry::from(here.as_ref());
        if let Some(file) = self.previous.file {
            current.file = file;
        }
        if let Some(order) = self
            .revised_order
            .as_ref()
            .or_else(|| super::super::update::episode_sequence(state))
        {
            // Empty orders and excluded episodes are deliberate single-title
            // admissions. Never fall back to a different order.
            let Some(at) =
                order.episodes.iter().position(|id| *id == episode.0)
            else {
                return Following::Standalone;
            };
            let later = &order.episodes[at + 1..];
            if later.contains(&episode.0) {
                return Following::Unknown;
            }
            let rest = later.iter().map(|id| {
                match repo.get(&MediaID::Episode(EpisodeID(*id))) {
                    Ok(Media::Episode(next))
                        if next.series_id == here.series_id
                            && next.library_id == here.library_id =>
                    {
                        Some(Entry::from(next.as_ref()))
                    }
                    _ => None,
                }
            });
            return after(current, rest, Some(&order.stop_after));
        }
        if current.season == 0 {
            return Following::Standalone;
        }
        if series::status_of_episode(state, episode)
            != series::SeriesStatus::Loaded
        {
            return Following::Unknown;
        }
        let Ok(all) = ferrex_player_media::selectors::ordered_series_episodes(
            repo,
            &here.series_id,
        ) else {
            return Following::Unknown;
        };
        let Some(at) = all.iter().position(|item| item.id == episode) else {
            return Following::Unknown;
        };
        after(
            current,
            all[at + 1..].iter().map(|item| Some(Entry::from(item))),
            None,
        )
    }
}

pub(super) fn last_label(state: &State, media: MediaID) -> &'static str {
    let repo = &state.domains.ui.state.repo_accessor;
    if let Ok(Media::Episode(episode)) = repo.get(&media)
        && let Ok(Media::Series(show)) =
            repo.get(&MediaID::Series(episode.series_id))
        && let Ok(Media::Season(season)) =
            repo.get(&MediaID::Season(episode.season_id))
        && finale(&show, &season, &episode)
    {
        return "Series finale";
    }
    "Caught up"
}

/// Being last in a library by itself says nothing about the series ending.
fn finale(
    series: &ferrex_model::Series,
    season: &ferrex_model::SeasonReference,
    episode: &EpisodeReference,
) -> bool {
    let series = &series.details;
    series
        .status
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("ended"))
        && series.in_production != Some(true)
        && series.number_of_seasons == Some(episode.season_number.value())
        && season.details.episode_count == episode.episode_number.value()
        && episode.season_number.value() != 0
        && episode.episode_number.value() != 0
        && episode.details.air_date.as_deref().is_some_and(|date| {
            chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok()
                && series.last_air_date.as_deref() == Some(date)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(number: u16, file: u128) -> Entry {
        Entry {
            id: EpisodeID(Uuid::from_u128(number.into())),
            file: Uuid::from_u128(file),
            season: 1,
            number,
        }
    }

    #[test]
    fn a_combined_file_never_starts_again_and_does_not_lose_a_stop() {
        let first = entry(1, 10);
        let second = entry(2, 10);
        let third = entry(3, 11);
        let rest = || [Some(second), Some(third)].into_iter();
        assert_eq!(
            after(first, rest(), None),
            Following::Episode {
                id: third.id,
                wait: false
            }
        );
        for stops in [[first.id.0], [second.id.0]] {
            assert_eq!(
                after(first, rest(), Some(&stops)),
                Following::Episode {
                    id: third.id,
                    wait: true
                }
            );
        }
        assert_eq!(
            after(first, [Some(second)].into_iter(), None),
            Following::Last
        );
        assert_eq!(
            after(first, [None, Some(third)].into_iter(), None),
            Following::Unknown
        );
    }

    #[test]
    fn only_an_unordered_gap_needs_an_inferred_stop() {
        let first = entry(3, 10);
        let later = entry(5, 11);
        let next = |e| std::iter::once(Some(e));
        assert_eq!(
            after(first, next(later), None),
            Following::Episode {
                id: later.id,
                wait: true
            }
        );
        assert_eq!(
            after(first, next(later), Some(&[])),
            Following::Episode {
                id: later.id,
                wait: false
            }
        );
        let premiere = Entry { season: 2, ..later };
        assert_eq!(
            after(first, next(premiere), None),
            Following::Episode {
                id: later.id,
                wait: false
            }
        );
    }
}
