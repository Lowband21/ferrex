//! What programs know about a file finds its way to whoever has to match it.

use ferrex_core::{
    database::repositories::match_hints::{Hint, MatchHints, TitleIds, hinted},
    error::Result,
};
use sqlx::PgPool;
use std::path::{Path, PathBuf};

fn film(tmdb: i64) -> TitleIds {
    TitleIds {
        tmdb: Some(tmdb),
        ..TitleIds::default()
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_file_has_the_ids_of_the_nearest_folder(pool: PgPool) -> Result<()> {
    let films = MatchHints::new(pool.clone(), "film-finder");
    let shows = MatchHints::new(pool.clone(), "series-finder");
    let about = async |path: &str| hinted(&pool, Path::new(path)).await;
    let by = |program: &str, ids: TitleIds| {
        let program = program.to_owned();
        Some(Hint { program, ids })
    };

    films.hint(Path::new("/m/Heat (1995)"), &film(949)).await?;
    films
        .hint(Path::new("/m/Unknown"), &TitleIds::default())
        .await?;
    let heat = about("/m/Heat (1995)/Heat.mkv").await?;
    assert_eq!(heat, by("film-finder", film(949)));
    assert_eq!(about("/m/Heat (1995) 2/Heat.mkv").await?, None);
    assert_eq!(about("/m/Unknown/Unknown.mkv").await?, None);

    let dark = TitleIds {
        tmdb: Some(70523),
        tvdb: Some(334824),
        imdb: Some("tt5753856".into()),
    };
    let series: PathBuf = "/tv/Dark".into();
    shows.hint_all(&[(series.clone(), dark.clone())]).await?;
    let episode = "/tv/Dark/Season 01/Dark S01E01.mkv";
    let dark = by("series-finder", dark);
    assert_eq!(about(episode).await?, dark);

    // The whole list of a program replaces what it said before, and only
    // that. A title that stands in it twice is no mistake worth failing for.
    let ronin: PathBuf = "/m/Ronin (1998)".into();
    let list = [(ronin.clone(), film(8195)), (ronin.clone(), film(8195))];
    films.hint_all(&list).await?;
    assert_eq!(about("/m/Heat (1995)").await?, None);
    let ronin = about("/m/Ronin (1998)").await?;
    assert_eq!(ronin, by("film-finder", film(8195)));
    films.forget().await?;
    assert_eq!(about("/m/Ronin (1998)").await?, None);
    assert_eq!(about(episode).await?, dark);
    Ok(())
}
