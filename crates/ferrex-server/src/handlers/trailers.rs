//! The trailers of a film or a series, for the page of that title.

use std::path::Path;

use axum::{
    Extension, Json,
    extract::{self, State},
};
use ferrex_core::{
    api::{ApiResponse, types::trailers::Trailer},
    database::repositories::trailers::{KeptTrailer, Trailers},
    domain::{
        content_access::AuthorizedCorpus,
        scan::trailers::{is_teaser, season_of},
    },
};
use uuid::Uuid;

use crate::infra::{app_state::AppState, errors::AppResult};

/// A title that somebody may not see has none for them, like one that does not
/// exist.
pub async fn of_title(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    extract::Path(title): extract::Path<Uuid>,
) -> AppResult<Json<ApiResponse<Vec<Trailer>>>> {
    let trailers = Trailers::new(state.postgres().pool().clone());
    let trailers = trailers.of(&corpus, title).await?;
    Ok(Json(ApiResponse::success(named(trailers))))
}

/// What is about all of a series comes first, then one season after the other,
/// and everywhere the trailers before the teasers. Those that would have the
/// same name are counted.
fn named(kept: Vec<KeptTrailer>) -> Vec<Trailer> {
    let mut all: Vec<_> = kept
        .into_iter()
        .map(|one| {
            let path = Path::new(&one.path);
            let season = one
                .is_of_series
                .then(|| season_of(path, Path::new(&one.seen_in)))
                .flatten();
            ((season, is_teaser(path)), one)
        })
        .collect();
    all.sort_by(|(about, one), (other_about, other)| {
        about
            .cmp(other_about)
            .then_with(|| one.path.cmp(&other.path))
    });
    let mut trailers = Vec::with_capacity(all.len());
    for same in all.chunk_by(|(about, _), (other, _)| about == other) {
        for (before, ((season, is_teaser), one)) in same.iter().enumerate() {
            let mut name = name(*season, *is_teaser);
            if same.len() > 1 {
                name = format!("{name} {}", before + 1);
            }
            trailers.push(Trailer {
                id: one.id,
                name,
                seconds: one.seconds.map(|long| long.round() as u32),
            });
        }
    }
    trailers
}

fn name(season: Option<u16>, is_teaser: bool) -> String {
    match (season, is_teaser) {
        (None, false) => "Trailer".into(),
        (None, true) => "Teaser".into(),
        (Some(0), false) => "Specials trailer".into(),
        (Some(0), true) => "Specials teaser".into(),
        (Some(season), false) => format!("Season {season} trailer"),
        (Some(season), true) => format!("Season {season} teaser"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(is_of_series: bool, files: &[(&str, &str)]) -> Vec<String> {
        let kept = files.iter().map(|(folder, name)| KeptTrailer {
            id: Uuid::nil(),
            path: format!("{folder}/{name}"),
            seen_in: (*folder).to_owned(),
            is_of_series,
            seconds: Some(147.6),
        });
        let trailers = named(kept.collect()).into_iter().map(|trailer| {
            assert_eq!(trailer.seconds, Some(148));
            trailer.name
        });
        trailers.collect()
    }

    #[test]
    fn trailers_of_a_film_are_counted_only_if_there_are_several() {
        let folder = "/films/Season 2 (2020)";
        let one = [(folder, "Season 2 Teaser.mkv"), (folder, "Trailer.mkv")];
        assert_eq!(names(false, &one), ["Trailer", "Teaser"]);
        let two = [(folder, "trailer.mkv"), (folder, "Final Trailer.mkv")];
        assert_eq!(names(false, &two), ["Trailer 1", "Trailer 2"]);
        assert!(names(false, &[]).is_empty());
    }

    #[test]
    fn trailers_of_a_series_say_which_season_they_are_about() {
        let files = [
            ("/series/Dark/Season 2", "Teaser.mkv"),
            ("/series/Dark/Season 2", "Trailer.mkv"),
            ("/series/Dark/Specials", "Trailer.mkv"),
            ("/series/Dark", "Dark Season 1 Trailer.mkv"),
            ("/series/Dark", "Dark S01 Trailer 2.mkv"),
            ("/series/Dark", "Dark Teaser.mkv"),
        ];
        let expected = [
            "Teaser",
            "Specials trailer",
            "Season 1 trailer 1",
            "Season 1 trailer 2",
            "Season 2 trailer",
            "Season 2 teaser",
        ];
        assert_eq!(names(true, &files), expected);
    }
}
