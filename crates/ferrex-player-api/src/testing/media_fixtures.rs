//! Deterministic references for isolated API, controller and native regressions.
use ferrex_core::player_prelude::{MovieBatchId, MovieReference};
use ferrex_model::{
    EnhancedMovieDetails, LibraryId, MediaFile, MediaID, MovieID,
    details::ExternalIds, image::MediaImages, titles::MovieTitle,
    urls::MovieURL,
};
use uuid::Uuid;
fn movie_details(id: u64, title: &str) -> EnhancedMovieDetails {
    EnhancedMovieDetails {
        original_language: None,
        metadata_coverage: Vec::new(),
        id,
        title: title.to_string(),
        original_title: None,
        overview: None,
        release_date: None,
        runtime: None,
        vote_average: None,
        vote_count: None,
        popularity: None,
        content_rating: None,
        content_ratings: Vec::new(),
        release_dates: Vec::new(),
        genres: Vec::new(),
        spoken_languages: Vec::new(),
        production_companies: Vec::new(),
        production_countries: Vec::new(),
        homepage: None,
        status: None,
        tagline: None,
        budget: None,
        revenue: None,
        poster_path: None,
        backdrop_path: None,
        logo_path: None,
        primary_poster_iid: None,
        primary_backdrop_iid: None,
        images: MediaImages::default(),
        cast: Vec::new(),
        crew: Vec::new(),
        videos: Vec::new(),
        keywords: Vec::new(),
        external_ids: ExternalIds::default(),
        alternative_titles: Vec::new(),
        translations: Vec::new(),
        collection: None,
        recommendations: Vec::new(),
        similar: Vec::new(),
    }
}

pub fn movie_reference(
    library_id: LibraryId,
    batch_id: MovieBatchId,
    index: u64,
) -> MovieReference {
    let movie_id = MovieID(Uuid::from_u128(10_000 + u128::from(index)));
    let title = format!("Movie {index:03}");
    MovieReference {
        id: movie_id,
        library_id,
        batch_id: Some(batch_id),
        tmdb_id: index,
        title: MovieTitle::from(title.clone()),
        details: movie_details(index, &title),
        endpoint: MovieURL::from(format!("/media/{index}")),
        file: MediaFile {
            id: Uuid::from_u128(20_000 + u128::from(index)),
            media_id: MediaID::Movie(movie_id),
            path: std::path::PathBuf::from(format!("/tmp/movie-{index}.mkv")),
            filename: format!("movie-{index}.mkv"),
            size: index + 1,
            discovered_at: ferrex_model::chrono::Utc::now(),
            created_at: ferrex_model::chrono::Utc::now(),
            media_file_metadata: None,
            library_id,
        },
        theme_color: None,
    }
}
